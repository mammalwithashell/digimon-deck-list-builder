"""Meta-Conditioned Attention Swap Policy & Dueling Double DQN (Spec Section 6.2).

Architecture (``MetaAttentionSwapPolicy``):
  1. Own Deck Global Token ``g`` (``d_model = 128``):
     ``[OwnCurve(32), MaskedMeanMax(own_main + egg)(192), PilotGlobalSummary(6)]``
  2. Candidate/Deck Card Tokens ``X`` (``(B, N, 128)``):
     ``[CardRaw(96), copy_frac, in_deck, can_remove, can_add, is_locked,
       min_frac, max_frac, CardTelemetry(10), has_card_telemetry]``
  3. Opponent Tokens ``Z`` (``(B, K, 128)``):
     ``[OppDeckPoolMeanMax(192), OppCurve(32), OppGameplaySig(12),
       FieldContext(4), MatchupDiagnostics(10), has_matchup_diag]``
  4. 2 layers of PR #818's ``PreLNAttentionBlock`` over ``[g, X]`` (strictly
     permutation-equivariant over cards; variable ``N``).
  5. PR #818's ``CrossAttentionBlock``: card tokens ``X`` attend over opponent
     tokens ``Z`` (strictly permutation-invariant over opponents; variable ``K``).
  6. Dueling Factorized ``(cut, add, STOP)`` Pointer Head:
       - ``V(s) = w_V^T h_g``
       - ``s_cut(i) = w_cut^T h_i``, ``s_add(k) = w_add^T h_k``
       - ``s_ctx(i, k) = Q_cut(h_i)^T K_add(h_k) / sqrt(d_p)``
       - ``s_sub(i, k) = e_i^T W_sub e_k`` over frozen 48-dim ``PilotBakedCardEmbed``
       - ``s_curve(i, k) = w_delta^T delta_curve(d, i -> k)`` (optional)
       - ``A(s, i -> k) = s_cut(i) + s_add(k) + s_ctx(i, k) + s_sub(i, k) + s_curve(i, k)``
       - ``A(s, STOP) = w_stop^T h_g``
       - ``Q(s, a) = V(s) + A(s, a) - mean_{a' in valid} A(s, a')`` masked strictly
         by ``action_mask``.

No DB/auth imports.
"""

from __future__ import annotations

import copy
import math
from collections import Counter
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Dict, List, Mapping, Optional, Sequence, Tuple

import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F

from digimon_gym.agents.architect_card_features import (
    CARD_RAW_DIM,
    PILOT_BAKED_DIM,
    CardFeatureBank,
)
from digimon_gym.agents.architect_curve import (
    CURVE_DIM,
    CurveMetrics,
    compute_curve_metrics,
)
from digimon_gym.agents.architect_field import MetaFieldSnapshot
from digimon_gym.agents.architect_pool import CandidatePool
from digimon_gym.agents.architect_simulator import DeckEvalReport
from digimon_gym.agents.entity_policy.entity_encoder import (
    CrossAttentionBlock,
    PreLNAttentionBlock,
)

GLOBAL_IN_DIM = CURVE_DIM + 2 * CARD_RAW_DIM + 6  # 32 + 192 + 6 = 230
CARD_TOKEN_IN_DIM = CARD_RAW_DIM + 7 + 10 + 1  # 96 + 7 + 10 + 1 = 114
OPP_TOKEN_IN_DIM = 2 * CARD_RAW_DIM + CURVE_DIM + 12 + 4 + 10 + 1  # 192 + 32 + 12 + 4 + 10 + 1 = 251


# ---------------------------------------------------------------------------
# Feature Pack Builder (State -> Policy Tensors)
# ---------------------------------------------------------------------------


@dataclass
class PolicyStateTensors:
    """Single-step unbatched numpy tensors ready for ``MetaAttentionSwapPolicy``."""

    global_feat: np.ndarray  # (GLOBAL_IN_DIM,)
    card_feats: np.ndarray  # (N, CARD_TOKEN_IN_DIM)
    card_pilot_embeds: np.ndarray  # (N, PILOT_BAKED_DIM)
    card_mask: np.ndarray  # (N,)
    opp_feats: np.ndarray  # (K, OPP_TOKEN_IN_DIM)
    opp_mask: np.ndarray  # (K,)
    action_mask: np.ndarray  # (N * N + 1,)


def build_policy_state(
    *,
    pool: CandidatePool,
    deck_counts: Mapping[str, int],
    egg_counts: Mapping[str, int],
    field_snapshot: MetaFieldSnapshot,
    feature_bank: CardFeatureBank,
    step: int = 0,
    max_swaps: int = 10,
    baseline_diagnostics: Optional[DeckEvalReport] = None,
    curve_metrics: Optional[CurveMetrics] = None,
    opp_weight_override: Optional[Mapping[str, float]] = None,
) -> PolicyStateTensors:
    """Construct variable-N, variable-K numpy inputs for ``MetaAttentionSwapPolicy``."""
    db = feature_bank.cards_db
    cm = (
        curve_metrics
        if curve_metrics is not None
        else compute_curve_metrics(deck_counts, egg_counts, cards_db=db)
    )
    full_deck: List[str] = []
    for cid, ct in egg_counts.items():
        full_deck.extend([cid] * int(ct))
    for cid, ct in deck_counts.items():
        full_deck.extend([cid] * int(ct))

    # 1. Global token (230)
    own_pool_vec = feature_bank.pool_deck_mean_max(full_deck)
    has_diag = 1.0 if baseline_diagnostics is not None else 0.0
    if baseline_diagnostics is not None:
        overall_wr = float(baseline_diagnostics.weighted_wr)
        v0_vals = [
            m.avg_v0 for m in baseline_diagnostics.matchups.values() if m.avg_v0 is not None
        ]
        avg_v0 = float(sum(v0_vals) / len(v0_vals)) if v0_vals else 0.0
        b_vals = [m.brick_rate for m in baseline_diagnostics.matchups.values()]
        avg_brick = float(sum(b_vals) / len(b_vals)) if b_vals else 0.0
    else:
        overall_wr = 0.5
        avg_v0 = 0.0
        avg_brick = cm.p_brick_mull

    step_frac = float(step) / float(max(max_swaps, 1))
    rem_frac = max(0.0, 1.0 - step_frac)
    pilot_summary = np.array(
        [overall_wr, avg_v0, avg_brick, step_frac, rem_frac, has_diag], dtype=np.float32
    )
    global_feat = np.concatenate([cm.to_vector(), own_pool_vec, pilot_summary], axis=0).astype(
        np.float32
    )

    # 2. Candidate card tokens (N, 114) + frozen pilot embeds (N, 48)
    cands = pool.candidates
    n = len(cands)
    card_feats = np.zeros((n, CARD_TOKEN_IN_DIM), dtype=np.float32)
    card_pilot_embeds = np.zeros((n, PILOT_BAKED_DIM), dtype=np.float32)
    card_mask = np.ones((n,), dtype=np.float32)

    pool_constraints = getattr(pool, "_card_constraints", {})
    for i, cid in enumerate(cands):
        raw_v = feature_bank.get_card_vector(cid)
        card_feats[i, :CARD_RAW_DIM] = raw_v
        card_pilot_embeds[i] = raw_v[:PILOT_BAKED_DIM]

        ct = int(deck_counts.get(cid, 0))
        c_obj = pool_constraints.get(cid)
        if c_obj is not None:
            min_c = c_obj.locked_count if (c_obj.locked and c_obj.locked_count is not None) else c_obj.min_count
            max_c = c_obj.locked_count if (c_obj.locked and c_obj.locked_count is not None) else (c_obj.max_count if c_obj.max_count is not None else 4)
        else:
            min_c, max_c = 0, 4
        is_locked = 1.0 if (c_obj is not None and c_obj.locked) else 0.0

        card_feats[i, 96] = float(ct) / float(max(max_c, 1))
        card_feats[i, 97] = 1.0 if ct > 0 else 0.0
        card_feats[i, 98] = 1.0 if ct > min_c else 0.0
        card_feats[i, 99] = 1.0 if ct < max_c else 0.0
        card_feats[i, 100] = is_locked
        card_feats[i, 101] = float(min_c) / 4.0
        card_feats[i, 102] = float(max_c) / 4.0

        tc = baseline_diagnostics.cards.get(cid) if baseline_diagnostics is not None else None
        if tc is not None:
            card_feats[i, 103] = float(tc.seen_in_hand_rate)
            card_feats[i, 104] = float(tc.play_conversion)
            card_feats[i, 105] = float(tc.dead_in_hand_rate)
            card_feats[i, 106] = float(tc.gih_wr_delta)
            card_feats[i, 107] = float(tc.entered_wr_delta)
            card_feats[i, 108] = (
                min(float(tc.avg_first_entry_turn) / 10.0, 2.0)
                if tc.avg_first_entry_turn is not None
                else 0.0
            )
            card_feats[i, 109] = min(float(tc.avg_memory_paid) / 10.0, 2.0)
            card_feats[i, 110] = float(tc.mean_dv_on_draw or 0.0)
            card_feats[i, 111] = float(tc.mean_dv_on_play or 0.0)
            card_feats[i, 112] = min(float(tc.opportunities) / 20.0, 2.0)
            card_feats[i, 113] = 1.0

    # 3. Opponent tokens (K, 251)
    slots = [s for s in field_snapshot.opponents if s.deck_pool]
    k_opps = max(len(slots), 1)
    opp_feats = np.zeros((k_opps, OPP_TOKEN_IN_DIM), dtype=np.float32)
    opp_mask = np.zeros((k_opps,), dtype=np.float32)

    for j, slot in enumerate(slots):
        opp_mask[j] = 1.0
        pool_vec = feature_bank.pool_deck_pool_mean_max(
            [(e.cards, e.weight) for e in slot.deck_pool]
        )
        rep_curve = compute_curve_metrics(
            Counter(slot.deck_pool[0].cards), {}, cards_db=db
        ).to_vector()
        w_j = (
            float(opp_weight_override[slot.archetype])
            if (opp_weight_override is not None and slot.archetype in opp_weight_override)
            else float(slot.weight)
        )
        threat_ratio = (
            float(slot.threat_adjusted_share) / max(float(slot.raw_attendance_share), 1e-4)
            if slot.raw_attendance_share > 0
            else 1.0
        )

        opp_feats[j, 0:192] = pool_vec
        opp_feats[j, 192:224] = rep_curve
        diag = (
            baseline_diagnostics.matchups.get(slot.archetype)
            if baseline_diagnostics is not None
            else None
        )
        if diag is not None:
            sig = list(diag.opp_gameplay_signature)[:12]
            sig.extend([0.0] * (12 - len(sig)))
            opp_feats[j, 224:236] = np.asarray(sig, dtype=np.float32)
        opp_feats[j, 236] = w_j
        opp_feats[j, 237] = min(threat_ratio, 3.0)
        opp_feats[j, 238] = float(slot.meta_velocity)
        opp_feats[j, 239] = float(slot.list_variance)

        if diag is not None:
            opp_feats[j, 240] = float(diag.wr)
            opp_feats[j, 241] = w_j * (1.0 - float(diag.wr))  # loss_mass under active w_j
            opp_feats[j, 242] = float(diag.wr_first if diag.wr_first is not None else diag.wr)
            opp_feats[j, 243] = float(diag.wr_second if diag.wr_second is not None else diag.wr)
            opp_feats[j, 244] = min(float(diag.avg_turns_loss or 8.0) / 15.0, 2.0)
            opp_feats[j, 245] = float(diag.avg_sec_margin)
            opp_feats[j, 246] = min(float(diag.avg_opp_sec_on_loss or 2.0) / 5.0, 2.0)
            opp_feats[j, 247] = float(diag.brick_rate)
            opp_feats[j, 248] = float(diag.avg_v0 or 0.0)
            opp_feats[j, 249] = float(diag.avg_min_dv or 0.0)
            opp_feats[j, 250] = 1.0

    action_mask = pool.get_action_mask(deck_counts)
    return PolicyStateTensors(
        global_feat=global_feat,
        card_feats=card_feats,
        card_pilot_embeds=card_pilot_embeds,
        card_mask=card_mask,
        opp_feats=opp_feats,
        opp_mask=opp_mask,
        action_mask=action_mask,
    )


# ---------------------------------------------------------------------------
# MetaAttentionSwapPolicy Neural Network
# ---------------------------------------------------------------------------


class MetaAttentionSwapPolicy(nn.Module):
    """Variable-N, variable-K Dueling Factorized Attention Swap Policy."""

    def __init__(
        self,
        *,
        d_model: int = 128,
        n_heads: int = 4,
        ffn_dim: int = 256,
        n_self_layers: int = 2,
        pair_dim: int = 64,
    ):
        super().__init__()
        self.d_model = int(d_model)
        self.n_heads = int(n_heads)
        self.ffn_dim = int(ffn_dim)
        self.n_self_layers = int(n_self_layers)
        self.pair_dim = int(pair_dim)

        self.global_proj = nn.Sequential(
            nn.Linear(GLOBAL_IN_DIM, self.d_model),
            nn.LayerNorm(self.d_model),
            nn.GELU(),
        )
        self.card_proj = nn.Sequential(
            nn.Linear(CARD_TOKEN_IN_DIM, self.d_model),
            nn.LayerNorm(self.d_model),
            nn.GELU(),
        )
        self.opp_proj = nn.Sequential(
            nn.Linear(OPP_TOKEN_IN_DIM, self.d_model),
            nn.LayerNorm(self.d_model),
            nn.GELU(),
        )

        # 2 layers of Pre-LN self-attention over [global, card_tokens]
        self.self_blocks = nn.ModuleList(
            [
                PreLNAttentionBlock(
                    d_model=self.d_model, n_heads=self.n_heads, ffn_dim=self.ffn_dim
                )
                for _ in range(self.n_self_layers)
            ]
        )

        # Cross-attention: [global, card_tokens] attend over opponent tokens Z
        self.cross_opp = CrossAttentionBlock(d_model=self.d_model, n_heads=self.n_heads)

        # Permutation-invariant meta-weighted room context FiLM conditioning:
        # z_room = sum_k w_k * z_k directly modulates card representations by room shares.
        self.room_film = nn.Sequential(
            nn.Linear(self.d_model, self.d_model * 2),
            nn.GELU(),
            nn.Linear(self.d_model * 2, self.d_model * 2),
        )

        # Dueling Factorized Pointer Head
        self.val_head = nn.Linear(self.d_model, 1)
        self.stop_head = nn.Linear(self.d_model, 1)
        self.cut_head = nn.Linear(self.d_model, 1)
        self.add_head = nn.Linear(self.d_model, 1)

        self.q_cut = nn.Linear(self.d_model, self.pair_dim)
        self.k_add = nn.Linear(self.d_model, self.pair_dim)

        # Raw 48-dim PilotBakedCardEmbed substitution bilinear residual: e_i^T W_sub e_k
        self.w_sub = nn.Parameter(torch.zeros(PILOT_BAKED_DIM, PILOT_BAKED_DIM))
        nn.init.eye_(self.w_sub)
        self.sub_scale = nn.Parameter(torch.tensor(0.1, dtype=torch.float32))

        # Analytical delta_curve linear head (32 -> 1)
        self.curve_delta_head = nn.Linear(CURVE_DIM, 1, bias=False)

        self.provenance: Dict[str, Any] = {}

    def forward(
        self,
        global_feat: torch.Tensor,  # (B, GLOBAL_IN_DIM)
        card_feats: torch.Tensor,  # (B, N, CARD_TOKEN_IN_DIM)
        card_pilot_embeds: torch.Tensor,  # (B, N, PILOT_BAKED_DIM)
        card_mask: torch.Tensor,  # (B, N)
        opp_feats: torch.Tensor,  # (B, K, OPP_TOKEN_IN_DIM)
        opp_mask: torch.Tensor,  # (B, K)
        action_mask: Optional[torch.Tensor] = None,  # (B, N*N + 1)
        delta_curve: Optional[torch.Tensor] = None,  # optional (B, N, N, 32)
    ) -> torch.Tensor:
        """Return Dueling Q-values of shape ``(B, N*N + 1)`` (index 0 = STOP)."""
        bsz, n_cards, _ = card_feats.shape

        g_tok = self.global_proj(global_feat).unsqueeze(1)  # (B, 1, D)
        c_tok = self.card_proj(card_feats) * card_mask.unsqueeze(-1)  # (B, N, D)
        z_tok = self.opp_proj(opp_feats) * opp_mask.unsqueeze(-1)  # (B, K, D)

        # Normalize opponent room weights from opp_feats[..., 236] (strictly permutation-equivariant)
        opp_w = opp_feats[:, :, 236].clamp(min=0.0) * opp_mask  # (B, K)
        opp_w_sum = opp_w.sum(dim=-1, keepdim=True)
        fallback_w = opp_mask / opp_mask.sum(dim=-1, keepdim=True).clamp(min=1.0)
        opp_w_norm = torch.where(
            opp_w_sum > 1e-6,
            opp_w / opp_w_sum.clamp(min=1e-6),
            fallback_w,
        ).unsqueeze(-1)  # (B, K, 1)

        z_room = (z_tok * opp_w_norm).sum(dim=1)  # (B, D)
        z_weighted = z_tok * (0.2 + 1.6 * opp_w_norm)

        seq = torch.cat([g_tok, c_tok], dim=1)  # (B, 1+N, D)
        g_mask = torch.ones((bsz, 1), dtype=card_mask.dtype, device=card_mask.device)
        seq_mask = torch.cat([g_mask, card_mask], dim=1)

        for blk in self.self_blocks:
            seq = blk(seq, seq_mask)

        # Cross-attend onto weight-modulated opponent tokens Z (strictly permutation-invariant over K)
        seq = self.cross_opp(seq, seq_mask, z_weighted, opp_mask)

        h_g = seq[:, 0, :] + z_room  # (B, D)
        gamma, beta = self.room_film(z_room).chunk(2, dim=-1)  # (B, D) each
        h_c = seq[:, 1:, :] * (1.0 + gamma.unsqueeze(1)) + beta.unsqueeze(1)  # (B, N, D)

        # Dueling baseline V(s) and STOP advantage
        v_s = self.val_head(h_g)  # (B, 1)
        a_stop = self.stop_head(h_g)  # (B, 1)

        # Factorized cut/add marginals + contextual bilinear synergy
        s_cut = self.cut_head(h_c).squeeze(-1)  # (B, N)
        s_add = self.add_head(h_c).squeeze(-1)  # (B, N)
        q_c = self.q_cut(h_c)  # (B, N, Dp)
        k_a = self.k_add(h_c)  # (B, N, Dp)
        s_ctx = torch.matmul(q_c, k_a.transpose(-2, -1)) / math.sqrt(float(self.pair_dim))  # (B, N, N)

        # Raw frozen PilotBakedCardEmbed substitution residual: e_i^T W_sub e_k
        e_norm = F.normalize(card_pilot_embeds, dim=-1, eps=1e-6)
        s_sub = self.sub_scale * torch.matmul(torch.matmul(e_norm, self.w_sub), e_norm.transpose(-2, -1))

        a_pairs = s_cut.unsqueeze(2) + s_add.unsqueeze(1) + s_ctx + s_sub  # (B, N, N)
        if delta_curve is not None:
            a_pairs = a_pairs + self.curve_delta_head(delta_curve).squeeze(-1)

        adv = torch.cat([a_stop, a_pairs.reshape(bsz, n_cards * n_cards)], dim=1)  # (B, 1 + N*N)

        if action_mask is not None:
            valid = action_mask.to(dtype=adv.dtype) > 0.5
            valid_f = valid.to(dtype=adv.dtype)
            denom = valid_f.sum(dim=-1, keepdim=True).clamp(min=1.0)
            adv_mean = (adv * valid_f).sum(dim=-1, keepdim=True) / denom
            q_vals = v_s + (adv - adv_mean)
            q_vals = q_vals.masked_fill(~valid, -1e9)
            return q_vals

        adv_mean = adv.mean(dim=-1, keepdim=True)
        return v_s + (adv - adv_mean)

    def save(self, path: str | Path, *, metadata: Optional[Mapping[str, Any]] = None) -> None:
        p = Path(path)
        p.parent.mkdir(parents=True, exist_ok=True)
        torch.save(
            {
                "schema": "architect-attention-policy-v1",
                "config": {
                    "d_model": self.d_model,
                    "n_heads": self.n_heads,
                    "ffn_dim": self.ffn_dim,
                    "n_self_layers": self.n_self_layers,
                    "pair_dim": self.pair_dim,
                },
                "provenance": dict(self.provenance),
                "metadata": dict(metadata or {}),
                "state_dict": self.state_dict(),
            },
            p,
        )

    @classmethod
    def load(cls, path: str | Path, *, device: str | torch.device = "cpu") -> "MetaAttentionSwapPolicy":
        payload = torch.load(Path(path), map_location=device, weights_only=False)
        cfg = payload.get("config") or {}
        model = cls(
            d_model=int(cfg.get("d_model", 128)),
            n_heads=int(cfg.get("n_heads", 4)),
            ffn_dim=int(cfg.get("ffn_dim", 256)),
            n_self_layers=int(cfg.get("n_self_layers", 2)),
            pair_dim=int(cfg.get("pair_dim", 64)),
        )
        model.load_state_dict(payload["state_dict"])
        model.provenance = dict(payload.get("provenance") or {})
        model.to(device)
        model.eval()
        return model


# ---------------------------------------------------------------------------
# Double DQN Agent Wrapper for MetaAttentionSwapPolicy
# ---------------------------------------------------------------------------


class MetaAttentionDQNAgent:
    """Double DQN training & inference wrapper for ``MetaAttentionSwapPolicy``."""

    def __init__(
        self,
        *,
        policy: Optional[MetaAttentionSwapPolicy] = None,
        lr: float = 3e-4,
        gamma: float = 0.99,
        tau: float = 0.01,
        eps_start: float = 0.8,
        eps_end: float = 0.05,
        eps_decay: float = 0.99,
        device: str | torch.device = "cpu",
    ):
        self.device = torch.device(device)
        self.policy = (policy if policy is not None else MetaAttentionSwapPolicy()).to(self.device)
        self.target = copy.deepcopy(self.policy).to(self.device)
        self.target.eval()
        self.optimizer = torch.optim.AdamW(self.policy.parameters(), lr=lr, weight_decay=1e-4)
        self.gamma = float(gamma)
        self.tau = float(tau)
        self.epsilon = float(eps_start)
        self.eps_end = float(eps_end)
        self.eps_decay = float(eps_decay)

    def _to_batch(self, state: PolicyStateTensors) -> Tuple[torch.Tensor, ...]:
        return (
            torch.from_numpy(state.global_feat).unsqueeze(0).to(self.device),
            torch.from_numpy(state.card_feats).unsqueeze(0).to(self.device),
            torch.from_numpy(state.card_pilot_embeds).unsqueeze(0).to(self.device),
            torch.from_numpy(state.card_mask).unsqueeze(0).to(self.device),
            torch.from_numpy(state.opp_feats).unsqueeze(0).to(self.device),
            torch.from_numpy(state.opp_mask).unsqueeze(0).to(self.device),
            torch.from_numpy(state.action_mask).unsqueeze(0).to(self.device),
        )

    @torch.no_grad()
    def predict_q(self, state: PolicyStateTensors) -> np.ndarray:
        self.policy.eval()
        q = self.policy(*self._to_batch(state))
        return q.squeeze(0).cpu().numpy()

    def select_action(
        self,
        state: PolicyStateTensors,
        *,
        deterministic: bool = False,
        temperature: float = 0.0,
        rng: Optional[np.random.Generator] = None,
    ) -> int:
        valid = np.where(state.action_mask > 0.5)[0]
        if len(valid) == 0:
            return 0
        gen = rng if rng is not None else np.random.default_rng()
        if not deterministic and float(gen.random()) < self.epsilon:
            return int(gen.choice(valid))
        q = self.predict_q(state)
        if temperature > 0.0:
            v_q = q[valid]
            v_q = (v_q - v_q.max()) / max(temperature, 1e-4)
            probs = np.exp(v_q)
            probs = probs / max(float(probs.sum()), 1e-12)
            return int(gen.choice(valid, p=probs))
        return int(valid[int(np.argmax(q[valid]))])

    def train_on_transitions(
        self,
        transitions: Sequence[Tuple[PolicyStateTensors, int, float, PolicyStateTensors, bool]],
    ) -> Optional[float]:
        """Double-DQN Huber update over a batch of variable-size transitions."""
        if not transitions:
            return None
        self.policy.train()
        losses: List[torch.Tensor] = []

        for s, action, reward, s_next, done in transitions:
            q_all = self.policy(*self._to_batch(s)).squeeze(0)
            q_sa = q_all[int(action)]
            with torch.no_grad():
                if done:
                    target_val = torch.tensor(float(reward), dtype=torch.float32, device=self.device)
                else:
                    q_next_online = self.policy(*self._to_batch(s_next)).squeeze(0)
                    best_next = int(torch.argmax(q_next_online).item())
                    q_next_target = self.target(*self._to_batch(s_next)).squeeze(0)[best_next]
                    target_val = float(reward) + self.gamma * q_next_target
            losses.append(F.smooth_l1_loss(q_sa, target_val))

        loss = torch.stack(losses).mean()
        self.optimizer.zero_grad()
        loss.backward()
        torch.nn.utils.clip_grad_norm_(self.policy.parameters(), 2.0)
        self.optimizer.step()

        # Soft target update
        with torch.no_grad():
            for p_src, p_tgt in zip(self.policy.parameters(), self.target.parameters()):
                p_tgt.data.mul_(1.0 - self.tau).add_(self.tau * p_src.data)

        return float(loss.item())

    def decay_epsilon(self) -> None:
        self.epsilon = max(self.eps_end, self.epsilon * self.eps_decay)

    def save(self, path: str | Path, *, metadata: Optional[Mapping[str, Any]] = None) -> None:
        self.policy.save(path, metadata=metadata)

    @classmethod
    def load(
        cls, path: str | Path, *, device: str | torch.device = "cpu", lr: float = 3e-4
    ) -> "MetaAttentionDQNAgent":
        pol = MetaAttentionSwapPolicy.load(path, device=device)
        return cls(policy=pol, lr=lr, device=device)
