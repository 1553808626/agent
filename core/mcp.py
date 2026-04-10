"""MCP协议接入 - Model Context Protocol客户端"""
import json
import logging
from typing import Any, Optional

import httpx

logger = logging.getLogger(__name__)


class MCPClient:
    """MCP客户端，支持 stdio 和 SSE 两种传输方式"""

    def __init__(self):
        self._servers: dict[str, dict] = {}
        self._tools: dict[str, dict] = {}  # tool_name -> {server, tool_info}

    async def connect_stdio(self, name: str, command: str, args: list[str], env: Optional[dict] = None):
        """连接 stdio 类型的 MCP 服务器（通过子进程）"""
        self._servers[name] = {
            "transport": "stdio",
            "command": command,
            "args": args,
            "env": env,
            "process": None,
        }
        logger.info(f"MCP 服务器 [{name}] 已注册 (stdio): {command} {' '.join(args)}")

    async def connect_sse(self, name: str, url: str):
        """连接 SSE 类型的 MCP 服务器"""
        self._servers[name] = {
            "transport": "sse",
            "url": url,
        }
        logger.info(f"MCP 服务器 [{name}] 已注册 (sse): {url}")
        # 尝试获取工具列表
        await self._discover_tools(name)

    async def _discover_tools(self, server_name: str):
        """从 MCP 服务器发现可用工具"""
        server = self._servers.get(server_name)
        if not server:
            return

        try:
            if server["transport"] == "sse":
                tools = await self._sse_list_tools(server["url"])
                for tool in tools:
                    tool_name = f"mcp_{server_name}_{tool['name']}"
                    self._tools[tool_name] = {
                        "server": server_name,
                        "original_name": tool["name"],
                        "tool_info": tool,
                    }
                    logger.info(f"发现 MCP 工具: {tool_name}")
        except Exception as e:
            logger.warning(f"从 MCP 服务器 [{server_name}] 发现工具失败: {e}")

    async def _sse_list_tools(self, url: str) -> list[dict]:
        """通过 SSE 端点列出工具"""
        # MCP SSE 协议: GET /sse 获取事件流，POST /messages 发送请求
        # 这里使用简化的 HTTP 方式发现工具
        async with httpx.AsyncClient(timeout=30) as client:
            # 尝试标准 MCP 端点
            try:
                resp = await client.post(
                    url.replace("/sse", "/messages"),
                    json={
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/list",
                        "params": {},
                    },
                )
                if resp.status_code == 200:
                    result = resp.json()
                    return result.get("result", {}).get("tools", [])
            except Exception:
                pass
        return []

    async def call_tool(self, tool_name: str, arguments: dict) -> str:
        """调用 MCP 工具"""
        tool_info = self._tools.get(tool_name)
        if not tool_info:
            return f"错误: MCP 工具 '{tool_name}' 不存在"

        server_name = tool_info["server"]
        server = self._servers.get(server_name)
        if not server:
            return f"错误: MCP 服务器 '{server_name}' 未连接"

        try:
            if server["transport"] == "sse":
                return await self._sse_call_tool(server["url"], tool_info["original_name"], arguments)
            else:
                return f"错误: stdio 传输暂未实现，请使用 SSE"
        except Exception as e:
            logger.error(f"MCP 工具调用失败 [{tool_name}]: {e}")
            return f"MCP 工具调用错误: {e}"

    async def _sse_call_tool(self, url: str, tool_name: str, arguments: dict) -> str:
        """通过 SSE 调用工具"""
        async with httpx.AsyncClient(timeout=60) as client:
            resp = await client.post(
                url.replace("/sse", "/messages"),
                json={
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": {
                        "name": tool_name,
                        "arguments": arguments,
                    },
                },
            )
            resp.raise_for_status()
            result = resp.json()
            content = result.get("result", {}).get("content", [])
            if content:
                return "\n".join(
                    c.get("text", str(c)) for c in content if isinstance(c, dict)
                )
            return json.dumps(result.get("result", {}), ensure_ascii=False)

    def get_tools_schema(self) -> list[dict]:
        """生成 OpenAI function calling 格式的工具列表"""
        tools = []
        for tool_name, info in self._tools.items():
            tool = info["tool_info"]
            tools.append(
                {
                    "type": "function",
                    "function": {
                        "name": tool_name,
                        "description": f"[MCP:{info['server']}] {tool.get('description', '')}",
                        "parameters": tool.get("inputSchema", {
                            "type": "object",
                            "properties": {},
                        }),
                    },
                }
            )
        return tools

    def list_tools(self) -> list[dict]:
        """列出所有已发现的 MCP 工具"""
        return [
            {
                "name": name,
                "server": info["server"],
                "original_name": info["original_name"],
                "description": info["tool_info"].get("description", ""),
            }
            for name, info in self._tools.items()
        ]

    async def disconnect(self, server_name: str):
        """断开 MCP 服务器"""
        server = self._servers.pop(server_name, None)
        if server and server.get("process"):
            server["process"].terminate()
        # 移除该服务器的工具
        to_remove = [n for n, i in self._tools.items() if i["server"] == server_name]
        for n in to_remove:
            del self._tools[n]
        logger.info(f"MCP 服务器 [{server_name}] 已断开")

    async def disconnect_all(self):
        """断开所有 MCP 服务器"""
        for name in list(self._servers.keys()):
            await self.disconnect(name)
