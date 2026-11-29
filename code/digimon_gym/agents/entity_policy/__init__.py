"""Entity-centric attention + recurrent LSTM + pointer action policy for Digimon TCG."""

from .card_metadata import CARD_STATIC_DIM, build_card_static_table
from .entity_encoder import EntityAttentionTrunk, PreLNAttentionBlock
from .pointer_head import FactorizedPointerHead

try:
    from .policy import EntityAttentionRecurrentPolicy
except ImportError:  # pragma: no cover - optional RL training dep (sb3_contrib)
    EntityAttentionRecurrentPolicy = None  # type: ignore[assignment]

__all__ = [
    "CARD_STATIC_DIM",
    "EntityAttentionRecurrentPolicy",
    "EntityAttentionTrunk",
    "FactorizedPointerHead",
    "PreLNAttentionBlock",
    "build_card_static_table",
]
