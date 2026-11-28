"""Shared per-entity encoders and ONNX-safe Pre-LN self-attention trunk.

Replaces `CardEmbeddingExtractor`'s flat `Linear(18494, features_dim)` with
permutation-equivariant entity encoders over `standard_v3` (and `standard_lite_v2`
/ `standard_lite_deck_v2`) sections, plus explicit opset-17-safe Multi-Head
Self-Attention (no PyTorch nested-tensor or SDPA ops that fail legacy ONNX
export).
"""

from __future__ import annotations

import math
from dataclasses import dataclass
from typing import Any, Optional

import torch
import torch.nn as nn
import torch.nn.functional as F

from .card_metadata import CARD_STATIC_DIM, build_card_static_table


@dataclass(frozen=True)
class LayoutSlices:
    """Resolved section offsets from `get_observation_layout(profile_id)`."""

    profile_id: str
    tensor_size: int
    off_global: int
    len_global: int
    off_player_summary: int
    len_player_summary: int
    off_permanents: int
    perm_rows: int
    perm_slot_size: int
    perm_max_sources: int
    perm_source_start: int
    perm_source_stride: int
    off_own_hand: int
    hand_rows: int
    hand_row_size: int
    off_known_zones: int
    known_rows: int
    known_row_size: int
    off_decision_ctx: int
    len_decision_ctx: int
    off_pending_choices: int
    pending_rows: int
    pending_row_size: int
    off_decklist: Optional[int]
    decklist_rows: int
    decklist_row_size: int
    use_raw_pending_action_id: bool


def resolve_layout_slices(profile_id: str) -> LayoutSlices:
    from digimon_gym.tensor_profiles import get_tensor_profile

    prof = get_tensor_profile(profile_id)
    sec_map = {s.name: s for s in prof.sections}

    def _req(name: str):
        if name not in sec_map:
            raise ValueError(f"Profile {profile_id!r} missing required section {name!r}")
        return sec_map[name]

    g = _req("global_features")
    ps = _req("player_summary")
    pm = _req("permanent_slots")
    hd = _req("own_hand")
    kz = _req("known_zone_cards")
    dc = _req("decision_context")
    pc = _req("pending_choice_features")
    dl = sec_map.get("own_original_decklist")

    perm_slot_size = int(prof.slot_size)
    perm_rows = int(pm.size // perm_slot_size)
    hand_rows, hand_row_size = int(hd.shape[0]), int(hd.shape[1])
    known_rows, known_row_size = int(kz.shape[0]), int(kz.shape[1])
    pending_rows, pending_row_size = int(pc.shape[0]), int(pc.shape[1])
    decklist_rows = int(dl.shape[0]) if dl is not None else 0
    decklist_row_size = int(dl.shape[1]) if dl is not None else 0

    return LayoutSlices(
        profile_id=prof.id,
        tensor_size=int(prof.tensor_size),
        off_global=int(g.offset),
        len_global=int(g.size),
        off_player_summary=int(ps.offset),
        len_player_summary=int(ps.size),
        off_permanents=int(pm.offset),
        perm_rows=perm_rows,
        perm_slot_size=perm_slot_size,
        perm_max_sources=int(prof.max_sources),
        perm_source_start=63,
        perm_source_stride=3,
        off_own_hand=int(hd.offset),
        hand_rows=hand_rows,
        hand_row_size=hand_row_size,
        off_known_zones=int(kz.offset),
        known_rows=known_rows,
        known_row_size=known_row_size,
        off_decision_ctx=int(dc.offset),
        len_decision_ctx=int(dc.size),
        off_pending_choices=int(pc.offset),
        pending_rows=pending_rows,
        pending_row_size=pending_row_size,
        off_decklist=int(dl.offset) if dl is not None else None,
        decklist_rows=decklist_rows,
        decklist_row_size=decklist_row_size,
        use_raw_pending_action_id=(int(prof.tensor_version) >= 3),
    )


class PreLNAttentionBlock(nn.Module):
    """ONNX opset-17 friendly Pre-LN Transformer block with key-padding masking."""

    def __init__(self, d_model: int = 128, n_heads: int = 4, ffn_dim: int = 256):
        super().__init__()
        if d_model % n_heads != 0:
            raise ValueError(f"d_model={d_model} must be divisible by n_heads={n_heads}")
        self.d_model = d_model
        self.n_heads = n_heads
        self.head_dim = d_model // n_heads
        self.scale = 1.0 / math.sqrt(self.head_dim)

        self.norm1 = nn.LayerNorm(d_model)
        self.qkv = nn.Linear(d_model, 3 * d_model)
        self.out_proj = nn.Linear(d_model, d_model)

        self.norm2 = nn.LayerNorm(d_model)
        self.ffn = nn.Sequential(
            nn.Linear(d_model, ffn_dim),
            nn.GELU(),
            nn.Linear(ffn_dim, d_model),
        )

    def forward(self, x: torch.Tensor, valid_mask: torch.Tensor) -> torch.Tensor:
        """
        Args:
            x: (B, N, D)
            valid_mask: (B, N) float32 in {0.0, 1.0}; position 0 (global) must be 1.0.
        """
        bsz, n_tok, d = x.shape
        h = self.norm1(x)
        qkv = self.qkv(h).reshape(bsz, n_tok, 3, self.n_heads, self.head_dim)
        q = qkv[:, :, 0].permute(0, 2, 1, 3)  # (B, H, N, Dh)
        k = qkv[:, :, 1].permute(0, 2, 1, 3)
        v = qkv[:, :, 2].permute(0, 2, 1, 3)

        scores = torch.matmul(q, k.transpose(-2, -1)) * self.scale  # (B, H, N, N)
        # Mask absent keys using arithmetic additive bias (cleanest ONNX graph).
        key_bias = (1.0 - valid_mask).unsqueeze(1).unsqueeze(2) * (-1e4)
        attn = torch.softmax(scores + key_bias, dim=-1)
        out = torch.matmul(attn, v).permute(0, 2, 1, 3).reshape(bsz, n_tok, d)
        x = x + self.out_proj(out)
        x = x + self.ffn(self.norm2(x))
        return x * valid_mask.unsqueeze(-1)


class CrossAttentionBlock(nn.Module):
    """Lightweight cross-attention from query tokens (pending choices) onto core tokens."""

    def __init__(self, d_model: int = 128, n_heads: int = 4):
        super().__init__()
        self.d_model = d_model
        self.n_heads = n_heads
        self.head_dim = d_model // n_heads
        self.scale = 1.0 / math.sqrt(self.head_dim)

        self.q_norm = nn.LayerNorm(d_model)
        self.kv_norm = nn.LayerNorm(d_model)
        self.q_proj = nn.Linear(d_model, d_model)
        self.kv_proj = nn.Linear(d_model, 2 * d_model)
        self.out_proj = nn.Linear(d_model, d_model)

    def forward(
        self,
        queries: torch.Tensor,
        query_mask: torch.Tensor,
        context: torch.Tensor,
        context_mask: torch.Tensor,
    ) -> torch.Tensor:
        bsz, n_q, d = queries.shape
        n_k = context.shape[1]
        q = self.q_proj(self.q_norm(queries)).reshape(bsz, n_q, self.n_heads, self.head_dim).permute(0, 2, 1, 3)
        kv = self.kv_proj(self.kv_norm(context)).reshape(bsz, n_k, 2, self.n_heads, self.head_dim)
        k = kv[:, :, 0].permute(0, 2, 1, 3)
        v = kv[:, :, 1].permute(0, 2, 1, 3)

        scores = torch.matmul(q, k.transpose(-2, -1)) * self.scale
        key_bias = (1.0 - context_mask).unsqueeze(1).unsqueeze(2) * (-1e4)
        attn = torch.softmax(scores + key_bias, dim=-1)
        out = torch.matmul(attn, v).permute(0, 2, 1, 3).reshape(bsz, n_q, d)
        return (queries + self.out_proj(out)) * query_mask.unsqueeze(-1)


class SharedCardEncoder(nn.Module):
    """Shared card identity encoder: frozen printed card features + residual ID embedding."""

    def __init__(
        self,
        vocab_size: int,
        card_dim: int = 48,
        id_embed_dim: int = 16,
        static_table: Optional[torch.Tensor] = None,
    ):
        super().__init__()
        self.vocab_size = int(vocab_size)
        self.card_dim = int(card_dim)
        if static_table is None:
            arr = build_card_static_table(self.vocab_size)
            static_table = torch.from_numpy(arr)
        self.register_buffer("card_static_table", static_table.to(dtype=torch.float32))
        self.id_embedding = nn.Embedding(self.vocab_size, id_embed_dim, padding_idx=0)
        self.proj = nn.Sequential(
            nn.Linear(CARD_STATIC_DIM + id_embed_dim, card_dim),
            nn.LayerNorm(card_dim),
            nn.GELU(),
        )

    def forward(self, card_ids_f32: torch.Tensor) -> torch.Tensor:
        ids = card_ids_f32.long().clamp(0, self.vocab_size - 1)
        static_feat = F.embedding(ids, self.card_static_table)
        id_feat = self.id_embedding(ids)
        return self.proj(torch.cat([static_feat, id_feat], dim=-1))


class EntityAttentionTrunk(nn.Module):
    """Parses flat observation tensors into structured entity representations.

    Emits all entity tensors needed by the recurrent core, pointer action head,
    and critic head.
    """

    def __init__(
        self,
        tensor_profile_id: str,
        vocab_size: int,
        d_model: int = 128,
        card_dim: int = 48,
        id_embed_dim: int = 16,
        n_heads: int = 4,
        n_attn_layers: int = 1,
        ffn_dim: int = 256,
        lstm_in_dim: int = 192,
    ):
        super().__init__()
        self.slices = resolve_layout_slices(tensor_profile_id)
        self.d_model = int(d_model)
        self.card_dim = int(card_dim)
        self.lstm_in_dim = int(lstm_in_dim)
        self.n_attn_layers = int(n_attn_layers)

        self.card_encoder = SharedCardEncoder(
            vocab_size=vocab_size,
            card_dim=card_dim,
            id_embed_dim=id_embed_dim,
        )

        # Global token: global[64] + player_summary[64] + decision_context[64]
        global_in = self.slices.len_global + self.slices.len_player_summary + self.slices.len_decision_ctx
        self.global_encoder = nn.Sequential(
            nn.Linear(global_in, d_model),
            nn.LayerNorm(d_model),
            nn.GELU(),
        )

        # Source encoder inside permanent stacks: card_dim + [opt_state, dp_contrib, pos_norm]
        self.source_encoder = nn.Sequential(
            nn.Linear(card_dim + 3, card_dim),
            nn.LayerNorm(card_dim),
            nn.GELU(),
        )
        # Permanent encoder: 63 header floats (card_id slot zeroed) + top_card + mean/max source pool
        self.perm_encoder = nn.Sequential(
            nn.Linear(63 + card_dim + 2 * card_dim, d_model),
            nn.LayerNorm(d_model),
            nn.GELU(),
        )
        # Own hand encoder: 32 hand floats (card_id slot zeroed) + card_dim
        self.hand_encoder = nn.Sequential(
            nn.Linear(self.slices.hand_row_size + card_dim, d_model),
            nn.LayerNorm(d_model),
            nn.GELU(),
        )
        # Known zone card encoder (trash, face-up security, revealed): 8 floats + card_dim
        self.zone_card_encoder = nn.Sequential(
            nn.Linear(self.slices.known_row_size + card_dim, card_dim),
            nn.LayerNorm(card_dim),
            nn.GELU(),
        )
        # Decklist card encoder: 8 floats + card_dim
        self.deck_card_encoder = nn.Sequential(
            nn.Linear(8 + card_dim, card_dim),
            nn.LayerNorm(card_dim),
            nn.GELU(),
        )
        # Zone pool projector: mean + max pool (2 * card_dim) + zone-id one-hot (6) -> d_model
        self.zone_pool_proj = nn.Sequential(
            nn.Linear(2 * card_dim + 6, d_model),
            nn.LayerNorm(d_model),
            nn.GELU(),
        )
        # Pending choice encoder: 128 floats + source_card_embed + page_card_embed
        self.choice_encoder = nn.Sequential(
            nn.Linear(self.slices.pending_row_size + 2 * card_dim, d_model),
            nn.LayerNorm(d_model),
            nn.GELU(),
        )

        # Learned role embeddings for the 67 core tokens:
        # 0=global, 1=my_battle, 2=my_breeding, 3=opp_battle, 4=opp_breeding, 5=hand, 6=zone
        self.role_embedding = nn.Embedding(7, d_model)
        role_ids = (
            [0]
            + [1] * 14
            + [2]
            + [3] * 14
            + [4]
            + [5] * self.slices.hand_rows
            + [6] * 6
        )
        self.register_buffer("core_role_ids", torch.tensor(role_ids, dtype=torch.long))
        self.register_buffer(
            "source_pos_norm",
            torch.linspace(0.0, 1.0, self.slices.perm_max_sources, dtype=torch.float32).view(1, 1, -1, 1),
        )
        self.register_buffer("zone_eye", torch.eye(6, dtype=torch.float32))

        self.attn_blocks = nn.ModuleList(
            [PreLNAttentionBlock(d_model=d_model, n_heads=n_heads, ffn_dim=ffn_dim) for _ in range(n_attn_layers)]
        )
        self.choice_cross_attn = CrossAttentionBlock(d_model=d_model, n_heads=n_heads)

        # Project [global, mean(my_perms), mean(opp_perms), mean(hand), mean(zones)] -> lstm_in_dim
        self.lstm_in_proj = nn.Sequential(
            nn.Linear(5 * d_model, lstm_in_dim),
            nn.LayerNorm(lstm_in_dim),
            nn.GELU(),
        )

    @staticmethod
    def _masked_mean_max(x: torch.Tensor, mask: torch.Tensor) -> torch.Tensor:
        """x: (B, K, C), mask: (B, K) in {0, 1} -> (B, 2*C)."""
        m = mask.unsqueeze(-1)
        denom = m.sum(dim=1).clamp(min=1.0)
        mean_v = (x * m).sum(dim=1) / denom
        neg_inf = (1.0 - m) * (-1e4)
        max_v = (x + neg_inf).max(dim=1).values
        has_any = (m.sum(dim=1) > 0.5).to(dtype=x.dtype)
        return torch.cat([mean_v, max_v * has_any], dim=-1)

    @staticmethod
    def _masked_mean(x: torch.Tensor, mask: torch.Tensor) -> torch.Tensor:
        m = mask.unsqueeze(-1)
        return (x * m).sum(dim=1) / m.sum(dim=1).clamp(min=1.0)

    def forward(self, obs: torch.Tensor) -> dict[str, torch.Tensor]:
        s = self.slices
        bsz = obs.shape[0]
        dev = obs.device

        # 1. Global token
        g_raw = torch.cat(
            [
                obs[:, s.off_global : s.off_global + s.len_global],
                obs[:, s.off_player_summary : s.off_player_summary + s.len_player_summary],
                obs[:, s.off_decision_ctx : s.off_decision_ctx + s.len_decision_ctx],
            ],
            dim=-1,
        )
        global_tok = self.global_encoder(g_raw).unsqueeze(1)  # (B, 1, D)

        # 2. Permanent tokens (30 = 15 own + 15 opp)
        perm_raw = obs[:, s.off_permanents : s.off_permanents + s.perm_rows * s.perm_slot_size].reshape(
            bsz, s.perm_rows, s.perm_slot_size
        )
        perm_present = (perm_raw[:, :, 0] > 0.5).to(dtype=obs.dtype)  # (B, 30)
        perm_top_ids = perm_raw[:, :, 8]
        perm_top_emb = self.card_encoder(perm_top_ids)  # (B, 30, C)

        # Zero out the raw integer card-id float before linear projection so
        # scale stays clean (card identity flows through `perm_top_emb`).
        perm_hdr = torch.cat(
            [perm_raw[:, :, :8], torch.zeros_like(perm_raw[:, :, 8:9]), perm_raw[:, :, 9:63]],
            dim=-1,
        )  # (B, 30, 63)

        src_raw = perm_raw[:, :, s.perm_source_start : s.perm_source_start + s.perm_max_sources * s.perm_source_stride]
        src_raw = src_raw.reshape(bsz, s.perm_rows, s.perm_max_sources, s.perm_source_stride)
        src_ids = src_raw[:, :, :, 0]
        src_present = (src_ids > 0.5).to(dtype=obs.dtype)  # (B, 30, 12)
        src_card_emb = self.card_encoder(src_ids)  # (B, 30, 12, C)
        src_pos = self.source_pos_norm.expand(bsz, s.perm_rows, -1, -1)
        src_feat = self.source_encoder(torch.cat([src_card_emb, src_raw[:, :, :, 1:3], src_pos], dim=-1))
        src_feat = src_feat * src_present.unsqueeze(-1)

        src_flat = src_feat.reshape(bsz * s.perm_rows, s.perm_max_sources, self.card_dim)
        src_mask_flat = src_present.reshape(bsz * s.perm_rows, s.perm_max_sources)
        src_pool = self._masked_mean_max(src_flat, src_mask_flat).reshape(bsz, s.perm_rows, 2 * self.card_dim)

        perm_tok = self.perm_encoder(torch.cat([perm_hdr, perm_top_emb, src_pool], dim=-1))
        perm_tok = perm_tok * perm_present.unsqueeze(-1)  # (B, 30, D)

        # Source embeddings for `SOURCE_SELECT` (2000..2168: own 14 battle × 12)
        # and `BREEDING_SOURCE_SELECT` (2168..2192: own breeding 12 + opp breeding 12).
        my_battle_src = src_feat[:, :14, :, :].reshape(bsz, 168, self.card_dim)
        my_breed_src = src_feat[:, 14:15, :, :].reshape(bsz, 12, self.card_dim)
        opp_breed_src = src_feat[:, 29:30, :, :].reshape(bsz, 12, self.card_dim)
        all_source_toks = torch.cat([my_battle_src, my_breed_src, opp_breed_src], dim=1)  # (B, 192, C)

        # 3. Own hand tokens (30)
        hand_raw = obs[:, s.off_own_hand : s.off_own_hand + s.hand_rows * s.hand_row_size].reshape(
            bsz, s.hand_rows, s.hand_row_size
        )
        hand_present = (hand_raw[:, :, 0] > 0.5).to(dtype=obs.dtype)
        hand_ids = hand_raw[:, :, 1]
        hand_card_emb = self.card_encoder(hand_ids)
        hand_scalars = torch.cat(
            [hand_raw[:, :, :1], torch.zeros_like(hand_raw[:, :, 1:2]), hand_raw[:, :, 2:]],
            dim=-1,
        )
        hand_tok = self.hand_encoder(torch.cat([hand_scalars, hand_card_emb], dim=-1))
        hand_tok = hand_tok * hand_present.unsqueeze(-1)  # (B, 30, D)

        # 4. Known zones -> 5 zone summary tokens + own_trash_tokens (45) for TRASH_EFFECT
        kz_raw = obs[:, s.off_known_zones : s.off_known_zones + s.known_rows * s.known_row_size].reshape(
            bsz, s.known_rows, s.known_row_size
        )
        kz_present = (kz_raw[:, :, 0] > 0.5).to(dtype=obs.dtype)
        kz_card_emb = self.card_encoder(kz_raw[:, :, 1])
        kz_scalars = torch.cat(
            [kz_raw[:, :, :1], torch.zeros_like(kz_raw[:, :, 1:2]), kz_raw[:, :, 2:]],
            dim=-1,
        )
        kz_tok = self.zone_card_encoder(torch.cat([kz_scalars, kz_card_emb], dim=-1)) * kz_present.unsqueeze(-1)
        own_trash_toks = kz_tok[:, 0:45, :]  # (B, 45, C)

        z0 = self._masked_mean_max(kz_tok[:, 0:45, :], kz_present[:, 0:45])
        z1 = self._masked_mean_max(kz_tok[:, 45:90, :], kz_present[:, 45:90])
        z2 = self._masked_mean_max(kz_tok[:, 90:100, :], kz_present[:, 90:100])
        z3 = self._masked_mean_max(kz_tok[:, 100:110, :], kz_present[:, 100:110])
        z4 = self._masked_mean_max(kz_tok[:, 110:120, :], kz_present[:, 110:120])

        # Decklist summary token (z5): weighted by remaining unseen count in v3 (or copy count in v2)
        if s.off_decklist is not None and s.decklist_rows > 0:
            dl_raw = obs[
                :, s.off_decklist : s.off_decklist + s.decklist_rows * s.decklist_row_size
            ].reshape(bsz, s.decklist_rows, s.decklist_row_size)
            dl_present = (dl_raw[:, :, 0] > 0.5).to(dtype=obs.dtype)
            dl_emb = self.card_encoder(dl_raw[:, :, 1])
            dl_scalars = torch.cat(
                [dl_raw[:, :, :1], torch.zeros_like(dl_raw[:, :, 1:2]), dl_raw[:, :, 2:]],
                dim=-1,
            )
            dl_tok = self.deck_card_encoder(torch.cat([dl_scalars, dl_emb], dim=-1)) * dl_present.unsqueeze(-1)
            z5 = self._masked_mean_max(dl_tok, dl_present)
            z5_valid = (dl_present.sum(dim=1, keepdim=True) > 0.5).to(dtype=obs.dtype)
        else:
            z5 = torch.zeros((bsz, 2 * self.card_dim), dtype=obs.dtype, device=dev)
            z5_valid = torch.zeros((bsz, 1), dtype=obs.dtype, device=dev)

        zone_pools = torch.stack([z0, z1, z2, z3, z4, z5], dim=1)  # (B, 6, 2*C)
        zone_eye = self.zone_eye.unsqueeze(0).expand(bsz, -1, -1)
        zone_tok = self.zone_pool_proj(torch.cat([zone_pools, zone_eye], dim=-1))  # (B, 6, D)
        zone_valid = torch.cat(
            [
                (kz_present[:, 0:45].sum(dim=1, keepdim=True) > 0.5).to(dtype=obs.dtype),
                (kz_present[:, 45:90].sum(dim=1, keepdim=True) > 0.5).to(dtype=obs.dtype),
                (kz_present[:, 90:100].sum(dim=1, keepdim=True) > 0.5).to(dtype=obs.dtype),
                (kz_present[:, 100:110].sum(dim=1, keepdim=True) > 0.5).to(dtype=obs.dtype),
                (kz_present[:, 110:120].sum(dim=1, keepdim=True) > 0.5).to(dtype=obs.dtype),
                z5_valid,
            ],
            dim=1,
        )
        zone_tok = zone_tok * zone_valid.unsqueeze(-1)

        # 5. Core Self-Attention over 67 tokens (1 global + 30 perms + 30 hand + 6 zones)
        core_tokens = torch.cat([global_tok, perm_tok, hand_tok, zone_tok], dim=1)  # (B, 67, D)
        core_valid = torch.cat(
            [torch.ones((bsz, 1), dtype=obs.dtype, device=dev), perm_present, hand_present, zone_valid],
            dim=1,
        )
        core_tokens = (core_tokens + self.role_embedding(self.core_role_ids).unsqueeze(0)) * core_valid.unsqueeze(-1)
        for blk in self.attn_blocks:
            core_tokens = blk(core_tokens, core_valid)

        # 6. Pending choice tokens (32) + cross-attention onto core tokens
        pc_raw = obs[
            :, s.off_pending_choices : s.off_pending_choices + s.pending_rows * s.pending_row_size
        ].reshape(bsz, s.pending_rows, s.pending_row_size)
        choice_present = (pc_raw[:, :, 0] > 0.5).to(dtype=obs.dtype)
        choice_src_emb = self.card_encoder(pc_raw[:, :, 44])
        choice_page_emb = self.card_encoder(pc_raw[:, :, 93])
        pc_scalars = torch.cat(
            [
                pc_raw[:, :, :44],
                torch.zeros_like(pc_raw[:, :, 44:45]),
                pc_raw[:, :, 45:93],
                torch.zeros_like(pc_raw[:, :, 93:94]),
                pc_raw[:, :, 94:],
            ],
            dim=-1,
        )
        choice_tok = self.choice_encoder(torch.cat([pc_scalars, choice_src_emb, choice_page_emb], dim=-1))
        choice_tok = choice_tok * choice_present.unsqueeze(-1)
        choice_tok = self.choice_cross_attn(choice_tok, choice_present, core_tokens, core_valid)

        if s.use_raw_pending_action_id:
            choice_action_ids = pc_raw[:, :, 5].round().long().clamp(0, 2191)
        else:
            choice_action_ids = (pc_raw[:, :, 2] * 2192.0).round().long().clamp(0, 2191)

        # 7. Pooled summary input for the LSTM core
        g_out = core_tokens[:, 0, :]
        my_perm_out = core_tokens[:, 1:16, :]
        opp_perm_out = core_tokens[:, 16:31, :]
        hand_out = core_tokens[:, 31 : 31 + s.hand_rows, :]
        zone_out = core_tokens[:, 31 + s.hand_rows :, :]

        pooled_summary = torch.cat(
            [
                g_out,
                self._masked_mean(my_perm_out, perm_present[:, :15]),
                self._masked_mean(opp_perm_out, perm_present[:, 15:30]),
                self._masked_mean(hand_out, hand_present),
                self._masked_mean(zone_out, zone_valid),
            ],
            dim=-1,
        )
        lstm_in = self.lstm_in_proj(pooled_summary)

        return {
            "lstm_in": lstm_in,
            "global_out": g_out,
            "my_perm_out": my_perm_out,
            "opp_perm_out": opp_perm_out,
            "hand_out": hand_out,
            "own_trash_toks": own_trash_toks,
            "all_source_toks": all_source_toks,
            "choice_tok": choice_tok,
            "choice_present": choice_present,
            "choice_action_ids": choice_action_ids,
        }
