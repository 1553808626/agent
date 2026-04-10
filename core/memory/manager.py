"""记忆管理器 - 统一入口，协调三层记忆

对外提供统一的记忆存取接口，内部协调工作记忆、情景记忆、语义记忆的联动。
"""
import logging
import os
import time
from typing import Optional

from core.memory.episodic_memory import EpisodicMemory
from core.memory.retriever import HybridRetriever
from core.memory.semantic_memory import MemoryItem, SemanticMemory
from core.memory.working_memory import WorkingMemory

logger = logging.getLogger(__name__)


class MemoryManager:
    """记忆管理器 - 统一入口

    协调三层记忆的联动：
    1. 存储时：同时写入情景记忆（完整历史）和语义记忆（关键信息）
    2. 检索时：合并语义检索 + 情景检索结果，混合排序
    3. 工作记忆：始终注入上下文，LLM 可通过工具直接读写
    4. 跨会话：通过 project_id 加载关联的历史记忆
    """

    def __init__(
        self,
        persist_dir: str = "./data",
        embedding_model_path: Optional[str] = None,
        retrieval_weights: Optional[dict[str, float]] = None,
    ):
        # 数据目录
        self.persist_dir = persist_dir
        chroma_dir = os.path.join(persist_dir, "chroma")
        episodic_dir = os.path.join(persist_dir, "episodic")

        # 三层记忆实例
        self.working = WorkingMemory()
        self.episodic = EpisodicMemory(persist_dir=episodic_dir)
        self.semantic = SemanticMemory(
            persist_dir=chroma_dir,
            embedding_model_path=embedding_model_path,
        )

        # 混合检索器
        self.retriever = HybridRetriever(weights=retrieval_weights)

        self._initialized = False

    async def initialize(self):
        """初始化记忆系统（启动时调用）"""
        if self._initialized:
            return

        # 初始化语义记忆（加载 ChromaDB 和嵌入模型）
        await self.semantic.initialize()

        self._initialized = True
        count = await self.semantic.count()
        logger.info(f"记忆系统初始化完成，语义记忆共 {count} 条")

    def _ensure_initialized(self):
        if not self._initialized:
            raise RuntimeError("记忆系统未初始化，请先调用 initialize()")

    # ===== 统一存取接口 =====

    async def store(
        self,
        content: str,
        category: str = "general",
        project_id: Optional[str] = None,
        session_id: Optional[str] = None,
        importance: float = 0.5,
    ) -> str:
        """存储关键信息到长期记忆（语义记忆）"""
        self._ensure_initialized()
        memory_id = await self.semantic.store(
            content=content,
            category=category,
            project_id=project_id,
            session_id=session_id,
            importance=importance,
        )
        logger.info(f"记忆存储: [{memory_id[:8]}...] 类别={category} 项目={project_id}")
        return memory_id

    async def search(
        self,
        query: str,
        top_k: int = 5,
        project_id: Optional[str] = None,
        category: Optional[str] = None,
    ) -> list[MemoryItem]:
        """检索记忆（语义搜索 + 混合排序）"""
        self._ensure_initialized()

        # 语义检索
        semantic_results = await self.semantic.search(
            query=query,
            top_k=top_k * 3,  # 多取一些用于 rerank
            project_id=project_id,
            category=category,
        )

        # 混合排序
        ranked_results = await self.retriever.retrieve(semantic_results, top_k=top_k)
        return ranked_results

    async def update(
        self,
        memory_id: str,
        content: Optional[str] = None,
        importance: Optional[float] = None,
        category: Optional[str] = None,
    ) -> bool:
        """更新记忆条目"""
        self._ensure_initialized()
        return await self.semantic.update(
            memory_id=memory_id,
            content=content,
            importance=importance,
            category=category,
        )

    async def delete(self, memory_id: str) -> bool:
        """删除记忆条目"""
        self._ensure_initialized()
        return await self.semantic.delete(memory_id=memory_id)

    async def get(self, memory_id: str) -> Optional[MemoryItem]:
        """获取单条记忆"""
        self._ensure_initialized()
        return await self.semantic.get(memory_id=memory_id)

    # ===== 工作记忆接口 =====

    def update_working_memory(self, block_name: str, content: str) -> bool:
        """更新工作记忆（核心内存块）"""
        return self.working.update_block(block_name, content)

    def get_working_memory_render(self) -> str:
        """获取工作记忆渲染文本（注入系统提示词用）"""
        return self.working.render()

    def list_working_blocks(self) -> list[dict]:
        """列出工作记忆块"""
        return self.working.list_blocks()

    # ===== 跨会话上下文 =====

    async def load_project_context(self, project_id: str, top_k: int = 10) -> str:
        """加载项目跨会话上下文

        从语义记忆中检索与项目相关的关键信息，
        组装为文本用于注入新会话的系统提示词。
        """
        self._ensure_initialized()

        results = await self.search(
            query=f"项目 {project_id} 的关键信息和状态",
            top_k=top_k,
            project_id=project_id,
        )

        if not results:
            return ""

        parts = [f"\n\n## 项目 [{project_id}] 历史记忆"]
        for item in results:
            parts.append(
                f"- [{item.category}] (重要性:{item.importance:.1f}) {item.content}"
            )

        return "\n".join(parts)

    # ===== 情景记忆接口 =====

    def save_session_messages(
        self,
        session_id: str,
        messages: list,
        project_id: Optional[str] = None,
    ):
        """保存会话消息到情景记忆"""
        from core.context import Message
        # 如果传入的是 Message 对象列表，直接保存；如果是 dict 列表，转换
        msg_list = []
        for m in messages:
            if isinstance(m, Message):
                msg_list.append(m)
            elif isinstance(m, dict):
                msg_list.append(Message(
                    role=m.get("role", "user"),
                    content=m.get("content", ""),
                    timestamp=m.get("timestamp", time.time()),
                    tool_calls=m.get("tool_calls"),
                    tool_call_id=m.get("tool_call_id"),
                ))
        self.episodic.save_messages(session_id, msg_list, project_id=project_id)

    def search_episodic(self, keyword: str, top_k: int = 5) -> list[dict]:
        """搜索情景记忆（按关键词）"""
        return self.episodic.search_by_keyword(keyword, top_k=top_k)

    def get_recent_sessions(self, limit: int = 10, project_id: Optional[str] = None) -> list[dict]:
        """获取最近会话列表"""
        return self.episodic.get_recent_sessions(limit=limit, project_id=project_id)

    # ===== 对话摘要归档 =====

    async def archive_session_summary(
        self,
        session_id: str,
        summary: str,
        project_id: Optional[str] = None,
    ):
        """归档会话摘要到语义记忆"""
        self._ensure_initialized()
        await self.semantic.store(
            content=f"[会话摘要] {summary}",
            category="summary",
            project_id=project_id,
            session_id=session_id,
            importance=0.7,
        )
        logger.info(f"会话摘要归档: session={session_id}")

    # ===== 统计信息 =====

    async def get_stats(self) -> dict:
        """获取记忆系统统计"""
        semantic_count = await self.semantic.count() if self._initialized else 0
        working_blocks = len(self.working.get_all_blocks())
        return {
            "initialized": self._initialized,
            "semantic_memory_count": semantic_count,
            "working_memory_blocks": working_blocks,
        }
