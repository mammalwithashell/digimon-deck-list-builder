"""Hybrid Surrogate + Attention Policy Proposal Engine (Spec Section 6.2 & 8.2).

Combines:
  - ``SurrogateBeamSearch`` (broad, transposition-deduplicated 1-card swap search
    guided by ``PairwiseMatchupSurrogate`` ensemble or analytical fallback)
  - ``MetaAttentionSwapPolicy`` (greedy + temperature-sampled multi-swap
    rollouts conditioned on local opponent deck pools and Pilot diagnostics)

All proposals are deduplicated by canonical main-deck hash, filtered by
``CandidatePool`` legality + optional ``CurveGuardrails``, and scored through
the same ``FieldDeckScorer`` to return a diverse Top-K finalist list in
``< 500 ms`` on CPU.

No DB/auth imports.
"""

from __future__ import annotations

import logging
import time
from collections import Counter
from dataclasses import dataclass
from typing import Any, Dict, List, Mapping, Optional, Sequence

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
from digimon_gym.agents.architect_policy import (
    MetaAttentionDQNAgent,
    MetaAttentionSwapPolicy,
    build_policy_state,
)
from digimon_gym.agents.architect_pool import CandidatePool
from digimon_gym.agents.architect_search import (
    FieldDeckScorer,
    SurrogateBeamSearch,
    SwapPlan,
    SwapStep,
    _build_rationale_tags,
    canonical_deck_hash,
    compute_curve_penalty,
    compute_ood_penalty,
    counts_to_deck_list,
)
from digimon_gym.agents.architect_simulator import DeckEvalReport
from digimon_gym.agents.architect_surrogate import PairwiseMatchupSurrogate

logger = logging.getLogger(__name__)


@dataclass
class ProposeResult:
    """Typed result matching ``ProposeResponse`` in Spec Section 8.2."""

    baseline_predicted_wr: float
    baseline_curve: CurveMetrics
    plans: List[SwapPlan]
    elapsed_ms: float

    def to_dict(self) -> dict:
        return {
            "baseline_predicted_wr": round(float(self.baseline_predicted_wr), 5),
            "baseline_curve": self.baseline_curve.to_dict(),
            "plans": [p.to_dict() for p in self.plans],
            "elapsed_ms": round(float(self.elapsed_ms), 2),
        }


class HybridProposer:
    """Fuse Surrogate Beam Search and Attention Swap Policy into Top-K swap plans."""

    def __init__(
        self,
        *,
        pool: CandidatePool,
        feature_bank: CardFeatureBank,
        field_snapshot: MetaFieldSnapshot,
        surrogate: Optional[PairwiseMatchupSurrogate] = None,
        policy: Optional[MetaAttentionSwapPolicy] = None,
        pilot_id: str = "greedy",
        baseline_diagnostics: Optional[DeckEvalReport] = None,
        guardrails: Optional[CurveGuardrails] = None,
        beta_unc: float = 0.50,
        lambda_curve: float = 0.15,
        lambda_novel_card: float = 0.015,
        lambda_novel_copy: float = 0.004,
        lambda_swap_step: float = 0.002,
        beam_width: int = 12,
        seed: int = 42,
        device: str = "cpu",
    ):
        self.pool = pool
        self.feature_bank = feature_bank
        self.field_snapshot = field_snapshot
        self.surrogate = surrogate
        self.policy = policy
        self.pilot_id = pilot_id
        self.baseline_diagnostics = baseline_diagnostics
        self.guardrails = guardrails
        self.beta_unc = float(beta_unc)
        self.lambda_curve = float(lambda_curve)
        self.lambda_novel_card = float(lambda_novel_card)
        self.lambda_novel_copy = float(lambda_novel_copy)
        self.lambda_swap_step = float(lambda_swap_step)
        self.beam_width = int(beam_width)
        self.seed = int(seed)
        self.device = device

        self.scorer = FieldDeckScorer(
            feature_bank=feature_bank,
            field_snapshot=field_snapshot,
            surrogate=surrogate,
            pilot_id=pilot_id,
            baseline_diagnostics=baseline_diagnostics,
            device=device,
        )

    def _rollout_policy_plans(
        self,
        base_main_counts: Mapping[str, int],
        egg_counts: Mapping[str, int],
        base_wr: float,
        base_curve: CurveMetrics,
        base_per_arch: Mapping[str, float],
        *,
        max_swaps: int,
        n_rollouts: int = 4,
    ) -> List[SwapPlan]:
        if self.policy is None:
            return []

        agent = MetaAttentionDQNAgent(policy=self.policy, eps_start=0.0, device=self.device)
        db = self.feature_bank.cards_db
        rng = np.random.default_rng(self.seed)
        base_hash = canonical_deck_hash(base_main_counts)
        seen_hashes = {base_hash}
        plans: List[SwapPlan] = []

        for r_idx in range(n_rollouts):
            cur_counts = {k: int(v) for k, v in base_main_counts.items() if int(v) > 0}
            cur_curve = base_curve
            swaps: List[SwapStep] = []
            temp = 0.0 if r_idx == 0 else (0.35 + 0.25 * r_idx)

            for step_i in range(1, max_swaps + 1):
                state = build_policy_state(
                    pool=self.pool,
                    deck_counts=cur_counts,
                    egg_counts=egg_counts,
                    field_snapshot=self.field_snapshot,
                    feature_bank=self.feature_bank,
                    step=step_i - 1,
                    max_swaps=max_swaps,
                    baseline_diagnostics=self.baseline_diagnostics,
                    curve_metrics=cur_curve,
                )
                action = agent.select_action(
                    state,
                    deterministic=(r_idx == 0),
                    temperature=temp,
                    rng=rng,
                )
                if action == 0:
                    break
                decoded = self.pool.decode_action(action)
                if decoded is None:
                    break
                rem_id, add_id = decoded

                nxt_counts = dict(cur_counts)
                nxt_counts[rem_id] = nxt_counts.get(rem_id, 0) - 1
                if nxt_counts[rem_id] <= 0:
                    nxt_counts.pop(rem_id, None)
                nxt_counts[add_id] = nxt_counts.get(add_id, 0) + 1

                after_curve, _ = compute_swap_delta_curve(
                    cur_counts,
                    egg_counts,
                    rem_id,
                    add_id,
                    baseline_metrics=cur_curve,
                    cards_db=db,
                )
                if self.guardrails is not None:
                    ok, _ = check_curve_guardrails(after_curve, self.guardrails)
                    if not ok:
                        break

                swaps.append(
                    SwapStep(
                        step=step_i,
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
                )
                cur_counts = nxt_counts
                cur_curve = after_curve

            h = canonical_deck_hash(cur_counts)
            if not swaps or h in seen_hashes:
                continue
            seen_hashes.add(h)

            wr, unc, per_arch = self.scorer.score_deck(
                cur_counts, egg_counts, curve_metrics=cur_curve
            )
            matchup_deltas = [
                {
                    "archetype": slot.archetype,
                    "weight": round(float(slot.weight), 4),
                    "wr_before": round(float(base_per_arch.get(slot.archetype, 0.5)), 4),
                    "wr_after": round(float(per_arch.get(slot.archetype, 0.5)), 4),
                    "delta": round(
                        float(per_arch.get(slot.archetype, 0.5) - base_per_arch.get(slot.archetype, 0.5)),
                        4,
                    ),
                }
                for slot in self.field_snapshot.opponents
            ]
            matchup_deltas.sort(key=lambda d: abs(d["delta"]) * d["weight"], reverse=True)
            tags = _build_rationale_tags(
                base_curve,
                cur_curve,
                matchup_deltas,
                baseline_diagnostics=self.baseline_diagnostics,
                swaps=swaps,
            )
            plans.append(
                SwapPlan(
                    plan_id=f"pol_{r_idx + 1}_{h[:6]}",
                    source="attention_policy",
                    swaps=swaps,
                    resulting_main_deck=counts_to_deck_list(cur_counts),
                    predicted_wr=wr,
                    predicted_wr_delta=wr - base_wr,
                    predicted_uncertainty=unc,
                    curve_after=cur_curve,
                    top_matchup_deltas=matchup_deltas[:5],
                    rationale_tags=tags,
                )
            )
        return plans

    def propose(
        self,
        main_deck: Sequence[str],
        egg_deck: Sequence[str],
        *,
        mode: str = "hybrid",  # "hybrid" | "surrogate" | "policy"
        max_swaps: int = 6,
        top_k: int = 6,
    ) -> ProposeResult:
        t0 = time.perf_counter()
        main_counts = Counter(main_deck)
        egg_counts = Counter(egg_deck)

        base_curve = compute_curve_metrics(
            main_counts, egg_counts, cards_db=self.feature_bank.cards_db
        )
        base_wr, _base_unc, base_per_arch = self.scorer.score_deck(
            main_counts, egg_counts, curve_metrics=base_curve
        )

        beam_plans: List[SwapPlan] = []
        policy_plans: List[SwapPlan] = []

        if mode in ("hybrid", "surrogate") or (mode == "policy" and self.policy is None):
            searcher = SurrogateBeamSearch(
                pool=self.pool,
                scorer=self.scorer,
                beta_unc=self.beta_unc,
                lambda_curve=self.lambda_curve,
                lambda_novel_card=self.lambda_novel_card,
                lambda_novel_copy=self.lambda_novel_copy,
                lambda_swap_step=self.lambda_swap_step,
                beam_width=self.beam_width,
                guardrails=self.guardrails,
            )
            _bw, _bc, beam_plans = searcher.search(
                main_counts, egg_counts, max_swaps=max_swaps, top_k=max(top_k, 6)
            )

        if mode in ("hybrid", "policy") and self.policy is not None:
            policy_plans = self._rollout_policy_plans(
                main_counts,
                egg_counts,
                base_wr,
                base_curve,
                base_per_arch,
                max_swaps=max_swaps,
                n_rollouts=max(4, top_k),
            )

        # Deduplicate by canonical deck hash, tagging overlaps as "hybrid"
        by_hash: Dict[str, SwapPlan] = {}
        for p in beam_plans:
            h = canonical_deck_hash(Counter(p.resulting_main_deck))
            by_hash[h] = p
        for p in policy_plans:
            h = canonical_deck_hash(Counter(p.resulting_main_deck))
            if h in by_hash:
                by_hash[h].source = "hybrid"
            else:
                by_hash[h] = p

        # Rank by conservative Surrogate objective J(d') including OOD/novel-card trust region
        ranked = sorted(
            by_hash.values(),
            key=lambda p: (
                p.predicted_wr
                - self.beta_unc * p.predicted_uncertainty
                - self.lambda_curve * compute_curve_penalty(p.curve_after, self.guardrails)
                - compute_ood_penalty(
                    main_counts,
                    Counter(p.resulting_main_deck),
                    baseline_diagnostics=self.baseline_diagnostics,
                    surrogate=self.surrogate,
                    pilot_id=self.pilot_id,
                    lambda_novel_card=self.lambda_novel_card,
                    lambda_novel_copy=self.lambda_novel_copy,
                    lambda_swap_step=self.lambda_swap_step,
                )
            ),
            reverse=True,
        )[:top_k]

        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        return ProposeResult(
            baseline_predicted_wr=base_wr,
            baseline_curve=base_curve,
            plans=ranked,
            elapsed_ms=elapsed_ms,
        )
