"""记忆工具 Skill - 提供5个记忆操作工具

将记忆操作注册为 Agent 可调用的工具，LLM 在 ReAct 循环中自主决定何时存取记忆。

工具列表：
- memory_store: 存储关键信息到长期记忆
- memory_search: 语义检索相关记忆
- memory_update: 更新已有记忆条目
- memory_delete: 删除过时记忆
- memory_load_context: 加载项目跨会话上下文到工作记忆
"""
import logging
from typing import ClassVar, Optional

from skills.base import SkillBase

logger = logging.getLogger(__name__)


class MemoryStoreSkill(SkillBase):
    """存储关键信息到长期记忆"""

    name: ClassVar[str] = "memory_store"
    description: ClassVar[str] = (
        "将重要信息存储到长期记忆中。适用于保存：用户偏好、项目决策、"
        "架构设计、代码修改记录、任务状态等需要跨会话记住的信息。"
    )
    parameters: ClassVar[dict] = {
        "type": "object",
        "properties": {
            "content": {
                "type": "string",
                "description": "要存储的记忆内容，请清晰、完整地描述",
            },
            "category": {
                "type": "string",
                "description": "记忆分类: decision(决策), architecture(架构), preference(偏好), task(任务), general(通用)",
                "default": "general",
            },
            "importance": {
                "type": "number",
                "description": "重要性评分 0.0~1.0，越高越重要。关键决策和架构设为0.8+，一般信息设为0.3~0.5",
                "default": 0.5,
            },
            "project_id": {
                "type": "string",
                "description": "关联的项目ID（可选）",
            },
        },
        "required": ["content"],
    }

    async def execute(self, content: str, category: str = "general",
                      importance: float = 0.5, project_id: Optional[str] = None,
                      **kwargs) -> str:
        from core.memory import MemoryManager
        mm: MemoryManager = self._memory_manager
        session_id = kwargs.get("_session_id")
        memory_id = await mm.store(
            content=content,
            category=category,
            project_id=project_id,
            session_id=session_id,
            importance=importance,
        )
        return f"已存储到长期记忆 (ID: {memory_id[:8]}..., 类别: {category}, 重要性: {importance})"


class MemorySearchSkill(SkillBase):
    """语义检索相关记忆"""

    name: ClassVar[str] = "memory_search"
    description: ClassVar[str] = (
        "从长期记忆中检索与查询语义相关的信息。适用于：回忆之前讨论过的决策、"
        "查找项目历史状态、获取用户偏好设置、了解代码修改记录等。"
    )
    parameters: ClassVar[dict] = {
        "type": "object",
        "properties": {
            "query": {
                "type": "string",
                "description": "搜索查询，描述你想查找的信息",
            },
            "top_k": {
                "type": "integer",
                "description": "返回结果数量，默认5",
                "default": 5,
            },
            "project_id": {
                "type": "string",
                "description": "限定项目ID（可选）",
            },
            "category": {
                "type": "string",
                "description": "限定记忆分类（可选）",
            },
        },
        "required": ["query"],
    }

    async def execute(self, query: str, top_k: int = 5,
                      project_id: Optional[str] = None,
                      category: Optional[str] = None, **kwargs) -> str:
        from core.memory import MemoryManager
        mm: MemoryManager = self._memory_manager
        results = await mm.search(
            query=query,
            top_k=top_k,
            project_id=project_id,
            category=category,
        )
        if not results:
            return "未找到相关记忆。"
        lines = [f"找到 {len(results)} 条相关记忆："]
        for i, item in enumerate(results, 1):
            lines.append(
                f"{i}. [{item.category}] (重要性:{item.importance:.1f}, "
                f"相似度:{item.score:.2f}) {item.content[:200]}"
            )
        return "\n".join(lines)


class MemoryUpdateSkill(SkillBase):
    """更新已有记忆条目"""

    name: ClassVar[str] = "memory_update"
    description: ClassVar[str] = (
        "更新长期记忆中已有的条目。适用于：修正之前存储的错误信息、"
        "更新项目状态描述、调整信息重要性、变更记忆分类等。"
    )
    parameters: ClassVar[dict] = {
        "type": "object",
        "properties": {
            "memory_id": {
                "type": "string",
                "description": "要更新的记忆ID",
            },
            "content": {
                "type": "string",
                "description": "新的记忆内容（可选，不传则保持原内容）",
            },
            "importance": {
                "type": "number",
                "description": "新的重要性评分（可选）",
            },
            "category": {
                "type": "string",
                "description": "新的分类（可选）",
            },
        },
        "required": ["memory_id"],
    }

    async def execute(self, memory_id: str, content: Optional[str] = None,
                      importance: Optional[float] = None,
                      category: Optional[str] = None, **kwargs) -> str:
        from core.memory import MemoryManager
        mm: MemoryManager = self._memory_manager
        success = await mm.update(
            memory_id=memory_id,
            content=content,
            importance=importance,
            category=category,
        )
        if success:
            return f"记忆 [{memory_id[:8]}...] 已更新。"
        return f"更新失败，记忆 [{memory_id[:8]}...] 可能不存在。"


class MemoryDeleteSkill(SkillBase):
    """删除过时记忆"""

    name: ClassVar[str] = "memory_delete"
    description: ClassVar[str] = (
        "从长期记忆中删除不再需要的条目。适用于：删除过时信息、"
        "移除错误记录、清理不需要的记忆等。请谨慎使用。"
    )
    parameters: ClassVar[dict] = {
        "type": "object",
        "properties": {
            "memory_id": {
                "type": "string",
                "description": "要删除的记忆ID",
            },
        },
        "required": ["memory_id"],
    }

    async def execute(self, memory_id: str, **kwargs) -> str:
        from core.memory import MemoryManager
        mm: MemoryManager = self._memory_manager
        success = await mm.delete(memory_id=memory_id)
        if success:
            return f"记忆 [{memory_id[:8]}...] 已删除。"
        return f"删除失败，记忆 [{memory_id[:8]}...] 可能不存在。"


class MemoryLoadContextSkill(SkillBase):
    """加载项目跨会话上下文"""

    name: ClassVar[str] = "memory_update_working"
    description: ClassVar[str] = (
        "加载指定项目的历史记忆到当前工作记忆中，并更新工作记忆的核心内存块。"
        "适用于：开始处理项目时加载上下文、更新项目状态描述、"
        "设置当前任务目标、记录用户偏好等。"
    )
    parameters: ClassVar[dict] = {
        "type": "object",
        "properties": {
            "project_id": {
                "type": "string",
                "description": "项目ID，用于加载关联的历史记忆",
            },
            "block_name": {
                "type": "string",
                "description": "要更新的工作记忆块名称: agent_identity, user_preference, project_state, current_task 或自定义名称",
            },
            "content": {
                "type": "string",
                "description": "工作记忆块的新内容",
            },
        },
        "required": ["block_name", "content"],
    }

    async def execute(self, block_name: str, content: str,
                      project_id: Optional[str] = None, **kwargs) -> str:
        from core.memory import MemoryManager
        mm: MemoryManager = self._memory_manager

        # 如果指定了 project_id，先加载项目上下文
        project_context = ""
        if project_id:
            project_context = await mm.load_project_context(project_id)
            # 同时更新 project_state 工作记忆
            mm.update_working_memory("project_state", f"项目ID: {project_id}")

        # 更新工作记忆块
        success = mm.update_working_memory(block_name, content)

        result_parts = []
        if success:
            result_parts.append(f"工作记忆 [{block_name}] 已更新。")
        else:
            result_parts.append(f"工作记忆 [{block_name}] 不存在，已自动创建。")
            mm.working.add_block(block_name, content)

        if project_context:
            result_parts.append(f"\n项目 [{project_id}] 历史记忆已加载。")

        return "\n".join(result_parts)


def register_memory_skills(memory_manager) -> list[SkillBase]:
    """注册所有记忆工具 Skill，并注入 MemoryManager 实例

    Args:
        memory_manager: MemoryManager 实例

    Returns:
        注册的 Skill 实例列表
    """
    skills = [
        MemoryStoreSkill(),
        MemorySearchSkill(),
        MemoryUpdateSkill(),
        MemoryDeleteSkill(),
        MemoryLoadContextSkill(),
    ]
    # 注入 MemoryManager 引用
    for skill in skills:
        skill._memory_manager = memory_manager
    return skills
