use std::{
    cmp::Reverse,
    env,
    ffi::OsStr,
    fs::{self, File},
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, SystemTime},
};

use agent_domain::{CliCapabilities, CliProvider, CliSession, CliSessionStatus};
use agent_storage::{SqliteStore, StorageError};
use chrono::Utc;
use serde::Deserialize;
use thiserror::Error;
use tokio::{io::AsyncWriteExt, process::Command};
use uuid::Uuid;

const DEFAULT_COLUMNS: u16 = 120;
const DEFAULT_ROWS: u16 = 40;
const MAX_SNAPSHOT_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone)]
pub struct CliLaunch {
    pub agent_id: String,
    pub agent_name: String,
    pub provider: CliProvider,
    pub command: Option<String>,
    pub args: Vec<String>,
}

#[derive(Debug, Error)]
pub enum CliSessionError {
    #[error(transparent)]
    Storage(#[from] StorageError),
    #[error("CLI session not found")]
    SessionNotFound,
    #[error("{0} is not installed or is not available in PATH")]
    DependencyMissing(String),
    #[error("workspace path is outside the configured root")]
    WorkspaceOutsideRoot,
    #[error("cannot resume this session because its native session id has not been discovered")]
    NativeSessionUnavailable,
    #[error("unsupported terminal key: {0}")]
    UnsupportedKey(String),
    #[error("terminal command failed: {0}")]
    Terminal(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Clone)]
pub struct CliSessionManager {
    store: SqliteStore,
    workspace_root: PathBuf,
    tmux_bin: String,
    codex_bin: String,
    claude_bin: String,
}

impl CliSessionManager {
    pub fn new(store: SqliteStore, workspace_root: PathBuf) -> Self {
        Self {
            store,
            workspace_root,
            tmux_bin: env::var("RELAY_TMUX_BIN").unwrap_or_else(|_| "tmux".into()),
            codex_bin: env::var("RELAY_CODEX_BIN").unwrap_or_else(|_| "codex".into()),
            claude_bin: env::var("RELAY_CLAUDE_BIN").unwrap_or_else(|_| "claude".into()),
        }
    }

    pub async fn capabilities(&self) -> CliCapabilities {
        CliCapabilities {
            tmux: command_version(&self.tmux_bin, &["-V"]).await,
            codex: command_version(&self.codex_bin, &["--version"]).await,
            claude: command_version(&self.claude_bin, &["--version"]).await,
        }
    }

    pub async fn create_session(
        &self,
        launch: CliLaunch,
        name: Option<String>,
        workspace_path: String,
    ) -> Result<CliSession, CliSessionError> {
        self.require_dependencies(launch.provider, launch.command.as_deref())
            .await?;
        let workspace = self.validate_workspace(&workspace_path)?;
        let id = Uuid::new_v4();
        let now = Utc::now();
        let native_session_id = match launch.provider {
            CliProvider::Codex => None,
            CliProvider::Claude => Some(id.to_string()),
            CliProvider::Custom => None,
        };
        let mut session = CliSession {
            id,
            provider: launch.provider,
            agent_id: launch.agent_id,
            agent_name: launch.agent_name.clone(),
            launch_command: launch.command,
            launch_args: launch.args,
            name: normalized_name(name, &launch.agent_name),
            workspace_path: workspace.to_string_lossy().into_owned(),
            tmux_name: format!("relay-{}", id.simple()),
            native_session_id,
            status: CliSessionStatus::Starting,
            approval_pending: false,
            last_snapshot: String::new(),
            created_at: now,
            updated_at: now,
        };
        self.store.create_cli_session(&session).await?;

        if let Err(error) = self.launch(&session, false).await {
            let message = error.to_string();
            self.store
                .update_cli_session_runtime(
                    session.id,
                    CliSessionStatus::Unavailable,
                    false,
                    &message,
                )
                .await?;
            return Err(error);
        }

        session.status = CliSessionStatus::Running;
        self.store
            .update_cli_session_runtime(session.id, session.status, false, "")
            .await?;
        Ok(session)
    }

    pub async fn get_session(&self, session_id: Uuid) -> Result<CliSession, CliSessionError> {
        let session = self
            .store
            .get_cli_session(session_id)
            .await?
            .ok_or(CliSessionError::SessionNotFound)?;
        self.refresh_session(session).await
    }

    pub async fn list_sessions(&self, limit: i64) -> Result<Vec<CliSession>, CliSessionError> {
        let sessions = self.store.list_cli_sessions(limit).await?;
        let mut refreshed = Vec::with_capacity(sessions.len());
        for session in sessions {
            refreshed.push(self.refresh_session(session).await?);
        }
        refreshed.sort_by_key(|session| Reverse(session.updated_at));
        Ok(refreshed)
    }

    pub async fn resume_session(&self, session_id: Uuid) -> Result<CliSession, CliSessionError> {
        let mut session = self
            .store
            .get_cli_session(session_id)
            .await?
            .ok_or(CliSessionError::SessionNotFound)?;
        self.require_dependencies(session.provider, session.launch_command.as_deref())
            .await?;

        if self.tmux_session_alive(&session.tmux_name).await? {
            session.status = CliSessionStatus::Running;
            return Ok(session);
        }
        let _ = self.kill_tmux_session(&session.tmux_name).await;
        if session.native_session_id.is_none() && session.provider == CliProvider::Codex {
            self.try_discover_codex_id(&mut session).await?;
        }
        if session.native_session_id.is_none() && session.provider != CliProvider::Custom {
            return Err(CliSessionError::NativeSessionUnavailable);
        }

        self.launch(&session, session.provider != CliProvider::Custom)
            .await?;
        session.status = CliSessionStatus::Running;
        session.approval_pending = false;
        self.store
            .update_cli_session_runtime(session.id, session.status, false, &session.last_snapshot)
            .await?;
        Ok(session)
    }

    pub async fn stop_session(&self, session_id: Uuid) -> Result<(), CliSessionError> {
        let session = self
            .store
            .get_cli_session(session_id)
            .await?
            .ok_or(CliSessionError::SessionNotFound)?;
        let snapshot = self
            .capture_snapshot(&session.tmux_name)
            .await
            .unwrap_or_else(|_| session.last_snapshot.clone());
        self.kill_tmux_session(&session.tmux_name).await?;
        self.store
            .update_cli_session_runtime(session.id, CliSessionStatus::Exited, false, &snapshot)
            .await?;
        Ok(())
    }

    pub async fn submit_text(&self, session_id: Uuid, text: &str) -> Result<(), CliSessionError> {
        self.paste_text(session_id, text).await?;
        self.send_key(session_id, "enter").await
    }

    pub async fn paste_text(&self, session_id: Uuid, text: &str) -> Result<(), CliSessionError> {
        let session = self.running_session(session_id).await?;
        let buffer_name = format!("relay-{}", session.id.simple());
        let mut child = Command::new(&self.tmux_bin)
            .args(["load-buffer", "-b", &buffer_name, "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(text.as_bytes()).await?;
        }
        let output = child.wait_with_output().await?;
        ensure_success(output, "load terminal input")?;
        self.tmux_output(vec![
            "paste-buffer".into(),
            "-d".into(),
            "-b".into(),
            buffer_name,
            "-t".into(),
            session.tmux_name,
        ])
        .await?;
        Ok(())
    }

    pub async fn send_key(&self, session_id: Uuid, key: &str) -> Result<(), CliSessionError> {
        let session = self.running_session(session_id).await?;
        let tmux_key = tmux_key(key)?;
        self.tmux_output(vec![
            "send-keys".into(),
            "-t".into(),
            session.tmux_name,
            tmux_key.into(),
        ])
        .await?;
        Ok(())
    }

    pub async fn resize(
        &self,
        session_id: Uuid,
        columns: u16,
        rows: u16,
    ) -> Result<(), CliSessionError> {
        let session = self.running_session(session_id).await?;
        self.tmux_output(vec![
            "resize-window".into(),
            "-t".into(),
            session.tmux_name,
            "-x".into(),
            columns.clamp(40, 300).to_string(),
            "-y".into(),
            rows.clamp(12, 120).to_string(),
        ])
        .await?;
        Ok(())
    }

    pub async fn snapshot(&self, session_id: Uuid) -> Result<CliSession, CliSessionError> {
        self.get_session(session_id).await
    }

    async fn refresh_session(
        &self,
        mut session: CliSession,
    ) -> Result<CliSession, CliSessionError> {
        let state = self.tmux_state(&session.tmux_name).await?;
        if state != TmuxState::Missing
            && let Ok(snapshot) = self.capture_snapshot(&session.tmux_name).await
        {
            session.last_snapshot = snapshot;
            session.approval_pending = self
                .capture_visible(&session.tmux_name)
                .await
                .map(|visible| approval_prompt_visible(&visible))
                .unwrap_or(false);
        }
        session.status = match state {
            TmuxState::Running => CliSessionStatus::Running,
            TmuxState::Exited => CliSessionStatus::Exited,
            TmuxState::Missing => CliSessionStatus::Unavailable,
        };
        if session.provider == CliProvider::Codex && session.native_session_id.is_none() {
            self.try_discover_codex_id(&mut session).await?;
        }
        session.updated_at = Utc::now();
        self.store
            .update_cli_session_runtime(
                session.id,
                session.status,
                session.approval_pending,
                &session.last_snapshot,
            )
            .await?;
        Ok(session)
    }

    async fn try_discover_codex_id(&self, session: &mut CliSession) -> Result<(), CliSessionError> {
        let workspace = session.workspace_path.clone();
        let created_at = session.created_at;
        let discovered = tokio::task::spawn_blocking(move || {
            discover_codex_session_id(Path::new(&workspace), created_at.timestamp())
        })
        .await
        .map_err(|error| CliSessionError::Terminal(error.to_string()))?;
        if let Some(native_id) = discovered {
            self.store
                .set_cli_native_session_id(session.id, &native_id)
                .await?;
            session.native_session_id = Some(native_id);
        }
        Ok(())
    }

    async fn running_session(&self, session_id: Uuid) -> Result<CliSession, CliSessionError> {
        let session = self
            .store
            .get_cli_session(session_id)
            .await?
            .ok_or(CliSessionError::SessionNotFound)?;
        if !self.tmux_session_alive(&session.tmux_name).await? {
            return Err(CliSessionError::Terminal(
                "terminal session is not running; resume it first".into(),
            ));
        }
        Ok(session)
    }

    async fn launch(&self, session: &CliSession, resume: bool) -> Result<(), CliSessionError> {
        let mut cli_args = Vec::new();
        match (session.provider, resume) {
            (CliProvider::Codex, true) => {
                cli_args.push("resume".into());
                cli_args.push(
                    session
                        .native_session_id
                        .clone()
                        .ok_or(CliSessionError::NativeSessionUnavailable)?,
                );
            }
            (CliProvider::Claude, true) => {
                cli_args.push("--resume".into());
                cli_args.push(
                    session
                        .native_session_id
                        .clone()
                        .ok_or(CliSessionError::NativeSessionUnavailable)?,
                );
            }
            (CliProvider::Claude, false) => {
                cli_args.push("--session-id".into());
                cli_args.push(session.id.to_string());
            }
            (CliProvider::Codex, false) => {}
            (CliProvider::Custom, _) => cli_args.clone_from(&session.launch_args),
        }
        let binary = match session.provider {
            CliProvider::Codex => &self.codex_bin,
            CliProvider::Claude => &self.claude_bin,
            CliProvider::Custom => session
                .launch_command
                .as_ref()
                .ok_or_else(|| CliSessionError::DependencyMissing("custom command".into()))?,
        };
        let shell_command = build_shell_command(binary, &cli_args);
        self.tmux_output(vec![
            "new-session".into(),
            "-d".into(),
            "-s".into(),
            session.tmux_name.clone(),
            "-c".into(),
            session.workspace_path.clone(),
            "-x".into(),
            DEFAULT_COLUMNS.to_string(),
            "-y".into(),
            DEFAULT_ROWS.to_string(),
            shell_command,
        ])
        .await?;
        self.tmux_output(vec![
            "set-option".into(),
            "-w".into(),
            "-t".into(),
            session.tmux_name.clone(),
            "remain-on-exit".into(),
            "on".into(),
        ])
        .await?;
        self.tmux_output(vec![
            "set-option".into(),
            "-w".into(),
            "-t".into(),
            session.tmux_name.clone(),
            "history-limit".into(),
            "10000".into(),
        ])
        .await?;
        Ok(())
    }

    async fn capture_snapshot(&self, tmux_name: &str) -> Result<String, CliSessionError> {
        let output = self
            .tmux_output(vec![
                "capture-pane".into(),
                "-p".into(),
                "-J".into(),
                "-S".into(),
                "-10000".into(),
                "-t".into(),
                tmux_name.into(),
            ])
            .await?;
        let mut snapshot = String::from_utf8_lossy(&output.stdout).into_owned();
        if snapshot.len() > MAX_SNAPSHOT_BYTES {
            let split_at = snapshot.len() - MAX_SNAPSHOT_BYTES;
            let valid_boundary = snapshot
                .char_indices()
                .find_map(|(index, _)| (index >= split_at).then_some(index))
                .unwrap_or(split_at);
            snapshot = snapshot[valid_boundary..].to_owned();
        }
        Ok(snapshot.trim_end().to_owned())
    }

    async fn capture_visible(&self, tmux_name: &str) -> Result<String, CliSessionError> {
        let output = self
            .tmux_output(vec![
                "capture-pane".into(),
                "-p".into(),
                "-J".into(),
                "-t".into(),
                tmux_name.into(),
            ])
            .await?;
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    async fn tmux_state(&self, tmux_name: &str) -> Result<TmuxState, CliSessionError> {
        let output = Command::new(&self.tmux_bin)
            .args(["display-message", "-p", "-t", tmux_name, "#{pane_dead}"])
            .output()
            .await?;
        if !output.status.success() {
            return Ok(TmuxState::Missing);
        }
        if String::from_utf8_lossy(&output.stdout).trim() == "1" {
            Ok(TmuxState::Exited)
        } else {
            Ok(TmuxState::Running)
        }
    }

    async fn tmux_session_alive(&self, tmux_name: &str) -> Result<bool, CliSessionError> {
        Ok(self.tmux_state(tmux_name).await? == TmuxState::Running)
    }

    async fn kill_tmux_session(&self, tmux_name: &str) -> Result<(), CliSessionError> {
        let output = Command::new(&self.tmux_bin)
            .args(["kill-session", "-t", tmux_name])
            .output()
            .await?;
        if output.status.success()
            || String::from_utf8_lossy(&output.stderr).contains("can't find session")
        {
            Ok(())
        } else {
            Err(CliSessionError::Terminal(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ))
        }
    }

    async fn tmux_output(
        &self,
        args: Vec<String>,
    ) -> Result<std::process::Output, CliSessionError> {
        let output = Command::new(&self.tmux_bin).args(args).output().await?;
        ensure_success(output, "tmux")
    }

    async fn require_dependencies(
        &self,
        provider: CliProvider,
        custom_command: Option<&str>,
    ) -> Result<(), CliSessionError> {
        if command_version(&self.tmux_bin, &["-V"]).await.is_none() {
            return Err(CliSessionError::DependencyMissing("tmux".into()));
        }
        if provider == CliProvider::Custom {
            return custom_command
                .filter(|command| !command.trim().is_empty())
                .map(|_| ())
                .ok_or_else(|| CliSessionError::DependencyMissing("custom command".into()));
        }
        let binary = match provider {
            CliProvider::Codex => &self.codex_bin,
            CliProvider::Claude => &self.claude_bin,
            CliProvider::Custom => unreachable!("custom commands are handled above"),
        };
        if command_version(binary, &["--version"]).await.is_none() {
            return Err(CliSessionError::DependencyMissing(binary.to_owned()));
        }
        Ok(())
    }

    fn validate_workspace(&self, requested: &str) -> Result<PathBuf, CliSessionError> {
        let root = self.workspace_root.canonicalize()?;
        let requested = Path::new(requested);
        let candidate = if requested.is_absolute() {
            requested.to_owned()
        } else {
            root.join(requested)
        }
        .canonicalize()?;
        if !candidate.starts_with(root) {
            return Err(CliSessionError::WorkspaceOutsideRoot);
        }
        Ok(candidate)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TmuxState {
    Running,
    Exited,
    Missing,
}

fn ensure_success(
    output: std::process::Output,
    operation: &str,
) -> Result<std::process::Output, CliSessionError> {
    if output.status.success() {
        Ok(output)
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(CliSessionError::Terminal(format!(
            "{operation}: {}",
            stderr.trim()
        )))
    }
}

async fn command_version(binary: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(binary).args(args).output().await.ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    Some(if stdout.is_empty() { stderr } else { stdout })
}

fn normalized_name(name: Option<String>, agent_name: &str) -> String {
    name.map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| format!("{agent_name} 会话"))
}

fn build_shell_command(binary: &str, args: &[String]) -> String {
    let mut command = format!("exec {}", shell_quote(binary));
    for argument in args {
        command.push(' ');
        command.push_str(&shell_quote(argument));
    }
    command
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn tmux_key(key: &str) -> Result<&'static str, CliSessionError> {
    match key.to_ascii_lowercase().as_str() {
        "enter" => Ok("Enter"),
        "escape" | "esc" => Ok("Escape"),
        "up" => Ok("Up"),
        "down" => Ok("Down"),
        "left" => Ok("Left"),
        "right" => Ok("Right"),
        "tab" => Ok("Tab"),
        "backspace" => Ok("BSpace"),
        "ctrl-c" => Ok("C-c"),
        "1" => Ok("1"),
        "2" => Ok("2"),
        "3" => Ok("3"),
        other => Err(CliSessionError::UnsupportedKey(other.into())),
    }
}

pub fn approval_prompt_visible(snapshot: &str) -> bool {
    let lower = snapshot.to_ascii_lowercase();
    [
        "allow this command",
        "allow this tool",
        "approve",
        "permission",
        "do you want to proceed",
        "would you like to proceed",
        "enter to confirm",
        "press enter to continue",
        "esc to cancel",
        "yes, proceed",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

fn discover_codex_session_id(workspace: &Path, created_after: i64) -> Option<String> {
    let codex_home = env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".codex")))?;
    let sessions_dir = codex_home.join("sessions");
    let threshold = SystemTime::UNIX_EPOCH
        .checked_add(Duration::from_secs(created_after.saturating_sub(10) as u64))?;
    let mut candidates = Vec::new();
    collect_session_files(&sessions_dir, threshold, &mut candidates);
    candidates.sort_by_key(|(modified, _)| *modified);

    let mut matches = Vec::new();
    for (_, path) in candidates {
        let Ok(file) = File::open(path) else {
            continue;
        };
        let mut line = String::new();
        if BufReader::new(file).read_line(&mut line).is_err() {
            continue;
        }
        let Ok(metadata) = serde_json::from_str::<CodexMetadataLine>(&line) else {
            continue;
        };
        let Ok(timestamp) = chrono::DateTime::parse_from_rfc3339(&metadata.payload.timestamp)
        else {
            continue;
        };
        if metadata.kind == "session_meta"
            && Path::new(&metadata.payload.cwd) == workspace
            && metadata.payload.originator == "codex-tui"
            && timestamp.timestamp() >= created_after.saturating_sub(10)
        {
            matches.push((timestamp, metadata.payload.id));
        }
    }
    matches.sort_by_key(|(timestamp, _)| *timestamp);
    matches.into_iter().next().map(|(_, id)| id)
}

fn collect_session_files(
    directory: &Path,
    threshold: SystemTime,
    output: &mut Vec<(SystemTime, PathBuf)>,
) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_session_files(&path, threshold, output);
            continue;
        }
        if path.extension() != Some(OsStr::new("jsonl")) {
            continue;
        }
        let Ok(modified) = entry.metadata().and_then(|metadata| metadata.modified()) else {
            continue;
        };
        if modified >= threshold {
            output.push((modified, path));
        }
    }
}

#[derive(Deserialize)]
struct CodexMetadataLine {
    #[serde(rename = "type")]
    kind: String,
    payload: CodexMetadataPayload,
}

#[derive(Deserialize)]
struct CodexMetadataPayload {
    id: String,
    cwd: String,
    originator: String,
    timestamp: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_common_approval_prompts() {
        assert!(approval_prompt_visible("Do you want to proceed?"));
        assert!(approval_prompt_visible("Permission required"));
        assert!(!approval_prompt_visible("Finished successfully"));
    }

    #[test]
    fn only_maps_supported_terminal_keys() {
        assert_eq!(tmux_key("enter").unwrap(), "Enter");
        assert_eq!(tmux_key("ctrl-c").unwrap(), "C-c");
        assert!(tmux_key("F12").is_err());
    }

    #[test]
    fn shell_command_quotes_arguments() {
        let command = build_shell_command(
            "/path with space/claude",
            &["--resume".into(), "a'b".into()],
        );
        assert_eq!(
            command,
            "exec '/path with space/claude' '--resume' 'a'\\''b'"
        );
    }
}
