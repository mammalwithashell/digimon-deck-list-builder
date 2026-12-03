"""Pairwise Matchup Surrogate Ensemble for Architect v2 (Spec Section 6.1).

Predicts matchup outcomes for any ``(my_deck, opp_deck, pilot)`` pair using:
  1. ``PreLNAttentionBlock`` (1 layer) over own-deck unique card tokens ``H_A``
  2. ``PreLNAttentionBlock`` (1 layer) over opponent-deck unique card tokens ``H_B``
  3. Bidirectional ``CrossAttentionBlock`` (``H_A <- CrossAttn(H_A, H_B)`` and
     ``H_B <- CrossAttn(H_B, H_A)``) capturing card-vs-card counterplay
  4. Pooled ``[MaskedMeanMax(H_A), MaskedMeanMax(H_B), OwnCurve(32),
     OppCurve(32), OppGameplaySig(12), PilotDescriptor(16)]`` fed into a
     Deep Ensemble of ``E = 5`` multi-task MLP heads outputting
     ``[wr_logit, wr_first_logit, wr_second_logit, sec_margin, turns_norm, brick_rate]``.

Training uses game-count-weighted Binomial NLL on win rates + Huber loss on
auxiliary continuous targets, with automatic symmetry augmentation
``(A, B, wr, margin) -> (B, A, 1 - wr, -margin)``.

No DB/auth imports.
"""

from __future__ import annotations

import hashlib
import json
import logging
import math
import sqlite3
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any, Dict, Iterable, List, Mapping, Optional, Sequence, Tuple

import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F

from digimon_gym.agents.architect_card_features import CARD_RAW_DIM, CardFeatureBank
from digimon_gym.agents.architect_curve import CURVE_DIM, compute_curve_metrics_for_deck
from digimon_gym.agents.entity_policy.entity_encoder import (
    CrossAttentionBlock,
    PreLNAttentionBlock,
)

logger = logging.getLogger(__name__)

OPP_SIG_DIM = 12
PILOT_DESC_DIM = 16
MAX_UNIQUE_CARDS = 32
SURROGATE_TARGETS = 6  # wr_logit, wr_first_logit, wr_second_logit, sec_margin, turns_norm, brick_rate


# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------


def encode_pilot_descriptor(pilot_id: str) -> np.ndarray:
    """Deterministic 16-float descriptor for a pilot identifier."""
    vec = np.zeros(PILOT_DESC_DIM, dtype=np.float32)
    low = (pilot_id or "greedy").strip().lower()
    if low == "greedy":
        vec[0] = 1.0
    elif low == "random":
        vec[1] = 1.0
    elif "v3" in low:
        vec[2] = 1.0
    elif "v2" in low:
        vec[3] = 1.0
    else:
        vec[4] = 1.0
    if "specialist" in low or "spec" in low:
        vec[5] = 1.0
    elif "generalist" in low or "gen" in low:
        vec[6] = 1.0
    # Deterministic hash signature in remaining dims [7..16]
    digest = hashlib.blake2b(low.encode("utf-8"), digest_size=9).digest()
    for i, b in enumerate(digest):
        vec[7 + i] = (float(b) / 127.5) - 1.0
    return vec


def _masked_mean_max(h: torch.Tensor, mask: torch.Tensor) -> torch.Tensor:
    """Pool ``(B, L, D)`` with float mask ``(B, L)`` into ``(B, 2*D)``."""
    m = mask.unsqueeze(-1)  # (B, L, 1)
    denom = m.sum(dim=1).clamp(min=1.0)
    mean_v = (h * m).sum(dim=1) / denom
    neg_inf = (1.0 - m) * (-1e4)
    max_v = (h + neg_inf).max(dim=1).values
    # Zero out max if entire sequence was masked
    has_any = (m.sum(dim=1) > 0.5).to(h.dtype)
    max_v = max_v * has_any
    return torch.cat([mean_v, max_v], dim=-1)


def _spearman_rho(x: Sequence[float], y: Sequence[float]) -> float:
    n = len(x)
    if n < 2 or n != len(y):
        return 0.0
    rx = np.argsort(np.argsort(np.asarray(x, dtype=np.float64))).astype(np.float64)
    ry = np.argsort(np.argsort(np.asarray(y, dtype=np.float64))).astype(np.float64)
    dx = rx - rx.mean()
    dy = ry - ry.mean()
    denom = float(math.sqrt(float(np.sum(dx * dx) * np.sum(dy * dy))))
    return float(np.sum(dx * dy) / denom) if denom > 1e-12 else 0.0


# ---------------------------------------------------------------------------
# Data records & multi-source ingestion
# ---------------------------------------------------------------------------


@dataclass
class MatchupRecord:
    """One labeled ``(my_deck, opp_deck, pilot_id)`` matchup observation."""

    my_deck: List[str]
    opp_deck: List[str]
    pilot_id: str
    games: int
    wr: float
    wr_first: Optional[float] = None
    wr_second: Optional[float] = None
    sec_margin: float = 0.0
    turns_norm: float = 0.5
    brick_rate: float = 0.0
    opp_gameplay_signature: List[float] = field(default_factory=lambda: [0.0] * OPP_SIG_DIM)
    symmetric_pilots: bool = True

    def to_dict(self) -> dict:
        return asdict(self)

    @classmethod
    def from_dict(cls, d: Mapping[str, Any]) -> "MatchupRecord":
        sig = list(d.get("opp_gameplay_signature") or [0.0] * OPP_SIG_DIM)
        if len(sig) < OPP_SIG_DIM:
            sig.extend([0.0] * (OPP_SIG_DIM - len(sig)))
        return cls(
            my_deck=[str(c) for c in d["my_deck"]],
            opp_deck=[str(c) for c in d["opp_deck"]],
            pilot_id=str(d.get("pilot_id", "greedy")),
            games=max(1, int(d.get("games", 1))),
            wr=float(np.clip(float(d["wr"]), 0.0, 1.0)),
            wr_first=float(d["wr_first"]) if d.get("wr_first") is not None else None,
            wr_second=float(d["wr_second"]) if d.get("wr_second") is not None else None,
            sec_margin=float(d.get("sec_margin", 0.0)),
            turns_norm=float(d.get("turns_norm", 0.5)),
            brick_rate=float(d.get("brick_rate", 0.0)),
            opp_gameplay_signature=sig[:OPP_SIG_DIM],
            symmetric_pilots=bool(d.get("symmetric_pilots", True)),
        )


def augment_symmetric_records(records: Sequence[MatchupRecord]) -> List[MatchupRecord]:
    """Double symmetric-pilot records via ``(A, B, wr, margin) -> (B, A, 1-wr, -margin)``."""
    out: List[MatchupRecord] = list(records)
    for r in records:
        if not r.symmetric_pilots:
            continue
        out.append(
            MatchupRecord(
                my_deck=list(r.opp_deck),
                opp_deck=list(r.my_deck),
                pilot_id=r.pilot_id,
                games=r.games,
                wr=float(np.clip(1.0 - r.wr, 0.0, 1.0)),
                wr_first=(1.0 - r.wr_second) if r.wr_second is not None else None,
                wr_second=(1.0 - r.wr_first) if r.wr_first is not None else None,
                sec_margin=-r.sec_margin,
                turns_norm=r.turns_norm,
                brick_rate=r.brick_rate,
                opp_gameplay_signature=[0.0] * OPP_SIG_DIM,
                symmetric_pilots=False,
            )
        )
    return out


def ingest_matchup_records(
    *,
    jsonl_paths: Sequence[str | Path] = (),
    sqlite_paths: Sequence[str | Path] = (),
    eval_report_paths: Sequence[str | Path] = (),
) -> List[MatchupRecord]:
    """Ingest labeled matchup records from JSONL logs, SQLite HMR stores, or eval JSONs."""
    records: List[MatchupRecord] = []

    for jp in jsonl_paths:
        p = Path(jp)
        if not p.is_file():
            continue
        for line in p.read_text(encoding="utf-8").splitlines():
            line = line.strip()
            if not line:
                continue
            try:
                obj = json.loads(line)
                if "my_deck" in obj and "opp_deck" in obj and "wr" in obj:
                    records.append(MatchupRecord.from_dict(obj))
            except Exception:
                continue

    for sp in sqlite_paths:
        p = Path(sp)
        if not p.is_file():
            continue
        try:
            conn = sqlite3.connect(str(p))
            cur = conn.execute(
                "SELECT my_deck_json, opp_deck_json, pilot_id, games, wr, wr_first, wr_second, "
                "sec_margin, turns_norm, brick_rate, opp_sig_json, symmetric_pilots FROM matchups"
            )
            for row in cur.fetchall():
                records.append(
                    MatchupRecord(
                        my_deck=json.loads(row[0]),
                        opp_deck=json.loads(row[1]),
                        pilot_id=str(row[2]),
                        games=int(row[3]),
                        wr=float(row[4]),
                        wr_first=float(row[5]) if row[5] is not None else None,
                        wr_second=float(row[6]) if row[6] is not None else None,
                        sec_margin=float(row[7] or 0.0),
                        turns_norm=float(row[8] or 0.5),
                        brick_rate=float(row[9] or 0.0),
                        opp_gameplay_signature=json.loads(row[10]) if row[10] else [0.0] * OPP_SIG_DIM,
                        symmetric_pilots=bool(row[11]),
                    )
                )
            conn.close()
        except Exception:
            logger.debug("Failed reading sqlite matchup store %s", p, exc_info=True)

    for ep in eval_report_paths:
        p = Path(ep)
        if not p.is_file():
            continue
        try:
            obj = json.loads(p.read_text(encoding="utf-8"))
            my_deck = obj.get("my_deck")
            field_snap = obj.get("field_snapshot") or {}
            report = obj.get("report") or obj
            if not my_deck or not isinstance(report, Mapping):
                continue
            opp_decks = {}
            for slot in field_snap.get("opponents", ()):
                pool = slot.get("deck_pool") or []
                if pool and pool[0].get("cards"):
                    opp_decks[slot["archetype"]] = pool[0]["cards"]
            pilot_id = str(report.get("pilot_id", "greedy"))
            for arch, m in (report.get("matchups") or {}).items():
                opp_deck = opp_decks.get(arch)
                if not opp_deck:
                    continue
                games = int(m.get("wins", 0)) + int(m.get("losses", 0)) + int(m.get("draws", 0))
                if games <= 0:
                    continue
                avg_t = m.get("avg_turns_win") or m.get("avg_turns_loss") or 8.0
                records.append(
                    MatchupRecord(
                        my_deck=list(my_deck),
                        opp_deck=list(opp_deck),
                        pilot_id=pilot_id,
                        games=games,
                        wr=float(m.get("wr", 0.5)),
                        wr_first=m.get("wr_first"),
                        wr_second=m.get("wr_second"),
                        sec_margin=float(m.get("avg_sec_margin", 0.0)),
                        turns_norm=min(float(avg_t) / 15.0, 2.0),
                        brick_rate=float(m.get("brick_rate", 0.0)),
                        opp_gameplay_signature=list(m.get("opp_gameplay_signature") or [0.0] * OPP_SIG_DIM),
                        symmetric_pilots=(m.get("opponent_pilot_id") == pilot_id),
                    )
                )
        except Exception:
            logger.debug("Failed ingesting eval report %s", p, exc_info=True)

    return records


# ---------------------------------------------------------------------------
# PairwiseMatchupSurrogate Neural Architecture
# ---------------------------------------------------------------------------


@dataclass
class SurrogatePrediction:
    """Ensemble mean & epistemic uncertainty for one ``(my_deck, opp_deck)`` pair."""

    wr_mean: float
    wr_std: float
    wr_first_mean: float
    wr_second_mean: float
    sec_margin_mean: float
    turns_norm_mean: float
    brick_rate_mean: float

    def to_dict(self) -> dict:
        return asdict(self)


class PairwiseMatchupSurrogate(nn.Module):
    """Cross-Attention Pairwise Matchup Surrogate with a Deep Ensemble of E heads."""

    def __init__(
        self,
        *,
        d_model: int = 128,
        n_heads: int = 4,
        ffn_dim: int = 256,
        ensemble_size: int = 5,
        head_hidden: int = 192,
        dropout: float = 0.05,
    ):
        super().__init__()
        self.d_model = int(d_model)
        self.n_heads = int(n_heads)
        self.ffn_dim = int(ffn_dim)
        self.ensemble_size = int(ensemble_size)
        self.head_hidden = int(head_hidden)

        # Project [CardRaw(96), copy_frac(1)] -> d_model
        self.card_in_proj = nn.Sequential(
            nn.Linear(CARD_RAW_DIM + 1, self.d_model),
            nn.LayerNorm(self.d_model),
            nn.GELU(),
        )

        # Intra-deck synergy self-attention (1 layer each, shared weights for symmetry)
        self.self_attn = PreLNAttentionBlock(
            d_model=self.d_model, n_heads=self.n_heads, ffn_dim=self.ffn_dim
        )

        # Bidirectional cross-attention (shared weights for counterplay symmetry)
        self.cross_attn = CrossAttentionBlock(d_model=self.d_model, n_heads=self.n_heads)

        pooled_dim = 4 * self.d_model + 2 * CURVE_DIM + OPP_SIG_DIM + PILOT_DESC_DIM
        self.heads = nn.ModuleList(
            [
                nn.Sequential(
                    nn.Linear(pooled_dim, head_hidden),
                    nn.LayerNorm(head_hidden),
                    nn.GELU(),
                    nn.Dropout(dropout),
                    nn.Linear(head_hidden, head_hidden // 2),
                    nn.GELU(),
                    nn.Linear(head_hidden // 2, SURROGATE_TARGETS),
                )
                for _ in range(self.ensemble_size)
            ]
        )
        self.provenance: Dict[str, Any] = {}

    def forward(
        self,
        my_tokens: torch.Tensor,
        my_mask: torch.Tensor,
        opp_tokens: torch.Tensor,
        opp_mask: torch.Tensor,
        my_curve: torch.Tensor,
        opp_curve: torch.Tensor,
        opp_sig: torch.Tensor,
        pilot_desc: torch.Tensor,
    ) -> torch.Tensor:
        """Return raw ensemble predictions of shape ``(B, E, 6)``."""
        h_a = self.card_in_proj(my_tokens) * my_mask.unsqueeze(-1)
        h_b = self.card_in_proj(opp_tokens) * opp_mask.unsqueeze(-1)

        h_a = self.self_attn(h_a, my_mask)
        h_b = self.self_attn(h_b, opp_mask)

        h_a_cross = self.cross_attn(h_a, my_mask, h_b, opp_mask)
        h_b_cross = self.cross_attn(h_b, opp_mask, h_a, my_mask)

        pool_a = _masked_mean_max(h_a_cross, my_mask)
        pool_b = _masked_mean_max(h_b_cross, opp_mask)

        feat = torch.cat(
            [pool_a, pool_b, my_curve, opp_curve, opp_sig, pilot_desc],
            dim=-1,
        )
        outs = [head(feat) for head in self.heads]
        return torch.stack(outs, dim=1)  # (B, E, 6)

    @torch.no_grad()
    def predict_batch(
        self,
        my_decks: Sequence[Sequence[str]],
        opp_decks: Sequence[Sequence[str]],
        *,
        feature_bank: CardFeatureBank,
        pilot_id: str = "greedy",
        opp_sigs: Optional[Sequence[Sequence[float]]] = None,
        my_curves: Optional[Sequence[np.ndarray]] = None,
        opp_curves: Optional[Sequence[np.ndarray]] = None,
        device: str | torch.device = "cpu",
    ) -> List[SurrogatePrediction]:
        """Score a batch of ``(my_deck, opp_deck)`` pairs returning ensemble means & stds."""
        n = len(my_decks)
        if n == 0:
            return []
        self.eval()

        my_tok_list, my_mask_list = [], []
        opp_tok_list, opp_mask_list = [], []
        my_c_list, opp_c_list = [], []
        sig_list = []

        pilot_v = encode_pilot_descriptor(pilot_id)
        for i in range(n):
            mt, mm = feature_bank.encode_deck_tokens(my_decks[i], max_unique=MAX_UNIQUE_CARDS)
            ot, om = feature_bank.encode_deck_tokens(opp_decks[i], max_unique=MAX_UNIQUE_CARDS)
            my_tok_list.append(mt)
            my_mask_list.append(mm)
            opp_tok_list.append(ot)
            opp_mask_list.append(om)
            if my_curves is not None:
                my_c_list.append(my_curves[i])
            else:
                my_c_list.append(
                    compute_curve_metrics_for_deck(my_decks[i], cards_db=feature_bank.cards_db).to_vector()
                )
            if opp_curves is not None:
                opp_c_list.append(opp_curves[i])
            else:
                opp_c_list.append(
                    compute_curve_metrics_for_deck(opp_decks[i], cards_db=feature_bank.cards_db).to_vector()
                )
            if opp_sigs is not None:
                s = list(opp_sigs[i])[:OPP_SIG_DIM]
                s.extend([0.0] * (OPP_SIG_DIM - len(s)))
                sig_list.append(np.asarray(s, dtype=np.float32))
            else:
                sig_list.append(np.zeros(OPP_SIG_DIM, dtype=np.float32))

        dev = torch.device(device)
        raw = self.forward(
            torch.from_numpy(np.stack(my_tok_list)).to(dev),
            torch.from_numpy(np.stack(my_mask_list)).to(dev),
            torch.from_numpy(np.stack(opp_tok_list)).to(dev),
            torch.from_numpy(np.stack(opp_mask_list)).to(dev),
            torch.from_numpy(np.stack(my_c_list)).to(dev),
            torch.from_numpy(np.stack(opp_c_list)).to(dev),
            torch.from_numpy(np.stack(sig_list)).to(dev),
            torch.from_numpy(np.repeat(pilot_v[None, :], n, axis=0)).to(dev),
        ).cpu()  # (B, E, 6)

        wr_probs = torch.sigmoid(raw[:, :, 0])
        wr1_probs = torch.sigmoid(raw[:, :, 1])
        wr2_probs = torch.sigmoid(raw[:, :, 2])
        sec_m = raw[:, :, 3]
        turns = F.softplus(raw[:, :, 4])
        bricks = torch.sigmoid(raw[:, :, 5])

        out: List[SurrogatePrediction] = []
        for i in range(n):
            out.append(
                SurrogatePrediction(
                    wr_mean=float(wr_probs[i].mean().item()),
                    wr_std=float(wr_probs[i].std(unbiased=False).item()),
                    wr_first_mean=float(wr1_probs[i].mean().item()),
                    wr_second_mean=float(wr2_probs[i].mean().item()),
                    sec_margin_mean=float(sec_m[i].mean().item()),
                    turns_norm_mean=float(turns[i].mean().item()),
                    brick_rate_mean=float(bricks[i].mean().item()),
                )
            )
        return out

    def card_support(self, card_id: str, pilot_id: Optional[str] = None) -> Optional[int]:
        """Return training-record support count for *card_id* (optionally scoped to *pilot_id*).

        Returns ``None`` for legacy checkpoints that did not record card support metadata.
        """
        pilot_map = self.provenance.get("pilot_card_counts")
        global_map = self.provenance.get("card_counts")
        if not isinstance(pilot_map, Mapping) and not isinstance(global_map, Mapping):
            return None
        if pilot_id and isinstance(pilot_map, Mapping):
            candidates = [str(pilot_id), Path(str(pilot_id)).name]
            for key in candidates:
                per_card = pilot_map.get(key)
                if isinstance(per_card, Mapping):
                    return int(per_card.get(card_id, 0))
        if isinstance(global_map, Mapping):
            return int(global_map.get(card_id, 0))
        return 0

    def save(self, path: str | Path, *, metadata: Optional[Mapping[str, Any]] = None) -> None:
        p = Path(path)
        p.parent.mkdir(parents=True, exist_ok=True)
        payload = {
            "schema": "architect-surrogate-v1",
            "config": {
                "d_model": self.d_model,
                "n_heads": self.n_heads,
                "ffn_dim": self.ffn_dim,
                "ensemble_size": self.ensemble_size,
                "head_hidden": self.head_hidden,
            },
            "provenance": dict(self.provenance),
            "metadata": dict(metadata or {}),
            "state_dict": self.state_dict(),
        }
        torch.save(payload, p)

    @classmethod
    def load(cls, path: str | Path, *, device: str | torch.device = "cpu") -> "PairwiseMatchupSurrogate":
        payload = torch.load(Path(path), map_location=device, weights_only=False)
        cfg = payload.get("config") or {}
        model = cls(
            d_model=int(cfg.get("d_model", 128)),
            n_heads=int(cfg.get("n_heads", 4)),
            ffn_dim=int(cfg.get("ffn_dim", 256)),
            ensemble_size=int(cfg.get("ensemble_size", 5)),
            head_hidden=int(cfg.get("head_hidden", 192)),
        )
        model.load_state_dict(payload["state_dict"])
        model.provenance = dict(payload.get("provenance") or {})
        model.to(device)
        model.eval()
        return model


# ---------------------------------------------------------------------------
# Training Loop (Binomial NLL weighted by game count + Huber aux loss)
# ---------------------------------------------------------------------------


def _featurize_records(
    records: Sequence[MatchupRecord],
    feature_bank: CardFeatureBank,
) -> Dict[str, np.ndarray]:
    n = len(records)
    my_toks = np.zeros((n, MAX_UNIQUE_CARDS, CARD_RAW_DIM + 1), dtype=np.float32)
    my_masks = np.zeros((n, MAX_UNIQUE_CARDS), dtype=np.float32)
    opp_toks = np.zeros((n, MAX_UNIQUE_CARDS, CARD_RAW_DIM + 1), dtype=np.float32)
    opp_masks = np.zeros((n, MAX_UNIQUE_CARDS), dtype=np.float32)
    my_curves = np.zeros((n, CURVE_DIM), dtype=np.float32)
    opp_curves = np.zeros((n, CURVE_DIM), dtype=np.float32)
    opp_sigs = np.zeros((n, OPP_SIG_DIM), dtype=np.float32)
    pilot_descs = np.zeros((n, PILOT_DESC_DIM), dtype=np.float32)

    wr = np.zeros(n, dtype=np.float32)
    wr1 = np.zeros(n, dtype=np.float32)
    wr2 = np.zeros(n, dtype=np.float32)
    has_split = np.zeros(n, dtype=np.float32)
    sec_m = np.zeros(n, dtype=np.float32)
    turns = np.zeros(n, dtype=np.float32)
    bricks = np.zeros(n, dtype=np.float32)
    weights = np.zeros(n, dtype=np.float32)

    curve_cache: Dict[Tuple[str, ...], np.ndarray] = {}
    tok_cache: Dict[Tuple[str, ...], Tuple[np.ndarray, np.ndarray]] = {}

    def _get_deck(d: Sequence[str]):
        key = tuple(sorted(d))
        if key not in tok_cache:
            tok_cache[key] = feature_bank.encode_deck_tokens(d, max_unique=MAX_UNIQUE_CARDS)
            curve_cache[key] = compute_curve_metrics_for_deck(
                d, cards_db=feature_bank.cards_db
            ).to_vector()
        return tok_cache[key], curve_cache[key]

    for i, r in enumerate(records):
        (mt, mm), mc = _get_deck(r.my_deck)
        (ot, om), oc = _get_deck(r.opp_deck)
        my_toks[i], my_masks[i], my_curves[i] = mt, mm, mc
        opp_toks[i], opp_masks[i], opp_curves[i] = ot, om, oc
        opp_sigs[i] = np.asarray(r.opp_gameplay_signature[:OPP_SIG_DIM], dtype=np.float32)
        pilot_descs[i] = encode_pilot_descriptor(r.pilot_id)
        wr[i] = r.wr
        if r.wr_first is not None and r.wr_second is not None:
            wr1[i] = r.wr_first
            wr2[i] = r.wr_second
            has_split[i] = 1.0
        else:
            wr1[i] = r.wr
            wr2[i] = r.wr
        sec_m[i] = r.sec_margin
        turns[i] = r.turns_norm
        bricks[i] = r.brick_rate
        # Sub-linear saturation so huge 1000-game matches don't drown out smaller sweeps
        weights[i] = min(float(max(r.games, 1)), 200.0) / 20.0

    return {
        "my_toks": my_toks,
        "my_masks": my_masks,
        "opp_toks": opp_toks,
        "opp_masks": opp_masks,
        "my_curves": my_curves,
        "opp_curves": opp_curves,
        "opp_sigs": opp_sigs,
        "pilot_descs": pilot_descs,
        "wr": wr,
        "wr1": wr1,
        "wr2": wr2,
        "has_split": has_split,
        "sec_m": sec_m,
        "turns": turns,
        "bricks": bricks,
        "weights": weights,
    }


def train_surrogate(
    records: Sequence[MatchupRecord],
    *,
    feature_bank: CardFeatureBank,
    epochs: int = 30,
    batch_size: int = 64,
    lr: float = 1e-3,
    weight_decay: float = 1e-4,
    val_fraction: float = 0.15,
    augment_symmetry: bool = True,
    ensemble_size: int = 5,
    d_model: int = 128,
    seed: int = 42,
    device: str | torch.device = "cpu",
) -> Tuple[PairwiseMatchupSurrogate, Dict[str, Any]]:
    """Train a ``PairwiseMatchupSurrogate`` ensemble and return ``(model, metrics)``."""
    if not records:
        raise ValueError("Cannot train PairwiseMatchupSurrogate on empty records")

    rng = np.random.default_rng(seed)
    torch.manual_seed(seed)

    idx = rng.permutation(len(records))
    n_val = max(1, int(round(len(records) * val_fraction))) if len(records) >= 5 else 0
    val_recs = [records[i] for i in idx[:n_val]]
    train_recs = [records[i] for i in idx[n_val:]] if n_val > 0 else list(records)
    if augment_symmetry:
        train_recs = augment_symmetric_records(train_recs)

    tr = _featurize_records(train_recs, feature_bank)
    va = _featurize_records(val_recs, feature_bank) if val_recs else None

    dev = torch.device(device)
    model = PairwiseMatchupSurrogate(
        d_model=d_model,
        ensemble_size=ensemble_size,
    ).to(dev)
    model.provenance = dict(feature_bank.provenance())

    # Record per-pilot and global card support counts for downstream OOD regularization
    global_card_counts: Dict[str, int] = {}
    pilot_card_counts: Dict[str, Dict[str, int]] = {}
    for rec in records:
        unique_cards = set(rec.my_deck)
        p_keys = {str(rec.pilot_id), Path(str(rec.pilot_id)).name}
        for cid in unique_cards:
            global_card_counts[cid] = global_card_counts.get(cid, 0) + 1
            for pk in p_keys:
                bucket = pilot_card_counts.setdefault(pk, {})
                bucket[cid] = bucket.get(cid, 0) + 1
    model.provenance["card_counts"] = global_card_counts
    model.provenance["pilot_card_counts"] = pilot_card_counts

    opt = torch.optim.AdamW(model.parameters(), lr=lr, weight_decay=weight_decay)

    n_train = len(train_recs)
    final_train_loss = 0.0

    for _ep in range(epochs):
        model.train()
        perm = rng.permutation(n_train)
        ep_loss = 0.0
        n_batches = 0

        for start in range(0, n_train, batch_size):
            b_idx = perm[start : start + batch_size]
            out = model(
                torch.from_numpy(tr["my_toks"][b_idx]).to(dev),
                torch.from_numpy(tr["my_masks"][b_idx]).to(dev),
                torch.from_numpy(tr["opp_toks"][b_idx]).to(dev),
                torch.from_numpy(tr["opp_masks"][b_idx]).to(dev),
                torch.from_numpy(tr["my_curves"][b_idx]).to(dev),
                torch.from_numpy(tr["opp_curves"][b_idx]).to(dev),
                torch.from_numpy(tr["opp_sigs"][b_idx]).to(dev),
                torch.from_numpy(tr["pilot_descs"][b_idx]).to(dev),
            )  # (B, E, 6)

            y_wr = torch.from_numpy(tr["wr"][b_idx]).to(dev).unsqueeze(1).expand(-1, ensemble_size)
            y_wr1 = torch.from_numpy(tr["wr1"][b_idx]).to(dev).unsqueeze(1).expand(-1, ensemble_size)
            y_wr2 = torch.from_numpy(tr["wr2"][b_idx]).to(dev).unsqueeze(1).expand(-1, ensemble_size)
            y_split = torch.from_numpy(tr["has_split"][b_idx]).to(dev).unsqueeze(1).expand(-1, ensemble_size)
            y_sec = torch.from_numpy(tr["sec_m"][b_idx]).to(dev).unsqueeze(1).expand(-1, ensemble_size)
            y_turns = torch.from_numpy(tr["turns"][b_idx]).to(dev).unsqueeze(1).expand(-1, ensemble_size)
            y_brick = torch.from_numpy(tr["bricks"][b_idx]).to(dev).unsqueeze(1).expand(-1, ensemble_size)
            w = torch.from_numpy(tr["weights"][b_idx]).to(dev).unsqueeze(1).expand(-1, ensemble_size)

            # Game-count-weighted Binomial NLL (BCE with soft probability target)
            loss_wr = (F.binary_cross_entropy_with_logits(out[:, :, 0], y_wr, reduction="none") * w).mean()
            loss_wr1 = (
                F.binary_cross_entropy_with_logits(out[:, :, 1], y_wr1, reduction="none") * w * y_split
            ).mean()
            loss_wr2 = (
                F.binary_cross_entropy_with_logits(out[:, :, 2], y_wr2, reduction="none") * w * y_split
            ).mean()
            loss_aux = (
                F.huber_loss(out[:, :, 3], y_sec)
                + F.huber_loss(F.softplus(out[:, :, 4]), y_turns)
                + F.huber_loss(torch.sigmoid(out[:, :, 5]), y_brick)
            )

            loss = loss_wr + 0.25 * (loss_wr1 + loss_wr2) + 0.20 * loss_aux
            opt.zero_grad()
            loss.backward()
            torch.nn.utils.clip_grad_norm_(model.parameters(), 2.0)
            opt.step()

            ep_loss += float(loss.item())
            n_batches += 1

        final_train_loss = ep_loss / max(n_batches, 1)

    metrics: Dict[str, Any] = {
        "train_records": n_train,
        "val_records": len(val_recs),
        "epochs": epochs,
        "final_train_loss": round(final_train_loss, 5),
        "val_mae": None,
        "val_spearman_rho": None,
        "val_mean_uncertainty": None,
    }

    if va is not None and len(val_recs) > 0:
        model.eval()
        with torch.no_grad():
            v_out = model(
                torch.from_numpy(va["my_toks"]).to(dev),
                torch.from_numpy(va["my_masks"]).to(dev),
                torch.from_numpy(va["opp_toks"]).to(dev),
                torch.from_numpy(va["opp_masks"]).to(dev),
                torch.from_numpy(va["my_curves"]).to(dev),
                torch.from_numpy(va["opp_curves"]).to(dev),
                torch.from_numpy(va["opp_sigs"]).to(dev),
                torch.from_numpy(va["pilot_descs"]).to(dev),
            ).cpu()
            v_probs = torch.sigmoid(v_out[:, :, 0])
            v_mean = v_probs.mean(dim=1).numpy()
            v_std = v_probs.std(dim=1, unbiased=False).numpy()
            y_true = va["wr"]
            metrics["val_mae"] = round(float(np.mean(np.abs(v_mean - y_true))), 5)
            metrics["val_spearman_rho"] = round(_spearman_rho(v_mean, y_true), 4)
            metrics["val_mean_uncertainty"] = round(float(np.mean(v_std)), 5)

    return model, metrics
