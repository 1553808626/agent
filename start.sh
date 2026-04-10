#!/bin/bash
# Agent服务启动脚本

set -e

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
cd "$SCRIPT_DIR"

echo "=========================================="
echo "  Agent 服务启动"
echo "=========================================="

# 检查依赖
if ! python3 -c "import fastapi" 2>/dev/null; then
    echo "安装依赖..."
    pip install -r requirements.txt -q
fi

# 启动服务
echo "启动Agent服务..."
python3 main.py
