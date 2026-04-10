"""LLM客户端 - 兼容OpenAI API的本地模型调用"""
import json
import logging
from typing import AsyncIterator, Optional

import httpx

logger = logging.getLogger(__name__)


class LLMClient:
    """本地模型客户端，兼容 vLLM / Ollama 等 OpenAI API 格式"""

    def __init__(
        self,
        api_base: str = "http://localhost:8000/v1",
        model_name: str = "./models/qwen/Qwen3-14B-AWQ",
        default_temperature: float = 0.7,
        default_max_tokens: int = 2048,
        timeout: int = 120,
    ):
        self.api_base = api_base.rstrip("/")
        self.model_name = model_name
        self.default_temperature = default_temperature
        self.default_max_tokens = default_max_tokens
        self.timeout = timeout

    async def chat(
        self,
        messages: list[dict],
        temperature: Optional[float] = None,
        max_tokens: Optional[int] = None,
        tools: Optional[list[dict]] = None,
    ) -> dict:
        """非流式对话

        Returns:
            {"content": str, "tool_calls": list | None}
        """
        payload = {
            "model": self.model_name,
            "messages": messages,
            "temperature": temperature or self.default_temperature,
            "max_tokens": max_tokens or self.default_max_tokens,
        }
        if tools:
            payload["tools"] = tools
            payload["tool_choice"] = "auto"

        async with httpx.AsyncClient(timeout=self.timeout) as client:
            resp = await client.post(
                f"{self.api_base}/chat/completions", json=payload
            )
            resp.raise_for_status()
            result = resp.json()

        if "choices" not in result:
            raise ValueError(f"LLM 响应异常: {result}")

        choice = result["choices"][0]
        message = choice["message"]

        return {
            "content": message.get("content", "") or "",
            "tool_calls": message.get("tool_calls"),
        }

    async def chat_stream(
        self,
        messages: list[dict],
        temperature: Optional[float] = None,
        max_tokens: Optional[int] = None,
    ) -> AsyncIterator[str]:
        """流式对话，逐token返回"""
        payload = {
            "model": self.model_name,
            "messages": messages,
            "temperature": temperature or self.default_temperature,
            "max_tokens": max_tokens or self.default_max_tokens,
            "stream": True,
        }

        async with httpx.AsyncClient(timeout=self.timeout) as client:
            async with client.stream(
                "POST", f"{self.api_base}/chat/completions", json=payload
            ) as resp:
                resp.raise_for_status()
                async for line in resp.aiter_lines():
                    if not line:
                        continue
                    if line.startswith("data: "):
                        data = line[6:]
                        if data == "[DONE]":
                            break
                        try:
                            chunk = json.loads(data)
                            delta = chunk["choices"][0].get("delta", {})
                            content = delta.get("content", "")
                            if content:
                                yield content
                        except (json.JSONDecodeError, KeyError, IndexError):
                            continue

    async def list_models(self) -> list[dict]:
        """列出可用模型"""
        async with httpx.AsyncClient(timeout=30) as client:
            resp = await client.get(f"{self.api_base}/models")
            resp.raise_for_status()
            return resp.json().get("data", [])
