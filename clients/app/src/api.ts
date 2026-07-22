import type {
  AgentDefinition,
  AgentEvent,
  AuthResponse,
  AuthStatus,
  CliCapabilities,
  CliSession,
  ProviderSettings,
  PermissionMode,
  Run,
  TerminalCommand,
  TerminalServerMessage,
  UserAccount,
} from "./types";

const HTTP_BASE = import.meta.env.VITE_AGENT_API ?? "http://127.0.0.1:9000/api/v1";
const WS_BASE = HTTP_BASE.replace(/^http/, "ws");
const TOKEN_KEY = "relay.access_token";

export function getAccessToken() {
  return window.localStorage.getItem(TOKEN_KEY);
}

export function setAccessToken(token?: string) {
  if (token) window.localStorage.setItem(TOKEN_KEY, token);
  else window.localStorage.removeItem(TOKEN_KEY);
}

async function request<T>(path: string, init?: RequestInit, authenticated = true): Promise<T> {
  const token = getAccessToken();
  const response = await fetch(`${HTTP_BASE}${path}`, {
    ...init,
    headers: {
      "Content-Type": "application/json",
      ...(authenticated && token ? { Authorization: `Bearer ${token}` } : {}),
      ...init?.headers,
    },
  });
  if (!response.ok) {
    const body = (await response.json().catch(() => null)) as { error?: string } | null;
    if (response.status === 401) window.dispatchEvent(new Event("relay:unauthorized"));
    throw new Error(body?.error ?? `请求失败，HTTP ${response.status}`);
  }
  return response.status === 204 ? (undefined as T) : ((await response.json()) as T);
}

function websocket(path: string) {
  const token = getAccessToken();
  return new WebSocket(`${WS_BASE}${path}`, ["relay", token ?? "missing-token"]);
}

export const api = {
  authStatus: () => request<AuthStatus>("/auth/status", undefined, false),
  register: (username: string, password: string) => request<AuthResponse>("/auth/register", {
    method: "POST",
    body: JSON.stringify({ username, password }),
  }, false),
  login: (username: string, password: string) => request<AuthResponse>("/auth/login", {
    method: "POST",
    body: JSON.stringify({ username, password }),
  }, false),
  me: () => request<UserAccount>("/auth/me"),
  logout: () => request<void>("/auth/logout", { method: "POST" }),

  providerSettings: () => request<ProviderSettings>("/settings/provider"),
  updateProviderSettings: (apiBase: string, model: string, models: string[], apiKey?: string) =>
    request<ProviderSettings>("/settings/provider", {
      method: "PUT",
      body: JSON.stringify({ api_base: apiBase, model, models, api_key: apiKey || undefined }),
    }),

  agents: () => request<AgentDefinition[]>("/agents"),
  createAgent: (name: string, command: string, args: string[]) =>
    request<AgentDefinition>("/agents", {
      method: "POST",
      body: JSON.stringify({ name, command, args }),
    }),
  updateAgent: (id: string, name: string, command: string, args: string[]) =>
    request<AgentDefinition>(`/agents/${id}`, {
      method: "PUT",
      body: JSON.stringify({ name, command, args }),
    }),
  deleteAgent: (id: string) => request<void>(`/agents/${id}`, { method: "DELETE" }),

  capabilities: () => request<CliCapabilities>("/cli/capabilities"),
  listCliSessions: () => request<CliSession[]>("/cli/sessions"),
  createCliSession: (agentId: string, workspacePath: string, name?: string) =>
    request<CliSession>("/cli/sessions", {
      method: "POST",
      body: JSON.stringify({ agent_id: agentId, workspace_path: workspacePath, name }),
    }),
  resumeCliSession: (sessionId: string) =>
    request<CliSession>(`/cli/sessions/${sessionId}/resume`, { method: "POST" }),
  stopCliSession: (sessionId: string) =>
    request<void>(`/cli/sessions/${sessionId}/stop`, { method: "POST" }),
  terminal: (
    sessionId: string,
    onMessage: (message: TerminalServerMessage) => void,
    onConnection: (connected: boolean) => void,
  ) => {
    const socket = websocket(`/cli/sessions/${sessionId}/terminal/ws`);
    socket.onopen = () => onConnection(true);
    socket.onclose = () => onConnection(false);
    socket.onerror = () => onConnection(false);
    socket.onmessage = (event) => onMessage(JSON.parse(event.data) as TerminalServerMessage);
    return {
      send(command: TerminalCommand) {
        if (socket.readyState !== WebSocket.OPEN) throw new Error("终端连接尚未就绪");
        socket.send(JSON.stringify(command));
      },
      close() { socket.close(); },
    };
  },

  listRuns: () => request<Run[]>("/runs"),
  createRun: (message: string, workspacePath: string) => request<Run>("/runs", {
    method: "POST",
    body: JSON.stringify({ message, workspace_path: workspacePath }),
  }),
  continueRun: (runId: string, message: string) => request<Run>(`/runs/${runId}/messages`, {
    method: "POST",
    body: JSON.stringify({ message }),
  }),
  updatePermissionMode: (runId: string, permissionMode: PermissionMode) => request<Run>(`/runs/${runId}/permission-mode`, {
    method: "PUT",
    body: JSON.stringify({ permission_mode: permissionMode }),
  }),
  updateRunModel: (runId: string, model: string) => request<Run>(`/runs/${runId}/model`, {
    method: "PUT",
    body: JSON.stringify({ model }),
  }),
  decideTool: (toolCallId: string, approved: boolean) => request<void>(`/tool-calls/${toolCallId}/decision`, {
    method: "POST",
    body: JSON.stringify({ approved }),
  }),
  runEvents: (
    runId: string,
    onEvent: (event: AgentEvent) => void,
    onConnection: (connected: boolean) => void,
  ) => {
    const socket = websocket(`/runs/${runId}/events/ws?after=0`);
    socket.onopen = () => onConnection(true);
    socket.onclose = () => onConnection(false);
    socket.onerror = () => onConnection(false);
    socket.onmessage = (event) => onEvent(JSON.parse(event.data) as AgentEvent);
    return { close() { socket.close(); } };
  },
};
