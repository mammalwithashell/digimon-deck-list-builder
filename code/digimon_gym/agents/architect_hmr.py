"""Meta-Independent Matchup Store & Hindsight Meta Replay (Spec Section 6.2).

Because ``(my_deck_hash, opp_deck_hash, pilot_id) -> MatchupDiagnostics`` does
not depend on the room's meta weights ``w``, every real simulated swap
transition ``(d -> d')`` can be replayed under **16–32 synthetic meta weight
vectors ``w'``** (historical store-weeks + Dirichlet perturbations +
single-archetype hate drills) at **zero extra game simulation cost**.

Rewards are recomputed analytically for each synthetic meta ``w'``:
    ``R(d, d', w') = exp(b * WR(d', w')) - exp(b * WR(d, w'))``

No app DB/auth imports. Uses stdlib ``sqlite3`` and JSONL.
"""

from __future__ import annotations

import hashlib
import json
import math
import sqlite3
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Dict, List, Mapping, Optional, Sequence, Tuple

import numpy as np

from digimon_gym.agents.architect_card_features import CardFeatureBank
from digimon_gym.agents.architect_field import MetaFieldSnapshot
from digimon_gym.agents.architect_pool import CandidatePool
from digimon_gym.agents.architect_policy import PolicyStateTensors, build_policy_state
from digimon_gym.agents.architect_simulator import DeckEvalReport, MatchupDiagnostics
from digimon_gym.agents.architect_surrogate import MatchupRecord


def deck_hash(deck: Sequence[str]) -> str:
    return hashlib.sha256("|".join(sorted(deck)).encode("utf-8")).hexdigest()[:16]


# ---------------------------------------------------------------------------
# Meta-Independent Matchup Store (SQLite + JSONL)
# ---------------------------------------------------------------------------


class MetaIndependentMatchupStore:
    """Persistent meta-weight-independent cache of ``(my_deck, opp_deck, pilot)`` stats."""

    def __init__(self, db_path: str | Path = ":memory:"):
        self.db_path = str(db_path)
        if self.db_path != ":memory:":
            Path(self.db_path).parent.mkdir(parents=True, exist_ok=True)
        self._conn = sqlite3.connect(self.db_path, check_same_thread=False)
        self._conn.execute(
            """
            CREATE TABLE IF NOT EXISTS matchups (
                my_hash TEXT NOT NULL,
                opp_hash TEXT NOT NULL,
                pilot_id TEXT NOT NULL,
                my_deck_json TEXT NOT NULL,
                opp_deck_json TEXT NOT NULL,
                games INTEGER NOT NULL,
                wr REAL NOT NULL,
                wr_first REAL,
                wr_second REAL,
                sec_margin REAL NOT NULL,
                turns_norm REAL NOT NULL,
                brick_rate REAL NOT NULL,
                opp_sig_json TEXT NOT NULL,
                symmetric_pilots INTEGER NOT NULL,
                PRIMARY KEY (my_hash, opp_hash, pilot_id)
            )
            """
        )
        self._conn.commit()

    def close(self) -> None:
        self._conn.close()

    def put_record(self, rec: MatchupRecord) -> None:
        mh = deck_hash(rec.my_deck)
        oh = deck_hash(rec.opp_deck)
        self._conn.execute(
            """
            INSERT INTO matchups (
                my_hash, opp_hash, pilot_id, my_deck_json, opp_deck_json,
                games, wr, wr_first, wr_second, sec_margin, turns_norm,
                brick_rate, opp_sig_json, symmetric_pilots
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(my_hash, opp_hash, pilot_id) DO UPDATE SET
                games = excluded.games,
                wr = excluded.wr,
                wr_first = excluded.wr_first,
                wr_second = excluded.wr_second,
                sec_margin = excluded.sec_margin,
                turns_norm = excluded.turns_norm,
                brick_rate = excluded.brick_rate,
                opp_sig_json = excluded.opp_sig_json,
                symmetric_pilots = excluded.symmetric_pilots
            """,
            (
                mh,
                oh,
                rec.pilot_id,
                json.dumps(list(rec.my_deck)),
                json.dumps(list(rec.opp_deck)),
                int(rec.games),
                float(rec.wr),
                rec.wr_first,
                rec.wr_second,
                float(rec.sec_margin),
                float(rec.turns_norm),
                float(rec.brick_rate),
                json.dumps(list(rec.opp_gameplay_signature)),
                1 if rec.symmetric_pilots else 0,
            ),
        )
        self._conn.commit()

    def record_eval_report(
        self,
        my_deck: Sequence[str],
        field_snapshot: MetaFieldSnapshot,
        report: DeckEvalReport,
    ) -> int:
        """Persist every matchup from a ``DeckEvalReport`` into the store."""
        written = 0
        opp_by_arch = {
            slot.archetype: slot.deck_pool[0].cards
            for slot in field_snapshot.opponents
            if slot.deck_pool
        }
        for arch, m in report.matchups.items():
            opp_deck = opp_by_arch.get(arch)
            if not opp_deck:
                continue
            games = m.wins + m.losses + m.draws
            if games <= 0:
                continue
            avg_t = m.avg_turns_win or m.avg_turns_loss or 8.0
            self.put_record(
                MatchupRecord(
                    my_deck=list(my_deck),
                    opp_deck=list(opp_deck),
                    pilot_id=report.pilot_id,
                    games=games,
                    wr=m.wr,
                    wr_first=m.wr_first,
                    wr_second=m.wr_second,
                    sec_margin=m.avg_sec_margin,
                    turns_norm=min(float(avg_t) / 15.0, 2.0),
                    brick_rate=m.brick_rate,
                    opp_gameplay_signature=list(m.opp_gameplay_signature),
                    symmetric_pilots=(m.opponent_pilot_id == report.pilot_id),
                )
            )
            written += 1
        return written

    def get(
        self, my_deck: Sequence[str], opp_deck: Sequence[str], pilot_id: str
    ) -> Optional[MatchupRecord]:
        mh, oh = deck_hash(my_deck), deck_hash(opp_deck)
        row = self._conn.execute(
            "SELECT my_deck_json, opp_deck_json, pilot_id, games, wr, wr_first, wr_second, "
            "sec_margin, turns_norm, brick_rate, opp_sig_json, symmetric_pilots "
            "FROM matchups WHERE my_hash=? AND opp_hash=? AND pilot_id=?",
            (mh, oh, pilot_id),
        ).fetchone()
        if row is None:
            return None
        return MatchupRecord(
            my_deck=json.loads(row[0]),
            opp_deck=json.loads(row[1]),
            pilot_id=str(row[2]),
            games=int(row[3]),
            wr=float(row[4]),
            wr_first=float(row[5]) if row[5] is not None else None,
            wr_second=float(row[6]) if row[6] is not None else None,
            sec_margin=float(row[7]),
            turns_norm=float(row[8]),
            brick_rate=float(row[9]),
            opp_gameplay_signature=json.loads(row[10]),
            symmetric_pilots=bool(row[11]),
        )

    def all_records(self) -> List[MatchupRecord]:
        rows = self._conn.execute(
            "SELECT my_deck_json, opp_deck_json, pilot_id, games, wr, wr_first, wr_second, "
            "sec_margin, turns_norm, brick_rate, opp_sig_json, symmetric_pilots FROM matchups"
        ).fetchall()
        return [
            MatchupRecord(
                my_deck=json.loads(r[0]),
                opp_deck=json.loads(r[1]),
                pilot_id=str(r[2]),
                games=int(r[3]),
                wr=float(r[4]),
                wr_first=float(r[5]) if r[5] is not None else None,
                wr_second=float(r[6]) if r[6] is not None else None,
                sec_margin=float(r[7]),
                turns_norm=float(r[8]),
                brick_rate=float(r[9]),
                opp_gameplay_signature=json.loads(r[10]),
                symmetric_pilots=bool(r[11]),
            )
            for r in rows
        ]

    def export_jsonl(self, path: str | Path) -> int:
        p = Path(path)
        p.parent.mkdir(parents=True, exist_ok=True)
        recs = self.all_records()
        with open(p, "w", encoding="utf-8") as f:
            for r in recs:
                f.write(json.dumps(r.to_dict()) + "\n")
        return len(recs)


# ---------------------------------------------------------------------------
# Hindsight Meta Replay Buffer
# ---------------------------------------------------------------------------


@dataclass
class SwapTransitionRecord:
    """Meta-independent swap transition storing per-archetype win rates before & after."""

    deck_before: Dict[str, int]
    deck_after: Dict[str, int]
    egg_counts: Dict[str, int]
    action_id: int
    step: int
    max_swaps: int
    done: bool
    wr_before_by_arch: Dict[str, float]
    wr_after_by_arch: Dict[str, float]
    field_snapshot: MetaFieldSnapshot
    diag_before: Optional[DeckEvalReport] = None
    diag_after: Optional[DeckEvalReport] = None


def sample_synthetic_meta_weights(
    archetypes: Sequence[str],
    base_weights: Mapping[str, float],
    *,
    n_samples: int = 16,
    historical_metas: Sequence[Mapping[str, float]] = (),
    rng: Optional[np.random.Generator] = None,
) -> List[Dict[str, float]]:
    """Sample ``n_samples`` diverse meta weight vectors ``w'`` over *archetypes*.

    Mixes:
      1. The original observed room weights
      2. Historical store-week meta snapshots (if provided)
      3. Single-archetype hate drills (80% weight on one opponent)
      4. Dirichlet perturbations around the observed room weights
    """
    gen = rng if rng is not None else np.random.default_rng()
    archs = list(archetypes)
    k = len(archs)
    if k == 0:
        return []
    if k == 1:
        return [{archs[0]: 1.0} for _ in range(max(1, n_samples))]

    out: List[Dict[str, float]] = []

    # 1. Original weights
    base_vec = np.array([max(float(base_weights.get(a, 0.0)), 1e-4) for a in archs], dtype=np.float64)
    base_vec /= base_vec.sum()
    out.append({a: float(w) for a, w in zip(archs, base_vec)})

    # 2. Historical store-weeks
    for hist in historical_metas:
        if len(out) >= n_samples:
            break
        hv = np.array([max(float(hist.get(a, 0.0)), 1e-4) for a in archs], dtype=np.float64)
        hv /= hv.sum()
        out.append({a: float(w) for a, w in zip(archs, hv)})

    # 3. Single-archetype hate drills
    for focus_idx in range(k):
        if len(out) >= n_samples:
            break
        v = np.full(k, 0.20 / max(k - 1, 1), dtype=np.float64)
        v[focus_idx] = 0.80
        out.append({a: float(w) for a, w in zip(archs, v)})

    # 4. Dirichlet perturbations
    while len(out) < n_samples:
        alpha = np.clip(base_vec * 6.0, 0.4, 20.0)
        w = gen.dirichlet(alpha)
        out.append({a: float(wi) for a, wi in zip(archs, w)})

    return out[:n_samples]


def compute_hindsight_reward(
    wr_before_by_arch: Mapping[str, float],
    wr_after_by_arch: Mapping[str, float],
    weights: Mapping[str, float],
    *,
    reward_amplification: float = 10.0,
) -> float:
    """Analytically recompute exponential win-rate reward under synthetic meta ``w'``."""
    w_tot = sum(max(0.0, float(v)) for v in weights.values()) or 1.0
    wr_b = sum((max(0.0, float(w)) / w_tot) * float(wr_before_by_arch.get(a, 0.5)) for a, w in weights.items())
    wr_a = sum((max(0.0, float(w)) / w_tot) * float(wr_after_by_arch.get(a, 0.5)) for a, w in weights.items())
    return math.exp(reward_amplification * wr_a) - math.exp(reward_amplification * wr_b)


class HindsightMetaReplayBuffer:
    """Replay buffer expanding each real swap transition into K synthetic meta goals."""

    def __init__(
        self,
        *,
        capacity: int = 2000,
        hmr_k: int = 16,
        reward_amplification: float = 10.0,
        historical_metas: Sequence[Mapping[str, float]] = (),
        seed: int = 42,
    ):
        self.capacity = int(capacity)
        self.hmr_k = max(1, int(hmr_k))
        self.reward_amplification = float(reward_amplification)
        self.historical_metas = list(historical_metas)
        self._rng = np.random.default_rng(seed)
        self._buffer: List[SwapTransitionRecord] = []

    def __len__(self) -> int:
        return len(self._buffer)

    def add(self, rec: SwapTransitionRecord) -> None:
        if len(self._buffer) >= self.capacity:
            self._buffer.pop(0)
        self._buffer.append(rec)

    def sample_batch(
        self,
        *,
        batch_size: int,
        pool: CandidatePool,
        feature_bank: CardFeatureBank,
    ) -> List[Tuple[PolicyStateTensors, int, float, PolicyStateTensors, bool]]:
        """Sample transitions and relabel each under a freshly drawn synthetic meta ``w'``."""
        if not self._buffer:
            return []

        n_pick = min(batch_size, len(self._buffer) * self.hmr_k)
        out: List[Tuple[PolicyStateTensors, int, float, PolicyStateTensors, bool]] = []

        for _ in range(n_pick):
            rec = self._buffer[int(self._rng.integers(0, len(self._buffer)))]
            archs = [s.archetype for s in rec.field_snapshot.opponents if s.deck_pool]
            base_w = {s.archetype: s.weight for s in rec.field_snapshot.opponents}
            synth_list = sample_synthetic_meta_weights(
                archs,
                base_w,
                n_samples=self.hmr_k,
                historical_metas=self.historical_metas,
                rng=self._rng,
            )
            w_prime = synth_list[int(self._rng.integers(0, len(synth_list)))] if synth_list else base_w

            reward = compute_hindsight_reward(
                rec.wr_before_by_arch,
                rec.wr_after_by_arch,
                w_prime,
                reward_amplification=self.reward_amplification,
            )
            s_before = build_policy_state(
                pool=pool,
                deck_counts=rec.deck_before,
                egg_counts=rec.egg_counts,
                field_snapshot=rec.field_snapshot,
                feature_bank=feature_bank,
                step=rec.step,
                max_swaps=rec.max_swaps,
                baseline_diagnostics=rec.diag_before,
                opp_weight_override=w_prime,
            )
            s_after = build_policy_state(
                pool=pool,
                deck_counts=rec.deck_after,
                egg_counts=rec.egg_counts,
                field_snapshot=rec.field_snapshot,
                feature_bank=feature_bank,
                step=min(rec.step + 1, rec.max_swaps),
                max_swaps=rec.max_swaps,
                baseline_diagnostics=rec.diag_after,
                opp_weight_override=w_prime,
            )
            out.append((s_before, rec.action_id, reward, s_after, rec.done))

        return out
