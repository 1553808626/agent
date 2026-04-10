"""混合检索器 - 多信号加权排序

综合语义相似度、时间衰减、重要性、访问频率四个信号，
对检索结果进行加权排序，提升记忆召回质量。
"""
import logging
import math
import time
from typing import Optional

from core.memory.semantic_memory import MemoryItem

logger = logging.getLogger(__name__)


class HybridRetriever:
    """混合检索器

    多信号加权公式：
    score = w_relevance * similarity
          + w_recency * recency_score
          + w_importance * importance
          + w_frequency * frequency_score

    默认权重：relevance=0.5, recency=0.2, importance=0.2, frequency=0.1
    """

    def __init__(
        self,
        weights: Optional[dict[str, float]] = None,
        recency_lambda: float = 0.1,
        recency_half_life_days: float = 30.0,
    ):
        self.weights = weights or {
            "relevance": 0.5,
            "recency": 0.2,
            "importance": 0.2,
            "frequency": 0.1,
        }
        self.recency_lambda = recency_lambda
        self.recency_half_life_days = recency_half_life_days

    def _recency_score(self, created_at: float) -> float:
        """计算时间衰减分数

        使用指数衰减：score = exp(-lambda * days)
        - 刚创建的记忆分数接近 1.0
        - 30天前的记忆分数约 0.5（默认半衰期）
        """
        if created_at <= 0:
            return 0.0
        days_since = (time.time() - created_at) / 86400.0
        return math.exp(-self.recency_lambda * days_since)

    def _frequency_score(self, accessed_count: int) -> float:
        """计算访问频率分数

        使用对数饱和：score = min(log(1 + count) / log(1 + N), 1.0)
        N=10 时，访问10次以上得满分
        """
        saturation = 10.0
        return min(math.log(1 + accessed_count) / math.log(1 + saturation), 1.0)

    def rerank(self, items: list[MemoryItem]) -> list[MemoryItem]:
        """对检索结果重新排序"""
        scored_items = []
        for item in items:
            relevance = max(item.score, 0.0)
            recency = self._recency_score(item.created_at)
            importance = max(min(item.importance, 1.0), 0.0)
            frequency = self._frequency_score(item.accessed_count)

            final_score = (
                self.weights["relevance"] * relevance
                + self.weights["recency"] * recency
                + self.weights["importance"] * importance
                + self.weights["frequency"] * frequency
            )

            # 更新 score 为混合分数
            item.score = final_score
            scored_items.append(item)

        scored_items.sort(key=lambda x: x.score, reverse=True)
        return scored_items

    async def retrieve(
        self,
        semantic_results: list[MemoryItem],
        top_k: int = 5,
    ) -> list[MemoryItem]:
        """混合检索与排序

        接收语义检索结果，应用多信号加权排序后返回 top_k
        """
        reranked = self.rerank(semantic_results)
        return reranked[:top_k]
