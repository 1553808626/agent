use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};

use agent_domain::{
    AgentEvent, Message, PermissionMode, Role, Run, RunStatus, StoredToolCall, ToolCall,
    ToolDefinition,
};
use agent_providers::{ModelProvider, ModelRequest, ProviderError};
use agent_storage::{SqliteStore, StorageError};
use chrono::Utc;
use futures_util::StreamExt;
use serde_json::{Value, json};
use thiserror::Error;
use tokio::{process::Command, sync::broadcast, time::timeout};
use tracing::error;
use uuid::Uuid;

const DEFAULT_SYSTEM_PROMPT: &str = "You are a coding agent. Inspect the workspace before changing it. Use tools when needed, explain failures plainly, and never claim a change succeeded before verifying it.";

#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error(transparent)]
    Storage(#[from] StorageError),
    #[error(transparent)]
    Provider(#[from] ProviderError),
    #[error("run not found")]
    RunNotFound,
    #[error("run is still active and cannot accept another message")]
    RunBusy,
    #[error("tool call not found")]
    ToolCallNotFound,
    #[error("tool call has already been decided")]
    ToolCallAlreadyDecided,
    #[error("workspace path is outside the configured root")]
    WorkspaceOutsideRoot,
    #[error("tool failed: {0}")]
    Tool(String),
}

#[derive(Clone)]
pub struct EventHub {
    channels: Arc<Mutex<HashMap<Uuid, broadcast::Sender<AgentEvent>>>>,
}

impl Default for EventHub {
    fn default() -> Self {
        Self {
            channels: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

impl EventHub {
    pub fn subscribe(&self, run_id: Uuid) -> broadcast::Receiver<AgentEvent> {
        self.sender(run_id).subscribe()
    }

    pub fn publish(&self, event: AgentEvent) {
        let _ = self.sender(event.run_id).send(event);
    }

    fn sender(&self, run_id: Uuid) -> broadcast::Sender<AgentEvent> {
        let mut channels = self.channels.lock().expect("event hub lock poisoned");
        channels
            .entry(run_id)
            .or_insert_with(|| broadcast::channel(256).0)
            .clone()
    }
}

#[derive(Clone)]
pub struct AgentRuntime {
    store: SqliteStore,
    provider: Arc<dyn ModelProvider>,
    event_hub: EventHub,
    tools: ToolExecutor,
    model: String,
    max_iterations: usize,
}

impl AgentRuntime {
    pub fn new(
        store: SqliteStore,
        provider: Arc<dyn ModelProvider>,
        event_hub: EventHub,
        workspace_root: PathBuf,
        model: String,
    ) -> Self {
        Self {
            store,
            provider,
            event_hub,
            tools: ToolExecutor::new(workspace_root),
            model,
            max_iterations: 12,
        }
    }

    pub fn event_hub(&self) -> &EventHub {
        &self.event_hub
    }

    pub async fn create_run(
        &self,
        prompt: String,
        workspace_path: String,
        system_prompt: Option<String>,
    ) -> Result<Run, RuntimeError> {
        let workspace = self.tools.validate_workspace(&workspace_path)?;
        let now = Utc::now();
        let run = Run {
            id: Uuid::new_v4(),
            status: RunStatus::Created,
            workspace_path: workspace.to_string_lossy().into_owned(),
            model: self.model.clone(),
            permission_mode: PermissionMode::Normal,
            created_at: now,
            updated_at: now,
        };
        self.store.create_run(&run).await?;
        self.store
            .append_message(
                run.id,
                &Message::text(
                    Role::System,
                    system_prompt.unwrap_or_else(|| DEFAULT_SYSTEM_PROMPT.into()),
                ),
            )
            .await?;
        self.store
            .append_message(run.id, &Message::text(Role::User, prompt.clone()))
            .await?;
        self.emit(
            run.id,
            "run.created",
            json!({"prompt": prompt, "permission_mode": PermissionMode::Normal}),
        )
        .await?;

        let run_id = run.id;
        let runtime = self.clone();
        tokio::spawn(async move {
            if let Err(error) = runtime.execute_loop(run_id).await {
                runtime.fail_run(run_id, error).await;
            }
        });
        Ok(run)
    }

    pub async fn continue_run(&self, run_id: Uuid, prompt: String) -> Result<Run, RuntimeError> {
        let mut run = self
            .store
            .get_run(run_id)
            .await?
            .ok_or(RuntimeError::RunNotFound)?;
        if !matches!(
            run.status,
            RunStatus::Completed | RunStatus::Failed | RunStatus::Cancelled
        ) || !self.store.try_begin_run_turn(run_id).await?
        {
            return Err(RuntimeError::RunBusy);
        }
        self.store
            .append_message(run_id, &Message::text(Role::User, prompt.clone()))
            .await?;
        self.emit(run_id, "run.continued", json!({"prompt": prompt}))
            .await?;

        run.status = RunStatus::Created;
        run.updated_at = Utc::now();
        let runtime = self.clone();
        tokio::spawn(async move {
            if let Err(error) = runtime.execute_loop(run_id).await {
                runtime.fail_run(run_id, error).await;
            }
        });
        Ok(run)
    }

    pub async fn decide_tool(
        &self,
        tool_call_id: &str,
        approved: bool,
    ) -> Result<(), RuntimeError> {
        let call = self
            .store
            .get_tool_call(tool_call_id)
            .await?
            .ok_or(RuntimeError::ToolCallNotFound)?;
        if call.status != "pending" {
            return Err(RuntimeError::ToolCallAlreadyDecided);
        }
        let run = self
            .store
            .get_run(call.run_id)
            .await?
            .ok_or(RuntimeError::RunNotFound)?;

        let result = if approved {
            self.emit(run.id, "approval.granted", json!({"tool_call_id": call.id}))
                .await?;
            self.execute_tool(&run, &call).await
        } else {
            let result = "Tool execution was denied by the user.".to_owned();
            self.store
                .update_tool_call(&call.id, "denied", Some(&result))
                .await?;
            self.emit(run.id, "approval.denied", json!({"tool_call_id": call.id}))
                .await?;
            result
        };
        self.store
            .append_message(
                run.id,
                &Message {
                    role: Role::Tool,
                    content: result,
                    tool_calls: Vec::new(),
                    tool_call_id: Some(call.id),
                },
            )
            .await?;

        if self.store.pending_tool_count(run.id).await? == 0 {
            self.store
                .update_run_status(run.id, RunStatus::Running)
                .await?;
            let runtime = self.clone();
            tokio::spawn(async move {
                if let Err(error) = runtime.execute_loop(run.id).await {
                    runtime.fail_run(run.id, error).await;
                }
            });
        }
        Ok(())
    }

    async fn execute_loop(&self, run_id: Uuid) -> Result<(), RuntimeError> {
        self.store
            .update_run_status(run_id, RunStatus::Running)
            .await?;
        self.emit(run_id, "run.running", Value::Null).await?;

        for iteration in 1..=self.max_iterations {
            let run = self
                .store
                .get_run(run_id)
                .await?
                .ok_or(RuntimeError::RunNotFound)?;
            if matches!(run.status, RunStatus::Cancelled) {
                return Ok(());
            }
            let request = ModelRequest {
                model: run.model.clone(),
                messages: self.store.messages(run_id).await?,
                tools: self.tools.definitions(),
                max_tokens: Some(4096),
                temperature: Some(0.2),
            };
            self.emit(
                run_id,
                "model.started",
                json!({"iteration": iteration, "model": run.model}),
            )
            .await?;

            let mut stream = self.provider.stream(request).await?;
            let mut content = String::new();
            let mut accumulators: Vec<ToolAccumulator> = Vec::new();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk?;
                if let Some(delta) = chunk.content {
                    content.push_str(&delta);
                    self.emit(run_id, "message.delta", json!({"content": delta}))
                        .await?;
                }
                for delta in chunk.tool_calls {
                    while accumulators.len() <= delta.index {
                        accumulators.push(ToolAccumulator::default());
                    }
                    accumulators[delta.index].merge(delta);
                }
            }

            let tool_calls: Vec<ToolCall> = accumulators
                .into_iter()
                .enumerate()
                .map(|(index, call)| call.finish(index))
                .collect();
            self.store
                .append_message(
                    run_id,
                    &Message {
                        role: Role::Assistant,
                        content: content.clone(),
                        tool_calls: tool_calls.clone(),
                        tool_call_id: None,
                    },
                )
                .await?;

            if tool_calls.is_empty() {
                self.store
                    .update_run_status(run_id, RunStatus::Completed)
                    .await?;
                self.emit(
                    run_id,
                    "run.completed",
                    json!({"response": content, "iteration": iteration}),
                )
                .await?;
                return Ok(());
            }

            let permission_mode = self
                .store
                .get_run(run_id)
                .await?
                .ok_or(RuntimeError::RunNotFound)?
                .permission_mode;
            let mut awaiting_approval = false;
            for call in tool_calls {
                let requires_approval = self.tools.requires_approval(permission_mode, &call);
                let stored = StoredToolCall {
                    id: call.id.clone(),
                    run_id,
                    name: call.name.clone(),
                    arguments: call.arguments.clone(),
                    status: if requires_approval {
                        "pending"
                    } else {
                        "running"
                    }
                    .into(),
                    result: None,
                };
                self.store.create_tool_call(&stored).await?;
                self.emit(
                    run_id,
                    "tool.requested",
                    json!({
                        "tool_call_id": call.id,
                        "name": call.name,
                        "arguments": call.arguments,
                        "requires_approval": requires_approval,
                    }),
                )
                .await?;
                if requires_approval {
                    awaiting_approval = true;
                    self.emit(
                        run_id,
                        "approval.required",
                        json!({"tool_call_id": stored.id, "name": stored.name, "arguments": stored.arguments}),
                    )
                    .await?;
                } else {
                    let result = self.execute_tool(&run, &stored).await;
                    self.store
                        .append_message(
                            run_id,
                            &Message {
                                role: Role::Tool,
                                content: result,
                                tool_calls: Vec::new(),
                                tool_call_id: Some(stored.id),
                            },
                        )
                        .await?;
                }
            }
            if awaiting_approval {
                self.store
                    .update_run_status(run_id, RunStatus::AwaitingApproval)
                    .await?;
                return Ok(());
            }
        }

        Err(RuntimeError::Tool(
            "maximum agent iterations reached".into(),
        ))
    }

    async fn execute_tool(&self, run: &Run, call: &StoredToolCall) -> String {
        let _ = self
            .emit(
                run.id,
                "tool.started",
                json!({"tool_call_id": call.id, "name": call.name}),
            )
            .await;
        let result = self
            .tools
            .execute(&run.workspace_path, &call.name, &call.arguments)
            .await
            .unwrap_or_else(|error| format!("Tool failed: {error}"));
        let status = if result.starts_with("Tool failed:") {
            "failed"
        } else {
            "completed"
        };
        let _ = self
            .store
            .update_tool_call(&call.id, status, Some(&result))
            .await;
        let _ = self
            .emit(
                run.id,
                "tool.output",
                json!({"tool_call_id": call.id, "name": call.name, "output": &result, "status": status}),
            )
            .await;
        result
    }

    async fn emit(
        &self,
        run_id: Uuid,
        kind: &str,
        data: Value,
    ) -> Result<AgentEvent, RuntimeError> {
        let event = self.store.append_event(run_id, kind, data).await?;
        self.event_hub.publish(event.clone());
        Ok(event)
    }

    async fn fail_run(&self, run_id: Uuid, error_value: RuntimeError) {
        error!(%run_id, error = %error_value, "agent run failed");
        let _ = self
            .store
            .update_run_status(run_id, RunStatus::Failed)
            .await;
        let _ = self
            .emit(
                run_id,
                "run.failed",
                json!({"error": error_value.to_string()}),
            )
            .await;
    }
}

#[derive(Default)]
struct ToolAccumulator {
    id: String,
    name: String,
    arguments: String,
}

impl ToolAccumulator {
    fn merge(&mut self, delta: agent_providers::ToolCallDelta) {
        if let Some(id) = delta.id {
            self.id = id;
        }
        if let Some(name) = delta.name {
            self.name.push_str(&name);
        }
        if let Some(arguments) = delta.arguments {
            self.arguments.push_str(&arguments);
        }
    }

    fn finish(self, index: usize) -> ToolCall {
        ToolCall {
            id: if self.id.is_empty() {
                format!("call_{}_{}", Uuid::new_v4(), index)
            } else {
                self.id
            },
            name: self.name,
            arguments: serde_json::from_str(&self.arguments)
                .unwrap_or_else(|_| json!({"raw": self.arguments})),
        }
    }
}

#[derive(Clone)]
struct ToolExecutor {
    workspace_root: PathBuf,
}

impl ToolExecutor {
    fn new(workspace_root: PathBuf) -> Self {
        Self { workspace_root }
    }

    fn validate_workspace(&self, requested: &str) -> Result<PathBuf, RuntimeError> {
        let root = self
            .workspace_root
            .canonicalize()
            .map_err(|error| RuntimeError::Tool(error.to_string()))?;
        let requested = Path::new(requested);
        let candidate = if requested.is_absolute() {
            requested.to_owned()
        } else {
            root.join(requested)
        };
        let candidate = candidate
            .canonicalize()
            .map_err(|error| RuntimeError::Tool(error.to_string()))?;
        if !candidate.starts_with(&root) {
            return Err(RuntimeError::WorkspaceOutsideRoot);
        }
        Ok(candidate)
    }

    fn definitions(&self) -> Vec<ToolDefinition> {
        vec![
            ToolDefinition {
                name: "read_file".into(),
                description: "Read a UTF-8 text file from the workspace.".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {"path": {"type": "string"}},
                    "required": ["path"]
                }),
            },
            ToolDefinition {
                name: "search_files".into(),
                description: "Search workspace text with ripgrep.".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {"query": {"type": "string"}},
                    "required": ["query"]
                }),
            },
            ToolDefinition {
                name: "run_command".into(),
                description: "Run a shell command in the workspace. Approval depends on the active permission mode.".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {"command": {"type": "string"}},
                    "required": ["command"]
                }),
            },
        ]
    }

    fn requires_approval(&self, mode: PermissionMode, call: &ToolCall) -> bool {
        match mode {
            PermissionMode::Restricted => true,
            PermissionMode::Automatic => false,
            PermissionMode::Normal => match call.name.as_str() {
                "read_file" | "search_files" => false,
                "run_command" => call
                    .arguments
                    .get("command")
                    .and_then(Value::as_str)
                    .is_none_or(is_high_risk_command),
                _ => true,
            },
        }
    }

    async fn execute(
        &self,
        workspace: &str,
        name: &str,
        arguments: &Value,
    ) -> Result<String, RuntimeError> {
        match name {
            "read_file" => {
                let relative = required_string(arguments, "path")?;
                let path = safe_existing_path(Path::new(workspace), &relative)?;
                let content = tokio::fs::read_to_string(path)
                    .await
                    .map_err(|error| RuntimeError::Tool(error.to_string()))?;
                Ok(limit_output(content))
            }
            "search_files" => {
                let query = required_string(arguments, "query")?;
                let output = Command::new("rg")
                    .args(["--line-number", "--hidden", "--glob", "!.git", &query, "."])
                    .current_dir(workspace)
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .output()
                    .await
                    .map_err(|error| RuntimeError::Tool(error.to_string()))?;
                let mut result = String::from_utf8_lossy(&output.stdout).into_owned();
                if !output.status.success() && output.status.code() != Some(1) {
                    result.push_str(&String::from_utf8_lossy(&output.stderr));
                }
                Ok(limit_output(result))
            }
            "run_command" => {
                let command = required_string(arguments, "command")?;
                #[cfg(target_os = "windows")]
                let mut child = {
                    let mut command_builder = Command::new("cmd");
                    command_builder.args(["/C", &command]);
                    command_builder
                };
                #[cfg(not(target_os = "windows"))]
                let mut child = {
                    let mut command_builder = Command::new("sh");
                    command_builder.args(["-lc", &command]);
                    command_builder
                };
                let output = timeout(
                    Duration::from_secs(60),
                    child
                        .current_dir(workspace)
                        .stdout(Stdio::piped())
                        .stderr(Stdio::piped())
                        .kill_on_drop(true)
                        .output(),
                )
                .await
                .map_err(|_| RuntimeError::Tool("command timed out after 60 seconds".into()))?
                .map_err(|error| RuntimeError::Tool(error.to_string()))?;
                let mut result = String::from_utf8_lossy(&output.stdout).into_owned();
                result.push_str(&String::from_utf8_lossy(&output.stderr));
                Ok(limit_output(result))
            }
            other => Err(RuntimeError::Tool(format!("unknown tool: {other}"))),
        }
    }
}

fn required_string(arguments: &Value, key: &str) -> Result<String, RuntimeError> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| RuntimeError::Tool(format!("missing string argument: {key}")))
}

fn is_high_risk_command(command: &str) -> bool {
    let lower = command.to_ascii_lowercase();
    let tokens: Vec<&str> = lower
        .split(|character: char| {
            character.is_whitespace()
                || matches!(character, ';' | '|' | '&' | '(' | ')' | '{' | '}')
        })
        .filter(|token| !token.is_empty())
        .collect();

    const HIGH_RISK_COMMANDS: &[&str] = &[
        "rm",
        "rmdir",
        "unlink",
        "shred",
        "del",
        "erase",
        "remove-item",
        "sudo",
        "doas",
        "su",
        "chmod",
        "chown",
        "mkfs",
        "fdisk",
        "diskutil",
        "shutdown",
        "reboot",
        "halt",
        "kill",
        "killall",
        "pkill",
        "truncate",
    ];
    if tokens.iter().any(|token| {
        let executable = token.rsplit(['/', '\\']).next().unwrap_or(token);
        HIGH_RISK_COMMANDS.contains(&executable)
    }) {
        return true;
    }

    const HIGH_RISK_PATTERNS: &[&str] = &[
        "git clean",
        "git reset --hard",
        "git checkout --",
        "git restore",
        "git branch -d",
        "git tag -d",
        "git stash drop",
        "git stash clear",
        "find -delete",
        "drop database",
        "drop table",
        "truncate table",
        "delete from",
        "npm uninstall",
        "pnpm remove",
        "yarn remove",
        "pip uninstall",
        "cargo uninstall",
        "brew uninstall",
        "apt remove",
        "apt purge",
        "dnf remove",
        "yum remove",
        "os.remove",
        "os.unlink",
        "shutil.rmtree",
        ".unlink(",
        "fs.rm(",
        "fs.unlink(",
        "deletefile(",
        "remove-item",
        "curl | sh",
        "curl | bash",
        "wget | sh",
        "wget | bash",
    ];
    HIGH_RISK_PATTERNS
        .iter()
        .any(|pattern| lower.contains(pattern))
}

fn safe_existing_path(workspace: &Path, relative: &str) -> Result<PathBuf, RuntimeError> {
    let workspace = workspace
        .canonicalize()
        .map_err(|error| RuntimeError::Tool(error.to_string()))?;
    let candidate = workspace
        .join(relative)
        .canonicalize()
        .map_err(|error| RuntimeError::Tool(error.to_string()))?;
    if !candidate.starts_with(&workspace) {
        return Err(RuntimeError::Tool("path escapes workspace".into()));
    }
    Ok(candidate)
}

fn limit_output(mut output: String) -> String {
    const MAX_BYTES: usize = 64 * 1024;
    if output.len() > MAX_BYTES {
        output.truncate(MAX_BYTES);
        output.push_str("\n[output truncated]");
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_providers::ToolCallDelta;

    #[test]
    fn combines_streamed_tool_call_fragments() {
        let mut accumulator = ToolAccumulator::default();
        accumulator.merge(ToolCallDelta {
            index: 0,
            id: Some("call_1".into()),
            name: Some("read_".into()),
            arguments: Some("{\"path\":\"README".into()),
        });
        accumulator.merge(ToolCallDelta {
            index: 0,
            id: None,
            name: Some("file".into()),
            arguments: Some(".md\"}".into()),
        });

        let call = accumulator.finish(0);
        assert_eq!(call.name, "read_file");
        assert_eq!(call.arguments["path"], "README.md");
    }

    #[test]
    fn rejects_paths_outside_workspace() {
        let workspace = std::env::current_dir().unwrap();
        let result = safe_existing_path(&workspace, "../../../../etc/passwd");
        assert!(result.is_err());
    }

    #[test]
    fn classifies_permission_modes_and_high_risk_commands() {
        let executor = ToolExecutor::new(std::env::current_dir().unwrap());
        let safe = ToolCall {
            id: "safe".into(),
            name: "run_command".into(),
            arguments: json!({"command": "cargo test --workspace"}),
        };
        let destructive = ToolCall {
            id: "destructive".into(),
            name: "run_command".into(),
            arguments: json!({"command": "/bin/rm -rf target"}),
        };

        assert!(executor.requires_approval(PermissionMode::Restricted, &safe));
        assert!(!executor.requires_approval(PermissionMode::Normal, &safe));
        assert!(executor.requires_approval(PermissionMode::Normal, &destructive));
        assert!(!executor.requires_approval(PermissionMode::Automatic, &destructive));
        assert!(is_high_risk_command("git reset --hard HEAD~1"));
        assert!(is_high_risk_command(
            "python -c 'import shutil; shutil.rmtree(\"src\")'"
        ));
        assert!(is_high_risk_command("DROP TABLE users"));
        assert!(!is_high_risk_command("npm run build"));
    }
}
