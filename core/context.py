"""上下文管理器 - 对话历史与系统提示词，集成工作记忆注入"""
import logging
import time
import uuid
from typing import Optional

from pydantic import BaseModel

logger = logging.getLogger(__name__)


class Message(BaseModel):
    role: str
    content: str
    tool_calls: Optional[list] = None
    tool_call_id: Optional[str] = None
    timestamp: float = time.time()


class ContextManager:
    """会话上下文管理，支持多会话、历史截断、系统提示词、工作记忆注入

    改进点：
    1. 工作记忆渲染文本自动注入到系统提示词
    2. Token 预算分配（system_prompt / memory / history / response_buffer）
    3. 历史截断时支持回调归档被截断的对话
    4. 会话支持 project_id 关联
    """

    # Token 预算默认分配比例
    DEFAULT_ALLOCATIONS = {
        "system_prompt": 0.05,
        "memory_context": 0.25,
        "chat_history": 0.35,
        "tool_results": 0.15,
        "response_buffer": 0.20,
    }

    def __init__(
        self,
        max_history_turns: int = 20,
        max_context_tokens: int = 8192,
        system_prompt: str = "",
        memory_manager=None,
        context_allocations: Optional[dict] = None,
    ):
        self.max_history_turns = max_history_turns
        self.max_context_tokens = max_context_tokens
        self.default_system_prompt = system_prompt
        self.memory_manager = memory_manager
        self.allocations = context_allocations or self.DEFAULT_ALLOCATIONS
        # session_id -> {"system_prompt": str, "messages": [Message], "project_id": Optional[str]}
        self._sessions: dict[str, dict] = {}
        # 截断回调（用于归档被截断的对话）
        self._on_trim_callback = None

    def set_on_trim_callback(self, callback):
        """设置截断回调函数

        callback(session_id, trimmed_messages, project_id)
        """
        self._on_trim_callback = callback

    def create_session(
        self,
        session_id: Optional[str] = None,
        system_prompt: Optional[str] = None,
        project_id: Optional[str] = None,
    ) -> str:
        """创建新会话，返回 session_id"""
        sid = session_id or str(uuid.uuid4())
        self._sessions[sid] = {
            "system_prompt": system_prompt or self.default_system_prompt,
            "messages": [],
            "project_id": project_id,
        }
        return sid

    def get_or_create_session(
        self,
        session_id: Optional[str] = None,
        system_prompt: Optional[str] = None,
        project_id: Optional[str] = None,
    ) -> str:
        """获取或创建会话"""
        if session_id and session_id in self._sessions:
            return session_id
        return self.create_session(session_id, system_prompt, project_id=project_id)

    def get_project_id(self, session_id: str) -> Optional[str]:
        """获取会话关联的项目ID"""
        self._ensure_session(session_id)
        return self._sessions[session_id].get("project_id")

    def set_system_prompt(self, session_id: str, prompt: str):
        """更新系统提示词"""
        self._ensure_session(session_id)
        self._sessions[session_id]["system_prompt"] = prompt

    def get_system_prompt(self, session_id: str) -> str:
        self._ensure_session(session_id)
        return self._sessions[session_id]["system_prompt"]

    def add_message(self, session_id: str, message: Message):
        """添加消息到会话历史"""
        self._ensure_session(session_id)
        self._sessions[session_id]["messages"].append(message)
        self._trim_history(session_id)

    def get_messages(self, session_id: str) -> list[dict]:
        """获取格式化的消息列表（含系统提示词 + 工作记忆注入）

        工作记忆渲染文本自动追加到系统提示词尾部
        """
        self._ensure_session(session_id)
        session = self._sessions[session_id]
        result = []

        # 构建系统提示词（含工作记忆注入）
        system_content = session["system_prompt"]
        if self.memory_manager:
            working_memory_text = self.memory_manager.get_working_memory_render()
            if working_memory_text:
                system_content += working_memory_text

            # 注入项目上下文（如果有 project_id）
            project_id = session.get("project_id")
            if project_id:
                # 同步获取已加载的项目上下文（避免在此处做异步调用）
                # 项目上下文在创建会话时已通过 load_project_context 加载到工作记忆
                pass

        if system_content:
            result.append({"role": "system", "content": system_content})

        for msg in session["messages"]:
            d: dict = {"role": msg.role, "content": msg.content}
            if msg.tool_calls:
                d["tool_calls"] = msg.tool_calls
            if msg.tool_call_id:
                d["tool_call_id"] = msg.tool_call_id
            result.append(d)
        return result

    def get_history(self, session_id: str) -> list[dict]:
        """获取对话历史（不含系统提示词）"""
        self._ensure_session(session_id)
        return [
            {
                "role": msg.role,
                "content": msg.content,
                "timestamp": msg.timestamp,
            }
            for msg in self._sessions[session_id]["messages"]
        ]

    def clear_history(self, session_id: str):
        """清空会话历史（保留系统提示词）"""
        self._ensure_session(session_id)
        self._sessions[session_id]["messages"] = []

    def delete_session(self, session_id: str):
        """删除会话"""
        self._sessions.pop(session_id, None)

    def list_sessions(self) -> list[str]:
        """列出所有会话ID"""
        return list(self._sessions.keys())

    def get_session_info(self, session_id: str) -> dict:
        """获取会话详细信息"""
        self._ensure_session(session_id)
        session = self._sessions[session_id]
        return {
            "session_id": session_id,
            "project_id": session.get("project_id"),
            "system_prompt": session["system_prompt"],
            "message_count": len(session["messages"]),
        }

    def _ensure_session(self, session_id: str):
        if session_id not in self._sessions:
            raise KeyError(f"会话 {session_id} 不存在")

    def _trim_history(self, session_id: str):
        """截断历史，保留最近的对话轮次

        改进：当截断量 > 2 轮时，触发回调归档被截断的对话
        """
        messages = self._sessions[session_id]["messages"]
        turn_count = sum(1 for m in messages if m.role in ("user", "assistant"))
        if turn_count <= self.max_history_turns:
            return

        # 保留最后 max_history_turns 轮
        keep = self.max_history_turns
        kept = 0
        new_messages = []
        for msg in reversed(messages):
            new_messages.insert(0, msg)
            if msg.role in ("user", "assistant"):
                kept += 1
            if kept >= keep:
                break

        # 被截断的消息
        trimmed = messages[: len(messages) - len(new_messages)]

        # 如果截断量 > 2 轮且有回调，触发归档
        trimmed_turns = sum(1 for m in trimmed if m.role in ("user", "assistant"))
        if trimmed_turns > 2 and self._on_trim_callback:
            project_id = self._sessions[session_id].get("project_id")
            try:
                self._on_trim_callback(session_id, trimmed, project_id)
            except Exception as e:
                logger.warning(f"截断回调执行失败: {e}")

        self._sessions[session_id]["messages"] = new_messages
