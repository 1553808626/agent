"""情景记忆 - 完整对话历史持久化与检索

将对话历史持久化到 JSON 文件，支持按会话、时间、关键词检索。
当对话被截断时，被截断的历史可自动生成摘要归档到语义记忆。
"""
import json
import logging
import os
import time
from typing import Optional

from core.context import Message

logger = logging.getLogger(__name__)


class EpisodicMemory:
    """情景记忆管理器

    存储结构：
    {persist_dir}/
        sessions/
            {session_id}.json     # 每个会话一个文件
        index.json                 # 会话索引（session_id -> metadata）
    """

    def __init__(self, persist_dir: str = "./data/episodic"):
        self.persist_dir = persist_dir
        self.sessions_dir = os.path.join(persist_dir, "sessions")
        self.index_path = os.path.join(persist_dir, "index.json")
        # 内存缓存：session_id -> {"messages": [...], "project_id": str, "metadata": dict}
        self._cache: dict[str, dict] = {}
        self._ensure_dirs()

    def _ensure_dirs(self):
        """确保目录存在"""
        os.makedirs(self.sessions_dir, exist_ok=True)

    def _load_index(self) -> dict:
        """加载会话索引"""
        if os.path.exists(self.index_path):
            try:
                with open(self.index_path, "r", encoding="utf-8") as f:
                    return json.load(f)
            except Exception as e:
                logger.warning(f"加载会话索引失败: {e}")
        return {}

    def _save_index(self, index: dict):
        """保存会话索引"""
        try:
            with open(self.index_path, "w", encoding="utf-8") as f:
                json.dump(index, f, ensure_ascii=False, indent=2)
        except Exception as e:
            logger.error(f"保存会话索引失败: {e}")

    def save_messages(
        self,
        session_id: str,
        messages: list[Message],
        project_id: Optional[str] = None,
    ):
        """保存会话消息到持久化存储"""
        # 更新缓存
        if session_id not in self._cache:
            self._cache[session_id] = {"messages": [], "project_id": project_id, "metadata": {}}
        self._cache[session_id]["messages"] = [
            {
                "role": m.role,
                "content": m.content,
                "timestamp": m.timestamp,
                "tool_calls": m.tool_calls,
                "tool_call_id": m.tool_call_id,
            }
            for m in messages
        ]
        if project_id:
            self._cache[session_id]["project_id"] = project_id

        # 持久化到文件
        self._persist_session(session_id)

        # 更新索引
        index = self._load_index()
        index[session_id] = {
            "project_id": project_id or self._cache[session_id].get("project_id"),
            "message_count": len(messages),
            "updated_at": time.time(),
        }
        self._save_index(index)

    def _persist_session(self, session_id: str):
        """将缓存中的会话数据写入文件"""
        if session_id not in self._cache:
            return
        filepath = os.path.join(self.sessions_dir, f"{session_id}.json")
        try:
            with open(filepath, "w", encoding="utf-8") as f:
                json.dump(self._cache[session_id], f, ensure_ascii=False, indent=2)
        except Exception as e:
            logger.error(f"持久化会话 [{session_id}] 失败: {e}")

    def load_messages(self, session_id: str) -> list[dict]:
        """加载会话历史消息"""
        # 先查缓存
        if session_id in self._cache:
            return self._cache[session_id]["messages"]

        # 从文件加载
        filepath = os.path.join(self.sessions_dir, f"{session_id}.json")
        if os.path.exists(filepath):
            try:
                with open(filepath, "r", encoding="utf-8") as f:
                    data = json.load(f)
                self._cache[session_id] = data
                return data.get("messages", [])
            except Exception as e:
                logger.error(f"加载会话 [{session_id}] 失败: {e}")
        return []

    def search_by_keyword(self, keyword: str, top_k: int = 5) -> list[dict]:
        """按关键词搜索对话历史"""
        results = []
        # 遍历索引中的会话
        index = self._load_index()
        for session_id in index:
            messages = self.load_messages(session_id)
            for msg in messages:
                if keyword.lower() in msg.get("content", "").lower():
                    results.append({
                        "session_id": session_id,
                        "role": msg.get("role"),
                        "content": msg.get("content", "")[:500],
                        "timestamp": msg.get("timestamp"),
                    })
                    if len(results) >= top_k:
                        return results
        return results

    def get_recent_sessions(self, limit: int = 10, project_id: Optional[str] = None) -> list[dict]:
        """获取最近的会话列表"""
        index = self._load_index()
        sessions = []
        for sid, meta in index.items():
            if project_id and meta.get("project_id") != project_id:
                continue
            sessions.append({
                "session_id": sid,
                "project_id": meta.get("project_id"),
                "message_count": meta.get("message_count", 0),
                "updated_at": meta.get("updated_at"),
            })
        sessions.sort(key=lambda x: x.get("updated_at", 0), reverse=True)
        return sessions[:limit]

    def get_project_sessions(self, project_id: str) -> list[str]:
        """获取项目关联的所有会话ID"""
        index = self._load_index()
        return [
            sid for sid, meta in index.items()
            if meta.get("project_id") == project_id
        ]

    def delete_session(self, session_id: str):
        """删除会话历史"""
        self._cache.pop(session_id, None)
        filepath = os.path.join(self.sessions_dir, f"{session_id}.json")
        if os.path.exists(filepath):
            os.remove(filepath)
        # 更新索引
        index = self._load_index()
        index.pop(session_id, None)
        self._save_index(index)

    def get_messages_by_time_range(
        self, start_time: float, end_time: Optional[float] = None, top_k: int = 20
    ) -> list[dict]:
        """按时间范围获取消息"""
        end_time = end_time or time.time()
        results = []
        index = self._load_index()
        for session_id in index:
            messages = self.load_messages(session_id)
            for msg in messages:
                ts = msg.get("timestamp", 0)
                if start_time <= ts <= end_time:
                    results.append({
                        "session_id": session_id,
                        "role": msg.get("role"),
                        "content": msg.get("content", "")[:500],
                        "timestamp": ts,
                    })
        results.sort(key=lambda x: x.get("timestamp", 0))
        return results[:top_k]
