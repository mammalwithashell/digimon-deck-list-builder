"""Architect Multi-Fidelity Pilot Benchmark (`architect_fidelity_eval.py`).

Measures how faithfully fast Tier-1 policy-only pilots (`greedy`, legacy `v2`
`.onnx`, distilled+PPO `v3` `.onnx`) rank decklist swap variants compared to a
Tier-2 ground-truth evaluator (higher-budget Rust PIMC-MCTS search).

Outputs:
  - Spearman rank correlation (`rho`) and Kendall `tau` vs Tier-2 rankings
  - Top-1 and Top-3 finalist overlap
  - Wall-clock throughput (games/sec and seconds/deck)
  - Disagreement flags identifying specific deck variants where Tier 1 and
    Tier 2 diverge (ready to trigger targeted search re-distillation).
"""

from __future__ import annotations

import argparse
import json
import math
import sys
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Callable, Mapping, Optional, Sequence

import numpy as np

REPO_ROOT = Path(__file__).resolve().parents[2]
CODE_ROOT = REPO_ROOT / "code"
if str(CODE_ROOT) not in sys.path:
    sys.path.insert(0, str(CODE_ROOT))


def _average_ranks(values: Sequence[float]) -> np.ndarray:
    """Compute 1-based average ranks (handling ties cleanly, descending order)."""
    arr = np.asarray(values, dtype=np.float64)
    n = len(arr)
    if n == 0:
        return np.zeros(0, dtype=np.float64)
    order = np.argsort(-arr, kind="mergesort")
    ranks = np.empty(n, dtype=np.float64)
    i = 0
    while i < n:
        j = i
        while j + 1 < n and arr[order[j + 1]] == arr[order[i]]:
            j += 1
        avg_rank = 0.5 * (i + j) + 1.0
        for k in range(i, j + 1):
            ranks[order[k]] = avg_rank
        i = j + 1
    return ranks


def spearman_rho(x: Sequence[float], y: Sequence[float]) -> float:
    """Exact tie-aware Spearman rank correlation coefficient in [-1, 1]."""
    if len(x) != len(y) or len(x) < 2:
        return 0.0
    rx = _average_ranks(x)
    ry = _average_ranks(y)
    dx = rx - rx.mean()
    dy = ry - ry.mean()
    denom = float(math.sqrt(float(np.sum(dx * dx) * np.sum(dy * dy))))
    if denom <= 1e-12:
        return 0.0
    return float(np.sum(dx * dy) / denom)


def kendall_tau(x: Sequence[float], y: Sequence[float]) -> float:
    """Tie-aware Kendall tau-b correlation in [-1, 1]."""
    n = len(x)
    if n != len(y) or n < 2:
        return 0.0
    concordant = discordant = ties_x = ties_y = 0
    for i in range(n):
        for j in range(i + 1, n):
            dx = float(x[i]) - float(x[j])
            dy = float(y[i]) - float(y[j])
            if dx == 0.0 and dy == 0.0:
                continue
            if dx == 0.0:
                ties_x += 1
            elif dy == 0.0:
                ties_y += 1
            elif (dx > 0.0 and dy > 0.0) or (dx < 0.0 and dy < 0.0):
                concordant += 1
            else:
                discordant += 1
    denom = math.sqrt(float((concordant + discordant + ties_x) * (concordant + discordant + ties_y)))
    if denom <= 1e-12:
        return 0.0
    return float((concordant - discordant) / denom)


def compute_fidelity_report(
    *,
    variant_names: Sequence[str],
    tier2_win_rates: Mapping[str, float],
    tier1_results: Mapping[str, Mapping[str, Any]],
    disagreement_rank_threshold: int = 3,
    disagreement_wr_threshold: float = 0.08,
) -> dict[str, Any]:
    """Compare one or more Tier-1 fast pilots against Tier-2 search ground truth."""
    names = list(variant_names)
    t2_vec = [float(tier2_win_rates[n]) for n in names]
    t2_ranks = _average_ranks(t2_vec)
    t2_order = [names[i] for i in np.argsort(-np.asarray(t2_vec), kind="mergesort")]
    top1_t2 = t2_order[0] if t2_order else None
    top3_t2 = set(t2_order[:3])

    pilots_out: dict[str, Any] = {}
    for pilot_name, res in tier1_results.items():
        wr_map = res["win_rates"]
        t1_vec = [float(wr_map[n]) for n in names]
        t1_ranks = _average_ranks(t1_vec)
        t1_order = [names[i] for i in np.argsort(-np.asarray(t1_vec), kind="mergesort")]

        rho = spearman_rho(t1_vec, t2_vec)
        tau = kendall_tau(t1_vec, t2_vec)
        top1_match = bool(t1_order and t1_order[0] == top1_t2)
        top3_overlap = len(set(t1_order[:3]) & top3_t2) / float(max(1, min(3, len(names))))
        mae = float(np.mean(np.abs(np.asarray(t1_vec) - np.asarray(t2_vec))))

        disagreements: list[dict[str, Any]] = []
        for idx, name in enumerate(names):
            rank_gap = abs(float(t1_ranks[idx]) - float(t2_ranks[idx]))
            wr_gap = float(t1_vec[idx] - t2_vec[idx])
            if rank_gap >= disagreement_rank_threshold or abs(wr_gap) >= disagreement_wr_threshold:
                disagreements.append(
                    {
                        "variant": name,
                        "tier1_wr": t1_vec[idx],
                        "tier2_wr": t2_vec[idx],
                        "wr_gap": wr_gap,
                        "tier1_rank": float(t1_ranks[idx]),
                        "tier2_rank": float(t2_ranks[idx]),
                        "needs_targeted_distill": True,
                    }
                )

        pilots_out[pilot_name] = {
            "spearman_rho": rho,
            "kendall_tau": tau,
            "top1_match": top1_match,
            "top3_overlap": top3_overlap,
            "win_rate_mae": mae,
            "ranking": t1_order,
            "win_rates": {n: float(wr_map[n]) for n in names},
            "elapsed_seconds": float(res.get("elapsed_seconds", 0.0)),
            "games_per_variant": int(res.get("games_per_variant", 0)),
            "disagreements": disagreements,
        }

    return {
        "schema": "architect-fidelity-report-v1",
        "variants": names,
        "tier2_ranking": t2_order,
        "tier2_win_rates": {n: float(tier2_win_rates[n]) for n in names},
        "pilots": pilots_out,
    }


def evaluate_tier1_pilot_on_variants(
    *,
    pilot_path: str,
    opponent_policy: str,
    variants: Mapping[str, list[str]],
    opponents: list[tuple[list[str], float]],
    games_per_opponent: int = 20,
    n_workers: int = 1,
    seed: int = 42,
) -> dict[str, Any]:
    """Run `DeckSimulator` across all deck variants for a single Tier-1 pilot."""
    from digimon_gym.agents.architect_simulator import DeckSimulator

    sim = DeckSimulator(
        pilot_policy_path=pilot_path,
        opponent_policy=opponent_policy,
        games_per_eval=games_per_opponent,
        n_workers=n_workers,
        seed=seed,
    )
    started = time.perf_counter()
    win_rates: dict[str, float] = {}
    for name, deck in variants.items():
        win_rates[name] = float(sim.evaluate_deck(deck, opponents))
    elapsed = time.perf_counter() - started
    return {
        "win_rates": win_rates,
        "elapsed_seconds": elapsed,
        "games_per_variant": games_per_opponent * len(opponents),
    }


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(description="Benchmark Tier-1 Architect pilots against Tier-2 search deck rankings")
    p.add_argument("--variants-json", type=Path, required=True, help="JSON map {variant_name: [card_id, ...]}")
    p.add_argument("--opponents-json", type=Path, required=True, help="JSON list of {cards: [...], weight: float}")
    p.add_argument("--tier2-scores-json", type=Path, required=True, help="JSON map {variant_name: search_win_rate}")
    p.add_argument("--pilot", action="append", default=[], help="Tier-1 pilot spec `label=path_or_greedy`")
    p.add_argument("--opponent-policy", default="greedy")
    p.add_argument("--games-per-opponent", type=int, default=20)
    p.add_argument("--workers", type=int, default=1)
    p.add_argument("--seed", type=int, default=42)
    p.add_argument("--out", type=Path, required=True)
    return p


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    variants = json.loads(args.variants_json.read_text(encoding="utf-8"))
    opp_raw = json.loads(args.opponents_json.read_text(encoding="utf-8"))
    opponents = [(list(item["cards"]), float(item.get("weight", 1.0))) for item in opp_raw]
    tier2 = json.loads(args.tier2_scores_json.read_text(encoding="utf-8"))

    tier1_results: dict[str, dict[str, Any]] = {}
    for spec in args.pilot:
        if "=" in spec:
            label, path = spec.split("=", 1)
        else:
            label, path = spec, spec
        tier1_results[label] = evaluate_tier1_pilot_on_variants(
            pilot_path=path,
            opponent_policy=args.opponent_policy,
            variants=variants,
            opponents=opponents,
            games_per_opponent=args.games_per_opponent,
            n_workers=args.workers,
            seed=args.seed,
        )

    report = compute_fidelity_report(
        variant_names=list(variants.keys()),
        tier2_win_rates=tier2,
        tier1_results=tier1_results,
    )
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    for name, stats in report["pilots"].items():
        print(
            f"[architect-fidelity] {name}: spearman_rho={stats['spearman_rho']:+.3f} "
            f"kendall_tau={stats['kendall_tau']:+.3f} top1={stats['top1_match']} "
            f"top3={stats['top3_overlap']:.2f} disagreements={len(stats['disagreements'])}",
            flush=True,
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
