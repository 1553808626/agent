"""代码执行技能 - 示例Skill"""
from typing import ClassVar

from skills.base import SkillBase


class CodeRunnerSkill(SkillBase):
    name: ClassVar[str] = "code_runner"
    description: ClassVar[str] = "执行Python代码片段并返回输出结果"
    parameters: ClassVar[dict] = {
        "type": "object",
        "properties": {
            "code": {
                "type": "string",
                "description": "要执行的Python代码"
            }
        },
        "required": ["code"]
    }

    async def execute(self, code: str, **kwargs) -> str:
        """在受限环境中执行Python代码"""
        import io
        import sys

        old_stdout = sys.stdout
        sys.stdout = buffer = io.StringIO()

        restricted_globals = {
            "__builtins__": {
                "print": print, "range": range, "len": len,
                "int": int, "float": float, "str": str,
                "list": list, "dict": dict, "tuple": tuple,
                "set": set, "bool": bool, "abs": abs,
                "sum": sum, "min": min, "max": max,
                "sorted": sorted, "enumerate": enumerate,
                "zip": zip, "map": map, "filter": filter,
                "round": round, "type": type, "isinstance": isinstance,
            }
        }

        try:
            exec(code, restricted_globals)
            output = buffer.getvalue()
            return output if output.strip() else "代码执行成功（无输出）"
        except Exception as e:
            return f"执行错误: {type(e).__name__}: {e}"
        finally:
            sys.stdout = old_stdout
