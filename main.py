"""Agent服务 - 主入口"""
import logging
import os
import sys

# 确保项目根目录（agent/）在 sys.path 中，解决非根路径运行时的 import 问题
_PROJECT_ROOT = os.path.dirname(os.path.abspath(__file__))
if _PROJECT_ROOT not in sys.path:
    sys.path.insert(0, _PROJECT_ROOT)

from fastapi import FastAPI
from fastapi.middleware.cors import CORSMiddleware

from api.routes import router
from config.loader import load_config
from core.context import ContextManager
from core.engine import AgentEngine
from core.llm_client import LLMClient
from core.memory.manager import MemoryManager
from core.mcp import MCPClient
from core.skills import SkillRegistry

# 配置日志
logging.basicConfig(
    level=logging.INFO,
    format="%(asctime)s [%(levelname)s] %(name)s: %(message)s",
)
logger = logging.getLogger(__name__)


def create_app(config_path: str | None = None) -> FastAPI:
    """创建FastAPI应用"""
    config = load_config(config_path)

    app = FastAPI(
        title="Agent Service",
        description="本地模型Agent服务 - 支持上下文、Skill、MCP、记忆系统、并发调用",
        version="2.0.0",
    )

    # CORS
    cors_origins = config.get("server", {}).get("cors_origins", ["*"])
    app.add_middleware(
        CORSMiddleware,
        allow_origins=cors_origins,
        allow_credentials=True,
        allow_methods=["*"],
        allow_headers=["*"],
    )

    # 初始化组件
    llm_cfg = config.get("llm", {})
    ctx_cfg = config.get("context", {})
    agent_cfg = config.get("agent", {})
    mcp_cfg = config.get("mcp", {})
    skill_cfg = config.get("skills", {})
    memory_cfg = config.get("memory", {})

    # 记忆管理器（先初始化，ContextManager 需要引用）
    data_dir = os.path.join(os.path.dirname(__file__), "data")
    memory = MemoryManager(
        persist_dir=memory_cfg.get("chroma_persist_dir", os.path.join(data_dir, "chroma")).replace("./data", data_dir) if not os.path.isabs(memory_cfg.get("chroma_persist_dir", "")) else memory_cfg.get("chroma_persist_dir"),
        embedding_model_path=memory_cfg.get("embedding_model"),
        retrieval_weights=memory_cfg.get("retrieval_weights"),
    ) if memory_cfg.get("enabled", True) else None

    # 处理相对路径
    if memory:
        # 确保 persist_dir 使用绝对路径
        if not os.path.isabs(memory.persist_dir):
            memory.persist_dir = os.path.join(data_dir, "chroma")
        episodic_dir = memory_cfg.get("episodic_persist_dir", "./data/episodic")
        if not os.path.isabs(episodic_dir):
            episodic_dir = os.path.join(data_dir, "episodic")
        memory.episodic.persist_dir = episodic_dir
        memory.episodic.sessions_dir = os.path.join(episodic_dir, "sessions")
        memory.episodic.index_path = os.path.join(episodic_dir, "index.json")

    # 嵌入模型路径处理
    if memory and memory_cfg.get("embedding_model"):
        emb_path = memory_cfg["embedding_model"]
        if not os.path.isabs(emb_path):
            emb_path = os.path.join(os.path.dirname(__file__), emb_path)
        memory.semantic.embedding_model_path = emb_path

    llm = LLMClient(
        api_base=llm_cfg.get("api_base", "http://localhost:8000/v1"),
        model_name=llm_cfg.get("model_name", "./models/qwen/Qwen3-14B-AWQ"),
        default_temperature=llm_cfg.get("default_temperature", 0.7),
        default_max_tokens=llm_cfg.get("default_max_tokens", 2048),
        timeout=llm_cfg.get("timeout", 120),
    )

    context = ContextManager(
        max_history_turns=ctx_cfg.get("max_history_turns", 20),
        max_context_tokens=ctx_cfg.get("max_context_tokens", 8192),
        system_prompt=ctx_cfg.get("system_prompt", ""),
        memory_manager=memory,
        context_allocations=memory_cfg.get("context_allocation"),
    )

    skills = SkillRegistry()

    mcp = MCPClient()

    engine = AgentEngine(
        llm=llm,
        context=context,
        skills=skills,
        mcp=mcp,
        max_iterations=agent_cfg.get("max_iterations", 10),
        memory=memory,
    )

    # 保存到 app.state
    app.state.engine = engine
    app.state.config = config
    app.state.memory = memory

    # 注册路由
    router.app = app
    app.include_router(router, prefix="/api/v1", tags=["Agent"])

    # 启动事件
    @app.on_event("startup")
    async def startup():
        logger.info("Agent 服务启动中...")

        # 初始化记忆系统（加载 ChromaDB 和嵌入模型）
        if memory and memory_cfg.get("enabled"):
            try:
                await memory.initialize()
                logger.info("记忆系统初始化完成")
            except Exception as e:
                logger.error(f"记忆系统初始化失败: {e}，将降级为仅内存模式")

        # 自动加载 Skill
        if skill_cfg.get("enabled") and skill_cfg.get("auto_load"):
            skills_dir = os.path.join(os.path.dirname(__file__), "skills")
            engine.skills.load_from_directory(skills_dir)
            logger.info(f"已加载 {len(engine.skills._skills)} 个技能")

        # 注册记忆工具 Skill
        if memory and memory_cfg.get("enabled"):
            try:
                from skills.memory_tools import register_memory_skills
                memory_skills = register_memory_skills(memory)
                for skill in memory_skills:
                    engine.skills.register(skill)
                logger.info(f"已注册 {len(memory_skills)} 个记忆工具")
            except Exception as e:
                logger.error(f"注册记忆工具失败: {e}")

        # 连接 MCP 服务器
        if mcp_cfg.get("enabled"):
            for server in mcp_cfg.get("servers", []):
                try:
                    if server.get("transport") == "sse":
                        await engine.mcp.connect_sse(server["name"], server["url"])
                    elif server.get("transport") == "stdio":
                        await engine.mcp.connect_stdio(
                            server["name"],
                            server.get("command", ""),
                            server.get("args", []),
                            server.get("env"),
                        )
                    logger.info(f"MCP 服务器 [{server.get('name')}] 已连接")
                except Exception as e:
                    logger.error(f"MCP 服务器 [{server.get('name')}] 连接失败: {e}")

        logger.info("Agent 服务启动完成！")

    @app.on_event("shutdown")
    async def shutdown():
        await engine.mcp.disconnect_all()
        logger.info("Agent 服务已关闭")

    return app


app = create_app()


if __name__ == "__main__":
    import uvicorn

    config = load_config()
    server_cfg = config.get("server", {})

    uvicorn.run(
        "main:app",
        host=server_cfg.get("host", "0.0.0.0"),
        port=server_cfg.get("port", 9000),
        workers=server_cfg.get("workers", 4),
        reload=False,
    )
