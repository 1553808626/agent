"""Skill插件系统 - 注册中心与自动加载"""
import importlib
import logging
import os
import sys
from typing import Optional

from skills.base import SkillBase

logger = logging.getLogger(__name__)


class SkillRegistry:
    """技能注册中心"""

    def __init__(self):
        self._skills: dict[str, SkillBase] = {}

    def register(self, skill: SkillBase):
        """注册一个技能"""
        name = skill.get_name()
        self._skills[name] = skill
        logger.info(f"注册技能: {name} - {skill.get_description()}")

    def unregister(self, name: str):
        """注销技能"""
        self._skills.pop(name, None)

    def get(self, name: str) -> Optional[SkillBase]:
        """获取技能"""
        return self._skills.get(name)

    def list_skills(self) -> list[dict]:
        """列出所有技能"""
        return [
            {
                "name": s.get_name(),
                "description": s.get_description(),
                "parameters": s.get_parameters(),
            }
            for s in self._skills.values()
        ]

    def get_tools_schema(self) -> list[dict]:
        """生成 OpenAI function calling 格式的工具列表"""
        return [
            {
                "type": "function",
                "function": {
                    "name": s.get_name(),
                    "description": s.get_description(),
                    "parameters": s.get_parameters(),
                },
            }
            for s in self._skills.values()
        ]

    async def execute_skill(self, name: str, **kwargs) -> str:
        """执行指定技能"""
        skill = self._skills.get(name)
        if not skill:
            return f"错误: 技能 '{name}' 不存在"
        try:
            return await skill.execute(**kwargs)
        except Exception as e:
            logger.error(f"技能 '{name}' 执行失败: {e}")
            return f"技能执行错误: {e}"

    def load_from_directory(self, skills_dir: str):
        """从目录自动加载所有技能"""
        if not os.path.isdir(skills_dir):
            logger.warning(f"技能目录不存在: {skills_dir}")
            return

        # 确保项目根目录在 sys.path 中（skills_dir 的父目录）
        project_root = os.path.dirname(skills_dir)
        if project_root not in sys.path:
            sys.path.insert(0, project_root)

        for item in os.listdir(skills_dir):
            skill_path = os.path.join(skills_dir, item)
            if os.path.isdir(skill_path) and os.path.exists(
                os.path.join(skill_path, "__init__.py")
            ):
                try:
                    # 动态导入技能模块
                    module_name = f"skills.{item}"
                    module = importlib.import_module(module_name)
                    # 查找 SkillBase 子类
                    for attr_name in dir(module):
                        attr = getattr(module, attr_name)
                        if (
                            isinstance(attr, type)
                            and issubclass(attr, SkillBase)
                            and attr is not SkillBase
                            and attr.get_name()
                        ):
                            self.register(attr())
                except Exception as e:
                    logger.error(f"加载技能 '{item}' 失败: {e}")
