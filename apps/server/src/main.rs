use std::{
    env,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use agent_domain::{
    AgentEvent, AgentProfile, CliCapabilities, CliProvider, CliSession, PermissionMode,
    ProviderSettings, Run, StoredUser, UserAccount,
};
use agent_providers::OpenAiCompatibleProvider;
use agent_runtime::{AgentRuntime, EventHub, RuntimeError};
use agent_storage::{SqliteStore, StorageError};
use axum::{
    Extension, Json, Router,
    body::Body,
    extract::{Path as AxumPath, Query, State, WebSocketUpgrade, ws::Message},
    http::{Request, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use cli_sessions::{CliLaunch, CliSessionError, CliSessionManager};
use ring::{
    digest, pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::signal;
use tower_http::{cors::CorsLayer, trace::TraceLayer};
use tracing::{info, warn};
use uuid::Uuid;

#[derive(Clone)]
struct AppState {
    cli_sessions: CliSessionManager,
    store: SqliteStore,
    event_hub: EventHub,
    workspace_root: PathBuf,
    default_llm: Option<LlmConfig>,
}

#[derive(Clone)]
struct AuthUser {
    id: Uuid,
    username: String,
    created_at: DateTime<Utc>,
    token_hash: String,
}

#[derive(Debug, Deserialize)]
struct CreateRunRequest {
    message: String,
    #[serde(default = "default_workspace")]
    workspace_path: String,
    system_prompt: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UpdatePermissionModeRequest {
    permission_mode: PermissionMode,
}

#[derive(Debug, Deserialize)]
struct ContinueRunRequest {
    message: String,
}

#[derive(Debug, Deserialize)]
struct DecisionRequest {
    approved: bool,
}

#[derive(Debug, Deserialize)]
struct CreateCliSessionRequest {
    agent_id: Option<String>,
    provider: Option<CliProvider>,
    name: Option<String>,
    #[serde(default = "default_workspace")]
    workspace_path: String,
}

#[derive(Debug, Deserialize)]
struct CredentialsRequest {
    username: String,
    password: String,
}

#[derive(Debug, Serialize)]
struct AuthStatusResponse {
    registration_required: bool,
}

#[derive(Debug, Serialize)]
struct AuthResponse {
    token: String,
    user: agent_domain::UserAccount,
}

#[derive(Debug, Serialize)]
struct ProviderSettingsResponse {
    api_base: String,
    model: String,
    models: Vec<String>,
    api_key_configured: bool,
    api_key_hint: Option<String>,
    source: &'static str,
}

#[derive(Debug, Deserialize)]
struct UpdateProviderSettingsRequest {
    api_base: String,
    model: String,
    #[serde(default)]
    models: Vec<String>,
    api_key: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UpdateRunModelRequest {
    model: String,
}

#[derive(Debug, Clone, Serialize)]
struct AgentDefinition {
    id: String,
    name: String,
    kind: &'static str,
    built_in: bool,
    available: bool,
    detail: String,
    command: Option<String>,
    args: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct AgentProfileRequest {
    name: String,
    command: String,
    #[serde(default)]
    args: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum TerminalClientMessage {
    Submit { text: String },
    Input { text: String },
    Key { key: String },
    Resize { columns: u16, rows: u16 },
}

#[derive(Debug, Deserialize)]
struct EventQuery {
    #[serde(default)]
    after: i64,
}

#[derive(Debug, Deserialize)]
struct ListQuery {
    #[serde(default = "default_limit")]
    limit: i64,
}

#[derive(Debug, Serialize)]
struct HealthResponse {
    status: &'static str,
    version: &'static str,
    built_in_provider: bool,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "agent_server=info,tower_http=info".into()),
        )
        .init();

    let config = Config::from_env()?;
    ensure_sqlite_parent(&config.database_url)?;
    let store = SqliteStore::connect(&config.database_url).await?;
    if config.llm.is_none() {
        info!("LLM_API_* is not configured; Relay Agent can be configured after login");
    }
    let cli_sessions = CliSessionManager::new(store.clone(), config.workspace_root.clone());
    let state = AppState {
        cli_sessions,
        store,
        event_hub: EventHub::default(),
        workspace_root: config.workspace_root,
        default_llm: config.llm,
    };

    let protected = Router::new()
        .route("/api/v1/auth/me", get(auth_me))
        .route("/api/v1/auth/logout", post(logout))
        .route(
            "/api/v1/settings/provider",
            get(get_provider_settings).put(update_provider_settings),
        )
        .route(
            "/api/v1/agents",
            get(list_agents).post(create_agent_profile),
        )
        .route(
            "/api/v1/agents/{agent_id}",
            axum::routing::put(update_agent_profile).delete(delete_agent_profile),
        )
        .route("/api/v1/runs", post(create_run).get(list_runs))
        .route("/api/v1/runs/{run_id}", get(get_run))
        .route("/api/v1/runs/{run_id}/messages", post(continue_run))
        .route(
            "/api/v1/runs/{run_id}/permission-mode",
            axum::routing::put(update_permission_mode),
        )
        .route(
            "/api/v1/runs/{run_id}/model",
            axum::routing::put(update_run_model),
        )
        .route("/api/v1/runs/{run_id}/events", get(list_events))
        .route("/api/v1/runs/{run_id}/events/ws", get(run_events_ws))
        .route(
            "/api/v1/tool-calls/{tool_call_id}/decision",
            post(decide_tool),
        )
        .route("/api/v1/cli/capabilities", get(cli_capabilities))
        .route(
            "/api/v1/cli/sessions",
            post(create_cli_session).get(list_cli_sessions),
        )
        .route("/api/v1/cli/sessions/{session_id}", get(get_cli_session))
        .route(
            "/api/v1/cli/sessions/{session_id}/resume",
            post(resume_cli_session),
        )
        .route(
            "/api/v1/cli/sessions/{session_id}/stop",
            post(stop_cli_session),
        )
        .route(
            "/api/v1/cli/sessions/{session_id}/terminal/ws",
            get(cli_terminal_ws),
        )
        .route_layer(middleware::from_fn_with_state(state.clone(), require_auth));

    let app = Router::new()
        .route("/api/v1/health", get(health))
        .route("/api/v1/auth/status", get(auth_status))
        .route("/api/v1/auth/register", post(register))
        .route("/api/v1/auth/login", post(login))
        .merge(protected)
        .layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http())
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(config.bind).await?;
    info!(address = %config.bind, "agent server listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

async fn health(State(state): State<AppState>) -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
        built_in_provider: state.default_llm.is_some(),
    })
}

async fn auth_status(State(state): State<AppState>) -> ApiResult<Json<AuthStatusResponse>> {
    Ok(Json(AuthStatusResponse {
        registration_required: !state.store.has_users().await?,
    }))
}

async fn register(
    State(state): State<AppState>,
    Json(request): Json<CredentialsRequest>,
) -> ApiResult<(StatusCode, Json<AuthResponse>)> {
    if state.store.has_users().await? {
        return Err(ApiError::conflict("local account has already been created"));
    }
    let username = validate_credentials(&request)?;
    let user = StoredUser {
        id: Uuid::new_v4(),
        username,
        password_hash: hash_password(request.password.as_bytes())?,
        created_at: Utc::now(),
    };
    state.store.create_user(&user).await?;
    let response = create_login(&state, user).await?;
    Ok((StatusCode::CREATED, Json(response)))
}

async fn login(
    State(state): State<AppState>,
    Json(request): Json<CredentialsRequest>,
) -> ApiResult<Json<AuthResponse>> {
    let username = request.username.trim();
    let user = state
        .store
        .user_by_username(username)
        .await?
        .filter(|user| verify_password(request.password.as_bytes(), &user.password_hash))
        .ok_or_else(|| ApiError::unauthorized("username or password is incorrect"))?;
    Ok(Json(create_login(&state, user).await?))
}

async fn auth_me(Extension(user): Extension<AuthUser>) -> Json<UserAccount> {
    Json(UserAccount {
        id: user.id,
        username: user.username,
        created_at: user.created_at,
    })
}

async fn logout(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
) -> ApiResult<StatusCode> {
    state.store.delete_auth_session(&user.token_hash).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_provider_settings(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
) -> ApiResult<Json<ProviderSettingsResponse>> {
    let stored = state.store.provider_settings(user.id).await?;
    let (settings, source) = match stored {
        Some(settings) => (Some(settings), "settings"),
        None => (
            state.default_llm.clone().map(|value| ProviderSettings {
                user_id: user.id,
                api_base: value.api_base,
                api_key: value.api_key,
                models: vec![value.model.clone()],
                model: value.model,
                updated_at: Utc::now(),
            }),
            "environment",
        ),
    };
    let response = match settings {
        Some(settings) => ProviderSettingsResponse {
            api_base: settings.api_base,
            model: settings.model,
            models: settings.models,
            api_key_configured: !settings.api_key.is_empty(),
            api_key_hint: mask_secret(&settings.api_key),
            source,
        },
        None => ProviderSettingsResponse {
            api_base: String::new(),
            model: String::new(),
            models: Vec::new(),
            api_key_configured: false,
            api_key_hint: None,
            source: "none",
        },
    };
    Ok(Json(response))
}

async fn update_provider_settings(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Json(request): Json<UpdateProviderSettingsRequest>,
) -> ApiResult<Json<ProviderSettingsResponse>> {
    let api_base = request.api_base.trim().trim_end_matches('/').to_owned();
    let model = request.model.trim().to_owned();
    let models = normalize_models(request.models, &model)?;
    if !(api_base.starts_with("http://") || api_base.starts_with("https://")) {
        return Err(ApiError::bad_request(
            "API URL must start with http:// or https://",
        ));
    }
    let existing = match state.store.provider_settings(user.id).await? {
        Some(settings) => Some(settings),
        None => effective_provider_settings(&state, user.id).await?,
    };
    let api_key = request
        .api_key
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .or_else(|| existing.map(|value| value.api_key))
        .ok_or_else(|| ApiError::bad_request("API key cannot be empty"))?;
    let settings = ProviderSettings {
        user_id: user.id,
        api_base,
        api_key,
        model,
        models,
        updated_at: Utc::now(),
    };
    state.store.upsert_provider_settings(&settings).await?;
    Ok(Json(ProviderSettingsResponse {
        api_base: settings.api_base,
        model: settings.model,
        models: settings.models,
        api_key_configured: true,
        api_key_hint: mask_secret(&settings.api_key),
        source: "settings",
    }))
}

async fn create_run(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Json(request): Json<CreateRunRequest>,
) -> ApiResult<Json<Run>> {
    if request.message.trim().is_empty() {
        return Err(ApiError::bad_request("message cannot be empty"));
    }
    let runtime = runtime_for(&state, user.id).await?;
    let run = runtime
        .create_run(
            request.message,
            request.workspace_path,
            request.system_prompt,
        )
        .await?;
    Ok(Json(run))
}

async fn continue_run(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    AxumPath(run_id): AxumPath<Uuid>,
    Json(request): Json<ContinueRunRequest>,
) -> ApiResult<Json<Run>> {
    let message = request.message.trim();
    if message.is_empty() {
        return Err(ApiError::bad_request("message cannot be empty"));
    }
    let runtime = runtime_for(&state, user.id).await?;
    Ok(Json(
        runtime.continue_run(run_id, message.to_owned()).await?,
    ))
}

async fn update_permission_mode(
    State(state): State<AppState>,
    AxumPath(run_id): AxumPath<Uuid>,
    Json(request): Json<UpdatePermissionModeRequest>,
) -> ApiResult<Json<Run>> {
    if !state
        .store
        .update_run_permission_mode(run_id, request.permission_mode)
        .await?
    {
        return Err(ApiError::not_found("run not found"));
    }
    let event = state
        .store
        .append_event(
            run_id,
            "permission.changed",
            json!({"permission_mode": request.permission_mode}),
        )
        .await?;
    state.event_hub.publish(event);
    state
        .store
        .get_run(run_id)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("run not found"))
}

async fn update_run_model(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    AxumPath(run_id): AxumPath<Uuid>,
    Json(request): Json<UpdateRunModelRequest>,
) -> ApiResult<Json<Run>> {
    let model = request.model.trim();
    let settings = effective_provider_settings(&state, user.id)
        .await?
        .ok_or_else(|| ApiError::service_unavailable("configure Relay Agent API settings first"))?;
    if !settings.models.iter().any(|configured| configured == model) {
        return Err(ApiError::bad_request(
            "model is not in the configured model list",
        ));
    }
    if !state.store.update_run_model(run_id, model).await? {
        return Err(ApiError::not_found("run not found"));
    }
    let event = state
        .store
        .append_event(run_id, "model.changed", json!({"model": model}))
        .await?;
    state.event_hub.publish(event);
    state
        .store
        .get_run(run_id)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("run not found"))
}

async fn list_runs(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
) -> ApiResult<Json<Vec<Run>>> {
    Ok(Json(state.store.list_runs(query.limit).await?))
}

async fn get_run(
    State(state): State<AppState>,
    AxumPath(run_id): AxumPath<Uuid>,
) -> ApiResult<Json<Run>> {
    state
        .store
        .get_run(run_id)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("run not found"))
}

async fn list_events(
    State(state): State<AppState>,
    AxumPath(run_id): AxumPath<Uuid>,
    Query(query): Query<EventQuery>,
) -> ApiResult<Json<Vec<AgentEvent>>> {
    Ok(Json(state.store.events_after(run_id, query.after).await?))
}

async fn decide_tool(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    AxumPath(tool_call_id): AxumPath<String>,
    Json(request): Json<DecisionRequest>,
) -> ApiResult<StatusCode> {
    let runtime = runtime_for(&state, user.id).await?;
    runtime.decide_tool(&tool_call_id, request.approved).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn run_events_ws(
    websocket: WebSocketUpgrade,
    State(state): State<AppState>,
    AxumPath(run_id): AxumPath<Uuid>,
    Query(query): Query<EventQuery>,
) -> Response {
    websocket
        .protocols(["relay"])
        .on_upgrade(move |mut socket| async move {
            match state.store.events_after(run_id, query.after).await {
                Ok(events) => {
                    for event in events {
                        if send_event(&mut socket, &event).await.is_err() {
                            return;
                        }
                    }
                }
                Err(error) => {
                    warn!(%run_id, %error, "failed to replay run events");
                    return;
                }
            }

            let mut receiver = state.event_hub.subscribe(run_id);
            loop {
                match receiver.recv().await {
                    Ok(event) if send_event(&mut socket, &event).await.is_err() => return,
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                }
            }
        })
}

async fn send_event(
    socket: &mut axum::extract::ws::WebSocket,
    event: &AgentEvent,
) -> Result<(), axum::Error> {
    let payload = serde_json::to_string(event).expect("agent event must serialize");
    socket.send(Message::Text(payload.into())).await
}

async fn list_agents(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
) -> ApiResult<Json<Vec<AgentDefinition>>> {
    let capabilities = state.cli_sessions.capabilities().await;
    let relay_available = effective_provider_settings(&state, user.id)
        .await?
        .is_some();
    let mut agents = vec![
        AgentDefinition {
            id: "relay".into(),
            name: "Relay Agent".into(),
            kind: "relay",
            built_in: true,
            available: relay_available,
            detail: if relay_available {
                "OpenAI-compatible Provider".into()
            } else {
                "需要配置 API".into()
            },
            command: None,
            args: Vec::new(),
        },
        AgentDefinition {
            id: "codex".into(),
            name: "Codex".into(),
            kind: "terminal",
            built_in: true,
            available: capabilities.codex.is_some() && capabilities.tmux.is_some(),
            detail: capabilities.codex.unwrap_or_else(|| "命令不可用".into()),
            command: None,
            args: Vec::new(),
        },
        AgentDefinition {
            id: "claude".into(),
            name: "Claude Code".into(),
            kind: "terminal",
            built_in: true,
            available: capabilities.claude.is_some() && capabilities.tmux.is_some(),
            detail: capabilities.claude.unwrap_or_else(|| "命令不可用".into()),
            command: None,
            args: Vec::new(),
        },
    ];
    agents.extend(
        state
            .store
            .list_agent_profiles(user.id)
            .await?
            .into_iter()
            .map(agent_definition),
    );
    Ok(Json(agents))
}

async fn create_agent_profile(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Json(request): Json<AgentProfileRequest>,
) -> ApiResult<(StatusCode, Json<AgentDefinition>)> {
    let (name, command, args) = validate_agent_profile(request)?;
    let now = Utc::now();
    let profile = AgentProfile {
        id: Uuid::new_v4(),
        user_id: user.id,
        name,
        command,
        args,
        created_at: now,
        updated_at: now,
    };
    state.store.create_agent_profile(&profile).await?;
    Ok((StatusCode::CREATED, Json(agent_definition(profile))))
}

async fn update_agent_profile(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    AxumPath(agent_id): AxumPath<Uuid>,
    Json(request): Json<AgentProfileRequest>,
) -> ApiResult<Json<AgentDefinition>> {
    let (name, command, args) = validate_agent_profile(request)?;
    let mut profile = state
        .store
        .agent_profile(user.id, agent_id)
        .await?
        .ok_or_else(|| ApiError::not_found("agent not found"))?;
    profile.name = name;
    profile.command = command;
    profile.args = args;
    profile.updated_at = Utc::now();
    state.store.update_agent_profile(&profile).await?;
    Ok(Json(agent_definition(profile)))
}

async fn delete_agent_profile(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    AxumPath(agent_id): AxumPath<Uuid>,
) -> ApiResult<StatusCode> {
    if !state.store.delete_agent_profile(user.id, agent_id).await? {
        return Err(ApiError::not_found("agent not found"));
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn cli_capabilities(State(state): State<AppState>) -> Json<CliCapabilities> {
    Json(state.cli_sessions.capabilities().await)
}

async fn create_cli_session(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Json(request): Json<CreateCliSessionRequest>,
) -> ApiResult<Json<CliSession>> {
    let agent_id = request
        .agent_id
        .or_else(|| request.provider.map(|value| value.as_str().to_owned()))
        .ok_or_else(|| ApiError::bad_request("agent_id is required"))?;
    let launch = match agent_id.as_str() {
        "codex" => CliLaunch {
            agent_id,
            agent_name: "Codex".into(),
            provider: CliProvider::Codex,
            command: None,
            args: Vec::new(),
        },
        "claude" => CliLaunch {
            agent_id,
            agent_name: "Claude Code".into(),
            provider: CliProvider::Claude,
            command: None,
            args: Vec::new(),
        },
        "relay" => {
            return Err(ApiError::bad_request(
                "Relay Agent does not use a terminal session",
            ));
        }
        value => {
            let profile_id =
                Uuid::parse_str(value).map_err(|_| ApiError::bad_request("unknown agent_id"))?;
            let profile = state
                .store
                .agent_profile(user.id, profile_id)
                .await?
                .ok_or_else(|| ApiError::not_found("agent not found"))?;
            CliLaunch {
                agent_id: profile.id.to_string(),
                agent_name: profile.name,
                provider: CliProvider::Custom,
                command: Some(profile.command),
                args: profile.args,
            }
        }
    };
    let session = state
        .cli_sessions
        .create_session(launch, request.name, request.workspace_path)
        .await?;
    Ok(Json(session))
}

async fn list_cli_sessions(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
) -> ApiResult<Json<Vec<CliSession>>> {
    Ok(Json(state.cli_sessions.list_sessions(query.limit).await?))
}

async fn get_cli_session(
    State(state): State<AppState>,
    AxumPath(session_id): AxumPath<Uuid>,
) -> ApiResult<Json<CliSession>> {
    Ok(Json(state.cli_sessions.get_session(session_id).await?))
}

async fn resume_cli_session(
    State(state): State<AppState>,
    AxumPath(session_id): AxumPath<Uuid>,
) -> ApiResult<Json<CliSession>> {
    Ok(Json(state.cli_sessions.resume_session(session_id).await?))
}

async fn stop_cli_session(
    State(state): State<AppState>,
    AxumPath(session_id): AxumPath<Uuid>,
) -> ApiResult<StatusCode> {
    state.cli_sessions.stop_session(session_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn cli_terminal_ws(
    websocket: WebSocketUpgrade,
    State(state): State<AppState>,
    AxumPath(session_id): AxumPath<Uuid>,
) -> Response {
    websocket
        .protocols(["relay"])
        .on_upgrade(move |socket| terminal_socket(socket, state.cli_sessions, session_id))
}

async fn terminal_socket(
    mut socket: axum::extract::ws::WebSocket,
    sessions: CliSessionManager,
    session_id: Uuid,
) {
    let mut interval = tokio::time::interval(Duration::from_millis(500));
    let mut previous_snapshot = String::new();
    let mut previous_status = None;
    let mut previous_approval = false;

    loop {
        tokio::select! {
            _ = interval.tick() => {
                match sessions.snapshot(session_id).await {
                    Ok(session) => {
                        let changed = session.last_snapshot != previous_snapshot
                            || previous_status != Some(session.status)
                            || previous_approval != session.approval_pending;
                        if changed {
                            previous_snapshot.clone_from(&session.last_snapshot);
                            previous_status = Some(session.status);
                            previous_approval = session.approval_pending;
                            if send_terminal_message(
                                &mut socket,
                                json!({"type": "snapshot", "session": session}),
                            )
                            .await
                            .is_err()
                            {
                                return;
                            }
                        }
                    }
                    Err(error) => {
                        let _ = send_terminal_message(
                            &mut socket,
                            json!({"type": "error", "message": error.to_string()}),
                        )
                        .await;
                        return;
                    }
                }
            }
            incoming = socket.recv() => {
                let Some(Ok(message)) = incoming else {
                    return;
                };
                let Message::Text(text) = message else {
                    continue;
                };
                let result = match serde_json::from_str::<TerminalClientMessage>(&text) {
                    Ok(TerminalClientMessage::Submit { text }) => {
                        sessions.submit_text(session_id, &text).await
                    }
                    Ok(TerminalClientMessage::Input { text }) => {
                        sessions.paste_text(session_id, &text).await
                    }
                    Ok(TerminalClientMessage::Key { key }) => {
                        sessions.send_key(session_id, &key).await
                    }
                    Ok(TerminalClientMessage::Resize { columns, rows }) => {
                        sessions.resize(session_id, columns, rows).await
                    }
                    Err(error) => Err(CliSessionError::Terminal(format!(
                        "invalid terminal message: {error}"
                    ))),
                };
                if let Err(error) = result
                    && send_terminal_message(
                        &mut socket,
                        json!({"type": "error", "message": error.to_string()}),
                    )
                    .await
                    .is_err()
                {
                    return;
                }
            }
        }
    }
}

async fn send_terminal_message(
    socket: &mut axum::extract::ws::WebSocket,
    payload: serde_json::Value,
) -> Result<(), axum::Error> {
    socket.send(Message::Text(payload.to_string().into())).await
}

async fn require_auth(
    State(state): State<AppState>,
    mut request: Request<Body>,
    next: Next,
) -> Response {
    let Some(token) = request_token(&request) else {
        return ApiError::unauthorized("login required").into_response();
    };
    let token_hash = digest_hex(token.as_bytes());
    match state.store.user_by_token_hash(&token_hash).await {
        Ok(Some(user)) => {
            request.extensions_mut().insert(AuthUser {
                id: user.id,
                username: user.username,
                created_at: user.created_at,
                token_hash,
            });
            next.run(request).await
        }
        Ok(None) => ApiError::unauthorized("login session is invalid or expired").into_response(),
        Err(error) => ApiError::from(error).into_response(),
    }
}

fn request_token(request: &Request<Body>) -> Option<String> {
    if let Some(value) = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|value| !value.is_empty())
    {
        return Some(value.to_owned());
    }
    request
        .headers()
        .get(header::SEC_WEBSOCKET_PROTOCOL)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| {
            let mut protocols = value.split(',').map(str::trim);
            (protocols.next() == Some("relay"))
                .then(|| protocols.next())
                .flatten()
        })
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

async fn create_login(state: &AppState, user: StoredUser) -> ApiResult<AuthResponse> {
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    state
        .store
        .create_auth_session(
            user.id,
            &digest_hex(token.as_bytes()),
            Utc::now() + ChronoDuration::days(30),
        )
        .await?;
    Ok(AuthResponse {
        token,
        user: user.into(),
    })
}

fn validate_credentials(request: &CredentialsRequest) -> ApiResult<String> {
    let username = request.username.trim();
    if username.len() < 2 || username.len() > 40 {
        return Err(ApiError::bad_request("username must be 2 to 40 characters"));
    }
    if request.password.len() < 8 {
        return Err(ApiError::bad_request(
            "password must be at least 8 characters",
        ));
    }
    Ok(username.to_owned())
}

const PASSWORD_ITERATIONS: u32 = 210_000;
const PASSWORD_HASH_LEN: usize = digest::SHA256_OUTPUT_LEN;

fn hash_password(password: &[u8]) -> ApiResult<String> {
    let mut salt = [0_u8; 16];
    SystemRandom::new()
        .fill(&mut salt)
        .map_err(|_| ApiError::internal("failed to generate password salt"))?;
    let mut hash = [0_u8; PASSWORD_HASH_LEN];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        std::num::NonZeroU32::new(PASSWORD_ITERATIONS).expect("iterations are non-zero"),
        &salt,
        password,
        &mut hash,
    );
    Ok(format!(
        "{PASSWORD_ITERATIONS}${}${}",
        bytes_to_hex(&salt),
        bytes_to_hex(&hash)
    ))
}

fn verify_password(password: &[u8], encoded: &str) -> bool {
    let mut parts = encoded.split('$');
    let Some(iterations) = parts.next().and_then(|value| value.parse::<u32>().ok()) else {
        return false;
    };
    let Some(salt) = parts.next().and_then(hex_to_bytes) else {
        return false;
    };
    let Some(hash) = parts.next().and_then(hex_to_bytes) else {
        return false;
    };
    parts.next().is_none()
        && std::num::NonZeroU32::new(iterations).is_some_and(|iterations| {
            pbkdf2::verify(
                pbkdf2::PBKDF2_HMAC_SHA256,
                iterations,
                &salt,
                password,
                &hash,
            )
            .is_ok()
        })
}

fn digest_hex(value: &[u8]) -> String {
    bytes_to_hex(digest::digest(&digest::SHA256, value).as_ref())
}

fn bytes_to_hex(value: &[u8]) -> String {
    value.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn hex_to_bytes(value: &str) -> Option<Vec<u8>> {
    if !value.len().is_multiple_of(2) {
        return None;
    }
    (0..value.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&value[index..index + 2], 16).ok())
        .collect()
}

async fn effective_provider_settings(
    state: &AppState,
    user_id: Uuid,
) -> ApiResult<Option<ProviderSettings>> {
    if let Some(settings) = state.store.provider_settings(user_id).await? {
        return Ok(provider_settings_ready(&settings).then_some(settings));
    }
    Ok(state.default_llm.clone().map(|value| ProviderSettings {
        user_id,
        api_base: value.api_base,
        api_key: value.api_key,
        models: vec![value.model.clone()],
        model: value.model,
        updated_at: Utc::now(),
    }))
}

async fn runtime_for(state: &AppState, user_id: Uuid) -> ApiResult<AgentRuntime> {
    let settings = effective_provider_settings(state, user_id)
        .await?
        .ok_or_else(|| ApiError::service_unavailable("configure Relay Agent API settings first"))?;
    let provider = Arc::new(
        OpenAiCompatibleProvider::new(
            settings.api_base,
            settings.api_key,
            Duration::from_secs(180),
        )
        .map_err(|error| ApiError::internal(error.to_string()))?,
    );
    Ok(AgentRuntime::new(
        state.store.clone(),
        provider,
        state.event_hub.clone(),
        state.workspace_root.clone(),
        settings.model,
    ))
}

fn agent_definition(profile: AgentProfile) -> AgentDefinition {
    AgentDefinition {
        id: profile.id.to_string(),
        name: profile.name,
        kind: "terminal",
        built_in: false,
        available: true,
        detail: profile.command.clone(),
        command: Some(profile.command),
        args: profile.args,
    }
}

fn normalize_models(models: Vec<String>, default_model: &str) -> ApiResult<Vec<String>> {
    if default_model.is_empty() {
        return if models.iter().all(|model| model.trim().is_empty()) {
            Ok(Vec::new())
        } else {
            Err(ApiError::bad_request(
                "default model is required when the model list is not empty",
            ))
        };
    }
    if default_model.len() > 200 {
        return Err(ApiError::bad_request("model name exceeds the allowed size"));
    }
    let mut normalized = Vec::new();
    for model in models {
        let model = model.trim();
        if model.is_empty() || normalized.iter().any(|value| value == model) {
            continue;
        }
        if model.len() > 200 || normalized.len() >= 50 {
            return Err(ApiError::bad_request("model list exceeds the allowed size"));
        }
        normalized.push(model.to_owned());
    }
    if normalized.is_empty() {
        normalized.push(default_model.to_owned());
    }
    if !normalized.iter().any(|model| model == default_model) {
        return Err(ApiError::bad_request(
            "default model must be included in the model list",
        ));
    }
    Ok(normalized)
}

fn provider_settings_ready(settings: &ProviderSettings) -> bool {
    !settings.api_base.is_empty()
        && !settings.api_key.is_empty()
        && !settings.model.is_empty()
        && settings.models.iter().any(|model| model == &settings.model)
}

fn validate_agent_profile(
    request: AgentProfileRequest,
) -> ApiResult<(String, String, Vec<String>)> {
    let name = request.name.trim().to_owned();
    let command = request.command.trim().to_owned();
    if name.is_empty() || name.len() > 60 {
        return Err(ApiError::bad_request(
            "agent name must be 1 to 60 characters",
        ));
    }
    if command.is_empty() || command.len() > 1024 {
        return Err(ApiError::bad_request(
            "startup command must be 1 to 1024 characters",
        ));
    }
    if request.args.len() > 64 || request.args.iter().any(|value| value.len() > 2048) {
        return Err(ApiError::bad_request(
            "agent arguments exceed the allowed size",
        ));
    }
    Ok((name, command, request.args))
}

fn mask_secret(value: &str) -> Option<String> {
    if value.is_empty() {
        return None;
    }
    let suffix: String = value
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    Some(format!("••••{suffix}"))
}

async fn shutdown_signal() {
    let ctrl_c = async {
        signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("failed to install terminate handler")
            .recv()
            .await;
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

struct Config {
    bind: SocketAddr,
    database_url: String,
    workspace_root: PathBuf,
    llm: Option<LlmConfig>,
}

#[derive(Clone)]
struct LlmConfig {
    api_base: String,
    api_key: String,
    model: String,
}

impl Config {
    fn from_env() -> Result<Self, String> {
        let llm_values = [
            optional_env("LLM_API_BASE"),
            optional_env("LLM_API_KEY"),
            optional_env("LLM_MODEL"),
        ];
        let llm = match llm_values {
            [None, None, None] => None,
            [Some(api_base), Some(api_key), Some(model)] => Some(LlmConfig {
                api_base,
                api_key,
                model,
            }),
            _ => {
                return Err(
                    "LLM_API_BASE, LLM_API_KEY and LLM_MODEL must be configured together".into(),
                );
            }
        };
        Ok(Self {
            bind: env_var("AGENT_BIND", Some("127.0.0.1:9000"))?
                .parse()
                .map_err(|error| format!("invalid AGENT_BIND: {error}"))?,
            database_url: env_var(
                "AGENT_DATABASE_URL",
                Some("sqlite://.data/agent.db?mode=rwc"),
            )?,
            workspace_root: PathBuf::from(env_var("AGENT_WORKSPACE_ROOT", Some("."))?),
            llm,
        })
    }
}

fn env_var(name: &str, default: Option<&str>) -> Result<String, String> {
    env::var(name)
        .ok()
        .or_else(|| default.map(ToOwned::to_owned))
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("required environment variable {name} is missing"))
}

fn optional_env(name: &str) -> Option<String> {
    env::var(name).ok().filter(|value| !value.trim().is_empty())
}

fn ensure_sqlite_parent(database_url: &str) -> Result<(), std::io::Error> {
    let Some(path) = database_url
        .strip_prefix("sqlite://")
        .and_then(|value| value.split('?').next())
    else {
        return Ok(());
    };
    if path == ":memory:" {
        return Ok(());
    }
    if let Some(parent) = Path::new(path).parent() {
        std::fs::create_dir_all(parent)?;
    }
    Ok(())
}

fn default_workspace() -> String {
    ".".into()
}

fn default_limit() -> i64 {
    30
}

type ApiResult<T> = Result<T, ApiError>;

#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }

    fn not_found(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: message.into(),
        }
    }

    fn unauthorized(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            message: message.into(),
        }
    }

    fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: message.into(),
        }
    }

    fn internal(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: message.into(),
        }
    }

    fn service_unavailable(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            message: message.into(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({"error": self.message}))).into_response()
    }
}

impl From<StorageError> for ApiError {
    fn from(error: StorageError) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: error.to_string(),
        }
    }
}

impl From<RuntimeError> for ApiError {
    fn from(error: RuntimeError) -> Self {
        let status = match error {
            RuntimeError::RunNotFound | RuntimeError::ToolCallNotFound => StatusCode::NOT_FOUND,
            RuntimeError::RunBusy => StatusCode::CONFLICT,
            RuntimeError::ToolCallAlreadyDecided => StatusCode::CONFLICT,
            RuntimeError::WorkspaceOutsideRoot | RuntimeError::Tool(_) => StatusCode::BAD_REQUEST,
            RuntimeError::Storage(_) | RuntimeError::Provider(_) => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
        };
        Self {
            status,
            message: error.to_string(),
        }
    }
}

impl From<CliSessionError> for ApiError {
    fn from(error: CliSessionError) -> Self {
        let status = match error {
            CliSessionError::SessionNotFound => StatusCode::NOT_FOUND,
            CliSessionError::DependencyMissing(_) | CliSessionError::NativeSessionUnavailable => {
                StatusCode::SERVICE_UNAVAILABLE
            }
            CliSessionError::WorkspaceOutsideRoot | CliSessionError::UnsupportedKey(_) => {
                StatusCode::BAD_REQUEST
            }
            CliSessionError::Storage(_) | CliSessionError::Terminal(_) | CliSessionError::Io(_) => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
        };
        Self {
            status,
            message: error.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_hash_round_trip() {
        let encoded = hash_password(b"correct horse battery staple").unwrap();
        assert!(verify_password(b"correct horse battery staple", &encoded));
        assert!(!verify_password(b"wrong password", &encoded));
        assert!(!encoded.contains("correct horse battery staple"));
    }

    #[test]
    fn secret_mask_only_reveals_suffix() {
        assert_eq!(mask_secret("sk-example-1234").as_deref(), Some("••••1234"));
        assert_eq!(mask_secret(""), None);
    }

    #[test]
    fn websocket_subprotocol_carries_token() {
        let request = Request::builder()
            .header(header::SEC_WEBSOCKET_PROTOCOL, "relay, token123")
            .body(Body::empty())
            .unwrap();
        assert_eq!(request_token(&request).as_deref(), Some("token123"));
    }

    #[test]
    fn normalizes_configured_model_list() {
        let models = normalize_models(
            vec![" model-a ".into(), "model-b".into(), "model-a".into()],
            "model-a",
        )
        .unwrap();
        assert_eq!(models, vec!["model-a", "model-b"]);
        assert!(normalize_models(vec!["model-b".into()], "model-a").is_err());
        assert_eq!(
            normalize_models(Vec::new(), "").unwrap(),
            Vec::<String>::new()
        );
    }

    #[test]
    fn provider_settings_require_a_default_model_before_use() {
        let mut settings = ProviderSettings {
            user_id: Uuid::new_v4(),
            api_base: "https://api.example.com/v1".into(),
            api_key: "secret".into(),
            model: String::new(),
            models: Vec::new(),
            updated_at: Utc::now(),
        };
        assert!(!provider_settings_ready(&settings));
        settings.model = "model-a".into();
        settings.models.push("model-a".into());
        assert!(provider_settings_ready(&settings));
    }
}
