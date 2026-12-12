"""Surrogate-Guided Beam Search & Multi-Fidelity Verification Driver (Spec Sections 6.1, 6.3).

Components:
  - ``SwapStep`` / ``SwapPlan`` dataclasses representing explainable multi-card
    swap proposals with exact per-swap ``delta_curve``, predicted WR/uncertainty,
    per-matchup deltas, and rationale tags.
  - ``SurrogateBeamSearch``: expands legal 1-card swaps (filtered by
    ``CandidatePool.get_action_mask`` + optional ``CurveGuardrails``) over up to
    ``max_swaps`` steps with ``beam_width = 16``, deduplicating transpositions
    by canonical deck hash, optimizing
    ``J(d') = sum_j w_j (mu_j(d') - beta_unc * sigma_j(d')) - lambda_curve * penalty(d')``.
    Also supports a zero-shot analytical curve + diagnostic heuristic scorer
    when no trained surrogate checkpoint is available yet.
  - ``MultiFidelityVerifier``:
    - Stage 1 (Tier-1 Live Eval): paired-seed CRN ``DeckSimulator`` over Base + Top-K
      with optional successive halving.
    - Stage 2 (Tier-2 Adaptive SPRT Shootout): wires PR #818's
      ``architect_fidelity_eval.compute_fidelity_report`` and
      ``run_v3_hybrid_campaign.evaluate_sprt_gate_decision`` over paired batches
      of 20 games, emitting ``architect-fidelity-report-v1`` + ``needs_targeted_distill``.

No DB/auth imports.
"""

from __future__ import annotations

import hashlib
import logging
import math
import time
from collections import Counter
from dataclasses import asdict, dataclass, field
from typing import Any, Callable, Dict, List, Mapping, Optional, Sequence, Tuple

import numpy as np

from digimon_gym.agents.architect_card_features import CardFeatureBank
from digimon_gym.agents.architect_curve import (
    CurveGuardrails,
    CurveMetrics,
    check_curve_guardrails,
    compute_curve_metrics,
    compute_swap_delta_curve,
)
from digimon_gym.agents.architect_field import MetaFieldSnapshot
from digimon_gym.agents.architect_pool import CandidatePool
from digimon_gym.agents.architect_simulator import DeckEvalReport, DeckSimulator
from digimon_gym.agents.architect_surrogate import PairwiseMatchupSurrogate

logger = logging.getLogger(__name__)


# ---------------------------------------------------------------------------
# Proposal dataclasses
# ---------------------------------------------------------------------------


@dataclass
class SwapStep:
    step: int
    removed: str
    added: str
    delta_curve_summary: Dict[str, float] = field(default_factory=dict)

    def to_dict(self) -> dict:
        return asdict(self)


@dataclass
class SwapPlan:
    plan_id: str
    source: str  # "hybrid" | "surrogate_beam" | "attention_policy"
    swaps: List[SwapStep]
    resulting_main_deck: List[str]
    predicted_wr: float
    predicted_wr_delta: float
    predicted_uncertainty: float
    curve_after: CurveMetrics
    top_matchup_deltas: List[Dict[str, Any]] = field(default_factory=list)
    rationale_tags: List[str] = field(default_factory=list)

    def to_dict(self) -> dict:
        return {
            "plan_id": self.plan_id,
            "source": self.source,
            "swaps": [s.to_dict() for s in self.swaps],
            "resulting_main_deck": list(self.resulting_main_deck),
            "predicted_wr": round(float(self.predicted_wr), 5),
            "predicted_wr_delta": round(float(self.predicted_wr_delta), 5),
            "predicted_uncertainty": round(float(self.predicted_uncertainty), 5),
            "curve_after": self.curve_after.to_dict(),
            "top_matchup_deltas": list(self.top_matchup_deltas),
            "rationale_tags": list(self.rationale_tags),
        }


def canonical_deck_hash(main_counts: Mapping[str, int]) -> str:
    key = "|".join(f"{k}:{v}" for k, v in sorted(main_counts.items()) if v > 0)
    return hashlib.sha256(key.encode("utf-8")).hexdigest()[:16]


def counts_to_deck_list(counts: Mapping[str, int]) -> List[str]:
    out: List[str] = []
    for cid in sorted(counts):
        ct = int(counts[cid])
        if ct > 0:
            out.extend([cid] * ct)
    return out


def compute_curve_penalty(
    metrics: CurveMetrics,
    guardrails: Optional[CurveGuardrails] = None,
) -> float:
    """Soft curve penalty for surrogate beam objective."""
    pen = 0.0
    if metrics.p_brick_mull > 0.15:
        pen += (metrics.p_brick_mull - 0.15) * 0.5
    if metrics.p_egg_matched_lv3_mull < 0.75:
        pen += (0.75 - metrics.p_egg_matched_lv3_mull) * 0.35
    if metrics.worst_searcher_whiff_rate > 0.30 and metrics.searcher_count > 0:
        pen += (metrics.worst_searcher_whiff_rate - 0.30) * 0.25
    if guardrails is not None:
        ok, violations = check_curve_guardrails(metrics, guardrails)
        if not ok:
            pen += 0.25 * len(violations)
    return pen


def compute_ood_penalty(
    base_counts: Mapping[str, int],
    cand_counts: Mapping[str, int],
    *,
    baseline_diagnostics: Optional[DeckEvalReport] = None,
    surrogate: Optional[PairwiseMatchupSurrogate] = None,
    pilot_id: str = "greedy",
    lambda_novel_card: float = 0.015,
    lambda_novel_copy: float = 0.004,
    lambda_swap_step: float = 0.002,
) -> float:
    """Trust-region & OOD extrapolation penalty for candidate swaps.

    Penalizes:
      1. Adding cards absent from *base_counts* with no baseline pilot telemetry
         (preventing neural surrogates from hallucinating large WR lifts by
         cramming unseen 1-of tech cards trained in other archetypes).
      2. Extra caution (1.5x) when the surrogate's provenance explicitly shows
         near-zero (< 5 records) support for ``(pilot_id, card_id)``.
      3. Small parsimony cost per swap step so 1–2 surgical swaps beat noisy
         6-card churn of equal predicted win rate.
    """
    pen = 0.0
    total_added = 0
    for cid, ct in cand_counts.items():
        base_ct = int(base_counts.get(cid, 0))
        added = int(ct) - base_ct
        if added <= 0:
            continue
        total_added += added
        if base_ct == 0:
            has_diag = (
                baseline_diagnostics is not None
                and cid in baseline_diagnostics.cards
                and baseline_diagnostics.cards[cid].games_seen_in_hand >= 3
            )
            if not has_diag:
                card_pen = lambda_novel_card + lambda_novel_copy * max(0, added - 1)
                if surrogate is not None:
                    sup = surrogate.card_support(cid, pilot_id=pilot_id)
                    if sup is not None and sup < 5:
                        card_pen *= 1.5
                pen += card_pen
    pen += lambda_swap_step * total_added
    return float(pen)


def _build_rationale_tags(
    base_curve: CurveMetrics,
    after_curve: CurveMetrics,
    matchup_deltas: Sequence[Mapping[str, Any]],
    baseline_diagnostics: Optional[DeckEvalReport] = None,
    swaps: Sequence[SwapStep] = (),
) -> List[str]:
    tags: List[str] = []
    if matchup_deltas:
        best_m = max(matchup_deltas, key=lambda d: d.get("delta", 0.0))
        if best_m.get("delta", 0.0) > 0.005:
            tags.append(f"improves_matchup:{best_m['archetype']}")
    if baseline_diagnostics is not None and baseline_diagnostics.matchups:
        worst_loss = max(
            baseline_diagnostics.matchups.values(), key=lambda m: m.loss_mass
        )
        for d in matchup_deltas:
            if d["archetype"] == worst_loss.archetype and d.get("delta", 0.0) > 0.0:
                tags.append(f"targets_high_loss_mass:{worst_loss.archetype}")
                break
        dead_cut = [
            s.removed
            for s in swaps
            if s.removed in baseline_diagnostics.cards
            and baseline_diagnostics.cards[s.removed].dead_in_hand_rate >= 0.30
            and baseline_diagnostics.cards[s.removed].gih_wr_delta <= 0.02
        ]
        if dead_cut:
            tags.append(f"cuts_dead_in_hand:{dead_cut[0]}")
    if after_curve.p_brick_mull < base_curve.p_brick_mull - 0.005:
        tags.append("reduces_brick_rate")
    if after_curve.p_lv3_and_legal_lv4_t2 > base_curve.p_lv3_and_legal_lv4_t2 + 0.005:
        tags.append("improves_t2_curve")
    if after_curve.worst_searcher_whiff_rate < base_curve.worst_searcher_whiff_rate - 0.01:
        tags.append("reduces_searcher_whiff")
    return tags[:5]


# ---------------------------------------------------------------------------
# Field Scorer (Surrogate Ensemble OR Zero-Shot Analytical Fallback)
# ---------------------------------------------------------------------------


class FieldDeckScorer:
    """Evaluate a candidate deck against a ``MetaFieldSnapshot`` in milliseconds."""

    def __init__(
        self,
        *,
        feature_bank: CardFeatureBank,
        field_snapshot: MetaFieldSnapshot,
        surrogate: Optional[PairwiseMatchupSurrogate] = None,
        pilot_id: str = "greedy",
        baseline_diagnostics: Optional[DeckEvalReport] = None,
        device: str = "cpu",
    ):
        self.feature_bank = feature_bank
        self.field_snapshot = field_snapshot
        self.surrogate = surrogate
        self.pilot_id = pilot_id
        self.baseline_diagnostics = baseline_diagnostics
        self.device = device

        # Precompute opponent representative decks, curves, and gameplay signatures
        self._opp_slots: List[dict] = []
        for slot in field_snapshot.opponents:
            if not slot.deck_pool:
                continue
            rep_deck = list(slot.deck_pool[0].cards)
            rep_curve = compute_curve_metrics(
                Counter(rep_deck), {}, cards_db=feature_bank.cards_db
            ).to_vector()
            diag = (
                baseline_diagnostics.matchups.get(slot.archetype)
                if baseline_diagnostics is not None
                else None
            )
            opp_sig = list(diag.opp_gameplay_signature) if diag is not None else [0.0] * 12
            opp_pool_vec = feature_bank.pool_deck_pool_mean_max(
                [(e.cards, e.weight) for e in slot.deck_pool]
            )
            self._opp_slots.append(
                {
                    "archetype": slot.archetype,
                    "weight": float(slot.weight),
                    "rep_deck": rep_deck,
                    "rep_curve": rep_curve,
                    "opp_sig": opp_sig,
                    "opp_pool_vec": opp_pool_vec,
                    "base_wr": float(diag.wr) if diag is not None else 0.5,
                }
            )

    def score_deck(
        self,
        main_counts: Mapping[str, int],
        egg_counts: Mapping[str, int],
        *,
        curve_metrics: Optional[CurveMetrics] = None,
    ) -> Tuple[float, float, Dict[str, float]]:
        """Return ``(weighted_wr, weighted_uncertainty, per_arch_wr)``."""
        cm = (
            curve_metrics
            if curve_metrics is not None
            else compute_curve_metrics(main_counts, egg_counts, cards_db=self.feature_bank.cards_db)
        )
        full_deck = counts_to_deck_list(egg_counts) + counts_to_deck_list(main_counts)

        if not self._opp_slots:
            return 0.5, 0.0, {}

        if self.surrogate is not None:
            my_vec = cm.to_vector()
            my_decks = [full_deck] * len(self._opp_slots)
            opp_decks = [s["rep_deck"] for s in self._opp_slots]
            opp_sigs = [s["opp_sig"] for s in self._opp_slots]
            my_curves = [my_vec] * len(self._opp_slots)
            opp_curves = [s["rep_curve"] for s in self._opp_slots]

            preds = self.surrogate.predict_batch(
                my_decks,
                opp_decks,
                feature_bank=self.feature_bank,
                pilot_id=self.pilot_id,
                opp_sigs=opp_sigs,
                my_curves=my_curves,
                opp_curves=opp_curves,
                device=self.device,
            )
            w_wr = 0.0
            w_unc = 0.0
            per_arch: Dict[str, float] = {}
            for slot, pred in zip(self._opp_slots, preds):
                w_wr += slot["weight"] * pred.wr_mean
                w_unc += slot["weight"] * pred.wr_std
                per_arch[slot["archetype"]] = pred.wr_mean
            return w_wr, w_unc, per_arch

        # Zero-shot analytical heuristic fallback (when no surrogate checkpoint is loaded):
        # Combines exact hypergeometric curve quality + tech counterplay alignment
        # against opponent deck pool tech profiles + pilot card telemetry penalty.
        my_pool_vec = self.feature_bank.pool_deck_mean_max(full_deck)
        # Tech slice is indices 48..96 inside mean (first 96 dims)
        my_tech = my_pool_vec[48:96]

        curve_score = (
            0.35 * cm.p_egg_matched_lv3_mull
            + 0.25 * cm.p_lv3_and_legal_lv4_t2
            + 0.15 * cm.p_lv3_lv4_lv5_chain_t3
            + 0.15 * (1.0 - cm.p_brick_mull)
            + 0.10 * (1.0 - cm.worst_searcher_whiff_rate)
        )

        # Telemetry adjustment: only reward cutting cards that are genuinely dead in hand
        # AND non-positive in GIH WR (preventing cuts of actively cast Options / finishers),
        # and iterate over all baseline cards so cuts all the way to 0 copies are accounted for.
        telem_adj = 0.0
        if self.baseline_diagnostics is not None and self.baseline_diagnostics.cards:
            for cid, tc in self.baseline_diagnostics.cards.items():
                ct = int(main_counts.get(cid, 0))
                delta_copies = ct - tc.copies
                if (
                    delta_copies < 0
                    and tc.games_seen_in_hand >= 3
                    and tc.dead_in_hand_rate > 0.35
                    and tc.gih_wr_delta <= 0.0
                ):
                    telem_adj += (-delta_copies) * 0.008 * tc.dead_in_hand_rate
                elif delta_copies > 0 and tc.gih_wr_delta > 0.0:
                    telem_adj += delta_copies * 0.015 * tc.gih_wr_delta

        w_wr = 0.0
        per_arch = {}
        for slot in self._opp_slots:
            opp_tech = slot["opp_pool_vec"][48:96]
            # Counterplay alignment:
            # - floodgate blocks_play_by_effect (idx 18) vs opp plays_by_effect (idx 25)
            # - removal (indices 8..16) vs opp protection/dp
            counter_bonus = 0.0
            counter_bonus += float(my_tech[18]) * float(opp_tech[25]) * 0.12
            counter_bonus += float(my_tech[13]) * float(opp_tech[24]) * 0.08  # de-digivolve vs protection
            counter_bonus += float(my_tech[8:17].sum()) * 0.015
            est = float(np.clip(0.32 + 0.30 * curve_score + counter_bonus + telem_adj, 0.05, 0.95))
            per_arch[slot["archetype"]] = est
            w_wr += slot["weight"] * est
        return w_wr, 0.05, per_arch


# ---------------------------------------------------------------------------
# Surrogate-Guided Beam Search
# ---------------------------------------------------------------------------


class SurrogateBeamSearch:
    """Fast CPU beam search over legal 1-card swaps with transposition dedup."""

    def __init__(
        self,
        *,
        pool: CandidatePool,
        scorer: FieldDeckScorer,
        beta_unc: float = 0.50,
        lambda_curve: float = 0.15,
        lambda_novel_card: float = 0.015,
        lambda_novel_copy: float = 0.004,
        lambda_swap_step: float = 0.002,
        beam_width: int = 16,
        max_branch_per_state: int = 48,
        guardrails: Optional[CurveGuardrails] = None,
        hard_guardrails: bool = True,
    ):
        self.pool = pool
        self.scorer = scorer
        self.beta_unc = float(beta_unc)
        self.lambda_curve = float(lambda_curve)
        self.lambda_novel_card = float(lambda_novel_card)
        self.lambda_novel_copy = float(lambda_novel_copy)
        self.lambda_swap_step = float(lambda_swap_step)
        self.beam_width = max(1, int(beam_width))
        self.max_branch_per_state = max(8, int(max_branch_per_state))
        self.guardrails = guardrails
        self.hard_guardrails = bool(hard_guardrails)

    def _prioritize_legal_swaps(
        self,
        deck_counts: Mapping[str, int],
        baseline_diagnostics: Optional[DeckEvalReport],
    ) -> List[Tuple[str, str]]:
        """Enumerate legal ``(remove_id, add_id)`` pairs ordered by diagnostic & pool priority."""
        mask = self.pool.get_action_mask(deck_counts)
        cands = self.pool.candidates

        # Score removals (prefer high dead-in-hand / negative GIH delta first,
        # damping dead_in_hand when a card has positive GIH delta).
        removable: List[Tuple[float, int, str]] = []
        in_deck_adds: List[Tuple[float, int, str]] = []
        novel_adds: List[Tuple[float, int, str]] = []
        pool_constraints = getattr(self.pool, "_card_constraints", {})
        for idx, cid in enumerate(cands):
            ct = deck_counts.get(cid, 0)
            c_obj = pool_constraints.get(cid)
            if c_obj is not None:
                min_c = c_obj.locked_count if (c_obj.locked and c_obj.locked_count is not None) else c_obj.min_count
                max_c = c_obj.locked_count if (c_obj.locked and c_obj.locked_count is not None) else (c_obj.max_count if c_obj.max_count is not None else 4)
            else:
                min_c, max_c = 0, 4
            if ct > min_c:
                rem_prio = 0.0
                if baseline_diagnostics and cid in baseline_diagnostics.cards:
                    tc = baseline_diagnostics.cards[cid]
                    dead_term = (
                        tc.dead_in_hand_rate
                        if tc.gih_wr_delta <= 0.0
                        else 0.25 * tc.dead_in_hand_rate
                    )
                    rem_prio += dead_term - 2.0 * tc.gih_wr_delta
                removable.append((rem_prio, idx, cid))
            if ct < max_c:
                add_prio = 0.0
                if baseline_diagnostics and cid in baseline_diagnostics.cards:
                    tc = baseline_diagnostics.cards[cid]
                    add_prio += tc.gih_wr_delta
                    if tc.mean_dv_on_play is not None:
                        add_prio += 0.5 * tc.mean_dv_on_play
                if ct > 0:
                    in_deck_adds.append((add_prio, idx, cid))
                else:
                    novel_adds.append((add_prio, idx, cid))

        removable.sort(key=lambda t: t[0], reverse=True)
        in_deck_adds.sort(key=lambda t: t[0], reverse=True)
        novel_adds.sort(key=lambda t: t[0], reverse=True)

        # Balance in-deck ratio upgrades and novel tech candidates so neither starves the other.
        top_in_deck = in_deck_adds[:10]
        top_novel = novel_adds[:6]
        if len(top_in_deck) < 10:
            top_novel = novel_adds[: 16 - len(top_in_deck)]
        elif len(top_novel) < 6:
            top_in_deck = in_deck_adds[: 16 - len(top_novel)]

        # Interleave in-deck upgrades first, then novel candidates
        top_add: List[Tuple[float, int, str]] = []
        max_len = max(len(top_in_deck), len(top_novel))
        for i in range(max_len):
            if i < len(top_in_deck):
                top_add.append(top_in_deck[i])
            if i < len(top_novel):
                top_add.append(top_novel[i])

        top_rem = removable[:12]
        pairs: List[Tuple[str, str]] = []
        for _rp, ri, rcid in top_rem:
            for _ap, ai, acid in top_add:
                if ri == ai:
                    continue
                action_id = self.pool.encode_action(rcid, acid)
                if 0 < action_id < len(mask) and mask[action_id] == 1:
                    pairs.append((rcid, acid))
                    if len(pairs) >= self.max_branch_per_state:
                        return pairs
        return pairs

    def search(
        self,
        base_main_counts: Mapping[str, int],
        egg_counts: Mapping[str, int],
        *,
        max_swaps: int = 6,
        top_k: int = 6,
    ) -> Tuple[float, CurveMetrics, List[SwapPlan]]:
        """Run beam search and return ``(base_wr, base_curve, top_k_plans)``."""
        db = self.scorer.feature_bank.cards_db
        base_counts = {k: int(v) for k, v in base_main_counts.items() if int(v) > 0}
        base_curve = compute_curve_metrics(base_counts, egg_counts, cards_db=db)
        base_wr, base_unc, base_per_arch = self.scorer.score_deck(
            base_counts, egg_counts, curve_metrics=base_curve
        )
        base_hash = canonical_deck_hash(base_counts)

        # Beam state: (objective, wr, unc, per_arch, counts, curve, swaps)
        base_obj = base_wr - self.beta_unc * base_unc - self.lambda_curve * compute_curve_penalty(
            base_curve, self.guardrails
        )
        beam = [(base_obj, base_wr, base_unc, base_per_arch, base_counts, base_curve, [])]
        visited: Dict[str, Tuple[float, float, float, Dict[str, float], Dict[str, int], CurveMetrics, List[SwapStep]]] = {
            base_hash: beam[0]
        }

        for step_idx in range(1, max_swaps + 1):
            next_candidates = []
            for _obj, _wr, _unc, _pa, cur_counts, cur_curve, cur_swaps in beam:
                pairs = self._prioritize_legal_swaps(
                    cur_counts, self.scorer.baseline_diagnostics
                )
                for rem_id, add_id in pairs:
                    nxt_counts = dict(cur_counts)
                    nxt_counts[rem_id] = nxt_counts.get(rem_id, 0) - 1
                    if nxt_counts[rem_id] <= 0:
                        nxt_counts.pop(rem_id, None)
                    nxt_counts[add_id] = nxt_counts.get(add_id, 0) + 1

                    h = canonical_deck_hash(nxt_counts)
                    if h in visited:
                        continue

                    after_curve, _dvec = compute_swap_delta_curve(
                        cur_counts,
                        egg_counts,
                        rem_id,
                        add_id,
                        baseline_metrics=cur_curve,
                        cards_db=db,
                    )
                    if self.hard_guardrails and self.guardrails is not None:
                        ok, _viol = check_curve_guardrails(after_curve, self.guardrails)
                        if not ok:
                            continue

                    wr, unc, per_arch = self.scorer.score_deck(
                        nxt_counts, egg_counts, curve_metrics=after_curve
                    )
                    ood_pen = compute_ood_penalty(
                        base_counts,
                        nxt_counts,
                        baseline_diagnostics=self.scorer.baseline_diagnostics,
                        surrogate=self.scorer.surrogate,
                        pilot_id=self.scorer.pilot_id,
                        lambda_novel_card=self.lambda_novel_card,
                        lambda_novel_copy=self.lambda_novel_copy,
                        lambda_swap_step=self.lambda_swap_step,
                    )
                    obj = (
                        wr
                        - self.beta_unc * unc
                        - self.lambda_curve * compute_curve_penalty(after_curve, self.guardrails)
                        - ood_pen
                    )
                    swap_step = SwapStep(
                        step=step_idx,
                        removed=rem_id,
                        added=add_id,
                        delta_curve_summary={
                            "p_lv3_mull": round(after_curve.p_lv3_mull - cur_curve.p_lv3_mull, 4),
                            "p_brick_mull": round(after_curve.p_brick_mull - cur_curve.p_brick_mull, 4),
                            "p_lv3_and_legal_lv4_t2": round(
                                after_curve.p_lv3_and_legal_lv4_t2 - cur_curve.p_lv3_and_legal_lv4_t2, 4
                            ),
                        },
                    )
                    entry = (obj, wr, unc, per_arch, nxt_counts, after_curve, cur_swaps + [swap_step])
                    visited[h] = entry
                    next_candidates.append(entry)

            if not next_candidates:
                break
            next_candidates.sort(key=lambda e: e[0], reverse=True)
            beam = next_candidates[: self.beam_width]

        # Collect top-K non-base distinct plans ranked by objective
        non_base = [v for k, v in visited.items() if k != base_hash]
        non_base.sort(key=lambda e: e[0], reverse=True)

        plans: List[SwapPlan] = []
        for rank_i, (_obj, wr, unc, per_arch, counts, after_curve, swaps) in enumerate(non_base[:top_k]):
            matchup_deltas = []
            for slot in self.scorer.field_snapshot.opponents:
                arch = slot.archetype
                wb = base_per_arch.get(arch, 0.5)
                wa = per_arch.get(arch, 0.5)
                matchup_deltas.append(
                    {
                        "archetype": arch,
                        "weight": round(float(slot.weight), 4),
                        "wr_before": round(wb, 4),
                        "wr_after": round(wa, 4),
                        "delta": round(wa - wb, 4),
                    }
                )
            matchup_deltas.sort(key=lambda d: abs(d["delta"]) * d["weight"], reverse=True)

            tags = _build_rationale_tags(
                base_curve,
                after_curve,
                matchup_deltas,
                baseline_diagnostics=self.scorer.baseline_diagnostics,
                swaps=swaps,
            )
            plans.append(
                SwapPlan(
                    plan_id=f"beam_{rank_i + 1}_{canonical_deck_hash(counts)[:6]}",
                    source="surrogate_beam",
                    swaps=swaps,
                    resulting_main_deck=counts_to_deck_list(counts),
                    predicted_wr=wr,
                    predicted_wr_delta=wr - base_wr,
                    predicted_uncertainty=unc,
                    curve_after=after_curve,
                    top_matchup_deltas=matchup_deltas[:5],
                    rationale_tags=tags,
                )
            )

        return base_wr, base_curve, plans


# ---------------------------------------------------------------------------
# Multi-Fidelity Verification Driver (Tier-1 CRN + Tier-2 Adaptive SPRT)
# ---------------------------------------------------------------------------


@dataclass
class VerificationResult:
    """Combined Stage 1 (Tier-1) + optional Stage 2 (Tier-2 SPRT MCTS) result."""

    tier1_reports: Dict[str, DeckEvalReport]
    tier1_ranking: List[str]
    tier2_fidelity_report: Optional[Dict[str, Any]] = None
    sprt_decisions: Dict[str, Dict[str, Any]] = field(default_factory=dict)
    needs_targeted_distill: bool = False
    disagreed_variants: List[str] = field(default_factory=list)
    best_variant: str = "base"

    def to_dict(self) -> dict:
        return {
            "tier1_reports": {k: v.to_dict() for k, v in self.tier1_reports.items()},
            "tier1_ranking": list(self.tier1_ranking),
            "tier2_fidelity_report": self.tier2_fidelity_report,
            "sprt_decisions": dict(self.sprt_decisions),
            "needs_targeted_distill": self.needs_targeted_distill,
            "disagreed_variants": list(self.disagreed_variants),
            "best_variant": self.best_variant,
        }


class MultiFidelityVerifier:
    """Runs Stage 1 Tier-1 CRN evaluation and Stage 2 Adaptive SPRT MCTS verification."""

    def __init__(
        self,
        *,
        simulator: DeckSimulator,
        field_snapshot: MetaFieldSnapshot,
    ):
        self.simulator = simulator
        self.field_snapshot = field_snapshot

    def verify_tier1(
        self,
        variants: Mapping[str, List[str]],
        *,
        collect_card_telemetry: bool = True,
        progress_callback: Optional[Callable[[int, int, str], None]] = None,
        cancel_event: Any = None,
    ) -> Tuple[Dict[str, DeckEvalReport], List[str]]:
        reports: Dict[str, DeckEvalReport] = {}
        total_v = len(variants)
        for v_idx, (name, deck) in enumerate(variants.items()):
            if cancel_event is not None and cancel_event.is_set():
                break

            def _cb(done: int, tot: int, arch: str, _v_idx=v_idx, _name=name):
                if progress_callback is not None:
                    progress_callback(_v_idx * max(tot, 1) + done, total_v * max(tot, 1), f"{_name}:{arch}")

            reports[name] = self.simulator.evaluate_deck_detailed(
                deck,
                self.field_snapshot,
                collect_card_telemetry=collect_card_telemetry,
                progress_callback=_cb,
                cancel_event=cancel_event,
            )

        ranking = sorted(reports.keys(), key=lambda k: reports[k].weighted_wr, reverse=True)
        return reports, ranking

    def verify_tier2_sprt(
        self,
        variants: Mapping[str, List[str]],
        tier1_reports: Mapping[str, DeckEvalReport],
        *,
        tier2_batch_eval_fn: Callable[[List[str], MetaFieldSnapshot, int, int], Tuple[int, int]],
        batch_pairs: int = 10,
        max_pairs: int = 40,
        promote_diff: float = 0.10,
        reject_diff: float = -0.075,
        stage_a_reject_wr: float = 0.35,
        base_name: str = "base",
        seed: int = 42,
        progress_callback: Optional[Callable[[int, int, str], None]] = None,
        cancel_event: Any = None,
    ) -> VerificationResult:
        """Run Stage 2 Adaptive SPRT shootout over Base + finalists.

        ``tier2_batch_eval_fn(deck, field_snapshot, n_games, batch_seed) -> (wins, losses)``
        evaluates one paired batch of Tier-2 Rust MCTS games.
        """
        from tools.architect_fidelity_eval import compute_fidelity_report
        from tools.run_v3_hybrid_campaign import evaluate_sprt_gate_decision

        tier1_ranking = sorted(
            tier1_reports.keys(), key=lambda k: tier1_reports[k].weighted_wr, reverse=True
        )
        names = list(variants.keys())
        tier2_wr: Dict[str, float] = {}
        sprt_decisions: Dict[str, Dict[str, Any]] = {}

        # Evaluate base first to anchor paired comparison
        base_wins_total = 0
        base_games_total = 0
        if base_name in variants:
            w, l = tier2_batch_eval_fn(variants[base_name], self.field_snapshot, batch_pairs * 2, seed)
            base_wins_total = w
            base_games_total = max(1, w + l)
            tier2_wr[base_name] = w / base_games_total

        total_steps = len(names) * max_pairs
        done_steps = 0

        for v_idx, name in enumerate(names):
            if cancel_event is not None and cancel_event.is_set():
                break
            if name == base_name:
                done_steps += max_pairs
                continue

            stage_a_wr = tier1_reports[name].weighted_wr if name in tier1_reports else None
            # Check Stage A policy screen before spending Tier-2 search
            pre_dec = evaluate_sprt_gate_decision(
                stage_a_wr=stage_a_wr,
                stage_a_reject_wr=stage_a_reject_wr,
                challenger_wins=0,
                champion_wins=0,
                pairs_played=0,
                max_pairs=max_pairs,
                promote_diff=promote_diff,
                reject_diff=reject_diff,
            )
            if pre_dec["status"] == "decided":
                sprt_decisions[name] = pre_dec
                tier2_wr[name] = float(stage_a_wr or 0.0)
                done_steps += max_pairs
                continue

            chal_wins = 0
            champ_wins = 0
            pairs_played = 0
            total_w = 0
            total_g = 0
            dec = pre_dec

            batch_idx = 0
            while pairs_played < max_pairs:
                if cancel_event is not None and cancel_event.is_set():
                    break
                cur_pairs = min(batch_pairs, max_pairs - pairs_played)
                b_seed = seed + v_idx * 1000 + batch_idx * 100
                w_c, l_c = tier2_batch_eval_fn(variants[name], self.field_snapshot, cur_pairs * 2, b_seed)
                total_w += w_c
                total_g += max(1, w_c + l_c)
                # Compare against base deck's paired win rate
                expected_base_w = int(round((base_wins_total / max(base_games_total, 1)) * (w_c + l_c)))
                chal_wins += w_c
                champ_wins += expected_base_w
                pairs_played += cur_pairs
                done_steps += cur_pairs
                if progress_callback is not None:
                    progress_callback(done_steps, total_steps, f"tier2:{name}")

                dec = evaluate_sprt_gate_decision(
                    stage_a_wr=stage_a_wr,
                    stage_a_reject_wr=stage_a_reject_wr,
                    challenger_wins=chal_wins,
                    champion_wins=champ_wins,
                    pairs_played=pairs_played,
                    max_pairs=max_pairs,
                    promote_diff=promote_diff,
                    reject_diff=reject_diff,
                )
                if dec["status"] == "decided":
                    break
                batch_idx += 1

            sprt_decisions[name] = dec
            tier2_wr[name] = total_w / max(total_g, 1)

        evaluated_names = [n for n in names if n in tier2_wr and n in tier1_reports]
        fidelity_report = None
        disagreed: List[str] = []
        if len(evaluated_names) >= 2:
            fidelity_report = compute_fidelity_report(
                variant_names=evaluated_names,
                tier2_win_rates=tier2_wr,
                tier1_results={
                    self.simulator.pilot_policy_path: {
                        "win_rates": {n: tier1_reports[n].weighted_wr for n in evaluated_names},
                        "elapsed_seconds": 0.0,
                        "games_per_variant": self.simulator.games_per_eval,
                    }
                },
            )
            pilot_block = fidelity_report["pilots"].get(self.simulator.pilot_policy_path, {})
            disagreed = [d["variant"] for d in pilot_block.get("disagreements", ())]

        best_var = max(tier2_wr, key=lambda k: tier2_wr[k]) if tier2_wr else (
            tier1_ranking[0] if tier1_ranking else base_name
        )

        return VerificationResult(
            tier1_reports=dict(tier1_reports),
            tier1_ranking=tier1_ranking,
            tier2_fidelity_report=fidelity_report,
            sprt_decisions=sprt_decisions,
            needs_targeted_distill=bool(disagreed),
            disagreed_variants=disagreed,
            best_variant=best_var,
        )
