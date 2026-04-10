"""API路由 - 对话接口与记忆管理"""
import json
import logging
from typing import Optional

from fastapi import APIRouter, HTTPException
from pydantic import BaseModel, Field
from sse_starlette.sse import EventSourceResponse

logger = logging.getLogger(__name__)
router = APIRouter()


# ===== 请求/响应模型 =====

class ChatRequest(BaseModel):
    message: str = Field(..., description="用户消息")
    session_id: Optional[str] = Field(None, description="会话ID，不传则创建新会话")
    system_prompt: Optional[str] = Field(None, description="自定义系统提示词")
    project_id: Optional[str] = Field(None, description="项目ID，用于关联记忆")
    temperature: Optional[float] = Field(None, description="温度参数")
    max_tokens: Optional[int] = Field(None, description="最大生成token数")
    stream: bool = Field(False, description="是否流式输出")


class ChatResponse(BaseModel):
    session_id: str
    response: str
    tool_calls: list = []
    iterations: int = 0


class SessionCreateRequest(BaseModel):
    session_id: Optional[str] = None
    system_prompt: Optional[str] = None
    project_id: Optional[str] = Field(None, description="关联项目ID")


class SystemPromptUpdateRequest(BaseModel):
    system_prompt: str


class MCPConnectSSERequest(BaseModel):
    name: str
    url: str


class MemoryStoreRequest(BaseModel):
    content: str = Field(..., description="记忆内容")
    category: str = Field("general", description="分类: decision|architecture|preference|task|general")
    importance: float = Field(0.5, description="重要性 0.0~1.0")
    project_id: Optional[str] = Field(None, description="关联项目ID")
    session_id: Optional[str] = Field(None, description="关联会话ID")


class MemorySearchRequest(BaseModel):
    query: str = Field(..., description="搜索查询")
    top_k: int = Field(5, description="返回结果数量")
    project_id: Optional[str] = Field(None, description="限定项目ID")
    category: Optional[str] = Field(None, description="限定分类")


class MemoryUpdateRequest(BaseModel):
    content: Optional[str] = None
    importance: Optional[float] = None
    category: Optional[str] = None


# ===== 路由 =====

@router.post("/chat", response_model=ChatResponse)
async def chat(req: ChatRequest):
    """非流式对话"""
    engine = router.app.state.engine

    # 获取或创建会话
    session_id = engine.context.get_or_create_session(
        req.session_id, req.system_prompt, project_id=req.project_id
    )

    try:
        result = await engine.run(
            session_id=session_id,
            user_input=req.message,
            temperature=req.temperature,
            max_tokens=req.max_tokens,
        )
        return ChatResponse(session_id=session_id, **result)
    except Exception as e:
        logger.error(f"对话失败: {e}", exc_info=True)
        raise HTTPException(status_code=500, detail=str(e))


@router.post("/chat/stream")
async def chat_stream(req: ChatRequest):
    """流式对话 (SSE)"""
    engine = router.app.state.engine

    session_id = engine.context.get_or_create_session(
        req.session_id, req.system_prompt, project_id=req.project_id
    )

    async def event_generator():
        try:
            async for chunk in engine.run_stream(
                session_id=session_id,
                user_input=req.message,
                temperature=req.temperature,
                max_tokens=req.max_tokens,
            ):
                yield {"event": chunk["type"], "data": json.dumps(chunk, ensure_ascii=False)}
        except Exception as e:
            logger.error(f"流式对话失败: {e}", exc_info=True)
            yield {"event": "error", "data": json.dumps({"error": str(e)})}

    return EventSourceResponse(event_generator())


# ===== 会话管理 =====

@router.post("/sessions")
async def create_session(req: SessionCreateRequest):
    """创建新会话"""
    engine = router.app.state.engine
    session_id = engine.context.create_session(
        req.session_id, req.system_prompt, project_id=req.project_id
    )
    return {"session_id": session_id}


@router.get("/sessions")
async def list_sessions():
    """列出所有会话"""
    engine = router.app.state.engine
    sessions = []
    for sid in engine.context.list_sessions():
        try:
            info = engine.context.get_session_info(sid)
            sessions.append(info)
        except KeyError:
            sessions.append({"session_id": sid})
    return {"sessions": sessions}


@router.get("/sessions/{session_id}")
async def get_session(session_id: str):
    """获取会话信息"""
    engine = router.app.state.engine
    try:
        history = engine.context.get_history(session_id)
        system_prompt = engine.context.get_system_prompt(session_id)
        project_id = engine.context.get_project_id(session_id)
        return {
            "session_id": session_id,
            "project_id": project_id,
            "system_prompt": system_prompt,
            "history": history,
        }
    except KeyError:
        raise HTTPException(status_code=404, detail="会话不存在")


@router.delete("/sessions/{session_id}")
async def delete_session(session_id: str):
    """删除会话"""
    engine = router.app.state.engine
    engine.context.delete_session(session_id)
    return {"message": "会话已删除"}


@router.put("/sessions/{session_id}/system-prompt")
async def update_system_prompt(session_id: str, req: SystemPromptUpdateRequest):
    """更新系统提示词"""
    engine = router.app.state.engine
    try:
        engine.context.set_system_prompt(session_id, req.system_prompt)
        return {"message": "系统提示词已更新"}
    except KeyError:
        raise HTTPException(status_code=404, detail="会话不存在")


@router.delete("/sessions/{session_id}/history")
async def clear_history(session_id: str):
    """清空会话历史"""
    engine = router.app.state.engine
    try:
        engine.context.clear_history(session_id)
        return {"message": "历史已清空"}
    except KeyError:
        raise HTTPException(status_code=404, detail="会话不存在")


# ===== 技能管理 =====

@router.get("/skills")
async def list_skills():
    """列出所有可用技能"""
    engine = router.app.state.engine
    return {"skills": engine.skills.list_skills()}


# ===== MCP管理 =====

@router.get("/mcp/tools")
async def list_mcp_tools():
    """列出所有MCP工具"""
    engine = router.app.state.engine
    return {"tools": engine.mcp.list_tools()}


@router.post("/mcp/connect/sse")
async def mcp_connect_sse(req: MCPConnectSSERequest):
    """连接SSE类型的MCP服务器"""
    engine = router.app.state.engine
    await engine.mcp.connect_sse(req.name, req.url)
    return {"message": f"MCP服务器 [{req.name}] 已连接", "tools": engine.mcp.list_tools()}


@router.delete("/mcp/disconnect/{name}")
async def mcp_disconnect(name: str):
    """断开MCP服务器"""
    engine = router.app.state.engine
    await engine.mcp.disconnect(name)
    return {"message": f"MCP服务器 [{name}] 已断开"}


# ===== 记忆管理 =====

@router.post("/memory")
async def store_memory(req: MemoryStoreRequest):
    """手动存储记忆"""
    memory = router.app.state.memory
    if not memory:
        raise HTTPException(status_code=503, detail="记忆系统未启用")
    try:
        memory_id = await memory.store(
            content=req.content,
            category=req.category,
            project_id=req.project_id,
            session_id=req.session_id,
            importance=req.importance,
        )
        return {"memory_id": memory_id, "message": "记忆已存储"}
    except Exception as e:
        logger.error(f"存储记忆失败: {e}", exc_info=True)
        raise HTTPException(status_code=500, detail=str(e))


@router.post("/memory/search")
async def search_memory(req: MemorySearchRequest):
    """检索记忆"""
    memory = router.app.state.memory
    if not memory:
        raise HTTPException(status_code=503, detail="记忆系统未启用")
    try:
        results = await memory.search(
            query=req.query,
            top_k=req.top_k,
            project_id=req.project_id,
            category=req.category,
        )
        return {
            "results": [
                {
                    "id": item.id,
                    "content": item.content,
                    "category": item.category,
                    "project_id": item.project_id,
                    "importance": item.importance,
                    "created_at": item.created_at,
                    "score": item.score,
                }
                for item in results
            ],
            "total": len(results),
        }
    except Exception as e:
        logger.error(f"检索记忆失败: {e}", exc_info=True)
        raise HTTPException(status_code=500, detail=str(e))


@router.get("/memory/{memory_id}")
async def get_memory(memory_id: str):
    """获取单条记忆"""
    memory = router.app.state.memory
    if not memory:
        raise HTTPException(status_code=503, detail="记忆系统未启用")
    try:
        item = await memory.get(memory_id)
        if not item:
            raise HTTPException(status_code=404, detail="记忆不存在")
        return {
            "id": item.id,
            "content": item.content,
            "category": item.category,
            "project_id": item.project_id,
            "importance": item.importance,
            "created_at": item.created_at,
            "accessed_count": item.accessed_count,
        }
    except HTTPException:
        raise
    except Exception as e:
        logger.error(f"获取记忆失败: {e}", exc_info=True)
        raise HTTPException(status_code=500, detail=str(e))


@router.put("/memory/{memory_id}")
async def update_memory(memory_id: str, req: MemoryUpdateRequest):
    """更新记忆"""
    memory = router.app.state.memory
    if not memory:
        raise HTTPException(status_code=503, detail="记忆系统未启用")
    try:
        success = await memory.update(
            memory_id=memory_id,
            content=req.content,
            importance=req.importance,
            category=req.category,
        )
        if not success:
            raise HTTPException(status_code=404, detail="记忆不存在")
        return {"message": "记忆已更新"}
    except HTTPException:
        raise
    except Exception as e:
        logger.error(f"更新记忆失败: {e}", exc_info=True)
        raise HTTPException(status_code=500, detail=str(e))


@router.delete("/memory/{memory_id}")
async def delete_memory(memory_id: str):
    """删除记忆"""
    memory = router.app.state.memory
    if not memory:
        raise HTTPException(status_code=503, detail="记忆系统未启用")
    try:
        success = await memory.delete(memory_id)
        if not success:
            raise HTTPException(status_code=404, detail="记忆不存在")
        return {"message": "记忆已删除"}
    except HTTPException:
        raise
    except Exception as e:
        logger.error(f"删除记忆失败: {e}", exc_info=True)
        raise HTTPException(status_code=500, detail=str(e))


@router.get("/memory/project/{project_id}")
async def get_project_memory(project_id: str, limit: int = 50):
    """获取项目关联的所有记忆"""
    memory = router.app.state.memory
    if not memory:
        raise HTTPException(status_code=503, detail="记忆系统未启用")
    try:
        items = await memory.semantic.get_by_project(project_id, limit=limit)
        return {
            "project_id": project_id,
            "memories": [
                {
                    "id": item.id,
                    "content": item.content,
                    "category": item.category,
                    "importance": item.importance,
                    "created_at": item.created_at,
                }
                for item in items
            ],
            "total": len(items),
        }
    except Exception as e:
        logger.error(f"获取项目记忆失败: {e}", exc_info=True)
        raise HTTPException(status_code=500, detail=str(e))


@router.get("/memory/stats")
async def memory_stats():
    """获取记忆系统统计"""
    memory = router.app.state.memory
    if not memory:
        return {"enabled": False}
    try:
        stats = await memory.get_stats()
        return stats
    except Exception as e:
        logger.error(f"获取记忆统计失败: {e}", exc_info=True)
        raise HTTPException(status_code=500, detail=str(e))


# ===== 模型信息 =====

@router.get("/models")
async def list_models():
    """列出可用模型"""
    engine = router.app.state.engine
    try:
        models = await engine.llm.list_models()
        return {"models": models}
    except Exception as e:
        raise HTTPException(status_code=500, detail=str(e))


# ===== 健康检查 =====

@router.get("/health")
async def health():
    return {"status": "ok"}
