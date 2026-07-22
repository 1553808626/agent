use agent_domain::{
    AgentEvent, AgentProfile, CliProvider, CliSession, CliSessionStatus, Message, PermissionMode,
    ProviderSettings, Role, Run, RunStatus, StoredToolCall, StoredUser, ToolCall,
};
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{Row, SqlitePool, sqlite::SqlitePoolOptions};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("stored data is invalid: {0}")]
    InvalidData(String),
}

#[derive(Clone)]
pub struct SqliteStore {
    pool: SqlitePool,
}

impl SqliteStore {
    pub async fn connect(database_url: &str) -> Result<Self, StorageError> {
        let max_connections = if database_url.contains(":memory:") {
            1
        } else {
            8
        };
        let pool = SqlitePoolOptions::new()
            .max_connections(max_connections)
            .connect(database_url)
            .await?;
        let store = Self { pool };
        store.migrate().await?;
        Ok(store)
    }

    async fn migrate(&self) -> Result<(), StorageError> {
        for statement in MIGRATIONS {
            sqlx::query(statement).execute(&self.pool).await?;
        }
        self.add_cli_column("agent_id", "TEXT NOT NULL DEFAULT ''")
            .await?;
        self.add_cli_column("agent_name", "TEXT NOT NULL DEFAULT ''")
            .await?;
        self.add_cli_column("launch_command", "TEXT").await?;
        self.add_cli_column("launch_args", "TEXT NOT NULL DEFAULT '[]'")
            .await?;
        self.add_run_column("permission_mode", "TEXT NOT NULL DEFAULT 'normal'")
            .await?;
        self.add_provider_column("models", "TEXT NOT NULL DEFAULT '[]'")
            .await?;
        sqlx::query(
            "UPDATE cli_sessions SET agent_id = provider, agent_name = CASE provider WHEN 'codex' THEN 'Codex' WHEN 'claude' THEN 'Claude Code' ELSE name END WHERE agent_id = ''",
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn add_cli_column(&self, name: &str, definition: &str) -> Result<(), StorageError> {
        let columns = sqlx::query("PRAGMA table_info(cli_sessions)")
            .fetch_all(&self.pool)
            .await?;
        if columns
            .iter()
            .any(|column| column.get::<String, _>("name") == name)
        {
            return Ok(());
        }
        sqlx::query(&format!(
            "ALTER TABLE cli_sessions ADD COLUMN {name} {definition}"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn add_run_column(&self, name: &str, definition: &str) -> Result<(), StorageError> {
        let columns = sqlx::query("PRAGMA table_info(runs)")
            .fetch_all(&self.pool)
            .await?;
        if columns
            .iter()
            .any(|column| column.get::<String, _>("name") == name)
        {
            return Ok(());
        }
        sqlx::query(&format!("ALTER TABLE runs ADD COLUMN {name} {definition}"))
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn add_provider_column(&self, name: &str, definition: &str) -> Result<(), StorageError> {
        let columns = sqlx::query("PRAGMA table_info(provider_settings)")
            .fetch_all(&self.pool)
            .await?;
        if columns
            .iter()
            .any(|column| column.get::<String, _>("name") == name)
        {
            return Ok(());
        }
        sqlx::query(&format!(
            "ALTER TABLE provider_settings ADD COLUMN {name} {definition}"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn has_users(&self) -> Result<bool, StorageError> {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
            .fetch_one(&self.pool)
            .await?;
        Ok(count > 0)
    }

    pub async fn create_user(&self, user: &StoredUser) -> Result<(), StorageError> {
        sqlx::query(
            "INSERT INTO users (id, username, password_hash, created_at) VALUES (?, ?, ?, ?)",
        )
        .bind(user.id.to_string())
        .bind(&user.username)
        .bind(&user.password_hash)
        .bind(user.created_at.to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn user_by_username(
        &self,
        username: &str,
    ) -> Result<Option<StoredUser>, StorageError> {
        let row = sqlx::query(
            "SELECT id, username, password_hash, created_at FROM users WHERE username = ?",
        )
        .bind(username)
        .fetch_optional(&self.pool)
        .await?;
        row.map(parse_user).transpose()
    }

    pub async fn create_auth_session(
        &self,
        user_id: Uuid,
        token_hash: &str,
        expires_at: DateTime<Utc>,
    ) -> Result<(), StorageError> {
        sqlx::query(
            "INSERT INTO auth_sessions (token_hash, user_id, expires_at, created_at) VALUES (?, ?, ?, ?)",
        )
        .bind(token_hash)
        .bind(user_id.to_string())
        .bind(expires_at.to_rfc3339())
        .bind(Utc::now().to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn user_by_token_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<StoredUser>, StorageError> {
        let row = sqlx::query(
            "SELECT users.id, users.username, users.password_hash, users.created_at FROM auth_sessions JOIN users ON users.id = auth_sessions.user_id WHERE auth_sessions.token_hash = ? AND auth_sessions.expires_at > ?",
        )
        .bind(token_hash)
        .bind(Utc::now().to_rfc3339())
        .fetch_optional(&self.pool)
        .await?;
        row.map(parse_user).transpose()
    }

    pub async fn delete_auth_session(&self, token_hash: &str) -> Result<(), StorageError> {
        sqlx::query("DELETE FROM auth_sessions WHERE token_hash = ?")
            .bind(token_hash)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn provider_settings(
        &self,
        user_id: Uuid,
    ) -> Result<Option<ProviderSettings>, StorageError> {
        let row = sqlx::query(
            "SELECT user_id, api_base, api_key, model, models, updated_at FROM provider_settings WHERE user_id = ?",
        )
        .bind(user_id.to_string())
        .fetch_optional(&self.pool)
        .await?;
        row.map(parse_provider_settings).transpose()
    }

    pub async fn upsert_provider_settings(
        &self,
        settings: &ProviderSettings,
    ) -> Result<(), StorageError> {
        sqlx::query(
            "INSERT INTO provider_settings (user_id, api_base, api_key, model, models, updated_at) VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT(user_id) DO UPDATE SET api_base = excluded.api_base, api_key = excluded.api_key, model = excluded.model, models = excluded.models, updated_at = excluded.updated_at",
        )
        .bind(settings.user_id.to_string())
        .bind(&settings.api_base)
        .bind(&settings.api_key)
        .bind(&settings.model)
        .bind(serde_json::to_string(&settings.models)?)
        .bind(settings.updated_at.to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn create_agent_profile(&self, profile: &AgentProfile) -> Result<(), StorageError> {
        sqlx::query(
            "INSERT INTO agent_profiles (id, user_id, name, command, args, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(profile.id.to_string())
        .bind(profile.user_id.to_string())
        .bind(&profile.name)
        .bind(&profile.command)
        .bind(serde_json::to_string(&profile.args)?)
        .bind(profile.created_at.to_rfc3339())
        .bind(profile.updated_at.to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn agent_profile(
        &self,
        user_id: Uuid,
        profile_id: Uuid,
    ) -> Result<Option<AgentProfile>, StorageError> {
        let row = sqlx::query(
            "SELECT id, user_id, name, command, args, created_at, updated_at FROM agent_profiles WHERE id = ? AND user_id = ?",
        )
        .bind(profile_id.to_string())
        .bind(user_id.to_string())
        .fetch_optional(&self.pool)
        .await?;
        row.map(parse_agent_profile).transpose()
    }

    pub async fn list_agent_profiles(
        &self,
        user_id: Uuid,
    ) -> Result<Vec<AgentProfile>, StorageError> {
        let rows = sqlx::query(
            "SELECT id, user_id, name, command, args, created_at, updated_at FROM agent_profiles WHERE user_id = ? ORDER BY created_at ASC",
        )
        .bind(user_id.to_string())
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(parse_agent_profile).collect()
    }

    pub async fn update_agent_profile(&self, profile: &AgentProfile) -> Result<bool, StorageError> {
        let result = sqlx::query(
            "UPDATE agent_profiles SET name = ?, command = ?, args = ?, updated_at = ? WHERE id = ? AND user_id = ?",
        )
        .bind(&profile.name)
        .bind(&profile.command)
        .bind(serde_json::to_string(&profile.args)?)
        .bind(profile.updated_at.to_rfc3339())
        .bind(profile.id.to_string())
        .bind(profile.user_id.to_string())
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    pub async fn delete_agent_profile(
        &self,
        user_id: Uuid,
        profile_id: Uuid,
    ) -> Result<bool, StorageError> {
        let result = sqlx::query("DELETE FROM agent_profiles WHERE id = ? AND user_id = ?")
            .bind(profile_id.to_string())
            .bind(user_id.to_string())
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }

    pub async fn create_run(&self, run: &Run) -> Result<(), StorageError> {
        sqlx::query(
            "INSERT INTO runs (id, status, workspace_path, model, permission_mode, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(run.id.to_string())
        .bind(run.status.as_str())
        .bind(&run.workspace_path)
        .bind(&run.model)
        .bind(run.permission_mode.as_str())
        .bind(run.created_at.to_rfc3339())
        .bind(run.updated_at.to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_run(&self, run_id: Uuid) -> Result<Option<Run>, StorageError> {
        let row = sqlx::query(
            "SELECT id, status, workspace_path, model, permission_mode, created_at, updated_at FROM runs WHERE id = ?",
        )
        .bind(run_id.to_string())
        .fetch_optional(&self.pool)
        .await?;

        row.map(parse_run).transpose()
    }

    pub async fn list_runs(&self, limit: i64) -> Result<Vec<Run>, StorageError> {
        let rows = sqlx::query(
            "SELECT id, status, workspace_path, model, permission_mode, created_at, updated_at FROM runs ORDER BY created_at DESC LIMIT ?",
        )
        .bind(limit.clamp(1, 100))
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(parse_run).collect()
    }

    pub async fn update_run_status(
        &self,
        run_id: Uuid,
        status: RunStatus,
    ) -> Result<(), StorageError> {
        sqlx::query("UPDATE runs SET status = ?, updated_at = ? WHERE id = ?")
            .bind(status.as_str())
            .bind(Utc::now().to_rfc3339())
            .bind(run_id.to_string())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn update_run_permission_mode(
        &self,
        run_id: Uuid,
        permission_mode: PermissionMode,
    ) -> Result<bool, StorageError> {
        let result =
            sqlx::query("UPDATE runs SET permission_mode = ?, updated_at = ? WHERE id = ?")
                .bind(permission_mode.as_str())
                .bind(Utc::now().to_rfc3339())
                .bind(run_id.to_string())
                .execute(&self.pool)
                .await?;
        Ok(result.rows_affected() == 1)
    }

    pub async fn update_run_model(&self, run_id: Uuid, model: &str) -> Result<bool, StorageError> {
        let result = sqlx::query("UPDATE runs SET model = ?, updated_at = ? WHERE id = ?")
            .bind(model)
            .bind(Utc::now().to_rfc3339())
            .bind(run_id.to_string())
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() == 1)
    }

    pub async fn try_begin_run_turn(&self, run_id: Uuid) -> Result<bool, StorageError> {
        let result = sqlx::query(
            "UPDATE runs SET status = 'created', updated_at = ? WHERE id = ? AND status IN ('completed', 'failed', 'cancelled')",
        )
        .bind(Utc::now().to_rfc3339())
        .bind(run_id.to_string())
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    pub async fn append_event(
        &self,
        run_id: Uuid,
        kind: impl Into<String>,
        data: Value,
    ) -> Result<AgentEvent, StorageError> {
        let mut tx = self.pool.begin().await?;
        let sequence: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(sequence), 0) + 1 FROM run_events WHERE run_id = ?",
        )
        .bind(run_id.to_string())
        .fetch_one(&mut *tx)
        .await?;
        let event = AgentEvent {
            id: Uuid::new_v4(),
            run_id,
            sequence,
            kind: kind.into(),
            data,
            created_at: Utc::now(),
        };
        sqlx::query(
            "INSERT INTO run_events (id, run_id, sequence, kind, data, created_at) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(event.id.to_string())
        .bind(run_id.to_string())
        .bind(event.sequence)
        .bind(&event.kind)
        .bind(event.data.to_string())
        .bind(event.created_at.to_rfc3339())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(event)
    }

    pub async fn events_after(
        &self,
        run_id: Uuid,
        sequence: i64,
    ) -> Result<Vec<AgentEvent>, StorageError> {
        let rows = sqlx::query(
            "SELECT id, run_id, sequence, kind, data, created_at FROM run_events WHERE run_id = ? AND sequence > ? ORDER BY sequence ASC",
        )
        .bind(run_id.to_string())
        .bind(sequence)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(parse_event).collect()
    }

    pub async fn append_message(
        &self,
        run_id: Uuid,
        message: &Message,
    ) -> Result<(), StorageError> {
        let sequence: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(sequence), 0) + 1 FROM messages WHERE run_id = ?",
        )
        .bind(run_id.to_string())
        .fetch_one(&self.pool)
        .await?;
        sqlx::query(
            "INSERT INTO messages (id, run_id, sequence, role, content, tool_calls, tool_call_id) VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(run_id.to_string())
        .bind(sequence)
        .bind(message.role.as_str())
        .bind(&message.content)
        .bind(serde_json::to_string(&message.tool_calls)?)
        .bind(&message.tool_call_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn messages(&self, run_id: Uuid) -> Result<Vec<Message>, StorageError> {
        let rows = sqlx::query(
            "SELECT role, content, tool_calls, tool_call_id FROM messages WHERE run_id = ? ORDER BY sequence ASC",
        )
        .bind(run_id.to_string())
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                let role = Role::try_from(row.get::<String, _>("role").as_str())
                    .map_err(StorageError::InvalidData)?;
                let calls =
                    serde_json::from_str::<Vec<ToolCall>>(&row.get::<String, _>("tool_calls"))?;
                Ok(Message {
                    role,
                    content: row.get("content"),
                    tool_calls: calls,
                    tool_call_id: row.get("tool_call_id"),
                })
            })
            .collect()
    }

    pub async fn create_tool_call(&self, call: &StoredToolCall) -> Result<(), StorageError> {
        sqlx::query(
            "INSERT INTO tool_calls (id, run_id, name, arguments, status, result) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&call.id)
        .bind(call.run_id.to_string())
        .bind(&call.name)
        .bind(call.arguments.to_string())
        .bind(&call.status)
        .bind(&call.result)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_tool_call(
        &self,
        tool_call_id: &str,
    ) -> Result<Option<StoredToolCall>, StorageError> {
        let row = sqlx::query(
            "SELECT id, run_id, name, arguments, status, result FROM tool_calls WHERE id = ?",
        )
        .bind(tool_call_id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(parse_tool_call).transpose()
    }

    pub async fn update_tool_call(
        &self,
        tool_call_id: &str,
        status: &str,
        result: Option<&str>,
    ) -> Result<(), StorageError> {
        sqlx::query("UPDATE tool_calls SET status = ?, result = ? WHERE id = ?")
            .bind(status)
            .bind(result)
            .bind(tool_call_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn pending_tool_count(&self, run_id: Uuid) -> Result<i64, StorageError> {
        let count = sqlx::query_scalar(
            "SELECT COUNT(*) FROM tool_calls WHERE run_id = ? AND status = 'pending'",
        )
        .bind(run_id.to_string())
        .fetch_one(&self.pool)
        .await?;
        Ok(count)
    }

    pub async fn create_cli_session(&self, session: &CliSession) -> Result<(), StorageError> {
        sqlx::query(
            "INSERT INTO cli_sessions (id, provider, agent_id, agent_name, launch_command, launch_args, name, workspace_path, tmux_name, native_session_id, status, approval_pending, last_snapshot, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(session.id.to_string())
        .bind(session.provider.as_str())
        .bind(&session.agent_id)
        .bind(&session.agent_name)
        .bind(&session.launch_command)
        .bind(serde_json::to_string(&session.launch_args)?)
        .bind(&session.name)
        .bind(&session.workspace_path)
        .bind(&session.tmux_name)
        .bind(&session.native_session_id)
        .bind(session.status.as_str())
        .bind(session.approval_pending)
        .bind(&session.last_snapshot)
        .bind(session.created_at.to_rfc3339())
        .bind(session.updated_at.to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_cli_session(
        &self,
        session_id: Uuid,
    ) -> Result<Option<CliSession>, StorageError> {
        let row = sqlx::query(
            "SELECT id, provider, agent_id, agent_name, launch_command, launch_args, name, workspace_path, tmux_name, native_session_id, status, approval_pending, last_snapshot, created_at, updated_at FROM cli_sessions WHERE id = ?",
        )
        .bind(session_id.to_string())
        .fetch_optional(&self.pool)
        .await?;
        row.map(parse_cli_session).transpose()
    }

    pub async fn list_cli_sessions(&self, limit: i64) -> Result<Vec<CliSession>, StorageError> {
        let rows = sqlx::query(
            "SELECT id, provider, agent_id, agent_name, launch_command, launch_args, name, workspace_path, tmux_name, native_session_id, status, approval_pending, last_snapshot, created_at, updated_at FROM cli_sessions ORDER BY updated_at DESC LIMIT ?",
        )
        .bind(limit.clamp(1, 100))
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(parse_cli_session).collect()
    }

    pub async fn update_cli_session_runtime(
        &self,
        session_id: Uuid,
        status: CliSessionStatus,
        approval_pending: bool,
        snapshot: &str,
    ) -> Result<(), StorageError> {
        sqlx::query(
            "UPDATE cli_sessions SET status = ?, approval_pending = ?, last_snapshot = ?, updated_at = ? WHERE id = ?",
        )
        .bind(status.as_str())
        .bind(approval_pending)
        .bind(snapshot)
        .bind(Utc::now().to_rfc3339())
        .bind(session_id.to_string())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn set_cli_native_session_id(
        &self,
        session_id: Uuid,
        native_session_id: &str,
    ) -> Result<(), StorageError> {
        sqlx::query("UPDATE cli_sessions SET native_session_id = ?, updated_at = ? WHERE id = ?")
            .bind(native_session_id)
            .bind(Utc::now().to_rfc3339())
            .bind(session_id.to_string())
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

fn parse_run(row: sqlx::sqlite::SqliteRow) -> Result<Run, StorageError> {
    Ok(Run {
        id: parse_uuid(row.get("id"))?,
        status: RunStatus::try_from(row.get::<String, _>("status").as_str())
            .map_err(StorageError::InvalidData)?,
        workspace_path: row.get("workspace_path"),
        model: row.get("model"),
        permission_mode: PermissionMode::try_from(row.get::<String, _>("permission_mode").as_str())
            .map_err(StorageError::InvalidData)?,
        created_at: parse_time(row.get("created_at"))?,
        updated_at: parse_time(row.get("updated_at"))?,
    })
}

fn parse_event(row: sqlx::sqlite::SqliteRow) -> Result<AgentEvent, StorageError> {
    Ok(AgentEvent {
        id: parse_uuid(row.get("id"))?,
        run_id: parse_uuid(row.get("run_id"))?,
        sequence: row.get("sequence"),
        kind: row.get("kind"),
        data: serde_json::from_str(&row.get::<String, _>("data"))?,
        created_at: parse_time(row.get("created_at"))?,
    })
}

fn parse_tool_call(row: sqlx::sqlite::SqliteRow) -> Result<StoredToolCall, StorageError> {
    Ok(StoredToolCall {
        id: row.get("id"),
        run_id: parse_uuid(row.get("run_id"))?,
        name: row.get("name"),
        arguments: serde_json::from_str(&row.get::<String, _>("arguments"))?,
        status: row.get("status"),
        result: row.get("result"),
    })
}

fn parse_cli_session(row: sqlx::sqlite::SqliteRow) -> Result<CliSession, StorageError> {
    Ok(CliSession {
        id: parse_uuid(row.get("id"))?,
        provider: CliProvider::try_from(row.get::<String, _>("provider").as_str())
            .map_err(StorageError::InvalidData)?,
        agent_id: row.get("agent_id"),
        agent_name: row.get("agent_name"),
        launch_command: row.get("launch_command"),
        launch_args: serde_json::from_str(&row.get::<String, _>("launch_args"))?,
        name: row.get("name"),
        workspace_path: row.get("workspace_path"),
        tmux_name: row.get("tmux_name"),
        native_session_id: row.get("native_session_id"),
        status: CliSessionStatus::try_from(row.get::<String, _>("status").as_str())
            .map_err(StorageError::InvalidData)?,
        approval_pending: row.get("approval_pending"),
        last_snapshot: row.get("last_snapshot"),
        created_at: parse_time(row.get("created_at"))?,
        updated_at: parse_time(row.get("updated_at"))?,
    })
}

fn parse_user(row: sqlx::sqlite::SqliteRow) -> Result<StoredUser, StorageError> {
    Ok(StoredUser {
        id: parse_uuid(row.get("id"))?,
        username: row.get("username"),
        password_hash: row.get("password_hash"),
        created_at: parse_time(row.get("created_at"))?,
    })
}

fn parse_provider_settings(row: sqlx::sqlite::SqliteRow) -> Result<ProviderSettings, StorageError> {
    let model: String = row.get("model");
    let mut models: Vec<String> = serde_json::from_str(&row.get::<String, _>("models"))?;
    if models.is_empty() && !model.is_empty() {
        models.push(model.clone());
    }
    Ok(ProviderSettings {
        user_id: parse_uuid(row.get("user_id"))?,
        api_base: row.get("api_base"),
        api_key: row.get("api_key"),
        model,
        models,
        updated_at: parse_time(row.get("updated_at"))?,
    })
}

fn parse_agent_profile(row: sqlx::sqlite::SqliteRow) -> Result<AgentProfile, StorageError> {
    Ok(AgentProfile {
        id: parse_uuid(row.get("id"))?,
        user_id: parse_uuid(row.get("user_id"))?,
        name: row.get("name"),
        command: row.get("command"),
        args: serde_json::from_str(&row.get::<String, _>("args"))?,
        created_at: parse_time(row.get("created_at"))?,
        updated_at: parse_time(row.get("updated_at"))?,
    })
}

fn parse_uuid(value: String) -> Result<Uuid, StorageError> {
    Uuid::parse_str(&value).map_err(|error| StorageError::InvalidData(error.to_string()))
}

fn parse_time(value: String) -> Result<DateTime<Utc>, StorageError> {
    DateTime::parse_from_rfc3339(&value)
        .map(|value| value.with_timezone(&Utc))
        .map_err(|error| StorageError::InvalidData(error.to_string()))
}

const MIGRATIONS: &[&str] = &[
    "PRAGMA journal_mode = WAL",
    "PRAGMA foreign_keys = ON",
    "CREATE TABLE IF NOT EXISTS runs (id TEXT PRIMARY KEY, status TEXT NOT NULL, workspace_path TEXT NOT NULL, model TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL)",
    "CREATE TABLE IF NOT EXISTS run_events (id TEXT PRIMARY KEY, run_id TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE, sequence INTEGER NOT NULL, kind TEXT NOT NULL, data TEXT NOT NULL, created_at TEXT NOT NULL, UNIQUE(run_id, sequence))",
    "CREATE INDEX IF NOT EXISTS idx_run_events_run_sequence ON run_events(run_id, sequence)",
    "CREATE TABLE IF NOT EXISTS messages (id TEXT PRIMARY KEY, run_id TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE, sequence INTEGER NOT NULL, role TEXT NOT NULL, content TEXT NOT NULL, tool_calls TEXT NOT NULL DEFAULT '[]', tool_call_id TEXT, UNIQUE(run_id, sequence))",
    "CREATE TABLE IF NOT EXISTS tool_calls (id TEXT PRIMARY KEY, run_id TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE, name TEXT NOT NULL, arguments TEXT NOT NULL, status TEXT NOT NULL, result TEXT)",
    "CREATE INDEX IF NOT EXISTS idx_tool_calls_run_status ON tool_calls(run_id, status)",
    "CREATE TABLE IF NOT EXISTS cli_sessions (id TEXT PRIMARY KEY, provider TEXT NOT NULL, name TEXT NOT NULL, workspace_path TEXT NOT NULL, tmux_name TEXT NOT NULL UNIQUE, native_session_id TEXT, status TEXT NOT NULL, approval_pending INTEGER NOT NULL DEFAULT 0, last_snapshot TEXT NOT NULL DEFAULT '', created_at TEXT NOT NULL, updated_at TEXT NOT NULL)",
    "CREATE INDEX IF NOT EXISTS idx_cli_sessions_updated_at ON cli_sessions(updated_at DESC)",
    "CREATE TABLE IF NOT EXISTS users (id TEXT PRIMARY KEY, username TEXT NOT NULL UNIQUE, password_hash TEXT NOT NULL, created_at TEXT NOT NULL)",
    "CREATE TABLE IF NOT EXISTS auth_sessions (token_hash TEXT PRIMARY KEY, user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE, expires_at TEXT NOT NULL, created_at TEXT NOT NULL)",
    "CREATE INDEX IF NOT EXISTS idx_auth_sessions_user ON auth_sessions(user_id)",
    "CREATE TABLE IF NOT EXISTS provider_settings (user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE, api_base TEXT NOT NULL, api_key TEXT NOT NULL, model TEXT NOT NULL, updated_at TEXT NOT NULL)",
    "CREATE TABLE IF NOT EXISTS agent_profiles (id TEXT PRIMARY KEY, user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE, name TEXT NOT NULL, command TEXT NOT NULL, args TEXT NOT NULL DEFAULT '[]', created_at TEXT NOT NULL, updated_at TEXT NOT NULL)",
    "CREATE INDEX IF NOT EXISTS idx_agent_profiles_user ON agent_profiles(user_id, created_at)",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stores_runs_and_ordered_events() {
        let store = SqliteStore::connect("sqlite::memory:").await.unwrap();
        let now = Utc::now();
        let run = Run {
            id: Uuid::new_v4(),
            status: RunStatus::Created,
            workspace_path: ".".into(),
            model: "test".into(),
            permission_mode: PermissionMode::Normal,
            created_at: now,
            updated_at: now,
        };
        store.create_run(&run).await.unwrap();
        store
            .append_event(run.id, "run.created", Value::Null)
            .await
            .unwrap();
        store
            .append_event(run.id, "run.running", Value::Null)
            .await
            .unwrap();

        let events = store.events_after(run.id, 0).await.unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[1].sequence, 2);

        store
            .update_run_status(run.id, RunStatus::Completed)
            .await
            .unwrap();
        assert!(store.try_begin_run_turn(run.id).await.unwrap());
        assert!(!store.try_begin_run_turn(run.id).await.unwrap());
        assert!(
            store
                .update_run_permission_mode(run.id, PermissionMode::Automatic)
                .await
                .unwrap()
        );
        assert_eq!(
            store
                .get_run(run.id)
                .await
                .unwrap()
                .unwrap()
                .permission_mode,
            PermissionMode::Automatic
        );
        assert!(store.update_run_model(run.id, "next-model").await.unwrap());
        assert_eq!(
            store.get_run(run.id).await.unwrap().unwrap().model,
            "next-model"
        );
    }

    #[tokio::test]
    async fn stores_cli_session_history() {
        let store = SqliteStore::connect("sqlite::memory:").await.unwrap();
        let now = Utc::now();
        let session = CliSession {
            id: Uuid::new_v4(),
            provider: CliProvider::Codex,
            agent_id: "codex".into(),
            agent_name: "Codex".into(),
            launch_command: None,
            launch_args: Vec::new(),
            name: "Review API".into(),
            workspace_path: "/tmp/project".into(),
            tmux_name: "relay-test".into(),
            native_session_id: None,
            status: CliSessionStatus::Running,
            approval_pending: false,
            last_snapshot: String::new(),
            created_at: now,
            updated_at: now,
        };
        store.create_cli_session(&session).await.unwrap();
        store
            .update_cli_session_runtime(
                session.id,
                CliSessionStatus::Running,
                true,
                "Allow command?",
            )
            .await
            .unwrap();

        let stored = store.get_cli_session(session.id).await.unwrap().unwrap();
        assert!(stored.approval_pending);
        assert_eq!(stored.last_snapshot, "Allow command?");
    }

    #[tokio::test]
    async fn stores_user_settings_and_custom_agents() {
        let store = SqliteStore::connect("sqlite::memory:").await.unwrap();
        let now = Utc::now();
        let user = StoredUser {
            id: Uuid::new_v4(),
            username: "owner".into(),
            password_hash: "hash".into(),
            created_at: now,
        };
        store.create_user(&user).await.unwrap();
        let settings = ProviderSettings {
            user_id: user.id,
            api_base: "https://api.example.com/v1".into(),
            api_key: "secret".into(),
            model: "test-model".into(),
            models: vec!["test-model".into(), "test-model-fast".into()],
            updated_at: now,
        };
        store.upsert_provider_settings(&settings).await.unwrap();
        let profile = AgentProfile {
            id: Uuid::new_v4(),
            user_id: user.id,
            name: "Aider".into(),
            command: "aider".into(),
            args: vec!["--no-auto-commits".into()],
            created_at: now,
            updated_at: now,
        };
        store.create_agent_profile(&profile).await.unwrap();

        assert_eq!(
            store
                .provider_settings(user.id)
                .await
                .unwrap()
                .unwrap()
                .model,
            "test-model"
        );
        assert_eq!(
            store
                .provider_settings(user.id)
                .await
                .unwrap()
                .unwrap()
                .models,
            vec!["test-model", "test-model-fast"]
        );
        let incomplete_settings = ProviderSettings {
            model: String::new(),
            models: Vec::new(),
            ..settings
        };
        store
            .upsert_provider_settings(&incomplete_settings)
            .await
            .unwrap();
        assert!(
            store
                .provider_settings(user.id)
                .await
                .unwrap()
                .unwrap()
                .models
                .is_empty()
        );
        assert_eq!(
            store.list_agent_profiles(user.id).await.unwrap()[0].args,
            vec!["--no-auto-commits"]
        );
    }
}
