"""计算器技能 - 示例Skill"""
import math
from typing import ClassVar

from skills.base import SkillBase


class CalculatorSkill(SkillBase):
    name: ClassVar[str] = "calculator"
    description: ClassVar[str] = "执行数学计算，支持基本运算和常用数学函数"
    parameters: ClassVar[dict] = {
        "type": "object",
        "properties": {
            "expression": {
                "type": "string",
                "description": "数学表达式，如 '2+3*4' 或 'sqrt(16)'"
            }
        },
        "required": ["expression"]
    }

    # 允许的安全函数
    SAFE_FUNCTIONS: ClassVar[dict] = {
        "abs": abs, "round": round, "min": min, "max": max,
        "sqrt": math.sqrt, "pow": pow, "log": math.log,
        "log10": math.log10, "sin": math.sin, "cos": math.cos,
        "tan": math.tan, "pi": math.pi, "e": math.e,
        "ceil": math.ceil, "floor": math.floor,
    }

    async def execute(self, expression: str, **kwargs) -> str:
        """安全地计算数学表达式"""
        try:
            result = eval(expression, {"__builtins__": {}}, self.SAFE_FUNCTIONS)
            return str(result)
        except Exception as e:
            return f"计算错误: {e}"
