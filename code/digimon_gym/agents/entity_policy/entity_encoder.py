"""Shared per-entity encoders and ONNX-safe Pre-LN self-attention trunk.

Replaces `CardEmbeddingExtractor`'s flat `Linear(18494, features_dim)` with
permutation-equivariant entity encoders over compact native `standard_v3`
(`5,890` floats) as well as legacy `standard_lite_v2` / `standard_lite_deck_v2`,
plus explicit opset-17-safe Multi-Head Self-Attention (no nested-tensor or SDPA
ops that fail legacy ONNX export).
"""

from __future__ import annotations

import math
from dataclasses import dataclass
from typing import Optional

import torch
import torch.nn as nn
import torch.nn.functional as F

from .card_metadata import (
    CARD_STATIC_DIM,
    build_card_static_table,
    card_static_dim_for_version,
)


@dataclass(frozen=True)
class LayoutSlices:
    """Resolved section offsets from `get_tensor_profile(profile_id)`."""

    profile_id: str
    tensor_version: int
    tensor_size: int
    off_global: int
    len_global: int
    off_player_summary: int
    len_player_summary: int
    off_permanents: int
    perm_rows: int
    perm_slot_size: int
    perm_header_size: int
    perm_top_card_offset: int
    perm_slot_index_offset: Optional[int]  # zeroed for strict permutation equivariance on v2
    perm_linked_id_offsets: tuple[int, ...]
    perm_max_sources: int
    perm_source_start: int
    perm_source_stride: int
    off_own_hand: int
    hand_rows: int
    hand_row_size: int
    off_known_zones: int
    known_rows: int
    known_row_size: int
    off_decision_ctx: Optional[int]
    len_decision_ctx: int
    off_pending_choices: int
    pending_rows: int
    pending_row_size: int
    pending_src_card_offset: int
    pending_page_card_offset: int
    pending_host_card_offset: Optional[int]
    off_decklist: Optional[int]
    decklist_rows: int
    decklist_row_size: int
    off_lingering: Optional[int]
    lingering_rows: int
    lingering_row_size: int
    off_queued: Optional[int]
    queued_rows: int
    queued_row_size: int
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
    dc = sec_map.get("decision_context")
    pc = _req("pending_choice_features")
    dl = sec_map.get("own_original_decklist")
    lg = sec_map.get("active_lingering_effects")
    qe = sec_map.get("queued_effects")

    is_v3 = int(prof.tensor_version) >= 3
    is_v4 = int(prof.tensor_version) >= 4
    perm_slot_size = int(prof.slot_size)
    perm_rows = int(pm.size // perm_slot_size)
    perm_max_sources = int(prof.max_sources)
    perm_source_stride = 3
    perm_source_start = perm_slot_size - perm_max_sources * perm_source_stride

    hand_rows, hand_row_size = int(hd.shape[0]), int(hd.shape[1])
    known_rows, known_row_size = int(kz.shape[0]), int(kz.shape[1])
    pending_rows, pending_row_size = int(pc.shape[0]), int(pc.shape[1])
    decklist_rows = int(dl.shape[0]) if dl is not None else 0
    decklist_row_size = int(dl.shape[1]) if dl is not None else 0
    lingering_rows = int(lg.shape[0]) if lg is not None else 0
    lingering_row_size = int(lg.shape[1]) if lg is not None else 0
    queued_rows = int(qe.shape[0]) if qe is not None else 0
    queued_row_size = int(qe.shape[1]) if qe is not None else 0

    return LayoutSlices(
        profile_id=prof.id,
        tensor_version=int(prof.tensor_version),
        tensor_size=int(prof.tensor_size),
        off_global=int(g.offset),
        len_global=int(g.size),
        off_player_summary=int(ps.offset),
        len_player_summary=int(ps.size),
        off_permanents=int(pm.offset),
        perm_rows=perm_rows,
        perm_slot_size=perm_slot_size,
        perm_header_size=perm_source_start,
        perm_top_card_offset=4 if is_v3 else 8,
        perm_slot_index_offset=None if is_v3 else 2,
        perm_linked_id_offsets=(13, 14) if is_v3 else (),
        perm_max_sources=perm_max_sources,
        perm_source_start=perm_source_start,
        perm_source_stride=perm_source_stride,
        off_own_hand=int(hd.offset),
        hand_rows=hand_rows,
        hand_row_size=hand_row_size,
        off_known_zones=int(kz.offset),
        known_rows=known_rows,
        known_row_size=known_row_size,
        off_decision_ctx=int(dc.offset) if dc is not None else None,
        len_decision_ctx=int(dc.size) if dc is not None else 0,
        off_pending_choices=int(pc.offset),
        pending_rows=pending_rows,
        pending_row_size=pending_row_size,
        pending_src_card_offset=7 if is_v3 else 44,
        pending_page_card_offset=55 if is_v3 else 93,
        pending_host_card_offset=59 if is_v4 else None,
        off_decklist=int(dl.offset) if dl is not None else None,
        decklist_rows=decklist_rows,
        decklist_row_size=decklist_row_size,
        off_lingering=int(lg.offset) if lg is not None else None,
        lingering_rows=lingering_rows,
        lingering_row_size=lingering_row_size,
        off_queued=int(qe.offset) if qe is not None else None,
        queued_rows=queued_rows,
        queued_row_size=queued_row_size,
        use_raw_pending_action_id=is_v3,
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
        bsz, n_tok, d = x.shape
        if not torch.onnx.is_in_onnx_export():
            if not x.is_cuda and bsz > 4:
                flat_valid = valid_mask.reshape(-1) > 0.5
                idx = flat_valid.nonzero(as_tuple=False).squeeze(-1)
                total_n = bsz * n_tok
                if idx.numel() == 0:
                    return x.new_zeros(x.shape)
                x_occ = x.reshape(total_n, d).index_select(0, idx)
                qkv_occ = self.qkv(self.norm1(x_occ))
                qkv_flat = qkv_occ.new_zeros((total_n, 3 * d)).index_copy(0, idx, qkv_occ)
                qkv = qkv_flat.reshape(bsz, n_tok, 3, self.n_heads, self.head_dim)
                q = qkv[:, :, 0].permute(0, 2, 1, 3)  # (B, H, N, Dh)
                k = qkv[:, :, 1].permute(0, 2, 1, 3)
                v = qkv[:, :, 2].permute(0, 2, 1, 3)

                key_bias = (1.0 - valid_mask).unsqueeze(1).unsqueeze(2) * (-1e4)
                attn_out = F.scaled_dot_product_attention(q, k, v, attn_mask=key_bias, scale=self.scale)
                out_occ = attn_out.permute(0, 2, 1, 3).reshape(total_n, d).index_select(0, idx)
                x_occ = x_occ + self.out_proj(out_occ)
                x_occ = x_occ + self.ffn(self.norm2(x_occ))
                return x_occ.new_zeros((total_n, d)).index_copy(0, idx, x_occ).reshape(bsz, n_tok, d)
            if x.is_cuda:
                # Dense Flash/cuDNN SDPA path on CUDA avoids CPU-GPU `.nonzero()` sync stalls.
                h = self.norm1(x)
                qkv = self.qkv(h).reshape(bsz, n_tok, 3, self.n_heads, self.head_dim)
                q = qkv[:, :, 0].permute(0, 2, 1, 3)
                k = qkv[:, :, 1].permute(0, 2, 1, 3)
                v = qkv[:, :, 2].permute(0, 2, 1, 3)
                key_bias = (1.0 - valid_mask).unsqueeze(1).unsqueeze(2).to(dtype=q.dtype) * (-1e4)
                attn_out = F.scaled_dot_product_attention(q, k, v, attn_mask=key_bias, scale=self.scale)
                out = attn_out.permute(0, 2, 1, 3).reshape(bsz, n_tok, d)
                x = x + self.out_proj(out)
                x = x + self.ffn(self.norm2(x))
                return x * valid_mask.unsqueeze(-1).to(dtype=x.dtype)

        h = self.norm1(x)
        qkv = self.qkv(h).reshape(bsz, n_tok, 3, self.n_heads, self.head_dim)
        q = qkv[:, :, 0].permute(0, 2, 1, 3)  # (B, H, N, Dh)
        k = qkv[:, :, 1].permute(0, 2, 1, 3)
        v = qkv[:, :, 2].permute(0, 2, 1, 3)

        scores = torch.matmul(q, k.transpose(-2, -1)) * self.scale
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
        if not torch.onnx.is_in_onnx_export():
            if not queries.is_cuda and bsz > 4:
                q_idx = (query_mask.reshape(-1) > 0.5).nonzero(as_tuple=False).squeeze(-1)
                if q_idx.numel() == 0:
                    return queries.new_zeros(queries.shape)
                k_idx = (context_mask.reshape(-1) > 0.5).nonzero(as_tuple=False).squeeze(-1)
                q_occ = queries.reshape(bsz * n_q, d).index_select(0, q_idx)
                q_proj_occ = self.q_proj(self.q_norm(q_occ))
                q = (
                    q_proj_occ.new_zeros((bsz * n_q, d))
                    .index_copy(0, q_idx, q_proj_occ)
                    .reshape(bsz, n_q, self.n_heads, self.head_dim)
                    .permute(0, 2, 1, 3)
                )
                c_occ = context.reshape(bsz * n_k, d).index_select(0, k_idx)
                kv_occ = self.kv_proj(self.kv_norm(c_occ))
                kv = (
                    kv_occ.new_zeros((bsz * n_k, 2 * d))
                    .index_copy(0, k_idx, kv_occ)
                    .reshape(bsz, n_k, 2, self.n_heads, self.head_dim)
                )
                k = kv[:, :, 0].permute(0, 2, 1, 3)
                v = kv[:, :, 1].permute(0, 2, 1, 3)

                key_bias = (1.0 - context_mask).unsqueeze(1).unsqueeze(2) * (-1e4)
                attn_out = F.scaled_dot_product_attention(q, k, v, attn_mask=key_bias, scale=self.scale)
                out_occ = attn_out.permute(0, 2, 1, 3).reshape(bsz * n_q, d).index_select(0, q_idx)
                res_occ = q_occ + self.out_proj(out_occ)
                return res_occ.new_zeros((bsz * n_q, d)).index_copy(0, q_idx, res_occ).reshape(bsz, n_q, d)
            if queries.is_cuda:
                q = self.q_proj(self.q_norm(queries)).reshape(bsz, n_q, self.n_heads, self.head_dim).permute(0, 2, 1, 3)
                kv = self.kv_proj(self.kv_norm(context)).reshape(bsz, n_k, 2, self.n_heads, self.head_dim)
                k = kv[:, :, 0].permute(0, 2, 1, 3)
                v = kv[:, :, 1].permute(0, 2, 1, 3)
                key_bias = (1.0 - context_mask).unsqueeze(1).unsqueeze(2).to(dtype=q.dtype) * (-1e4)
                attn_out = F.scaled_dot_product_attention(q, k, v, attn_mask=key_bias, scale=self.scale)
                out = attn_out.permute(0, 2, 1, 3).reshape(bsz, n_q, d)
                return (queries + self.out_proj(out)) * query_mask.unsqueeze(-1).to(dtype=queries.dtype)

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
        card_feature_version: int = 1,
    ):
        super().__init__()
        self.vocab_size = int(vocab_size)
        self.card_dim = int(card_dim)
        self.card_feature_version = int(card_feature_version)
        if static_table is None:
            arr = build_card_static_table(
                self.vocab_size, feature_version=self.card_feature_version
            )
            static_table = torch.from_numpy(arr)
        self.static_dim = int(static_table.shape[1])
        self.register_buffer("card_static_table", static_table.to(dtype=torch.float32))
        self.id_embedding = nn.Embedding(self.vocab_size, id_embed_dim, padding_idx=0)
        self.proj = nn.Sequential(
            nn.Linear(self.static_dim + id_embed_dim, card_dim),
            nn.LayerNorm(card_dim),
            nn.GELU(),
        )
        # Transient precomputed table for lossless ONNX export (one Gather instead of
        # re-running Linear+LayerNorm+GELU across all card slots on every leaf).
        self.register_buffer("_export_baked_table", None, persistent=False)

    @torch.no_grad()
    def refresh_static_table(self, cards_json_path=None) -> None:
        """Reload the static card-feature buffer from `cards.json` so newly added
        cards (e.g. promos / next-set Architect swaps) get zero-shot features."""
        arr = build_card_static_table(
            self.vocab_size,
            cards_json_path=cards_json_path,
            feature_version=self.card_feature_version,
        )
        self.card_static_table.copy_(
            torch.from_numpy(arr).to(
                device=self.card_static_table.device, dtype=self.card_static_table.dtype
            )
        )
        if self._export_baked_table is not None:
            self.bake_for_export()

    @torch.no_grad()
    def bake_for_export(self) -> None:
        baked = self.proj(torch.cat([self.card_static_table, self.id_embedding.weight], dim=-1)).detach()
        self.register_buffer("_export_baked_table", baked, persistent=False)

    def unbake_for_export(self) -> None:
        self.register_buffer("_export_baked_table", None, persistent=False)

    def forward(self, card_ids_f32: torch.Tensor) -> torch.Tensor:
        ids = card_ids_f32.long().clamp(0, self.vocab_size - 1)
        if self._export_baked_table is not None:
            return F.embedding(ids, self._export_baked_table)
        # During batched training, observations contain hundreds of repeated/zero
        # card IDs per step (e.g. N * 727 lookups). Projecting only the unique
        # IDs present in the tensor is mathematically identical and differentiable,
        # while avoiding millions of redundant Linear+LayerNorm+GELU evaluations.
        if not ids.is_cuda and not torch.onnx.is_in_onnx_export() and ids.numel() > 512:
            uniq_ids, inv = torch.unique(ids, return_inverse=True)
            static_feat = F.embedding(uniq_ids, self.card_static_table)
            id_feat = self.id_embedding(uniq_ids)
            uniq_emb = self.proj(torch.cat([static_feat, id_feat], dim=-1))
            return uniq_emb[inv]
        static_feat = F.embedding(ids, self.card_static_table)
        id_feat = self.id_embedding(ids)
        return self.proj(torch.cat([static_feat, id_feat], dim=-1))


class EntityAttentionTrunk(nn.Module):
    """Parses flat observation tensors into structured entity representations."""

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
        card_feature_version: Optional[int] = None,
    ):
        super().__init__()
        self.slices = resolve_layout_slices(tensor_profile_id)
        self.d_model = int(d_model)
        self.card_dim = int(card_dim)
        self.lstm_in_dim = int(lstm_in_dim)
        self.n_attn_layers = int(n_attn_layers)
        if card_feature_version is None:
            card_feature_version = 2 if self.slices.tensor_version >= 4 else 1
        self.card_feature_version = int(card_feature_version)

        self.card_encoder = SharedCardEncoder(
            vocab_size=vocab_size,
            card_dim=card_dim,
            id_embed_dim=id_embed_dim,
            card_feature_version=self.card_feature_version,
        )

        # Global token: global + player_summary (+ decision_context on v2)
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
        # Permanent encoder: header scalars (with card-id & v2 slot-index zeroed)
        # + top_card_emb + linked_card_pool (when profile exposes linked card IDs) + mean/max source pool
        self.has_linked_ids = len(self.slices.perm_linked_id_offsets) > 0
        perm_in = self.slices.perm_header_size + card_dim * (4 if self.has_linked_ids else 3)
        self.perm_encoder = nn.Sequential(
            nn.Linear(perm_in, d_model),
            nn.LayerNorm(d_model),
            nn.GELU(),
        )
        # Precomputed constant mask to zero integer card-id (and v2 slot-index) floats in headers
        perm_hdr_mask = torch.ones(self.slices.perm_header_size, dtype=torch.float32)
        perm_hdr_mask[self.slices.perm_top_card_offset] = 0.0
        for loff in self.slices.perm_linked_id_offsets:
            perm_hdr_mask[loff] = 0.0
        if self.slices.perm_slot_index_offset is not None:
            perm_hdr_mask[self.slices.perm_slot_index_offset] = 0.0
        self.register_buffer("perm_hdr_scalar_mask", perm_hdr_mask.view(1, 1, -1))

        hand_mask = torch.ones(self.slices.hand_row_size, dtype=torch.float32)
        hand_mask[1] = 0.0
        self.register_buffer("hand_scalar_mask", hand_mask.view(1, 1, -1))

        kz_mask = torch.ones(self.slices.known_row_size, dtype=torch.float32)
        kz_mask[1] = 0.0
        self.register_buffer("kz_scalar_mask", kz_mask.view(1, 1, -1))

        pc_mask = torch.ones(self.slices.pending_row_size, dtype=torch.float32)
        pc_mask[self.slices.pending_src_card_offset] = 0.0
        pc_mask[self.slices.pending_page_card_offset] = 0.0
        if self.slices.pending_host_card_offset is not None:
            pc_mask[self.slices.pending_host_card_offset] = 0.0
        if self.slices.use_raw_pending_action_id:
            # Keep normalized action_id at offset 2; zero huge unnormalized integer action_id at offset 5
            pc_mask[5] = 0.0
        self.register_buffer("pc_scalar_mask", pc_mask.view(1, 1, -1))

        dl_row_size = self.slices.decklist_row_size if self.slices.decklist_row_size > 0 else 6
        dl_mask = torch.ones(dl_row_size, dtype=torch.float32)
        dl_mask[1] = 0.0
        self.register_buffer("dl_scalar_mask", dl_mask.view(1, 1, -1))

        lg_row_size = self.slices.lingering_row_size if self.slices.lingering_row_size > 0 else 8
        lg_mask = torch.ones(lg_row_size, dtype=torch.float32)
        lg_mask[1] = 0.0
        self.register_buffer("lg_scalar_mask", lg_mask.view(1, 1, -1))

        self.has_queued_effects = self.slices.off_queued is not None and self.slices.queued_rows > 0
        if self.has_queued_effects:
            qe_row_size = self.slices.queued_row_size
            qe_mask = torch.ones(qe_row_size, dtype=torch.float32)
            qe_mask[1] = 0.0
            qe_mask[2] = 0.0
            self.register_buffer("qe_scalar_mask", qe_mask.view(1, 1, -1))

        # Own hand encoder
        self.hand_encoder = nn.Sequential(
            nn.Linear(self.slices.hand_row_size + card_dim, d_model),
            nn.LayerNorm(d_model),
            nn.GELU(),
        )
        # Known zone card encoder (trash, face-up security, revealed)
        self.zone_card_encoder = nn.Sequential(
            nn.Linear(self.slices.known_row_size + card_dim, card_dim),
            nn.LayerNorm(card_dim),
            nn.GELU(),
        )
        # Decklist card encoder
        self.deck_card_encoder = nn.Sequential(
            nn.Linear(dl_row_size + card_dim, card_dim),
            nn.LayerNorm(card_dim),
            nn.GELU(),
        )
        # Active lingering / global blanket effect encoder (Ruin Mode, Ceresmon, Ice Wall!)
        self.lingering_encoder = nn.Sequential(
            nn.Linear(lg_row_size + card_dim, card_dim),
            nn.LayerNorm(card_dim),
            nn.GELU(),
        )
        if self.has_queued_effects:
            # Queued triggered effects encoder (source_card + host_top_card + scalars)
            self.queued_encoder = nn.Sequential(
                nn.Linear(self.slices.queued_row_size + 2 * card_dim, card_dim),
                nn.LayerNorm(card_dim),
                nn.GELU(),
            )
        # Zone pool projector: mean + max pool (2 * card_dim) + zone-id one-hot -> d_model
        # (own_trash, opp_trash, own_sec, opp_sec, revealed, decklist, active_lingering_effects[, queued_effects])
        self.n_zone_tokens = 8 if self.has_queued_effects else 7
        self.zone_pool_proj = nn.Sequential(
            nn.Linear(2 * card_dim + self.n_zone_tokens, d_model),
            nn.LayerNorm(d_model),
            nn.GELU(),
        )
        # Pending choice encoder: pending row scalars + source_card_embed + page_card_embed (+ host_card_embed on v4)
        self.has_pending_host_card = self.slices.pending_host_card_offset is not None
        choice_card_embs = 3 if self.has_pending_host_card else 2
        self.choice_encoder = nn.Sequential(
            nn.Linear(self.slices.pending_row_size + choice_card_embs * card_dim, d_model),
            nn.LayerNorm(d_model),
            nn.GELU(),
        )

        # Learned role embeddings for the 68 core tokens:
        # 0=global, 1=my_battle, 2=my_breeding, 3=opp_battle, 4=opp_breeding, 5=hand, 6=zone/lingering
        self.role_embedding = nn.Embedding(7, d_model)
        role_ids = (
            [0]
            + [1] * 14
            + [2]
            + [3] * 14
            + [4]
            + [5] * self.slices.hand_rows
            + [6] * self.n_zone_tokens
        )
        self.register_buffer("core_role_ids", torch.tensor(role_ids, dtype=torch.long))
        self.register_buffer(
            "source_pos_norm",
            torch.linspace(0.0, 1.0, self.slices.perm_max_sources, dtype=torch.float32).view(1, 1, -1, 1),
        )
        self.register_buffer("zone_eye", torch.eye(self.n_zone_tokens, dtype=torch.float32))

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

    @staticmethod
    def _apply_sparse_mlp(
        module: nn.Module,
        x: torch.Tensor,
        present: torch.Tensor,
        out_dim: int,
    ) -> torch.Tensor:
        """Apply `module` only to occupied slots (`present > 0.5`).

        Mathematically identical to `module(x) * present.unsqueeze(-1)` (zero gradient
        on empty slots), while avoiding 80-97% wasted MLP/LayerNorm compute on empty
        permanents, digivolution sources, hand, trash, and pending-choice slots.
        Used both for CPU training batches and ONNX inference export.
        """
        if torch.onnx.is_in_onnx_export():
            lead_shape = present.shape
            flat_x = x.reshape(-1, x.shape[-1])
            idx = torch.nonzero(present.reshape(-1) > 0.5, as_tuple=False).squeeze(-1)
            out_valid = module(flat_x.index_select(0, idx))
            out_flat = torch.zeros(
                (flat_x.shape[0], out_dim), dtype=out_valid.dtype, device=out_valid.device
            )
            out_flat = out_flat.index_copy(0, idx, out_valid)
            return out_flat.reshape(*lead_shape, out_dim)
        if x.is_cuda or x.shape[0] <= 4:
            return module(x) * present.unsqueeze(-1)
        lead_shape = present.shape
        flat_pres = present.reshape(-1) > 0.5
        idx = flat_pres.nonzero(as_tuple=False).squeeze(-1)
        total_n = flat_pres.shape[0]
        if idx.numel() == 0:
            return x.new_zeros((*lead_shape, out_dim))
        if idx.numel() * 4 >= total_n * 3:
            return module(x) * present.unsqueeze(-1)
        flat_x = x.reshape(total_n, x.shape[-1]).index_select(0, idx)
        out_valid = module(flat_x)
        out_flat = out_valid.new_zeros((total_n, out_dim)).index_copy(0, idx, out_valid)
        return out_flat.reshape(*lead_shape, out_dim)

    def _compact_core_attention_onnx(
        self,
        core_tokens: torch.Tensor,
        core_valid: torch.Tensor,
    ) -> tuple[torch.Tensor, torch.Tensor, torch.Tensor]:
        """Lossless dynamic token compaction before ONNX self-attention blocks.

        Compacts `(B, 68, D)` down to `(B, k, D)` where `k = max(1, max_b sum(core_valid))`
        using `TopK` + 2D flat `index_select`/`index_copy` (avoiding 3D ScatterElements),
        runs all Pre-LN Transformer blocks on the occupied tokens only, and scatters back
        to the original 68 positions while returning `(comp_core, comp_valid)` for direct
        reuse by `choice_cross_attn`.
        """
        bsz, n_tok, d = core_tokens.shape
        k = core_valid.sum(dim=1).max().long().clamp(min=1)
        comp_valid, comp_idx = torch.topk(core_valid, k, dim=1, largest=True, sorted=False)
        batch_offsets = (
            torch.arange(bsz, device=core_tokens.device, dtype=comp_idx.dtype) * n_tok
        ).unsqueeze(1)
        flat_idx = (comp_idx + batch_offsets).reshape(-1)
        comp_x = core_tokens.reshape(bsz * n_tok, d).index_select(0, flat_idx).reshape(bsz, k, d)
        for blk in self.attn_blocks:
            comp_x = blk(comp_x, comp_valid)
        out_flat = torch.zeros((bsz * n_tok, d), dtype=comp_x.dtype, device=comp_x.device)
        out_flat = out_flat.index_copy(0, flat_idx, comp_x.reshape(bsz * k, d))
        return out_flat.reshape(bsz, n_tok, d), comp_x, comp_valid

    def _compact_cross_attention_onnx(
        self,
        choice_tok: torch.Tensor,
        choice_present: torch.Tensor,
        comp_core: torch.Tensor,
        comp_core_valid: torch.Tensor,
    ) -> torch.Tensor:
        """Compact active pending-choice queries `(B, 32, D) -> (B, k_q, D)` before cross-attention."""
        bsz, n_q, d = choice_tok.shape
        k_q = choice_present.sum(dim=1).max().long().clamp(min=1)
        cq_valid, cq_idx = torch.topk(choice_present, k_q, dim=1, largest=True, sorted=False)
        batch_offsets = (
            torch.arange(bsz, device=choice_tok.device, dtype=cq_idx.dtype) * n_q
        ).unsqueeze(1)
        flat_idx = (cq_idx + batch_offsets).reshape(-1)
        cq = choice_tok.reshape(bsz * n_q, d).index_select(0, flat_idx).reshape(bsz, k_q, d)
        co = self.choice_cross_attn(cq, cq_valid, comp_core, comp_core_valid)
        out_flat = torch.zeros((bsz * n_q, d), dtype=co.dtype, device=co.device)
        out_flat = out_flat.index_copy(0, flat_idx, co.reshape(bsz * k_q, d))
        return out_flat.reshape(bsz, n_q, d)

    def forward(self, obs: torch.Tensor) -> dict[str, torch.Tensor]:
        s = self.slices
        bsz = obs.shape[0]
        dev = obs.device

        # 1. Global token
        g_parts = [
            obs[:, s.off_global : s.off_global + s.len_global],
            obs[:, s.off_player_summary : s.off_player_summary + s.len_player_summary],
        ]
        if s.off_decision_ctx is not None and s.len_decision_ctx > 0:
            g_parts.append(obs[:, s.off_decision_ctx : s.off_decision_ctx + s.len_decision_ctx])
        global_tok = self.global_encoder(torch.cat(g_parts, dim=-1)).unsqueeze(1)  # (B, 1, D)

        # 2. Permanent tokens (30 = 15 own + 15 opp)
        perm_raw = obs[:, s.off_permanents : s.off_permanents + s.perm_rows * s.perm_slot_size].reshape(
            bsz, s.perm_rows, s.perm_slot_size
        )
        perm_present = (perm_raw[:, :, 0] > 0.5).to(dtype=obs.dtype)  # (B, 30)
        perm_top_emb = self.card_encoder(perm_raw[:, :, s.perm_top_card_offset])  # (B, 30, C)
        perm_hdr = perm_raw[:, :, : s.perm_header_size] * self.perm_hdr_scalar_mask

        src_raw = perm_raw[
            :, :, s.perm_source_start : s.perm_source_start + s.perm_max_sources * s.perm_source_stride
        ].reshape(bsz, s.perm_rows, s.perm_max_sources, s.perm_source_stride)
        src_ids = src_raw[:, :, :, 0]
        src_present = (src_ids > 0.5).to(dtype=obs.dtype)  # (B, 30, 12)
        src_card_emb = self.card_encoder(src_ids)  # (B, 30, 12, C)
        src_pos = self.source_pos_norm.expand(bsz, s.perm_rows, -1, -1)
        src_feat = self._apply_sparse_mlp(
            self.source_encoder,
            torch.cat([src_card_emb, src_raw[:, :, :, 1:3], src_pos], dim=-1),
            src_present,
            self.card_dim,
        )

        src_flat = src_feat.reshape(bsz * s.perm_rows, s.perm_max_sources, self.card_dim)
        src_mask_flat = src_present.reshape(bsz * s.perm_rows, s.perm_max_sources)
        src_pool = self._masked_mean_max(src_flat, src_mask_flat).reshape(bsz, s.perm_rows, 2 * self.card_dim)

        if self.has_linked_ids:
            # Permutation-invariant sum pool over visible linked card IDs
            linked_terms = []
            for loff in s.perm_linked_id_offsets:
                l_ids = perm_raw[:, :, loff]
                l_pres = (l_ids > 0.5).to(dtype=obs.dtype).unsqueeze(-1)
                linked_terms.append(self.card_encoder(l_ids) * l_pres)
            linked_emb = linked_terms[0]
            for term in linked_terms[1:]:
                linked_emb = linked_emb + term
            perm_cat = torch.cat([perm_hdr, perm_top_emb, linked_emb, src_pool], dim=-1)
        else:
            perm_cat = torch.cat([perm_hdr, perm_top_emb, src_pool], dim=-1)

        perm_tok = self._apply_sparse_mlp(self.perm_encoder, perm_cat, perm_present, self.d_model)  # (B, 30, D)

        # Source embeddings for SOURCE_SELECT (2000..2168) and BREEDING_SOURCE_SELECT (2168..2192)
        my_battle_src = src_feat[:, :14, :, :].reshape(bsz, 168, self.card_dim)
        my_breed_src = src_feat[:, 14:15, :, :].reshape(bsz, 12, self.card_dim)
        opp_breed_src = src_feat[:, 29:30, :, :].reshape(bsz, 12, self.card_dim)
        all_source_toks = torch.cat([my_battle_src, my_breed_src, opp_breed_src], dim=1)  # (B, 192, C)

        # 3. Own hand tokens (30)
        hand_raw = obs[:, s.off_own_hand : s.off_own_hand + s.hand_rows * s.hand_row_size].reshape(
            bsz, s.hand_rows, s.hand_row_size
        )
        hand_present = (hand_raw[:, :, 0] > 0.5).to(dtype=obs.dtype)
        hand_card_emb = self.card_encoder(hand_raw[:, :, 1])
        hand_scalars = hand_raw * self.hand_scalar_mask
        hand_tok = self._apply_sparse_mlp(
            self.hand_encoder,
            torch.cat([hand_scalars, hand_card_emb], dim=-1),
            hand_present,
            self.d_model,
        )

        # 4. Known zones -> 5 zone summary tokens + own_trash_tokens (45) for TRASH_EFFECT
        kz_raw = obs[:, s.off_known_zones : s.off_known_zones + s.known_rows * s.known_row_size].reshape(
            bsz, s.known_rows, s.known_row_size
        )
        kz_present = (kz_raw[:, :, 0] > 0.5).to(dtype=obs.dtype)
        kz_card_emb = self.card_encoder(kz_raw[:, :, 1])
        kz_scalars = kz_raw * self.kz_scalar_mask
        kz_tok = self._apply_sparse_mlp(
            self.zone_card_encoder,
            torch.cat([kz_scalars, kz_card_emb], dim=-1),
            kz_present,
            self.card_dim,
        )
        own_trash_toks = kz_tok[:, 0:45, :]  # (B, 45, C)

        z0 = self._masked_mean_max(kz_tok[:, 0:45, :], kz_present[:, 0:45])
        z1 = self._masked_mean_max(kz_tok[:, 45:90, :], kz_present[:, 45:90])
        z2 = self._masked_mean_max(kz_tok[:, 90:100, :], kz_present[:, 90:100])
        z3 = self._masked_mean_max(kz_tok[:, 100:110, :], kz_present[:, 100:110])
        z4 = self._masked_mean_max(kz_tok[:, 110:120, :], kz_present[:, 110:120])

        if s.off_decklist is not None and s.decklist_rows > 0:
            dl_raw = obs[
                :, s.off_decklist : s.off_decklist + s.decklist_rows * s.decklist_row_size
            ].reshape(bsz, s.decklist_rows, s.decklist_row_size)
            dl_present = (dl_raw[:, :, 0] > 0.5).to(dtype=obs.dtype)
            dl_emb = self.card_encoder(dl_raw[:, :, 1])
            dl_scalars = dl_raw * self.dl_scalar_mask
            dl_tok = self._apply_sparse_mlp(
                self.deck_card_encoder,
                torch.cat([dl_scalars, dl_emb], dim=-1),
                dl_present,
                self.card_dim,
            )
            z5 = self._masked_mean_max(dl_tok, dl_present)
            z5_valid = (dl_present.sum(dim=1, keepdim=True) > 0.5).to(dtype=obs.dtype)
        else:
            z5 = torch.zeros((bsz, 2 * self.card_dim), dtype=obs.dtype, device=dev)
            z5_valid = torch.zeros((bsz, 1), dtype=obs.dtype, device=dev)

        if s.off_lingering is not None and s.lingering_rows > 0:
            lg_raw = obs[
                :, s.off_lingering : s.off_lingering + s.lingering_rows * s.lingering_row_size
            ].reshape(bsz, s.lingering_rows, s.lingering_row_size)
            lg_present = (lg_raw[:, :, 0] > 0.5).to(dtype=obs.dtype)
            lg_emb = self.card_encoder(lg_raw[:, :, 1])
            lg_scalars = lg_raw * self.lg_scalar_mask
            lg_tok = self._apply_sparse_mlp(
                self.lingering_encoder,
                torch.cat([lg_scalars, lg_emb], dim=-1),
                lg_present,
                self.card_dim,
            )
            z6 = self._masked_mean_max(lg_tok, lg_present)
            z6_valid = (lg_present.sum(dim=1, keepdim=True) > 0.5).to(dtype=obs.dtype)
        else:
            z6 = torch.zeros((bsz, 2 * self.card_dim), dtype=obs.dtype, device=dev)
            z6_valid = torch.zeros((bsz, 1), dtype=obs.dtype, device=dev)

        zone_pool_list = [z0, z1, z2, z3, z4, z5, z6]
        zone_valid_list = [
            (kz_present[:, 0:45].sum(dim=1, keepdim=True) > 0.5).to(dtype=obs.dtype),
            (kz_present[:, 45:90].sum(dim=1, keepdim=True) > 0.5).to(dtype=obs.dtype),
            (kz_present[:, 90:100].sum(dim=1, keepdim=True) > 0.5).to(dtype=obs.dtype),
            (kz_present[:, 100:110].sum(dim=1, keepdim=True) > 0.5).to(dtype=obs.dtype),
            (kz_present[:, 110:120].sum(dim=1, keepdim=True) > 0.5).to(dtype=obs.dtype),
            z5_valid,
            z6_valid,
        ]
        if self.has_queued_effects:
            qe_raw = obs[
                :, s.off_queued : s.off_queued + s.queued_rows * s.queued_row_size
            ].reshape(bsz, s.queued_rows, s.queued_row_size)
            qe_present = (qe_raw[:, :, 0] > 0.5).to(dtype=obs.dtype)
            qe_src_emb = self.card_encoder(qe_raw[:, :, 1])
            qe_host_emb = self.card_encoder(qe_raw[:, :, 2])
            qe_scalars = qe_raw * self.qe_scalar_mask
            qe_tok = self._apply_sparse_mlp(
                self.queued_encoder,
                torch.cat([qe_scalars, qe_src_emb, qe_host_emb], dim=-1),
                qe_present,
                self.card_dim,
            )
            z7 = self._masked_mean_max(qe_tok, qe_present)
            z7_valid = (qe_present.sum(dim=1, keepdim=True) > 0.5).to(dtype=obs.dtype)
            zone_pool_list.append(z7)
            zone_valid_list.append(z7_valid)

        zone_pools = torch.stack(zone_pool_list, dim=1)  # (B, 7 or 8, 2*C)
        zone_eye = self.zone_eye.unsqueeze(0).expand(bsz, -1, -1)
        zone_tok = self.zone_pool_proj(torch.cat([zone_pools, zone_eye], dim=-1))
        zone_valid = torch.cat(zone_valid_list, dim=1)
        zone_tok = zone_tok * zone_valid.unsqueeze(-1)

        # 5. Core Self-Attention over 68 tokens (1 global + 30 perms + 30 hand + 7 zones/lingering)
        core_tokens = torch.cat([global_tok, perm_tok, hand_tok, zone_tok], dim=1)  # (B, 68, D)
        core_valid = torch.cat(
            [torch.ones((bsz, 1), dtype=obs.dtype, device=dev), perm_present, hand_present, zone_valid],
            dim=1,
        )
        core_tokens = (core_tokens + self.role_embedding(self.core_role_ids).unsqueeze(0)) * core_valid.unsqueeze(-1)
        comp_core = None
        comp_core_valid = None
        if torch.onnx.is_in_onnx_export():
            core_tokens, comp_core, comp_core_valid = self._compact_core_attention_onnx(
                core_tokens, core_valid
            )
        else:
            for blk in self.attn_blocks:
                core_tokens = blk(core_tokens, core_valid)

        # 6. Pending choice tokens (32) + cross-attention onto core tokens
        pc_raw = obs[
            :, s.off_pending_choices : s.off_pending_choices + s.pending_rows * s.pending_row_size
        ].reshape(bsz, s.pending_rows, s.pending_row_size)
        choice_present = (pc_raw[:, :, 0] > 0.5).to(dtype=obs.dtype)
        choice_src_emb = self.card_encoder(pc_raw[:, :, s.pending_src_card_offset])
        choice_page_emb = self.card_encoder(pc_raw[:, :, s.pending_page_card_offset])
        pc_scalars = pc_raw * self.pc_scalar_mask
        if self.has_pending_host_card:
            choice_host_emb = self.card_encoder(pc_raw[:, :, s.pending_host_card_offset])
            choice_in = torch.cat([pc_scalars, choice_src_emb, choice_page_emb, choice_host_emb], dim=-1)
        else:
            choice_in = torch.cat([pc_scalars, choice_src_emb, choice_page_emb], dim=-1)
        choice_tok = self._apply_sparse_mlp(
            self.choice_encoder,
            choice_in,
            choice_present,
            self.d_model,
        )
        if torch.onnx.is_in_onnx_export():
            choice_tok = self._compact_cross_attention_onnx(
                choice_tok, choice_present, comp_core, comp_core_valid
            )
        elif not obs.is_cuda and bsz > 4:
            has_choice_rows = (choice_present.sum(dim=1) > 0.5).nonzero(as_tuple=False).squeeze(-1)
            if has_choice_rows.numel() == 0:
                choice_tok = choice_tok.new_zeros(choice_tok.shape)
            elif has_choice_rows.numel() * 4 < bsz * 3:
                c_sub = self.choice_cross_attn(
                    choice_tok.index_select(0, has_choice_rows),
                    choice_present.index_select(0, has_choice_rows),
                    core_tokens.index_select(0, has_choice_rows),
                    core_valid.index_select(0, has_choice_rows),
                )
                choice_tok = c_sub.new_zeros(choice_tok.shape).index_copy(0, has_choice_rows, c_sub)
            else:
                choice_tok = self.choice_cross_attn(choice_tok, choice_present, core_tokens, core_valid)
        else:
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
