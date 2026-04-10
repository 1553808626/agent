"""语义记忆 - ChromaDB 向量存储与检索

使用 ChromaDB 作为向量数据库，结合 sentence-transformers 本地嵌入模型，
存储关键信息片段并通过语义相似度检索。
"""
import logging
import os
import time
import uuid
from typing import Optional

from pydantic import BaseModel, Field

logger = logging.getLogger(__name__)


class MemoryItem(BaseModel):
    """记忆条目"""
    id: str = Field(..., description="记忆ID")
    content: str = Field(..., description="记忆内容")
    category: str = Field("general", description="分类: decision|architecture|preference|general")
    project_id: Optional[str] = Field(None, description="关联项目ID")
    session_id: Optional[str] = Field(None, description="关联会话ID")
    importance: float = Field(0.5, description="重要性 0.0~1.0")
    created_at: float = Field(default_factory=time.time)
    accessed_count: int = Field(0, description="访问次数")
    score: float = Field(0.0, description="检索得分")


class SemanticMemory:
    """语义记忆管理器

    使用 ChromaDB 进行向量存储和检索，支持：
    - 关键信息存储（决策、架构、偏好）
    - 语义相似度搜索
    - 按项目/分类过滤
    - 持久化到磁盘
    """

    def __init__(
        self,
        persist_dir: str = "./data/chroma",
        embedding_model_path: Optional[str] = None,
        collection_name: str = "agent_memory",
    ):
        self.persist_dir = persist_dir
        self.embedding_model_path = embedding_model_path
        self.collection_name = collection_name
        self._client = None
        self._collection = None
        self._embedding_fn = None
        self._initialized = False

    async def initialize(self):
        """初始化 ChromaDB 和嵌入模型"""
        if self._initialized:
            return

        try:
            import chromadb

            # 持久化客户端
            os.makedirs(self.persist_dir, exist_ok=True)
            self._client = chromadb.PersistentClient(path=self.persist_dir)

            # 嵌入函数
            self._embedding_fn = self._create_embedding_fn()

            # 获取或创建集合
            self._collection = self._client.get_or_create_collection(
                name=self.collection_name,
                embedding_function=self._embedding_fn,
                metadata={"hnsw:space": "cosine"},
            )

            self._initialized = True
            logger.info(
                f"语义记忆初始化完成，集合 [{self.collection_name}] 共有 "
                f"{self._collection.count()} 条记忆"
            )
        except ImportError:
            logger.warning("chromadb 未安装，语义记忆功能不可用")
            self._initialized = False
        except Exception as e:
            logger.error(f"语义记忆初始化失败: {e}")
            self._initialized = False

    def _create_embedding_fn(self):
        """创建嵌入函数"""
        try:
            from chromadb.utils.embedding_functions import SentenceTransformerEmbeddingFunction

            model_path = self.embedding_model_path
            if model_path and os.path.exists(model_path):
                logger.info(f"使用本地嵌入模型: {model_path}")
                return SentenceTransformerEmbeddingFunction(
                    model_name=model_path,
                )
            else:
                logger.info("使用默认嵌入模型: all-MiniLM-L6-v2")
                return SentenceTransformerEmbeddingFunction(
                    model_name="all-MiniLM-L6-v2",
                )
        except Exception as e:
            logger.error(f"创建嵌入函数失败: {e}")
            # 降级：使用 ChromaDB 默认嵌入
            return None

    def _ensure_initialized(self):
        """确保已初始化"""
        if not self._initialized:
            raise RuntimeError("语义记忆未初始化，请先调用 initialize()")

    async def store(
        self,
        content: str,
        category: str = "general",
        project_id: Optional[str] = None,
        session_id: Optional[str] = None,
        importance: float = 0.5,
    ) -> str:
        """存储一条记忆，返回 memory_id"""
        self._ensure_initialized()

        memory_id = str(uuid.uuid4())
        metadata = {
            "category": category,
            "importance": importance,
            "created_at": time.time(),
            "accessed_count": 0,
        }
        if project_id:
            metadata["project_id"] = project_id
        if session_id:
            metadata["session_id"] = session_id

        try:
            self._collection.add(
                ids=[memory_id],
                documents=[content],
                metadatas=[metadata],
            )
            logger.debug(f"语义记忆: 存储记忆 [{memory_id[:8]}...] 类别={category}")
            return memory_id
        except Exception as e:
            logger.error(f"存储记忆失败: {e}")
            raise

    async def search(
        self,
        query: str,
        top_k: int = 5,
        project_id: Optional[str] = None,
        category: Optional[str] = None,
    ) -> list[MemoryItem]:
        """语义搜索记忆"""
        self._ensure_initialized()

        # 构建过滤条件
        where_filter = {}
        conditions = []
        if project_id:
            conditions.append({"project_id": project_id})
        if category:
            conditions.append({"category": category})
        if len(conditions) == 1:
            where_filter = conditions[0]
        elif len(conditions) > 1:
            where_filter = {"$and": conditions}

        try:
            results = self._collection.query(
                query_texts=[query],
                n_results=min(top_k * 2, self._collection.count() or 1),
                where=where_filter if where_filter else None,
                include=["documents", "metadatas", "distances"],
            )
        except Exception as e:
            logger.error(f"搜索记忆失败: {e}")
            return []

        if not results or not results["ids"] or not results["ids"][0]:
            return []

        items = []
        for i, doc_id in enumerate(results["ids"][0]):
            doc = results["documents"][0][i] if results["documents"] else ""
            meta = results["metadatas"][0][i] if results["metadatas"] else {}
            distance = results["distances"][0][i] if results["distances"] else 0.0

            # 余弦距离 -> 相似度
            similarity = 1.0 - distance

            # 更新访问计数
            new_count = meta.get("accessed_count", 0) + 1
            try:
                self._collection.update(
                    ids=[doc_id],
                    metadatas=[{**meta, "accessed_count": new_count}],
                )
            except Exception:
                pass

            items.append(MemoryItem(
                id=doc_id,
                content=doc,
                category=meta.get("category", "general"),
                project_id=meta.get("project_id"),
                session_id=meta.get("session_id"),
                importance=meta.get("importance", 0.5),
                created_at=meta.get("created_at", 0),
                accessed_count=new_count,
                score=similarity,
            ))

        return items

    async def update(
        self,
        memory_id: str,
        content: Optional[str] = None,
        importance: Optional[float] = None,
        category: Optional[str] = None,
    ) -> bool:
        """更新记忆条目"""
        self._ensure_initialized()

        try:
            # 获取现有数据
            existing = self._collection.get(ids=[memory_id], include=["metadatas", "documents"])
            if not existing["ids"]:
                return False

            old_meta = existing["metadatas"][0] if existing["metadatas"] else {}
            new_meta = {**old_meta}
            if importance is not None:
                new_meta["importance"] = importance
            if category is not None:
                new_meta["category"] = category

            if content is not None:
                self._collection.update(
                    ids=[memory_id],
                    documents=[content],
                    metadatas=[new_meta],
                )
            else:
                self._collection.update(
                    ids=[memory_id],
                    metadatas=[new_meta],
                )
            logger.debug(f"语义记忆: 更新记忆 [{memory_id[:8]}...]")
            return True
        except Exception as e:
            logger.error(f"更新记忆失败: {e}")
            return False

    async def delete(self, memory_id: str) -> bool:
        """删除记忆条目"""
        self._ensure_initialized()

        try:
            self._collection.delete(ids=[memory_id])
            logger.debug(f"语义记忆: 删除记忆 [{memory_id[:8]}...]")
            return True
        except Exception as e:
            logger.error(f"删除记忆失败: {e}")
            return False

    async def get(self, memory_id: str) -> Optional[MemoryItem]:
        """获取单条记忆"""
        self._ensure_initialized()

        try:
            result = self._collection.get(ids=[memory_id], include=["documents", "metadatas"])
            if not result["ids"]:
                return None

            doc = result["documents"][0] if result["documents"] else ""
            meta = result["metadatas"][0] if result["metadatas"] else {}

            return MemoryItem(
                id=memory_id,
                content=doc,
                category=meta.get("category", "general"),
                project_id=meta.get("project_id"),
                session_id=meta.get("session_id"),
                importance=meta.get("importance", 0.5),
                created_at=meta.get("created_at", 0),
                accessed_count=meta.get("accessed_count", 0),
            )
        except Exception as e:
            logger.error(f"获取记忆失败: {e}")
            return None

    async def get_by_project(self, project_id: str, limit: int = 50) -> list[MemoryItem]:
        """获取项目关联的所有记忆"""
        self._ensure_initialized()

        try:
            results = self._collection.get(
                where={"project_id": project_id},
                include=["documents", "metadatas"],
                limit=limit,
            )
        except Exception as e:
            logger.error(f"获取项目记忆失败: {e}")
            return []

        items = []
        if not results["ids"]:
            return items

        for i, doc_id in enumerate(results["ids"]):
            doc = results["documents"][i] if results["documents"] else ""
            meta = results["metadatas"][i] if results["metadatas"] else {}
            items.append(MemoryItem(
                id=doc_id,
                content=doc,
                category=meta.get("category", "general"),
                project_id=meta.get("project_id"),
                session_id=meta.get("session_id"),
                importance=meta.get("importance", 0.5),
                created_at=meta.get("created_at", 0),
                accessed_count=meta.get("accessed_count", 0),
            ))
        return items

    async def count(self) -> int:
        """获取记忆总数"""
        if not self._initialized or not self._collection:
            return 0
        return self._collection.count()
