export type CliProvider = "codex" | "claude" | "custom";
export type CliSessionStatus = "starting" | "running" | "exited" | "unavailable";
export type RunStatus = "created" | "running" | "awaiting_approval" | "completed" | "failed" | "cancelled";
export type PermissionMode = "restricted" | "normal" | "automatic";

export interface UserAccount {
  id: string;
  username: string;
  created_at: string;
}

export interface AuthStatus {
  registration_required: boolean;
}

export interface AuthResponse {
  token: string;
  user: UserAccount;
}

export interface ProviderSettings {
  api_base: string;
  model: string;
  models: string[];
  api_key_configured: boolean;
  api_key_hint?: string;
  source: "settings" | "environment" | "none";
}

export interface AgentDefinition {
  id: string;
  name: string;
  kind: "relay" | "terminal";
  built_in: boolean;
  available: boolean;
  detail: string;
  command?: string;
  args: string[];
}

export interface CliSession {
  id: string;
  provider: CliProvider;
  agent_id: string;
  agent_name: string;
  name: string;
  workspace_path: string;
  tmux_name: string;
  native_session_id?: string;
  status: CliSessionStatus;
  approval_pending: boolean;
  last_snapshot: string;
  created_at: string;
  updated_at: string;
}

export interface CliCapabilities {
  tmux?: string;
  codex?: string;
  claude?: string;
}

export interface Run {
  id: string;
  status: RunStatus;
  workspace_path: string;
  model: string;
  permission_mode: PermissionMode;
  created_at: string;
  updated_at: string;
}

export interface AgentEvent {
  id: string;
  run_id: string;
  sequence: number;
  kind: string;
  data: Record<string, unknown> | null;
  created_at: string;
}

export type TerminalCommand =
  | { type: "submit"; text: string }
  | { type: "input"; text: string }
  | { type: "key"; key: string }
  | { type: "resize"; columns: number; rows: number };

export type TerminalServerMessage =
  | { type: "snapshot"; session: CliSession }
  | { type: "error"; message: string };
