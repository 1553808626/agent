"""工作记忆 - 核心内存块，始终保持在上下文窗口内

参考 MemGPT 的 Core Memory 设计，工作记忆由可编辑的 key-value 内存块组成，
始终注入到系统提示词中，确保 Agent 在每次推理时都能访问关键信息。
"""
import logging
from typing import Optional

from pydantic import BaseModel, Field

logger = logging.getLogger(__name__)


class MemoryBlock(BaseModel):
    """核心内存块"""
    name: str = Field(..., description="内存块名称，如 'user_preference', 'project_state'")
    content: str = Field("", description="内存块内容")
    category: str = Field("general", description="分类标签")


class WorkingMemory:
    """工作记忆管理器

    核心内存块始终保持在 LLM 上下文窗口内，存储：
    - 用户偏好和身份信息
    - 当前项目状态和任务目标
    - 关键决策和架构设计
    - Agent 自身身份描述
    """

    def __init__(self):
        self._blocks: dict[str, MemoryBlock] = {}
        # 默认核心内存块
        self._init_default_blocks()

    def _init_default_blocks(self):
        """初始化默认的核心内存块"""
        self.add_block("agent_identity", "我是一个智能助手，能够记住用户偏好和项目状态。", "identity")
        self.add_block("user_preference", "", "preference")
        self.add_block("project_state", "", "project")
        self.add_block("current_task", "", "task")

    def add_block(self, name: str, content: str = "", category: str = "general") -> MemoryBlock:
        """添加一个核心内存块"""
        block = MemoryBlock(name=name, content=content, category=category)
        self._blocks[name] = block
        logger.debug(f"工作记忆: 添加内存块 [{name}]")
        return block

    def update_block(self, name: str, content: str) -> bool:
        """更新核心内存块内容"""
        if name not in self._blocks:
            logger.warning(f"工作记忆: 内存块 [{name}] 不存在")
            return False
        self._blocks[name].content = content
        logger.debug(f"工作记忆: 更新内存块 [{name}]")
        return True

    def delete_block(self, name: str) -> bool:
        """删除核心内存块"""
        if name not in self._blocks:
            return False
        del self._blocks[name]
        logger.debug(f"工作记忆: 删除内存块 [{name}]")
        return True

    def get_block(self, name: str) -> Optional[MemoryBlock]:
        """获取指定内存块"""
        return self._blocks.get(name)

    def get_all_blocks(self) -> list[MemoryBlock]:
        """获取所有内存块"""
        return list(self._blocks.values())

    def list_blocks(self) -> list[dict]:
        """列出所有内存块信息"""
        return [
            {"name": b.name, "content": b.content, "category": b.category}
            for b in self._blocks.values()
        ]

    def render(self) -> str:
        """渲染为文本片段，用于注入系统提示词"""
        parts = ["\n\n## 核心记忆（工作记忆）"]
        has_content = False
        for block in self._blocks.values():
            if block.content:
                has_content = True
                parts.append(f"\n### {block.name}")
                parts.append(block.content)

        if not has_content:
            return ""

        parts.append("\n（你可以通过 memory_update 工具更新这些记忆）")
        return "\n".join(parts)

    def clear(self):
        """清空所有内存块（保留默认）"""
        self._blocks.clear()
        self._init_default_blocks()

    def to_dict(self) -> dict:
        """序列化为字典"""
        return {name: block.model_dump() for name, block in self._blocks.items()}

    def from_dict(self, data: dict):
        """从字典恢复"""
        self._blocks.clear()
        for name, block_data in data.items():
            self._blocks[name] = MemoryBlock(**block_data)
