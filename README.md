# Relay

Relay 是一个面向 Windows、macOS、Linux、Web 和移动端的跨平台代码 Agent 控制台。左上角默认提供 Relay Agent、Codex、Claude Code 三个 Agent，也可以添加任意自定义终端 Agent。桌面端通过 tmux 运行 CLI；移动端通过 WebSocket 查看同一个终端、发送消息并处理权限确认。

Codex/Claude Code 模式不要求填写 API Key、模型名称或认证参数，启动进程会继承桌面用户环境，并沿用 `~/.codex`、`~/.claude` 和项目目录中的默认配置。Relay Agent 使用 OpenAI-compatible Provider，用户登录后可以在设置中直接填写 API URL、API Key 和模型；环境变量仅作为可选默认值。

## 当前能力

- 首次启动创建本地管理员账户，后续使用用户名和密码登录。
- REST 和 WebSocket 接口统一校验 30 天登录令牌。
- 左上角统一切换 Relay Agent、Codex、Claude Code 和自定义 Agent。
- 在设置中直接保存外部 API URL、API Key 和模型，保存后立即生效。
- 在设置中维护可用模型列表和默认模型，并在对话标题栏动态切换当前模型。
- 自定义 Agent 支持配置名称、启动命令和参数列表。
- 使用 tmux 保持终端，会话不受浏览器、移动网络或后端 WebSocket 断开影响。
- 移动端输入直接粘贴到桌面 tmux pane，并发送 Enter。
- 权限提示出现时提供方向键、数字、Enter、Esc 和 Ctrl+C 软键。
- 将 CLI 类型、工作区、tmux 名称、原生 session ID 和终端快照保存到 SQLite。
- 历史会话优先重新连接现有 tmux；tmux 丢失时调用 CLI 原生 resume。
- Codex/Claude 模式直接使用桌面端现有登录和默认配置。
- 可选使用外部 OpenAI-compatible API 运行 Relay 内置 Agent。
- Relay Agent 在同一任务中支持连续输入，后续消息复用完整历史上下文。
- 使用显式状态机管理 Agent 任务和工具循环。
- 将任务、消息、工具调用和事件持久化到 SQLite。
- 通过 REST 创建和查询任务，通过 WebSocket 实时推送事件。
- 客户端断线后可根据事件序号重放执行轨迹。
- 内置文件读取、全文搜索和 Shell 命令工具。
- Relay Agent 支持受限、普通、自动运行三种权限模式，默认为普通模式。
- 校验工作区边界，阻止工具读取工作区以外的路径。
- React UI 可复用于 Web、Tauri 桌面端和 Capacitor 移动端。

## 总体架构

```text
┌─────────────────────────────────────────────────────────────┐
│                     React 共享客户端                         │
│       Web / Tauri Desktop / Capacitor Mobile                │
└──────────────────────────┬──────────────────────────────────┘
                           │ REST + WebSocket
┌──────────────────────────▼──────────────────────────────────┐
│                      Axum API Server                        │
│  登录认证 / 请求校验 / 事件重放 / 实时推送 / 设置管理        │
└──────────────────────────┬──────────────────────────────────┘
                           │
┌───────────────┬─────────────────────────────────────────────┐
│ CLI Sessions  │             Agent Runtime（可选）            │
│ tmux/历史/恢复 │    Provider / 工具循环 / 事件流              │
└───────┬───────┴──────────────────┬──────────────────────────┘
        │                          │
┌───────▼────────────────┐  ┌──────▼──────────────────────────┐
│ Desktop tmux           │  │ OpenAI-compatible API          │
│ codex/claude/自定义命令 │  │ 界面设置或 LLM_API_*           │
└───────┬────────────────┘  └──────┬──────────────────────────┘
        │                          │
        └──────────────┬───────────┘
                       ▼
                 SQLite 会话与快照
```

后端采用模块化单体，而不是在早期拆分微服务。领域模型、存储、Provider 和运行时分别位于独立 crate，既保留清晰边界，也避免 Agent 循环跨服务后产生额外的一致性问题。

## 项目结构

```text
relay/
├── Cargo.toml                     # Rust workspace 与统一依赖版本
├── Cargo.lock                     # Rust 依赖锁文件
├── rust-toolchain.toml            # Rust stable minimal 工具链
├── .env.example                   # 后端环境变量示例
├── apps/
│   └── server/
│       ├── Cargo.toml
│       └── src/main.rs            # Axum 服务入口、路由与配置加载
├── crates/
│   ├── domain/
│   │   ├── Cargo.toml
│   │   └── src/lib.rs             # Run、Message、Event、Tool 等领域协议
│   ├── storage/
│   │   ├── Cargo.toml
│   │   └── src/lib.rs             # SQLite 建表、读写与事件序号管理
│   ├── providers/
│   │   ├── Cargo.toml
│   │   └── src/lib.rs             # 外部模型接口与 SSE 增量解析
│   ├── agent-runtime/
│   │   ├── Cargo.toml
│   │   └── src/lib.rs             # Agent 状态机、工具、审批与事件总线
│   └── cli-sessions/
│       ├── Cargo.toml
│       └── src/lib.rs             # tmux、CLI 启动、终端输入、快照与恢复
├── clients/
│   └── app/
│       ├── package.json            # React、Vite、Tauri、Capacitor 依赖
│       ├── capacitor.config.ts     # iOS/Android 容器配置
│       ├── vite.config.ts          # Web 开发服务器配置
│       ├── src/
│       │   ├── App.tsx             # 登录、Agent 选择、设置、历史和终端界面
│       │   ├── api.ts              # REST 与 WebSocket 客户端
│       │   ├── types.ts            # 前端协议类型
│       │   ├── styles.css          # 桌面与移动端响应式样式
│       │   └── main.tsx            # React 入口
│       └── src-tauri/
│           ├── Cargo.toml
│           ├── tauri.conf.json     # 桌面窗口和打包配置
│           └── src/main.rs         # Tauri 桌面入口
└── README.md
```

`target/`、`node_modules/`、`dist/` 和 `.data/` 都是构建或运行时生成目录，不属于项目源码。

## 后端模块

### `crates/domain`

领域层不依赖具体传输协议和数据库，定义所有模块共享的稳定数据结构：

- `Run`：一次 Agent 任务，包括 ID、状态、工作区、模型和时间。
- `RunStatus`：任务状态枚举。
- `Message`：发给模型的系统、用户、助手和工具消息。
- `ToolCall`：模型请求执行的结构化工具调用。
- `AgentEvent`：可持久化并推送给客户端的事件。
- `ToolDefinition`：发送给外部模型的工具 JSON Schema。
- `StoredToolCall`：数据库中的工具调用及其审批、执行状态。
- `CliProvider`：`codex`、`claude` 或 `custom` 终端模式。
- `CliSession`：桌面 CLI 会话、Agent 来源、启动参数、tmux、原生 session ID 和快照。
- `CliCapabilities`：桌面端检测到的 tmux/Codex/Claude 版本。
- `StoredUser`、`UserAccount`：本地账户的存储模型与公开模型。
- `ProviderSettings`：Relay Agent 的外部 API 连接设置。
- `ProviderSettings.models`：用户允许在对话中切换的模型列表，`model` 表示新任务默认模型。
- `AgentProfile`：用户添加的终端 Agent 名称、命令和参数。

其他 crate 应优先依赖这些领域结构，避免各自定义不兼容的请求格式。

### `crates/providers`

Provider 层隔离不同模型服务的协议差异。`ModelProvider` trait 是 Agent Runtime 唯一依赖的模型接口，当前实现为 `OpenAiCompatibleProvider`。

主要职责：

- 组装 `/chat/completions` 请求。
- 添加 Bearer API Key。
- 转换消息和工具定义。
- 读取 SSE 流并解析文本增量。
- 合并流式 Tool Call 的名称和参数片段。
- 将 HTTP、流式传输和 JSON 错误转换为统一错误。

后续接入 Anthropic、Gemini 或企业内部协议时，应新增 Provider 实现，不修改 Agent Runtime。

### `crates/storage`

存储层当前使用 SQLx 和 SQLite。服务启动时会自动创建表，无需单独执行迁移命令。

| 表               | 作用                                                 |
| ---------------- | ---------------------------------------------------- |
| `runs`         | 保存任务状态、工作区和模型                           |
| `run_events`   | 按任务保存不可变事件和递增序号                       |
| `messages`     | 保存发送给模型的完整上下文                           |
| `tool_calls`   | 保存工具参数、审批状态和执行结果                     |
| `cli_sessions` | 保存 CLI 模式、工作区、tmux、原生 ID、状态和终端快照 |
| `users` | 保存本地账户和带盐密码摘要 |
| `auth_sessions` | 保存登录令牌摘要和过期时间 |
| `provider_settings` | 保存用户配置的 API URL、API Key 和模型 |
| `agent_profiles` | 保存自定义终端 Agent 的启动命令和参数 |

事件写入在事务中计算下一个序号，同一任务内的事件可以稳定排序。开发和桌面本地模式使用 SQLite；云端多实例部署时，应通过相同存储边界增加 PostgreSQL 实现。

### `crates/agent-runtime`

运行时是后端核心，负责把用户输入、模型输出、工具执行和人工审批连接为可恢复流程。

任务状态：

```text
created
   │
   ▼
running ────────────────┐
   │                    │
   ├── 无工具调用 ──────┴──► completed
   │
   ├── 只读工具 ─► 执行工具 ─► running
   │
   └── 高风险工具 ─► awaiting_approval
                           │
                    允许或拒绝
                           │
                           └────► running

任意执行错误 ───────────────────► failed
```

一次执行的主要步骤：

1. 创建 `Run`，保存系统消息和用户消息。
2. 发布 `run.created`，在后台启动 Agent 循环。
3. 从数据库加载完整消息上下文。
4. 调用外部 Provider，并持续发布 `message.delta`。
5. 将模型文本和 Tool Call 保存为助手消息。
6. 没有工具时完成任务；有工具时按权限策略处理。
7. 只读工具立即执行，高风险工具进入审批状态。
8. 工具结果保存为 `tool` 消息，再次调用模型生成最终回复。

运行时最多执行 12 次模型/工具迭代，防止错误模型持续调用工具。单次命令默认最多运行 60 秒，工具输出最多保留 64 KiB。

### `crates/cli-sessions`

CLI 会话层负责连接 Relay 和桌面端已经登录的 Codex/Claude Code：

- 创建唯一的 `relay-{uuid}` tmux session。
- 新 Codex 会话执行 `codex`，不附加 API Key、模型、profile 或权限策略参数。
- 新 Claude 会话仅附加 `--session-id {uuid}`，认证、模型和项目设置仍使用 Claude Code 默认值。
- 自定义 Agent 以“命令 + 独立参数数组”启动，不经过用户输入的 shell 拼接。
- 恢复时分别执行 `codex resume {id}` 和 `claude --resume {id}`。
- 使用 `tmux load-buffer` 和 `paste-buffer` 安全传输任意用户文本。
- 将 Enter、Esc、方向键、数字和 Ctrl+C 映射为受限 tmux key。
- 每 500 毫秒抓取当前终端快照，通过 WebSocket 推送给客户端。
- 使用当前可见 pane 检测权限提示，避免历史滚动内容造成误报。
- 保存最多 512 KiB、10000 行 tmux 历史用于重新进入会话。

Claude 会话在创建时即可获得确定的原生 UUID。Codex 没有新会话 ID 参数，因此 Relay 会在第一次输入后，从 `CODEX_HOME/sessions` 的结构化 `session_meta` 中按工作区和创建时间识别 ID；识别不到时不会猜测或使用 `--last`，避免恢复到错误会话。

自定义 Agent 在 tmux 仍存在时可以直接重新进入。tmux 丢失后 Relay 会使用该历史会话保存的命令和参数重新启动进程；是否能够恢复 Agent 自身上下文取决于该命令是否提供原生恢复能力。

### `apps/server`

服务层使用 Axum，将 Runtime、CLI Session Manager 和 Storage 暴露为 REST/WebSocket API，并处理：

- 环境变量读取与启动校验。
- 首次注册、登录、退出和 Bearer Token 校验。
- Provider 设置与自定义 Agent 配置管理。
- SQLite 数据目录创建。
- 请求参数验证。
- 历史事件重放。
- 广播实时事件。
- 双向转发终端文本、软键和 resize 消息。
- 在没有 `LLM_API_*` 时仍可启动，并允许登录后从设置界面配置 Relay Agent。
- API 错误状态码转换。
- CORS、请求 Trace 和优雅退出。

## 客户端结构

### React 共享界面

`clients/app/src` 是桌面、Web 和移动端共享的 UI。主界面分为：

- 登录页：首次创建本地管理员账户，之后验证用户名和密码。
- 左上角 Agent 选择器：默认显示 Relay Agent、Codex、Claude Code，并包含用户添加的 Agent。
- 左侧历史栏：按当前 Agent 显示 Relay 任务或终端会话。
- 设置抽屉：采用一级目录和独立详情页，分别管理基础配置、模型配置、Agent 配置和个人中心。
- 终端区域：显示桌面 tmux 历史和当前输出。
- 权限操作条：检测到确认提示时显示上一项、下一项、确认和拒绝。
- 终端软键：提供数字、方向键、Esc、Ctrl+C 和 Enter。
- 底部输入：将移动端消息直接提交到桌面 CLI。

WebSocket 断开后客户端每 1.5 秒自动重连。tmux session 独立于 WebSocket 存在，因此断网不会终止 Codex 或 Claude Code。

### 设置页面结构

点击工作台右上角的设置按钮后，首先进入设置目录，不会把所有表单堆叠在同一页面。目录包含四个入口：

| 页面 | 作用 |
| ---- | ---- |
| 基础配置 | 保存 Relay Agent 使用的 OpenAI-compatible API URL 和 API Key |
| 模型配置 | 添加可用模型、删除模型、指定新会话默认模型 |
| Agent 配置 | 添加、编辑和删除自定义终端 Agent，包括启动命令与逐行参数 |
| 个人中心 | 查看本地账户名、创建时间并退出登录 |

每个入口都会进入独立详情页，页头左侧的返回按钮回到设置目录。Codex 和 Claude Code 不使用这里的 API 或模型配置，它们继续继承桌面端 CLI 已有的登录状态和默认配置。

首次配置 Relay Agent 时，推荐按以下顺序操作：

1. 进入“基础配置”，填写 API URL 和 API Key，然后保存。
2. 返回目录并进入“模型配置”。
3. 在顶部输入准确的模型标识，点击“添加模型”。
4. 添加多个模型后，可点击某一行的“设为默认”。
5. 点击“保存模型配置”。完成后 Relay Agent 才会变为可用。

模型名称必须与外部服务实际支持的标识一致。模型配置最多保存 50 项；删除当前默认模型时，界面会自动选择列表中的第一项作为新默认值，但仍需点击保存才会写入后端。API Key 只在基础配置页输入，后续调整模型列表时会沿用后端已保存的 Key，不要求重复填写。

### Tauri 桌面端

`clients/app/src-tauri` 将共享 React UI 封装为 Windows、macOS 和 Linux 桌面应用。当前已完成窗口和构建配置；`agent-server` 仍需独立启动，后续将打包为 Tauri sidecar。

### Capacitor 移动端

`capacitor.config.ts` 用于生成 iOS 和 Android 容器。移动端连接桌面 `agent-server` 后，操作的是桌面 tmux 和桌面文件系统，不在手机上启动 Codex/Claude。当前通过 `VITE_AGENT_API` 指定桌面地址；生产版应增加设备配对和加密通道。

## CLI 终端协议

客户端连接：

```text
ws://{desktop}:9000/api/v1/cli/sessions/{session_id}/terminal/ws
```

客户端可发送：

```json
{"type":"submit","text":"检查当前改动并运行测试"}
{"type":"input","text":"只粘贴，不发送 Enter"}
{"type":"key","key":"enter"}
{"type":"key","key":"escape"}
{"type":"resize","columns":120,"rows":40}
```

服务端推送完整快照：

```json
{
  "type": "snapshot",
  "session": {
    "provider": "codex",
    "status": "running",
    "approval_pending": true,
    "last_snapshot": "..."
  }
}
```

`submit` 使用 tmux buffer 粘贴文本后发送 Enter。`input` 只粘贴文本。`key` 只接受后端白名单中的软键，不允许客户端构造任意 tmux 命令。

## 事件协议

客户端可能收到以下事件：

| 事件                  | 说明             |
| --------------------- | ---------------- |
| `run.created`       | 任务已创建       |
| `run.running`       | Agent 正在执行   |
| `model.started`     | 开始调用外部模型 |
| `model.changed`     | 对话切换当前模型 |
| `message.delta`     | 模型输出文本增量 |
| `tool.requested`    | 模型请求调用工具 |
| `approval.required` | 工具等待用户审批 |
| `approval.granted`  | 用户允许执行     |
| `approval.denied`   | 用户拒绝执行     |
| `permission.changed` | 对话切换权限模式 |
| `tool.started`      | 工具开始执行     |
| `tool.output`       | 工具执行结果     |
| `run.completed`     | 任务成功结束     |
| `run.failed`        | 任务执行失败     |

`AgentEvent` 包含 `sequence` 字段。WebSocket 的 `after` 参数表示只获取该序号之后的事件，可用于断线续传。

## 内置工具与权限

每个 Relay Agent 任务创建时默认为普通模式。进入对话后，可以在标题栏随时切换权限模式；选择会立即持久化到 `runs.permission_mode`，并通过事件流同步到其他已连接客户端。已经进入等待审批状态的工具不会因为切换模式而被静默批准，新模式从后续工具请求开始生效。

| 模式 | 审批策略 |
| ---- | -------- |
| `restricted`（受限模式） | 每个工具调用都进入人工审批，包括文件读取和搜索 |
| `normal`（普通模式，默认） | 读取、搜索及一般命令自动执行；删除、强制 Git 回退、数据库清空、提权、系统控制等高风险命令需要审批 |
| `automatic`（自动运行） | 所有工具调用直接执行，不进入人工审批 |

| 工具             | 作用                         | 默认策略                 |
| ---------------- | ---------------------------- | ------------------------ |
| `read_file`    | 读取工作区内 UTF-8 文本文件  | 自动允许                 |
| `search_files` | 使用`rg` 搜索工作区内容    | 自动允许                 |
| `run_command`  | 在工作区执行 Shell 命令      | 普通模式下按风险分类     |
| 未知工具         | 防止 Provider 返回未注册调用 | 必须审批，执行时返回错误 |

所有工作区路径都经过规范化，并检查是否位于 `AGENT_WORKSPACE_ROOT` 内。文件工具不能通过 `../` 或符号链接逃逸到根目录之外。

普通模式会识别文件删除、`git clean`、`git reset --hard`、数据库 `DROP`/`TRUNCATE`、权限提升、磁盘和系统控制、进程终止、软件卸载以及常见脚本删除 API。Shell 命令具有高度动态性，该识别是安全分类而不是操作系统级沙箱；处理不可信任务时应使用受限模式。

## 环境要求

- Rust stable，推荐使用仓库中的 `rust-toolchain.toml`。
- Node.js 20 或更高版本。
- npm 10 或更高版本。
- tmux 3.3 或更高版本。
- 已安装并在桌面终端完成登录的 Codex CLI 或 Claude Code。
- `rg`，用于 `search_files` 工具。
- 可选：支持 OpenAI Chat Completions 流式响应的外部模型服务，仅内置 Provider 模式使用。

macOS 可安装 tmux：

```bash
brew install tmux
```

Linux 使用发行版包管理器安装。Windows 原生环境目前需要通过 WSL 运行 tmux、Codex/Claude 和 `agent-server`；原生 ConPTY 后端尚未实现。

## 配置

参考 `.env.example` 设置环境变量：

| 变量                     | 必填 | 默认值                                | 说明                                    |
| ------------------------ | ---- | ------------------------------------- | --------------------------------------- |
| `LLM_API_BASE`         | 否   | 无                                    | 可选内置 Provider 的外部模型 API 根地址 |
| `LLM_API_KEY`          | 否   | 无                                    | 可选内置 Provider API Key               |
| `LLM_MODEL`            | 否   | 无                                    | 可选内置 Provider 模型名称              |
| `AGENT_BIND`           | 否   | `127.0.0.1:9000`                    | 后端监听地址                            |
| `AGENT_DATABASE_URL`   | 否   | `sqlite://.data/agent.db?mode=rwc`  | SQLite 连接地址                         |
| `AGENT_WORKSPACE_ROOT` | 否   | `.`                                 | 允许 Agent 访问的根目录                 |
| `RUST_LOG`             | 否   | `agent_server=info,tower_http=info` | Rust 日志过滤规则                       |
| `VITE_AGENT_API`       | 否   | `http://127.0.0.1:9000/api/v1`      | 前端使用的后端地址                      |
| `RELAY_TMUX_BIN`       | 否   | `tmux`                              | tmux 命令或绝对路径                     |
| `RELAY_CODEX_BIN`      | 否   | `codex`                             | Codex 命令或绝对路径                    |
| `RELAY_CLAUDE_BIN`     | 否   | `claude`                            | Claude Code 命令或绝对路径              |

开发时可以直接导出变量：

```bash
export AGENT_WORKSPACE_ROOT="$HOME/projects"
```

Codex/Claude Code 模式不需要设置 `LLM_API_BASE`、`LLM_API_KEY` 或 `LLM_MODEL`。Relay 不读取 CLI 的认证文件内容，只让子进程按工具自身逻辑读取现有登录状态。三个 `LLM_API_*` 必须同时设置或同时不设置，它们只作为 Relay Agent 的初始回退配置；用户在设置界面保存的值优先。

## 启动后端

在项目根目录执行：

```bash
cargo run -p agent-server
```

默认地址为 `http://127.0.0.1:9000`。检查服务：

```bash
curl http://127.0.0.1:9000/api/v1/health
```

预期响应：

```json
{"status":"ok","version":"0.1.0","built_in_provider":false}
```

第一次打开前端时需要创建本地管理员账户。账户创建后注册接口自动关闭，不允许创建第二个账户。登录会话默认有效 30 天，退出登录会立即删除当前令牌。

## 启动 Web 客户端

```bash
cd clients/app
npm install
npm run dev
```

默认开发地址为 `http://127.0.0.1:5173`。

移动端连接同一局域网桌面时，需要将 `AGENT_BIND` 设置为桌面局域网地址或 `0.0.0.0:9000`，并在构建移动端时设置 `VITE_AGENT_API=http://{桌面IP}:9000/api/v1`。接口要求登录，但当前没有 TLS 和设备绑定，只应在可信局域网中使用，不应直接暴露到公网。

## 启动桌面端

先启动后端，再执行：

```bash
cd clients/app
npm run desktop
```

构建桌面安装包：

```bash
npm run desktop:build
```

## 生成移动端工程

首次生成平台工程：

```bash
cd clients/app
npx cap add ios
npx cap add android
npm run build
npm run mobile:sync
```

iOS 构建需要 macOS 和 Xcode，Android 构建需要 Android Studio 与对应 SDK。

## 接口说明

| 方法     | 路径                                              | 作用                                 |
| -------- | ------------------------------------------------- | ------------------------------------ |
| `GET`  | `/api/v1/health`                                | 获取服务健康状态                     |
| `GET` | `/api/v1/auth/status` | 获取是否需要首次注册 |
| `POST` | `/api/v1/auth/register` | 创建唯一的本地管理员账户 |
| `POST` | `/api/v1/auth/login` | 登录并获取 30 天访问令牌 |
| `POST` | `/api/v1/auth/logout` | 注销当前访问令牌 |
| `GET`/`PUT` | `/api/v1/settings/provider` | 读取或更新 Relay Agent API 设置 |
| `GET`/`POST` | `/api/v1/agents` | 获取或添加 Agent |
| `PUT`/`DELETE` | `/api/v1/agents/{agent_id}` | 修改或删除自定义 Agent |
| `POST` | `/api/v1/runs`                                  | 创建并启动任务                       |
| `GET`  | `/api/v1/runs`                                  | 获取最近任务列表                     |
| `GET`  | `/api/v1/runs/{run_id}`                         | 获取单个任务状态                     |
| `POST` | `/api/v1/runs/{run_id}/messages`                | 向已结束的 Relay 任务追加下一轮消息   |
| `PUT` | `/api/v1/runs/{run_id}/permission-mode`          | 在对话过程中切换权限模式             |
| `PUT` | `/api/v1/runs/{run_id}/model`                    | 在对话过程中切换当前模型             |
| `GET`  | `/api/v1/runs/{run_id}/events`                  | 按序号重放历史事件                   |
| `GET`  | `/api/v1/runs/{run_id}/events/ws`               | 订阅实时事件                         |
| `POST` | `/api/v1/tool-calls/{tool_call_id}/decision`    | 允许或拒绝工具执行                   |
| `GET`  | `/api/v1/cli/capabilities`                      | 检测 tmux、Codex 和 Claude Code 版本 |
| `POST` | `/api/v1/cli/sessions`                          | 创建内置或自定义 tmux 会话           |
| `GET`  | `/api/v1/cli/sessions`                          | 获取 CLI 历史会话                    |
| `GET`  | `/api/v1/cli/sessions/{session_id}`             | 获取终端快照和状态                   |
| `POST` | `/api/v1/cli/sessions/{session_id}/resume`      | 重新连接或恢复 CLI 原生会话          |
| `POST` | `/api/v1/cli/sessions/{session_id}/stop`        | 停止 tmux 会话并保存快照             |
| `GET`  | `/api/v1/cli/sessions/{session_id}/terminal/ws` | 双向传输终端快照、输入和软键         |

除健康检查、注册状态、注册和登录外，REST 请求都必须携带 `Authorization: Bearer {token}`。浏览器 WebSocket 使用 `relay, {token}` 子协议传递同一令牌，服务端只回显固定的 `relay` 协议名，令牌不会进入 URL。

### 登录

```bash
curl -X POST http://127.0.0.1:9000/api/v1/auth/login \
  -H 'Content-Type: application/json' \
  -d '{"username":"owner","password":"your-password"}'
```

### 创建 Codex 会话

```bash
curl -X POST http://127.0.0.1:9000/api/v1/cli/sessions \
  -H 'Content-Type: application/json' \
  -H 'Authorization: Bearer {token}' \
  -d '{
    "agent_id": "codex",
    "name": "修复登录接口",
    "workspace_path": "."
  }'
```

创建 Claude Code 会话时只需把 `agent_id` 改为 `claude`。自定义 Agent 使用配置接口返回的 UUID。Codex 和 Claude Code 请求中没有 API Key、模型或权限模式字段。

### 创建任务

```bash
curl -X POST http://127.0.0.1:9000/api/v1/runs \
  -H 'Content-Type: application/json' \
  -H 'Authorization: Bearer {token}' \
  -d '{
    "message": "检查当前项目并总结架构",
    "workspace_path": "."
  }'
```

任务完成后可以继续使用同一个 `run_id` 对话：

```bash
curl -X POST http://127.0.0.1:9000/api/v1/runs/{run_id}/messages \
  -H 'Content-Type: application/json' \
  -H 'Authorization: Bearer {token}' \
  -d '{"message":"继续检查测试覆盖率"}'
```

运行中或等待权限审批的任务会返回 HTTP `409`，需要等待当前轮结束或先处理审批。

对话过程中切换到自动运行模式：

```bash
curl -X PUT http://127.0.0.1:9000/api/v1/runs/{run_id}/permission-mode \
  -H 'Content-Type: application/json' \
  -H 'Authorization: Bearer {token}' \
  -d '{"permission_mode":"automatic"}'
```

对话过程中切换模型：

```bash
curl -X PUT http://127.0.0.1:9000/api/v1/runs/{run_id}/model \
  -H 'Content-Type: application/json' \
  -H 'Authorization: Bearer {token}' \
  -d '{"model":"model-fast"}'
```

模型必须存在于设置中的模型列表。切换不会取消当前正在进行的流式请求，从下一次模型调用开始生效。

### 查询历史事件

```bash
curl 'http://127.0.0.1:9000/api/v1/runs/{run_id}/events?after=0'
```

### 订阅实时事件

```text
ws://127.0.0.1:9000/api/v1/runs/{run_id}/events/ws?after=0
```

### 审批工具调用

```bash
curl -X POST http://127.0.0.1:9000/api/v1/tool-calls/{tool_call_id}/decision \
  -H 'Content-Type: application/json' \
  -H 'Authorization: Bearer {token}' \
  -d '{"approved":true}'
```

## 开发与验证

后端格式化：

```bash
cargo fmt --all
```

后端测试：

```bash
cargo test --workspace
```

后端静态检查：

```bash
cargo clippy --workspace --all-targets -- -D warnings
```

前端生产构建：

```bash
cd clients/app
npm run build
```

## 安全边界

当前版本已经实现：

- 单一本地管理员账户和首次注册锁定。
- PBKDF2-HMAC-SHA256 密码摘要、随机盐和 30 天登录令牌。
- 数据库只保存登录令牌的 SHA-256 摘要。
- 工作区根目录限制与路径逃逸检查。
- Shell 工具人工审批。
- Relay Agent 权限模式持久化与普通模式高风险命令分类。
- 命令执行超时。
- 工具输出长度限制。
- API Key 仅由后端使用，读取设置时只返回末四位掩码。
- SQLite 事件持久化和执行审计。
- CLI 会话元数据、原生 session ID 和终端快照持久化。
- 任意用户文本通过 tmux buffer 传输，不拼接进 Shell 命令。
- 终端软键白名单，移动端不能发送任意 tmux 子命令。
- Codex/Claude 子进程不传递 API Key、模型覆盖或跳过权限参数。

Codex/Claude 在桌面用户账户下运行，拥有该用户和 CLI 自身权限策略允许的能力。移动端“确认当前选项”发送的是 Enter，实际批准内容始终以终端当前高亮项为准。Relay 不使用 `--dangerously-bypass-approvals-and-sandbox`、`--dangerously-skip-permissions` 等跳过权限参数。

自定义 Agent 命令由账户所有者配置，并以桌面用户权限运行；添加命令等同于授权该程序访问当前用户可访问的文件和网络。启动命令与参数分别存储并逐项引用，不会把参数拼接为未经转义的 Shell 输入。

Provider API Key 当前保存在本地 SQLite 数据库中，因此操作系统上能读取 `.data/agent.db` 的用户也能读取密钥。生产桌面版本应迁移到 macOS Keychain、Windows Credential Manager 或 Linux Secret Service。

自动运行模式会直接执行模型发起的所有工具调用，仅应在可信工作区和可信任务中使用。受限模式提供最强的人工控制，但不替代操作系统账户隔离、容器或虚拟机沙箱。

账户认证不能替代传输加密。绑定 `0.0.0.0` 会让同一网络内其他设备连接服务，因此只允许在可信局域网测试；公网部署前必须增加设备配对、TLS 和明确的 CORS 来源限制。

## 当前限制与后续方向

- 目前只有 OpenAI-compatible Provider，尚未实现其他供应商适配器。
- 尚未实现结构化文件 Patch 和 Git checkpoint；代码修改暂时需要审批后通过命令完成。
- 运行中的模型请求暂不能即时取消。
- Tauri 尚未自动捆绑和管理 `agent-server` sidecar。
- iOS/Android 平台工程需要按需生成。
- Windows 原生 tmux 不可用，当前 Windows 路径为 WSL；后续需要实现 ConPTY 会话后端。
- 移动端后端地址目前通过 `VITE_AGENT_API` 在构建时指定，尚未实现二维码配对。
- API Key 尚未接入操作系统密钥库。
- 权限提示检测基于 Codex/Claude 当前可见终端文本；CLI 大幅修改文案时需要更新检测规则，软键仍可手动操作。
- 当前是单账户本地工作台；云端多用户隔离、PostgreSQL、任务队列和容器 Worker 尚未实现。
- CORS 当前适合本地开发，公开部署前应配置明确来源。

这些限制应按“设备配对与 TLS → Tauri sidecar → Windows ConPTY → 结构化终端事件 → 云端隔离与同步”的顺序推进。
