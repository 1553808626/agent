# Agent Service

基于本地大模型（Qwen3-14B-AWQ）的智能 Agent 服务，支持上下文对话、Skill 插件、MCP 协议接入、自定义系统提示词、流式输出、**分层记忆系统（工作记忆/情景记忆/语义记忆）**，并提供高并发 HTTP API。

## 项目结构

```
agent/
├── main.py                  # 服务入口
├── config/
│   ├── settings.yaml        # 配置文件
│   └── loader.py            # 配置加载器
├── core/
│   ├── __init__.py
│   ├── llm_client.py        # LLM客户端（兼容OpenAI API）
│   ├── context.py           # 上下文管理器（会话、历史、提示词、工作记忆注入）
│   ├── engine.py            # Agent核心引擎（ReAct循环、记忆集成）
│   ├── skills.py            # Skill插件系统
│   ├── mcp.py               # MCP协议客户端
│   └── memory/              # ★ 分层记忆系统
│       ├── __init__.py
│       ├── working_memory.py    # 工作记忆（核心内存块，始终在上下文窗口）
│       ├── episodic_memory.py   # 情景记忆（对话历史持久化）
│       ├── semantic_memory.py   # 语义记忆（ChromaDB向量存储）
│       ├── retriever.py         # 混合检索器（多信号加权排序）
│       └── manager.py           # 记忆统一管理器
├── skills/                  # 技能插件目录
│   ├── __init__.py
│   ├── calculator/          # 计算器技能
│   ├── web_search/          # Web搜索技能
│   ├── code_runner/         # 代码执行技能
│   └── memory_tools/        # ★ 记忆工具技能
│       └── __init__.py          # memory_store/search/update/delete/update_working
├── data/                    # ★ 持久化数据目录
│   ├── chroma/                  # ChromaDB向量数据
│   └── episodic/                # 情景记忆JSON
├── api/
│   ├── __init__.py
│   └── routes.py            # API路由（含记忆管理端点）
├── requirements.txt
├── start.sh                 # 启动脚本
└── README.md
```

## 核心功能

| 功能 | 说明 |
|------|------|
| **上下文对话** | 多会话管理，自动维护对话历史，支持自定义系统提示词 |
| **Skill 插件** | 可扩展的工具插件系统，自动加载 `skills/` 目录下的技能 |
| **MCP 接入** | 支持 SSE/Stdio 传输方式的 MCP 服务器，自动发现工具 |
| **ReAct 循环** | 自动推理-行动循环，模型可自主调用工具完成任务 |
| **流式输出** | SSE 流式输出，支持实时 token 级别推送 |
| **并发调用** | 基于 FastAPI + uvicorn 异步架构，支持高并发 |
| **思考模式** | 自动处理 Qwen3 的 `/think` 标签 |
| **分层记忆系统** | ★ 三层记忆架构：工作记忆（上下文窗口内）、情景记忆（对话历史持久化）、语义记忆（ChromaDB向量检索） |
| **跨会话上下文** | ★ 通过 project_id 关联记忆，新会话自动加载项目历史上下文 |
| **LLM自主记忆管理** | ★ LLM在ReAct循环中通过5个记忆工具自主存取记忆 |
| **混合检索** | ★ 多信号加权排序：语义相似度(0.5) + 时间衰减(0.2) + 重要性(0.2) + 访问频率(0.1) |

## 快速开始

### 1. 前置条件

- Python 3.10+
- 已启动本地模型服务（vLLM / Ollama 等），默认 `http://localhost:8000/v1`

### 2. 安装依赖

```bash
cd llm/agent
pip install -r requirements.txt
```

### 3. 修改配置

编辑 `config/settings.yaml`，修改 LLM 地址和模型名称：

```yaml
llm:
  api_base: "http://localhost:8000/v1"
  model_name: "./models/qwen/Qwen3-14B-AWQ"
```

### 4. 启动服务

```bash
bash start.sh
# 或者
python main.py
```

服务默认监听 `http://0.0.0.0:9000`。

## 记忆系统

Agent 集成了三层分层记忆架构，支持短期记忆（对话暂存）、长期记忆（向量归档）和跨会话上下文复用，确保 Agent 能够准确追踪项目状态并对大项目代码进行精准修改。

### 架构设计

```
┌─────────────────────────────────────────────────────┐
│                    LLM 上下文窗口                      │
│  ┌─────────────────────────────────────────────────┐ │
│  │            工作记忆 (Working Memory)              │ │
│  │  ┌──────────┐ ┌──────────┐ ┌────────────────┐  │ │
│  │  │身份/偏好  │ │项目状态   │ │ 当前任务目标    │  │ │
│  │  └──────────┘ └──────────┘ └────────────────┘  │ │
│  └─────────────────────────────────────────────────┘ │
└─────────────────────────────────────────────────────┘
           ↕ (LLM 通过 memory_update_working 工具读写)
┌─────────────────────────────────────────────────────┐
│            情景记忆 (Episodic Memory)                  │
│  完整对话历史 · JSON文件持久化 · 关键词/时间检索       │
│  截断归档：超长历史自动摘要后存入语义记忆              │
└─────────────────────────────────────────────────────┘
           ↕ (save/load/search)
┌─────────────────────────────────────────────────────┐
│            语义记忆 (Semantic Memory)                  │
│  ChromaDB 向量存储 · sentence-transformers 嵌入      │
│  混合检索：语义相似度 + 时间衰减 + 重要性 + 频率       │
│  按 project_id 组织，支持跨会话上下文加载              │
└─────────────────────────────────────────────────────┘
```

### 记忆工具（LLM 可自主调用）

| 工具名 | 功能 | 参数 |
|--------|------|------|
| `memory_store` | 存储关键信息到长期记忆 | content, category, importance, project_id |
| `memory_search` | 语义检索相关记忆 | query, top_k, category, project_id |
| `memory_update` | 更新已有记忆 | memory_id, content, importance |
| `memory_delete` | 删除过时记忆 | memory_id |
| `memory_update_working` | 更新工作记忆 | block_name, content, project_id |

### 记忆类别

| 类别 | 说明 |
|------|------|
| `architecture` | 项目架构决策 |
| `decision` | 重要技术决策 |
| `preference` | 用户偏好 |
| `general` | 通用知识 |
| `code_change` | 代码变更记录 |
| `error_solution` | 错误与解决方案 |
| `project_state` | 项目状态快照 |

### 跨会话上下文复用

```bash
# 创建会话时指定 project_id，自动加载项目历史上下文
curl -X POST http://localhost:9000/api/v1/sessions \
  -H "Content-Type: application/json" \
  -d '{"project_id": "my-project", "system_prompt": "你是一个代码助手"}'

# 对话时携带 project_id，记忆按项目隔离
curl -X POST http://localhost:9000/api/v1/chat \
  -H "Content-Type: application/json" \
  -d '{"message": "项目当前进度如何？", "project_id": "my-project"}'
```

## API 接口

### 对话

**非流式对话**
```bash
curl -X POST http://localhost:9000/api/v1/chat \
  -H "Content-Type: application/json" \
  -d '{
    "message": "计算 sqrt(144) + 3*5",
    "session_id": null
  }'
```

**流式对话**
```bash
curl -X POST http://localhost:9000/api/v1/chat/stream \
  -H "Content-Type: application/json" \
  -d '{
    "message": "你好",
    "stream": true
  }'
```

**带自定义系统提示词**
```bash
curl -X POST http://localhost:9000/api/v1/chat \
  -H "Content-Type: application/json" \
  -d '{
    "message": "帮我写一首诗",
    "system_prompt": "你是一位诗人，擅长写古诗"
  }'
```

### 会话管理

```bash
# 创建会话（支持 project_id 关联记忆）
curl -X POST http://localhost:9000/api/v1/sessions \
  -H "Content-Type: application/json" \
  -d '{"system_prompt": "你是一个翻译助手", "project_id": "my-project"}'

# 列出所有会话
curl http://localhost:9000/api/v1/sessions

# 获取会话详情
curl http://localhost:9000/api/v1/sessions/{session_id}

# 更新系统提示词
curl -X PUT http://localhost:9000/api/v1/sessions/{session_id}/system-prompt \
  -H "Content-Type: application/json" \
  -d '{"system_prompt": "新的提示词"}'

# 清空对话历史
curl -X DELETE http://localhost:9000/api/v1/sessions/{session_id}/history

# 删除会话
curl -X DELETE http://localhost:9000/api/v1/sessions/{session_id}
```

### 记忆管理

```bash
# 存储记忆
curl -X POST http://localhost:9000/api/v1/memory/store \
  -H "Content-Type: application/json" \
  -d '{"content": "项目A采用FastAPI+PostgreSQL架构", "category": "architecture", "importance": 0.8, "project_id": "proj-A"}'

# 语义检索记忆
curl -X POST http://localhost:9000/api/v1/memory/search \
  -H "Content-Type: application/json" \
  -d '{"query": "项目A的技术架构", "top_k": 5, "project_id": "proj-A"}'

# 更新记忆
curl -X PUT http://localhost:9000/api/v1/memory/{memory_id} \
  -H "Content-Type: application/json" \
  -d '{"content": "更新后的内容", "importance": 0.9}'

# 删除记忆
curl -X DELETE http://localhost:9000/api/v1/memory/{memory_id}

# 获取/更新工作记忆
curl http://localhost:9000/api/v1/memory/working
curl -X PUT http://localhost:9000/api/v1/memory/working \
  -H "Content-Type: application/json" \
  -d '{"block_name": "project_state", "content": "项目A - 测试阶段", "project_id": "proj-A"}'

# 加载项目上下文
curl -X POST http://localhost:9000/api/v1/memory/load-context \
  -H "Content-Type: application/json" \
  -d '{"project_id": "proj-A"}'

# 获取记忆统计
curl http://localhost:9000/api/v1/memory/stats

# 获取项目的所有记忆
curl http://localhost:9000/api/v1/memory/project/{project_id}
```

### 技能管理

```bash
# 列出所有技能
curl http://localhost:9000/api/v1/skills
```

### MCP 管理

```bash
# 列出MCP工具
curl http://localhost:9000/api/v1/mcp/tools

# 连接SSE类型的MCP服务器
curl -X POST http://localhost:9000/api/v1/mcp/connect/sse \
  -H "Content-Type: application/json" \
  -d '{"name": "my-server", "url": "http://localhost:3001/sse"}'

# 断开MCP服务器
curl -X DELETE http://localhost:9000/api/v1/mcp/disconnect/my-server
```

### 其他

```bash
# 健康检查
curl http://localhost:9000/api/v1/health

# 列出可用模型
curl http://localhost:9000/api/v1/models
```

## 自定义 Skill

在 `skills/` 目录下创建新的子目录，实现 `SkillBase` 子类即可：

```python
# skills/my_skill/__init__.py
from skills.base import SkillBase


class MySkill(SkillBase):
    name = "my_skill"                  # 技能名称（全局唯一）
    description = "我的自定义技能"       # 技能描述
    parameters = {                     # OpenAI function calling 格式
        "type": "object",
        "properties": {
            "input": {
                "type": "string",
                "description": "输入参数"
            }
        },
        "required": ["input"]
    }

    async def execute(self, input: str, **kwargs) -> str:
        # 实现技能逻辑
        return f"处理结果: {input}"
```

服务启动时会自动加载。

## 接入 MCP 服务器

在 `config/settings.yaml` 中配置：

```yaml
mcp:
  enabled: true
  servers:
    - name: "filesystem"
      transport: "sse"
      url: "http://localhost:3001/sse"
```

或通过 API 动态连接。

## 配置说明

| 配置项 | 默认值 | 说明 |
|--------|--------|------|
| `server.host` | 0.0.0.0 | 监听地址 |
| `server.port` | 9000 | 监听端口 |
| `server.workers` | 4 | 工作进程数 |
| `llm.api_base` | http://localhost:8000/v1 | 模型API地址 |
| `llm.model_name` | ./models/qwen/Qwen3-14B-AWQ | 模型名称 |
| `llm.default_temperature` | 0.7 | 默认温度 |
| `llm.default_max_tokens` | 2048 | 默认最大token |
| `context.max_history_turns` | 20 | 最大对话轮次 |
| `context.system_prompt` | (内置) | 默认系统提示词 |
| `agent.max_iterations` | 10 | ReAct最大迭代次数 |
| `memory.enabled` | true | ★ 是否启用记忆系统 |
| `memory.embedding_model` | ../paraphrase-MiniLM-L6-v2 | ★ 嵌入模型路径 |
| `memory.chroma_persist_dir` | ./data/chroma | ★ ChromaDB持久化目录 |
| `memory.episodic_persist_dir` | ./data/episodic | ★ 情景记忆持久化目录 |
| `memory.retrieval_weights.relevance` | 0.5 | ★ 语义相似度权重 |
| `memory.retrieval_weights.recency` | 0.2 | ★ 时间衰减权重 |
| `memory.retrieval_weights.importance` | 0.2 | ★ 重要性权重 |
| `memory.retrieval_weights.frequency` | 0.1 | ★ 访问频率权重 |
| `memory.context_allocation.system_prompt` | 0.05 | ★ 系统提示词Token分配 |
| `memory.context_allocation.memory_context` | 0.25 | ★ 记忆上下文Token分配 |
| `memory.context_allocation.chat_history` | 0.35 | ★ 对话历史Token分配 |
| `memory.context_allocation.tool_results` | 0.15 | ★ 工具结果Token分配 |
| `memory.context_allocation.response_buffer` | 0.20 | ★ 回复缓冲Token分配 |
