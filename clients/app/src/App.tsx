import { FormEvent, useEffect, useRef, useState } from "react";
import {
  ArrowLeft,
  ArrowDown,
  ArrowUp,
  Bot,
  Check,
  ChevronDown,
  ChevronRight,
  CircleAlert,
  CircleStop,
  Code2,
  CornerDownLeft,
  Cpu,
  FolderGit2,
  KeyRound,
  LockKeyhole,
  LoaderCircle,
  LogOut,
  Pencil,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  Save,
  Settings,
  ShieldCheck,
  SlidersHorizontal,
  Sparkles,
  TerminalSquare,
  Trash2,
  UserRound,
  X,
  Zap,
} from "lucide-react";
import { api, getAccessToken, setAccessToken } from "./api";
import type {
  AgentDefinition,
  AgentEvent,
  CliCapabilities,
  CliProvider,
  CliSession,
  ProviderSettings,
  PermissionMode,
  Run,
  TerminalCommand,
  UserAccount,
} from "./types";

const cliStatusLabel: Record<CliSession["status"], string> = {
  starting: "启动中",
  running: "运行中",
  exited: "已退出",
  unavailable: "可恢复",
};

const runStatusLabel: Record<Run["status"], string> = {
  created: "已创建",
  running: "运行中",
  awaiting_approval: "待确认",
  completed: "已完成",
  failed: "失败",
  cancelled: "已取消",
};

const permissionLabel: Record<PermissionMode, string> = {
  restricted: "受限模式",
  normal: "普通模式",
  automatic: "自动运行",
};

type TerminalHandle = ReturnType<typeof api.terminal>;
type RunHandle = ReturnType<typeof api.runEvents>;
type SettingsPage = "root" | "basic" | "models" | "agents" | "account";

export function App() {
  const [loading, setLoading] = useState(true);
  const [registrationRequired, setRegistrationRequired] = useState(false);
  const [user, setUser] = useState<UserAccount>();

  useEffect(() => {
    const unauthorized = () => {
      setAccessToken();
      setUser(undefined);
    };
    window.addEventListener("relay:unauthorized", unauthorized);
    void (async () => {
      try {
        const status = await api.authStatus();
        setRegistrationRequired(status.registration_required);
        if (getAccessToken()) setUser(await api.me());
      } catch {
        setAccessToken();
      } finally {
        setLoading(false);
      }
    })();
    return () => window.removeEventListener("relay:unauthorized", unauthorized);
  }, []);

  if (loading) return <div className="boot-screen"><LoaderCircle className="spin" size={22} /> Relay</div>;
  if (!user) {
    return (
      <LoginScreen
        registrationRequired={registrationRequired}
        onAuthenticated={(response) => {
          setAccessToken(response.token);
          setUser(response.user);
          setRegistrationRequired(false);
        }}
      />
    );
  }
  return <Workbench user={user} onLoggedOut={() => { setAccessToken(); setUser(undefined); }} />;
}

function LoginScreen({
  registrationRequired,
  onAuthenticated,
}: {
  registrationRequired: boolean;
  onAuthenticated: (response: Awaited<ReturnType<typeof api.login>>) => void;
}) {
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (busy) return;
    setBusy(true);
    try {
      const response = registrationRequired
        ? await api.register(username, password)
        : await api.login(username, password);
      onAuthenticated(response);
    } catch (value) {
      setError(messageFrom(value));
    } finally {
      setBusy(false);
    }
  }

  return (
    <main className="auth-shell">
      <section className="auth-panel">
        <div className="auth-brand"><Code2 size={21} /> Relay</div>
        <div className="auth-heading">
          <span className="eyebrow">{registrationRequired ? "首次使用" : "本地账户"}</span>
          <h1>{registrationRequired ? "创建管理员账户" : "登录工作台"}</h1>
        </div>
        {error && <div className="error-banner"><CircleAlert size={16} />{error}</div>}
        <form className="auth-form" onSubmit={submit}>
          <label><span>用户名</span><input autoComplete="username" autoFocus value={username} onChange={(event) => setUsername(event.target.value)} /></label>
          <label><span>密码</span><input type="password" autoComplete={registrationRequired ? "new-password" : "current-password"} value={password} onChange={(event) => setPassword(event.target.value)} /></label>
          <button className="primary-command" disabled={busy || !username.trim() || password.length < 8}>
            {busy ? <LoaderCircle className="spin" size={16} /> : <KeyRound size={16} />}
            {registrationRequired ? "创建并进入" : "登录"}
          </button>
        </form>
      </section>
    </main>
  );
}

function Workbench({ user, onLoggedOut }: { user: UserAccount; onLoggedOut: () => void }) {
  const [agents, setAgents] = useState<AgentDefinition[]>([]);
  const [sessions, setSessions] = useState<CliSession[]>([]);
  const [runs, setRuns] = useState<Run[]>([]);
  const [capabilities, setCapabilities] = useState<CliCapabilities>({});
  const [providerSettings, setProviderSettings] = useState<ProviderSettings>();
  const [selectedAgentId, setSelectedAgentId] = useState("relay");
  const [selectedSessionId, setSelectedSessionId] = useState<string>();
  const [selectedRunId, setSelectedRunId] = useState<string>();
  const [events, setEvents] = useState<AgentEvent[]>([]);
  const [connected, setConnected] = useState(false);
  const [agentMenuOpen, setAgentMenuOpen] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const terminalRef = useRef<TerminalHandle | undefined>(undefined);
  const runRef = useRef<RunHandle | undefined>(undefined);
  const terminalViewportRef = useRef<HTMLPreElement>(null);

  const selectedAgent = agents.find((agent) => agent.id === selectedAgentId) ?? agents[0];
  const selectedSession = sessions.find((session) => session.id === selectedSessionId);
  const selectedRun = runs.find((run) => run.id === selectedRunId);
  const visibleSessions = sessions.filter((session) => session.agent_id === selectedAgentId);

  async function refresh() {
    try {
      const [nextAgents, nextSessions, nextRuns, nextCapabilities, nextProviderSettings] = await Promise.all([
        api.agents(), api.listCliSessions(), api.listRuns(), api.capabilities(), api.providerSettings(),
      ]);
      setAgents(nextAgents);
      setSessions(nextSessions);
      setRuns(nextRuns);
      if (!nextAgents.some((agent) => agent.id === selectedAgentId)) setSelectedAgentId("relay");
      setCapabilities(nextCapabilities);
      setProviderSettings(nextProviderSettings);
      setError(undefined);
    } catch (value) {
      setError(messageFrom(value));
    }
  }

  useEffect(() => { void refresh(); }, []);

  useEffect(() => {
    if (!selectedSessionId) return;
    let disposed = false;
    let timer: number | undefined;
    const connect = () => {
      if (disposed) return;
      terminalRef.current = api.terminal(selectedSessionId, (message) => {
        if (message.type === "error") return setError(message.message);
        setSessions((current) => upsertSession(current, message.session));
        setError(undefined);
      }, (ready) => {
        setConnected(ready);
        if (!ready && !disposed) timer = window.setTimeout(connect, 1500);
      });
    };
    connect();
    return () => {
      disposed = true;
      if (timer) window.clearTimeout(timer);
      terminalRef.current?.close();
      terminalRef.current = undefined;
      setConnected(false);
    };
  }, [selectedSessionId]);

  useEffect(() => {
    if (!selectedRunId) return;
    setEvents([]);
    let disposed = false;
    let timer: number | undefined;
    const connect = () => {
      if (disposed) return;
      runRef.current = api.runEvents(selectedRunId, (event) => {
        setEvents((current) => upsertEvent(current, event));
        if (event.kind.startsWith("run.") || event.kind === "permission.changed" || event.kind === "model.changed") void api.listRuns().then(setRuns);
      }, (ready) => {
        setConnected(ready);
        if (!ready && !disposed) timer = window.setTimeout(connect, 1500);
      });
    };
    connect();
    return () => {
      disposed = true;
      if (timer) window.clearTimeout(timer);
      runRef.current?.close();
      runRef.current = undefined;
      setConnected(false);
    };
  }, [selectedRunId]);

  useEffect(() => {
    const viewport = terminalViewportRef.current;
    if (viewport) viewport.scrollTop = viewport.scrollHeight;
  }, [selectedSession?.last_snapshot, events]);

  function chooseAgent(id: string) {
    setSelectedAgentId(id);
    setSelectedSessionId(undefined);
    setSelectedRunId(undefined);
    setAgentMenuOpen(false);
    setError(undefined);
  }

  async function logout() {
    try { await api.logout(); } finally { onLoggedOut(); }
  }

  const workspace = selectedSession?.workspace_path ?? selectedRun?.workspace_path ?? ".";
  const connectionReady = selectedSessionId || selectedRunId ? connected : Boolean(selectedAgent?.available);

  return (
    <main className="cli-shell">
      <header className="topbar">
        <div className="agent-picker-wrap">
          <button className="agent-picker" onClick={() => setAgentMenuOpen((value) => !value)} aria-expanded={agentMenuOpen}>
            <AgentMark agent={selectedAgent} />
            <span>{selectedAgent?.name ?? "Relay"}</span>
            <ChevronDown size={14} />
          </button>
          {agentMenuOpen && (
            <div className="agent-menu">
              {agents.map((agent) => (
                <button className={agent.id === selectedAgentId ? "active" : ""} key={agent.id} onClick={() => chooseAgent(agent.id)}>
                  <AgentMark agent={agent} />
                  <span><strong>{agent.name}</strong><small>{agent.detail}</small></span>
                  {!agent.available && <CircleAlert size={14} />}
                </button>
              ))}
              <button className="agent-menu-manage" onClick={() => { setAgentMenuOpen(false); setSettingsOpen(true); }}>
                <Settings size={15} /><span><strong>管理 Agent</strong><small>API 与启动命令</small></span>
              </button>
            </div>
          )}
        </div>
        <div className="workspace-line"><FolderGit2 size={15} />{workspace}</div>
        <span className={`connection ${connectionReady ? "online" : ""}`}>{connectionReady ? "已就绪" : "不可用"}</span>
        <button className="icon-button" onClick={() => void refresh()} title="刷新"><RefreshCw size={16} /></button>
        <button className="icon-button" onClick={() => setSettingsOpen(true)} title="设置"><Settings size={16} /></button>
      </header>

      <aside className="session-sidebar">
        <div className="pane-heading">
          <span>{selectedAgent?.kind === "relay" ? "任务" : "会话"}</span>
          <button className="icon-button" onClick={() => { setSelectedSessionId(undefined); setSelectedRunId(undefined); }} title="新建"><Plus size={16} /></button>
        </div>
        <nav className="session-list">
          {selectedAgent?.kind === "relay" ? runs.map((run) => (
            <button className={`session-row ${run.id === selectedRunId ? "active" : ""}`} key={run.id} onClick={() => setSelectedRunId(run.id)}>
              <span className="provider-mark relay"><Bot size={15} /></span>
              <span className="session-copy"><strong>{run.workspace_path.split("/").pop() || run.workspace_path}</strong><small>{runStatusLabel[run.status]} · {new Date(run.updated_at).toLocaleString()}</small></span>
              <ChevronRight size={14} />
            </button>
          )) : visibleSessions.map((session) => (
            <button className={`session-row ${session.id === selectedSessionId ? "active" : ""}`} key={session.id} onClick={() => void selectSession(session, setBusy, setSessions, setSelectedSessionId, setError)}>
              <ProviderMark provider={session.provider} />
              <span className="session-copy"><strong>{session.name}</strong><small>{cliStatusLabel[session.status]} · {new Date(session.updated_at).toLocaleString()}</small></span>
              <ChevronRight size={14} />
            </button>
          ))}
          {((selectedAgent?.kind === "relay" && !runs.length) || (selectedAgent?.kind !== "relay" && !visibleSessions.length)) && <div className="empty-sidebar">还没有记录</div>}
        </nav>
      </aside>

      <section className="terminal-pane">
        {selectedAgent?.kind === "relay" ? (
          <RelayPane
            agent={selectedAgent}
            run={selectedRun}
            events={events}
            busy={busy}
            error={error}
            viewportRef={terminalViewportRef}
            models={providerSettings?.models ?? []}
            onConfigure={() => setSettingsOpen(true)}
            onCreate={async (prompt, path) => {
              setBusy(true);
              try {
                const run = await api.createRun(prompt, path);
                setRuns((current) => [run, ...current]);
                setSelectedRunId(run.id);
                setError(undefined);
                return true;
              } catch (value) { setError(messageFrom(value)); return false; } finally { setBusy(false); }
            }}
            onContinue={async (runId, message) => {
              setBusy(true);
              try {
                const next = await api.continueRun(runId, message);
                setRuns((current) => upsertRun(current, next));
                setError(undefined);
                return true;
              } catch (value) { setError(messageFrom(value)); return false; } finally { setBusy(false); }
            }}
            onPermissionMode={async (runId, permissionMode) => {
              try {
                const next = await api.updatePermissionMode(runId, permissionMode);
                setRuns((current) => upsertRun(current, next));
                setError(undefined);
              } catch (value) { setError(messageFrom(value)); }
            }}
            onModel={async (runId, model) => {
              try {
                const next = await api.updateRunModel(runId, model);
                setRuns((current) => upsertRun(current, next));
                setError(undefined);
              } catch (value) { setError(messageFrom(value)); }
            }}
            onDecision={async (id, approved) => {
              try { await api.decideTool(id, approved); setError(undefined); } catch (value) { setError(messageFrom(value)); }
            }}
          />
        ) : (
          <TerminalPane
            agent={selectedAgent}
            session={selectedSession}
            capabilities={capabilities}
            connected={connected}
            busy={busy}
            error={error}
            viewportRef={terminalViewportRef}
            onCreate={async (path, name) => {
              if (!selectedAgent) return;
              setBusy(true);
              try {
                const session = await api.createCliSession(selectedAgent.id, path, name || undefined);
                setSessions((current) => upsertSession(current, session));
                setSelectedSessionId(session.id);
                setError(undefined);
              } catch (value) { setError(messageFrom(value)); } finally { setBusy(false); }
            }}
            onResume={async () => {
              if (!selectedSession) return;
              setBusy(true);
              try { const next = await api.resumeCliSession(selectedSession.id); setSessions((current) => upsertSession(current, next)); setError(undefined); }
              catch (value) { setError(messageFrom(value)); } finally { setBusy(false); }
            }}
            onStop={async () => {
              if (!selectedSession) return;
              setBusy(true);
              try { await api.stopCliSession(selectedSession.id); setSessions((current) => current.map((item) => item.id === selectedSession.id ? { ...item, status: "exited" } : item)); setError(undefined); }
              catch (value) { setError(messageFrom(value)); } finally { setBusy(false); }
            }}
            send={(command) => {
              try { terminalRef.current?.send(command); setError(undefined); }
              catch (value) { setError(messageFrom(value)); }
            }}
          />
        )}
      </section>

      {settingsOpen && <SettingsDrawer user={user} agents={agents} onClose={() => setSettingsOpen(false)} onChanged={() => void refresh()} onLogout={() => void logout()} />}
    </main>
  );
}

function RelayPane({ agent, run, events, busy, error, viewportRef, models, onConfigure, onCreate, onContinue, onPermissionMode, onModel, onDecision }: {
  agent: AgentDefinition;
  run?: Run;
  events: AgentEvent[];
  busy: boolean;
  error?: string;
  viewportRef: React.RefObject<HTMLPreElement | null>;
  models: string[];
  onConfigure: () => void;
  onCreate: (prompt: string, workspace: string) => Promise<boolean>;
  onContinue: (runId: string, prompt: string) => Promise<boolean>;
  onPermissionMode: (runId: string, permissionMode: PermissionMode) => Promise<void>;
  onModel: (runId: string, model: string) => Promise<void>;
  onDecision: (id: string, approved: boolean) => Promise<void>;
}) {
  const [workspace, setWorkspace] = useState(".");
  const [prompt, setPrompt] = useState("");
  const approval = pendingApproval(events);
  if (!run) {
    return (
      <div className="session-create relay-create">
        <div className="create-heading"><span className="eyebrow">Relay Agent</span><h1>新建 Agent 任务</h1></div>
        {error && <div className="error-banner"><CircleAlert size={16} />{error}</div>}
        {!agent.available && <button className="provider-callout" onClick={onConfigure}><KeyRound size={18} /><span><strong>配置模型连接</strong><small>API URL、API Key 与模型</small></span><ChevronRight size={16} /></button>}
        <label className="field"><span>工作区</span><input value={workspace} onChange={(event) => setWorkspace(event.target.value)} /></label>
        <label className="field"><span>任务</span><textarea rows={6} value={prompt} onChange={(event) => setPrompt(event.target.value)} placeholder="输入要完成的任务" /></label>
        <div className="create-footer"><span className={agent.available ? "available" : "unavailable"}>{agent.detail}</span><button className="primary-command" disabled={busy || !agent.available || !prompt.trim()} onClick={() => void (async () => { if (await onCreate(prompt, workspace)) setPrompt(""); })()}>{busy ? <LoaderCircle className="spin" size={16} /> : <Play size={16} />}运行任务</button></div>
      </div>
    );
  }
  const runId = run.id;
  const availableModels = models.includes(run.model) ? models : [run.model, ...models];
  const acceptsInput = run.status === "completed" || run.status === "failed" || run.status === "cancelled";
  async function submitFollowUp(event: FormEvent) {
    event.preventDefault();
    if (!prompt.trim() || !acceptsInput || busy) return;
    if (await onContinue(runId, prompt)) setPrompt("");
  }
  return (
    <>
      <div className="terminal-header"><div className="terminal-identity"><span className="provider-mark relay"><Bot size={15} /></span><div><span className="eyebrow">Relay Agent · {runStatusLabel[run.status]}</span><h1>{run.workspace_path}</h1></div></div><div className="run-meta"><select className="model-select" aria-label="当前模型" value={run.model} onChange={(event) => void onModel(run.id, event.target.value)}>{availableModels.map((model) => <option key={model} value={model}>{model}</option>)}</select><div className="conversation-permission" role="group" aria-label="权限模式"><button className={run.permission_mode === "restricted" ? "active restricted" : ""} onClick={() => void onPermissionMode(run.id, "restricted")} title={permissionLabel.restricted}><LockKeyhole size={14} /><span>受限</span></button><button className={run.permission_mode === "normal" ? "active normal" : ""} onClick={() => void onPermissionMode(run.id, "normal")} title={permissionLabel.normal}><ShieldCheck size={14} /><span>普通</span></button><button className={run.permission_mode === "automatic" ? "active automatic" : ""} onClick={() => void onPermissionMode(run.id, "automatic")} title={permissionLabel.automatic}><Zap size={14} /><span>自动</span></button></div></div></div>
      {error && <div className="error-banner"><CircleAlert size={16} />{error}</div>}
      <pre className="terminal-viewport agent-output" ref={viewportRef}>{formatRunEvents(events) || "Agent 正在启动..."}</pre>
      {approval && <div className="approval-bar"><span><CircleAlert size={16} />{String(approval.data?.name ?? "工具")} 正在等待确认</span><div><button className="confirm" onClick={() => void onDecision(String(approval.data?.tool_call_id), true)}><Check size={15} />允许</button><button onClick={() => void onDecision(String(approval.data?.tool_call_id), false)}><X size={15} />拒绝</button></div></div>}
      <form className="terminal-composer relay-composer" onSubmit={submitFollowUp}><textarea aria-label="继续与 Relay Agent 对话" placeholder={acceptsInput ? "继续输入消息" : run.status === "awaiting_approval" ? "请先处理权限确认" : "Agent 正在运行"} value={prompt} onChange={(event) => setPrompt(event.target.value)} rows={2} disabled={!acceptsInput || busy} /><button className="primary-command" disabled={!prompt.trim() || !acceptsInput || busy}>{busy ? <LoaderCircle className="spin" size={16} /> : <CornerDownLeft size={16} />}发送</button></form>
    </>
  );
}

function TerminalPane({ agent, session, capabilities, connected, busy, error, viewportRef, onCreate, onResume, onStop, send }: {
  agent?: AgentDefinition;
  session?: CliSession;
  capabilities: CliCapabilities;
  connected: boolean;
  busy: boolean;
  error?: string;
  viewportRef: React.RefObject<HTMLPreElement | null>;
  onCreate: (workspace: string, name: string) => Promise<void>;
  onResume: () => Promise<void>;
  onStop: () => Promise<void>;
  send: (command: TerminalCommand) => void;
}) {
  const [workspace, setWorkspace] = useState(".");
  const [name, setName] = useState("");
  const [prompt, setPrompt] = useState("");
  if (!session) {
    const version = agent?.id === "codex" ? capabilities.codex : agent?.id === "claude" ? capabilities.claude : agent?.detail;
    return (
      <div className="session-create">
        <div className="create-heading"><span className="eyebrow">终端 Agent</span><h1>启动 {agent?.name}</h1></div>
        {error && <div className="error-banner"><CircleAlert size={16} />{error}</div>}
        <div className="create-fields"><label><span>工作区</span><input value={workspace} onChange={(event) => setWorkspace(event.target.value)} /></label><label><span>会话名称</span><input value={name} onChange={(event) => setName(event.target.value)} placeholder="可选" /></label></div>
        <div className="command-preview"><TerminalSquare size={15} /><code>{agent?.command ? [agent.command, ...agent.args].join(" ") : agent?.id}</code></div>
        <div className="create-footer"><span className={agent?.available ? "available" : "unavailable"}>{version || "桌面命令不可用"}</span><button className="primary-command" disabled={busy || !agent?.available} onClick={() => void onCreate(workspace, name)}>{busy ? <LoaderCircle className="spin" size={16} /> : <Play size={16} />}启动会话</button></div>
      </div>
    );
  }
  function submit(event: FormEvent) {
    event.preventDefault();
    if (!prompt.trim() || !connected) return;
    send({ type: "submit", text: prompt });
    setPrompt("");
  }
  return (
    <>
      <div className="terminal-header"><div className="terminal-identity"><ProviderMark provider={session.provider} /><div><span className="eyebrow">{session.agent_name} · {cliStatusLabel[session.status]}</span><h1>{session.name}</h1></div></div><div className="session-actions">{session.status !== "running" && <button className="secondary-command" onClick={() => void onResume()} disabled={busy}><RotateCcw size={15} />继续</button>}{session.status === "running" && <button className="icon-button stop" onClick={() => void onStop()} disabled={busy} title="停止会话"><CircleStop size={17} /></button>}</div></div>
      {error && <div className="error-banner"><CircleAlert size={16} />{error}</div>}
      <pre className="terminal-viewport" ref={viewportRef}>{session.last_snapshot || `${session.agent_name} 正在启动...`}</pre>
      {session.approval_pending && <div className="approval-bar"><span><CircleAlert size={16} />终端正在等待确认</span><div><button onClick={() => send({ type: "key", key: "up" })} title="上一项"><ArrowUp size={15} /></button><button onClick={() => send({ type: "key", key: "down" })} title="下一项"><ArrowDown size={15} /></button><button className="confirm" onClick={() => send({ type: "key", key: "enter" })}><Check size={15} />确认当前选项</button><button onClick={() => send({ type: "key", key: "escape" })}><X size={15} />拒绝/返回</button></div></div>}
      <div className="soft-keys"><button onClick={() => send({ type: "key", key: "up" })}><ArrowUp size={15} /></button><button onClick={() => send({ type: "key", key: "down" })}><ArrowDown size={15} /></button>{["1", "2", "3"].map((key) => <button key={key} onClick={() => send({ type: "key", key })}>{key}</button>)}<button onClick={() => send({ type: "key", key: "escape" })}>Esc</button><button onClick={() => send({ type: "key", key: "ctrl-c" })}>Ctrl+C</button><button onClick={() => send({ type: "key", key: "enter" })}><CornerDownLeft size={15} /></button></div>
      <form className="terminal-composer" onSubmit={submit}><textarea aria-label="发送到桌面 Agent" placeholder="输入消息" value={prompt} onChange={(event) => setPrompt(event.target.value)} rows={2} /><button className="primary-command" disabled={!prompt.trim() || !connected}><CornerDownLeft size={16} />发送</button></form>
    </>
  );
}

function SettingsDrawer({ user, agents, onClose, onChanged, onLogout }: { user: UserAccount; agents: AgentDefinition[]; onClose: () => void; onChanged: () => void; onLogout: () => void }) {
  const [page, setPage] = useState<SettingsPage>("root");
  const [provider, setProvider] = useState<ProviderSettings>();
  const [apiBase, setApiBase] = useState("");
  const [model, setModel] = useState("");
  const [models, setModels] = useState<string[]>([]);
  const [newModel, setNewModel] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [agentEditorOpen, setAgentEditorOpen] = useState(false);
  const [editingId, setEditingId] = useState<string>();
  const [agentName, setAgentName] = useState("");
  const [command, setCommand] = useState("");
  const [args, setArgs] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const customAgents = agents.filter((agent) => !agent.built_in);

  useEffect(() => { void api.providerSettings().then((value) => { setProvider(value); setApiBase(value.api_base); setModel(value.model); setModels(value.models); }).catch((value) => setError(messageFrom(value))); }, []);

  function edit(agent?: AgentDefinition) {
    setAgentEditorOpen(Boolean(agent));
    setEditingId(agent?.id);
    setAgentName(agent?.name ?? "");
    setCommand(agent?.command ?? "");
    setArgs(agent?.args.join("\n") ?? "");
  }

  function openNewAgent() {
    edit();
    setAgentEditorOpen(true);
  }

  async function saveProvider(nextApiBase: string, nextModel: string, nextModels: string[], nextApiKey?: string) {
    setBusy(true);
    try {
      const value = await api.updateProviderSettings(nextApiBase, nextModel, nextModels, nextApiKey);
      setProvider(value);
      setApiBase(value.api_base);
      setModel(value.model);
      setModels(value.models);
      setApiKey("");
      setError(undefined);
      onChanged();
    } catch (value) {
      setError(messageFrom(value));
    } finally {
      setBusy(false);
    }
  }

  function addModel(event: FormEvent) {
    event.preventDefault();
    const value = newModel.trim();
    if (!value || models.includes(value)) return;
    setModels((current) => [...current, value]);
    if (!model) setModel(value);
    setNewModel("");
  }

  function removeModel(value: string) {
    const next = models.filter((item) => item !== value);
    setModels(next);
    if (model === value) setModel(next[0] ?? "");
  }

  const pageTitle = page === "basic" ? "基础配置" : page === "models" ? "模型配置" : page === "agents" ? "Agent 配置" : page === "account" ? "个人中心" : "设置";
  const connectionReady = Boolean(provider?.api_key_configured && provider.api_base.trim());

  return (
    <div className="drawer-backdrop" onMouseDown={(event) => { if (event.target === event.currentTarget) onClose(); }}>
      <aside className="settings-drawer">
        <header>
          <div className="settings-header-title">
            {page !== "root" && <button className="icon-button" onClick={() => { setPage("root"); setError(undefined); }} title="返回设置"><ArrowLeft size={18} /></button>}
            <div><span className="eyebrow">工作台</span><h1>{pageTitle}</h1></div>
          </div>
          <button className="icon-button" onClick={onClose} title="关闭"><X size={18} /></button>
        </header>
        {error && <div className="error-banner"><CircleAlert size={16} />{error}</div>}
        <div className="settings-scroll">
          {page === "root" && <nav className="settings-home" aria-label="设置分类">
            <button className="settings-menu-row" onClick={() => setPage("basic")}><span className="settings-menu-icon"><SlidersHorizontal size={18} /></span><span><strong>基础配置</strong><small>外部 API 地址与访问密钥</small></span><span className={connectionReady ? "status-ready" : "status-pending"}>{connectionReady ? "已配置" : "待配置"}</span><ChevronRight size={17} /></button>
            <button className="settings-menu-row" onClick={() => setPage("models")}><span className="settings-menu-icon"><Cpu size={18} /></span><span><strong>模型配置</strong><small>添加模型并设置默认模型</small></span><span>{models.length ? `${models.length} 个` : "未添加"}</span><ChevronRight size={17} /></button>
            <button className="settings-menu-row" onClick={() => setPage("agents")}><span className="settings-menu-icon"><Bot size={18} /></span><span><strong>Agent 配置</strong><small>管理自定义终端 Agent</small></span><span>{customAgents.length ? `${customAgents.length} 个` : "未添加"}</span><ChevronRight size={17} /></button>
            <button className="settings-menu-row" onClick={() => setPage("account")}><span className="settings-menu-icon"><UserRound size={18} /></span><span><strong>个人中心</strong><small>账户信息与登录状态</small></span><span>{user.username}</span><ChevronRight size={17} /></button>
          </nav>}

          {page === "basic" && <section className="settings-section settings-detail">
            <div className="section-heading"><div><KeyRound size={17} /><h2>Relay Agent 连接</h2></div><span>{provider?.source === "environment" ? "环境变量" : provider?.api_key_configured ? "已保存" : "未配置"}</span></div>
            <div className="settings-fields">
              <label><span>API URL</span><input value={apiBase} onChange={(event) => setApiBase(event.target.value)} placeholder="https://api.example.com/v1" /></label>
              <label><span>API Key</span><input type="password" value={apiKey} onChange={(event) => setApiKey(event.target.value)} placeholder={provider?.api_key_hint ?? "输入 API Key"} /></label>
            </div>
            <button className="primary-command" disabled={busy || !apiBase.trim() || (!apiKey.trim() && !provider?.api_key_configured)} onClick={() => void saveProvider(apiBase, provider?.model ?? "", provider?.models ?? [], apiKey)}>{busy ? <LoaderCircle className="spin" size={15} /> : <Save size={15} />}保存基础配置</button>
          </section>}

          {page === "models" && <section className="settings-section settings-detail">
            <div className="section-heading"><div><Cpu size={17} /><h2>可用模型</h2></div><span>{models.length}/50</span></div>
            <form className="model-add-form" onSubmit={addModel}><input aria-label="模型名称" value={newModel} onChange={(event) => setNewModel(event.target.value)} placeholder="例如 gpt-5.2-codex" /><button className="primary-command" disabled={!newModel.trim() || models.includes(newModel.trim())}><Plus size={15} />添加模型</button></form>
            <div className="model-list">
              {models.map((value) => <div className="model-row" key={value}><Cpu size={15} /><code>{value}</code><button className={model === value ? "model-default active" : "model-default"} onClick={() => setModel(value)}>{model === value ? <Check size={14} /> : null}{model === value ? "默认" : "设为默认"}</button><button className="icon-button stop" onClick={() => removeModel(value)} title={`删除 ${value}`}><Trash2 size={14} /></button></div>)}
              {!models.length && <div className="empty-settings">尚未添加模型，请在上方输入模型名称</div>}
            </div>
            {!connectionReady && <div className="settings-notice"><CircleAlert size={15} />请先在基础配置中保存 API URL 和 API Key</div>}
            <button className="primary-command" disabled={busy || !connectionReady || !model || !models.includes(model)} onClick={() => void saveProvider(provider?.api_base ?? "", model, models)}>{busy ? <LoaderCircle className="spin" size={15} /> : <Save size={15} />}保存模型配置</button>
          </section>}

          {page === "agents" && <section className="settings-section settings-detail">
            <div className="section-heading"><div><TerminalSquare size={17} /><h2>自定义 Agent</h2></div><button className="secondary-command" onClick={openNewAgent}><Plus size={15} />添加 Agent</button></div>
            <div className="agent-config-list">
              {customAgents.map((agent) => <div className="agent-config-row" key={agent.id}><AgentMark agent={agent} /><span><strong>{agent.name}</strong><code>{[agent.command, ...agent.args].join(" ")}</code></span><button className="icon-button" onClick={() => edit(agent)} title="编辑"><Pencil size={14} /></button><button className="icon-button stop" onClick={() => void (async () => { if (!window.confirm(`删除 ${agent.name}？`)) return; try { await api.deleteAgent(agent.id); if (editingId === agent.id) edit(); onChanged(); } catch (value) { setError(messageFrom(value)); } })()} title="删除"><Trash2 size={14} /></button></div>)}
              {!customAgents.length && <div className="empty-settings">尚未添加自定义 Agent</div>}
            </div>
            {agentEditorOpen && <div className="agent-editor">
              <label><span>名称</span><input value={agentName} onChange={(event) => setAgentName(event.target.value)} placeholder="例如 Aider" /></label>
              <label><span>启动命令</span><input value={command} onChange={(event) => setCommand(event.target.value)} placeholder="aider" /></label>
              <label><span>参数（每行一个）</span><textarea rows={4} value={args} onChange={(event) => setArgs(event.target.value)} placeholder={"--config\n/path/to/config.yml"} /></label>
              <div className="editor-actions"><button className="secondary-command" onClick={() => edit()}>取消</button><button className="primary-command" disabled={busy || !agentName.trim() || !command.trim()} onClick={() => void (async () => { setBusy(true); try { const values = args.split("\n").map((value) => value.trim()).filter(Boolean); if (editingId) await api.updateAgent(editingId, agentName, command, values); else await api.createAgent(agentName, command, values); edit(); setError(undefined); onChanged(); } catch (value) { setError(messageFrom(value)); } finally { setBusy(false); } })()}><Save size={15} />{editingId ? "保存 Agent" : "添加 Agent"}</button></div>
            </div>}
          </section>}

          {page === "account" && <section className="settings-section settings-detail account-view">
            <div className="account-avatar"><UserRound size={22} /></div>
            <div><span>用户名</span><strong>{user.username}</strong></div>
            <div><span>账户创建时间</span><strong>{new Date(user.created_at).toLocaleString("zh-CN")}</strong></div>
            <button className="secondary-command account-logout" onClick={onLogout}><LogOut size={15} />退出登录</button>
          </section>}
        </div>
      </aside>
    </div>
  );
}

function AgentMark({ agent }: { agent?: AgentDefinition }) {
  if (agent?.id === "relay") return <span className="provider-mark relay"><Bot size={15} /></span>;
  if (agent?.id === "claude") return <span className="provider-mark claude"><Sparkles size={15} /></span>;
  return <span className={`provider-mark ${agent?.built_in ? "codex" : "custom"}`}><TerminalSquare size={15} /></span>;
}

function ProviderMark({ provider }: { provider: CliProvider }) {
  return <span className={`provider-mark ${provider}`}>{provider === "claude" ? <Sparkles size={15} /> : <TerminalSquare size={15} />}</span>;
}

async function selectSession(session: CliSession, setBusy: (value: boolean) => void, setSessions: React.Dispatch<React.SetStateAction<CliSession[]>>, setSelected: (id: string) => void, setError: (value?: string) => void) {
  setBusy(true);
  try {
    const next = session.status === "running" ? session : await api.resumeCliSession(session.id);
    setSessions((current) => upsertSession(current, next));
    setSelected(next.id);
    setError(undefined);
  } catch (value) { setSelected(session.id); setError(messageFrom(value)); } finally { setBusy(false); }
}

function pendingApproval(events: AgentEvent[]) {
  const decided = new Set(events.filter((event) => event.kind === "approval.granted" || event.kind === "approval.denied").map((event) => String(event.data?.tool_call_id)));
  return [...events].reverse().find((event) => event.kind === "approval.required" && !decided.has(String(event.data?.tool_call_id)));
}

function formatRunEvents(events: AgentEvent[]) {
  let output = "";
  for (const event of events) {
    if (event.kind === "run.created" || event.kind === "run.continued") output += `${output ? "\n\n" : ""}› ${String(event.data?.prompt ?? "")}\n\n`;
    else if (event.kind === "message.delta") output += String(event.data?.content ?? "");
    else if (event.kind === "tool.requested") output += `\n\n[工具] ${String(event.data?.name ?? "unknown")}\n`;
    else if (event.kind === "approval.denied") output += "\n[已拒绝]\n";
    else if (event.kind === "run.failed") output += `\n\n[失败] ${String(event.data?.error ?? "运行失败")}\n`;
  }
  return output.trimStart();
}

function upsertSession(sessions: CliSession[], next: CliSession) {
  return [next, ...sessions.filter((session) => session.id !== next.id)].sort((left, right) => Date.parse(right.updated_at) - Date.parse(left.updated_at));
}

function upsertRun(runs: Run[], next: Run) {
  return [next, ...runs.filter((run) => run.id !== next.id)].sort((left, right) => Date.parse(right.updated_at) - Date.parse(left.updated_at));
}

function upsertEvent(events: AgentEvent[], next: AgentEvent) {
  return [...events.filter((event) => event.sequence !== next.sequence), next].sort((left, right) => left.sequence - right.sequence);
}

function messageFrom(value: unknown) {
  return value instanceof Error ? value.message : "操作失败";
}
