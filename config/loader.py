"""配置加载"""
import os
from typing import Any

import yaml


def load_config(config_path: str | None = None) -> dict[str, Any]:
    """加载配置文件"""
    if config_path is None:
        config_path = os.path.join(
            os.path.dirname(os.path.dirname(__file__)), "config", "settings.yaml"
        )

    if os.path.exists(config_path):
        with open(config_path, "r", encoding="utf-8") as f:
            return yaml.safe_load(f) or {}

    return get_default_config()


def get_default_config() -> dict[str, Any]:
    """默认配置"""
    return {
        "server": {
            "host": "0.0.0.0",
            "port": 9000,
            "workers": 4,
            "cors_origins": ["*"],
        },
        "llm": {
            "api_base": "http://localhost:8000/v1",
            "model_name": "./models/qwen/Qwen3-14B-AWQ",
            "default_temperature": 0.7,
            "default_max_tokens": 2048,
            "timeout": 120,
        },
        "context": {
            "max_history_turns": 20,
            "max_context_tokens": 8192,
            "system_prompt": "你是一个智能助手，能够使用工具来帮助用户解决问题。",
        },
        "agent": {
            "max_iterations": 10,
            "thinking_enabled": True,
        },
        "mcp": {
            "enabled": True,
            "servers": [],
        },
        "skills": {
            "enabled": True,
            "auto_load": True,
        },
    }
