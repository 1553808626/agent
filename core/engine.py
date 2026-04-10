"""Agent核心引擎 - ReAct循环与工具调用，集成记忆系统"""
import json
import logging
from typing import AsyncIterator, Optional

from core.context import ContextManager, Message
from core.llm_client import LLMClient
from core.memory.manager import MemoryManager
from core.mcp import MCPClient
from core.skills import SkillRegistry

logger = logging.getLogger(__name__)


class AgentEngine:
    """Agent核心引擎

    支持:
    - ReAct (Reasoning + Acting) 循环
    - Skill 工具调用
    - MCP 工具调用
    - 上下文管理
    - 流式/非流式输出
    - 记忆系统集成（工作记忆/情景记忆/语义记忆）
    """

    def __init__(
        self,
        llm: LLMClient,
        context: ContextManager,
        skills: SkillRegistry,
        mcp: MCPClient,
        max_iterations: int = 10,
        memory: Optional[MemoryManager] = None,
    ):
        self.llm = llm
        self.context = context
        self.skills = skills
        self.mcp = mcp
        self.max_iterations = max_iterations
        self.memory = memory

        # 设置截断回调：当对话被截断时自动归档
        if self.memory:
            self.context.set_on_trim_callback(self._on_history_trimmed)

    def _on_history_trimmed(self, session_id: str, trimmed_messages: list, project_id: Optional[str] = None):
        """对话历史被截断时的回调 - 保存到情景记忆"""
        if not self.memory:
            return
        try:
            # 保存被截断的消息到情景记忆
            self.memory.save_session_messages(
                session_id=session_id,
                messages=trimmed_messages,
                project_id=project_id,
            )
            # 提取截断对话的简要摘要信息用于语义记忆归档
            # （异步操作，这里只记录日志，实际归档在对话结束时做）
            logger.info(
                f"会话 [{session_id[:8]}...] 截断 {len(trimmed_messages)} 条消息已归档到情景记忆"
            )
        except Exception as e:
            logger.warning(f"截断归档失败: {e}")

    def _get_all_tools(self) -> list[dict]:
        """合并所有工具的 schema"""
        tools = []
        if self.skills._skills:
            tools.extend(self.skills.get_tools_schema())
        if self.mcp._tools:
            tools.extend(self.mcp.get_tools_schema())
        return tools

    async def run(
        self,
        session_id: str,
        user_input: str,
        temperature: Optional[float] = None,
        max_tokens: Optional[int] = None,
    ) -> dict:
        """运行Agent（非流式）

        Returns:
            {"response": str, "tool_calls": list, "iterations": int}
        """
        # 添加用户消息
        self.context.add_message(session_id, Message(role="user", content=user_input))

        tools = self._get_all_tools()
        all_tool_calls = []
        iterations = 0

        while iterations < self.max_iterations:
            iterations += 1
            messages = self.context.get_messages(session_id)

            # 调用LLM
            result = await self.llm.chat(
                messages=messages,
                temperature=temperature,
                max_tokens=max_tokens,
                tools=tools if tools else None,
            )

            content = result["content"]
            tool_calls = result.get("tool_calls")

            # 处理思考模式（Qwen3 的 /think 标签）
            content = self._process_thinking(content)

            if not tool_calls:
                # 没有工具调用，添加助手回复并结束
                self.context.add_message(
                    session_id, Message(role="assistant", content=content)
                )
                # 对话完成后保存到情景记忆
                await self._post_response(session_id)
                return {
                    "response": content,
                    "tool_calls": all_tool_calls,
                    "iterations": iterations,
                }

            # 有工具调用，执行工具
            assistant_msg = Message(
                role="assistant",
                content=content or "",
                tool_calls=[
                    {
                        "id": tc["id"],
                        "type": "function",
                        "function": {
                            "name": tc["function"]["name"],
                            "arguments": tc["function"]["arguments"],
                        },
                    }
                    for tc in tool_calls
                ],
            )
            self.context.add_message(session_id, assistant_msg)

            # 执行每个工具调用
            for tc in tool_calls:
                fn_name = tc["function"]["name"]
                fn_args_str = tc["function"]["arguments"]
                try:
                    fn_args = json.loads(fn_args_str) if isinstance(fn_args_str, str) else fn_args_str
                except json.JSONDecodeError:
                    fn_args = {}

                # 注入 session_id 到工具参数（记忆工具需要）
                tool_result = await self._execute_tool(fn_name, fn_args, session_id)
                all_tool_calls.append(
                    {
                        "name": fn_name,
                        "arguments": fn_args,
                        "result": tool_result,
                    }
                )

                # 将工具结果加入上下文
                self.context.add_message(
                    session_id,
                    Message(
                        role="tool",
                        content=tool_result,
                        tool_call_id=tc["id"],
                    ),
                )

        # 超过最大迭代次数
        await self._post_response(session_id)
        return {
            "response": content or "达到最大迭代次数，请简化您的问题。",
            "tool_calls": all_tool_calls,
            "iterations": iterations,
        }

    async def run_stream(
        self,
        session_id: str,
        user_input: str,
        temperature: Optional[float] = None,
        max_tokens: Optional[int] = None,
    ) -> AsyncIterator[dict]:
        """运行Agent（流式输出）

        Yields:
            {"type": "token"|"tool_call"|"tool_result"|"done", ...}
        """
        # 添加用户消息
        self.context.add_message(session_id, Message(role="user", content=user_input))

        tools = self._get_all_tools()

        # 流式模式：直接流式输出，暂不进行工具调用循环
        # 工具调用需要完整响应，流式模式仅用于最终文本输出
        messages = self.context.get_messages(session_id)

        # 先检查是否需要工具调用（非流式探测）
        probe = await self.llm.chat(
            messages=messages,
            temperature=temperature,
            max_tokens=max_tokens,
            tools=tools if tools else None,
        )

        if probe.get("tool_calls"):
            # 有工具调用，执行工具后再流式输出
            all_tool_calls = []
            content = probe["content"] or ""
            if content:
                self._process_thinking(content)

            assistant_msg = Message(
                role="assistant",
                content=content,
                tool_calls=[
                    {
                        "id": tc["id"],
                        "type": "function",
                        "function": {
                            "name": tc["function"]["name"],
                            "arguments": tc["function"]["arguments"],
                        },
                    }
                    for tc in probe["tool_calls"]
                ],
            )
            self.context.add_message(session_id, assistant_msg)

            for tc in probe["tool_calls"]:
                fn_name = tc["function"]["name"]
                fn_args_str = tc["function"]["arguments"]
                try:
                    fn_args = json.loads(fn_args_str) if isinstance(fn_args_str, str) else fn_args_str
                except json.JSONDecodeError:
                    fn_args = {}

                yield {
                    "type": "tool_call",
                    "name": fn_name,
                    "arguments": fn_args,
                }

                tool_result = await self._execute_tool(fn_name, fn_args, session_id)

                yield {"type": "tool_result", "name": fn_name, "result": tool_result}

                all_tool_calls.append(
                    {"name": fn_name, "arguments": fn_args, "result": tool_result}
                )
                self.context.add_message(
                    session_id,
                    Message(role="tool", content=tool_result, tool_call_id=tc["id"]),
                )

            # 工具调用完成，流式输出最终回答
            messages = self.context.get_messages(session_id)
            full_response = ""
            async for token in self.llm.chat_stream(
                messages=messages, temperature=temperature, max_tokens=max_tokens
            ):
                full_response += token
                yield {"type": "token", "content": token}

            self.context.add_message(
                session_id, Message(role="assistant", content=full_response)
            )
            await self._post_response(session_id)
            yield {"type": "done", "response": full_response, "tool_calls": all_tool_calls}
        else:
            # 无工具调用，直接流式输出
            full_response = ""
            async for token in self.llm.chat_stream(
                messages=messages, temperature=temperature, max_tokens=max_tokens
            ):
                full_response += token
                yield {"type": "token", "content": token}

            full_response = self._process_thinking(full_response)
            self.context.add_message(
                session_id, Message(role="assistant", content=full_response)
            )
            await self._post_response(session_id)
            yield {"type": "done", "response": full_response, "tool_calls": []}

    async def _execute_tool(self, name: str, arguments: dict, session_id: str = "") -> str:
        """执行工具（Skill 或 MCP），记忆工具注入 session_id"""
        # 先尝试 Skill
        if self.skills.get(name):
            # 为记忆工具注入 _session_id
            if name.startswith("memory_"):
                arguments["_session_id"] = session_id
            return await self.skills.execute_skill(name, **arguments)

        # 再尝试 MCP
        if name.startswith("mcp_") or name in self.mcp._tools:
            return await self.mcp.call_tool(name, arguments)

        return f"错误: 工具 '{name}' 不存在"

    async def _post_response(self, session_id: str):
        """对话完成后的后处理 - 保存到情景记忆"""
        if not self.memory:
            return
        try:
            session = self.context._sessions.get(session_id)
            if session:
                project_id = session.get("project_id")
                messages = session["messages"]
                if messages:
                    self.memory.save_session_messages(
                        session_id=session_id,
                        messages=messages,
                        project_id=project_id,
                    )
        except Exception as e:
            logger.warning(f"后处理保存情景记忆失败: {e}")

    def _process_thinking(self, content: str) -> str:
        """处理Qwen3思考模式的 /think 标签"""
        if "</think" in content:
            # 移除 <think...</think 部分
            idx = content.find("</think")
            end = content.find(">", idx)
            if end != -1:
                content = content[end + 1:].strip()
        return content
