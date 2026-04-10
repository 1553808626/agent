"""Skill基类"""
from typing import ClassVar

from pydantic import BaseModel


class SkillBase(BaseModel):
    """所有Skill的基类

    子类通过 ClassVar 类属性定义 name / description / parameters，
    这些不是 Pydantic 字段，不会参与序列化。
    """

    model_config = {"arbitrary_types_allowed": True}

    name: ClassVar[str] = ""
    description: ClassVar[str] = ""
    parameters: ClassVar[dict] = {}

    async def execute(self, **kwargs) -> str:
        raise NotImplementedError

    @classmethod
    def get_name(cls) -> str:
        return cls.name

    @classmethod
    def get_description(cls) -> str:
        return cls.description

    @classmethod
    def get_parameters(cls) -> dict:
        return cls.parameters
