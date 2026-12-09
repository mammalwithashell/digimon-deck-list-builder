"""Architect Agent training CLI — deck optimization via meta-aware DQN.

Trains an architect agent to optimize a base decklist for a given archetype
against a target meta. The agent learns card-swap decisions that maximise
win rate using the MetaOptimizer pipeline.

Usage:
    python -m digimon_gym.agents.architect_training --archetype "Medusamon"
    python -m digimon_gym.agents.architect_training --archetype "Medusamon" \
        --meta local_meta.json --pilot models/mlp_agent.onnx --episodes 500
    python -m digimon_gym.agents.architect_training --archetype "Medusamon" \
        --extra-cards "BT24-001,EX10-036" --workers 4 --seed 42

No DB imports. No auth. Pure engine + training.
"""

from __future__ import annotations

import argparse
import json
import logging
import sys
from pathlib import Path
from typing import Dict, List, Optional

from digimon_gym.agents.architect_admission import first_admissible_decklist
from digimon_gym.agents.architect_optimizer import MetaOptimizer
from digimon_gym.agents.architect_pool import CardConstraint

logger = logging.getLogger(__name__)

from data_paths import DECK_LIBRARY as _DECK_LIBRARY_PATH

# Prefer decklists from sources with better data quality.
_SOURCE_PREFERENCE = {
    "digilab": 3,
    "digimonmeta": 2,
    "egman": 1,
}


def resolve_base_deck(archetype_name: str) -> List[str]:
    """Find the best decklist for the given archetype from deck_library.

    Prefers decklists from higher-quality sources (digilab > digimonmeta > egman).
    Returns the card ID list for the first decklist whose cards are all
    admissible under the training gate (`architect_admission`).

    Raises:
        ValueError: If the archetype has no decklists in the library.
        NotAdmissibleDeckError: If it has decklists but none is admissible.
        MechanicsNotReadyError: If the mechanics gate is closed.
        FileNotFoundError: If deck_library.json is missing.
    """
    if not _DECK_LIBRARY_PATH.exists():
        raise FileNotFoundError(
            f"deck_library.json not found at {_DECK_LIBRARY_PATH}"
        )

    with open(_DECK_LIBRARY_PATH, "r", encoding="utf-8") as f:
        library = json.load(f)

    arch = library.get("archetypes", {}).get(archetype_name)
    if not arch or not arch.get("decklists"):
        raise ValueError(f"No decklists found for archetype: {archetype_name}")

    decklists = sorted(
        arch["decklists"],
        key=lambda d: _SOURCE_PREFERENCE.get(d.get("source", ""), 0),
        reverse=True,
    )

    # Training gate (rule 34): the best ADMISSIBLE decklist; a list holding a
    # non-admissible card is skipped (final review I5).
    return first_admissible_decklist(decklists, label=f"archetype {archetype_name!r}")


def build_default_meta_config() -> dict:
    """Build a meta config from deck_library.json global stats.

    Filters archetypes with less than 0.5% meta share to keep the
    opponent pool focused on relevant threats.
    """
    if not _DECK_LIBRARY_PATH.exists():
        raise FileNotFoundError(
            f"deck_library.json not found at {_DECK_LIBRARY_PATH}"
        )

    with open(_DECK_LIBRARY_PATH, "r", encoding="utf-8") as f:
        library = json.load(f)

    archetypes = {}
    for arch_name, arch_data in library.get("archetypes", {}).items():
        stats = arch_data.get("stats", {})
        meta_share = stats.get("meta_share", 0)
        if meta_share > 0.005:
            archetypes[arch_name] = {
                "global_meta_share": meta_share,
                "global_conversion_rate": stats.get("conversion_rate", 0),
            }

    return {"archetypes": archetypes}


def _parse_card_pairs(raw: str) -> Dict[str, int]:
    """Parse 'CARD:N,CARD:N,...' into {card_id: count}."""
    result: Dict[str, int] = {}
    for pair in raw.split(","):
        pair = pair.strip()
        if not pair:
            continue
        if ":" not in pair:
            raise ValueError(f"Invalid card:count pair: {pair!r}")
        card_id, count_str = pair.rsplit(":", 1)
        result[card_id.strip()] = int(count_str.strip())
    return result


def _build_constraints(args: argparse.Namespace) -> Optional[Dict[str, CardConstraint]]:
    """Build CardConstraint dict from CLI flags."""
    locks: Dict[str, int] = {}
    mins: Dict[str, int] = {}
    maxs: Dict[str, int] = {}

    if args.lock_cards:
        locks = _parse_card_pairs(args.lock_cards)
    if args.min_counts:
        mins = _parse_card_pairs(args.min_counts)
    if args.max_counts:
        maxs = _parse_card_pairs(args.max_counts)

    if not locks and not mins and not maxs:
        return None

    all_cards = set(locks) | set(mins) | set(maxs)
    constraints: Dict[str, CardConstraint] = {}
    for cid in all_cards:
        if cid in locks:
            constraints[cid] = CardConstraint(
                locked=True,
                locked_count=locks[cid],
            )
        else:
            constraints[cid] = CardConstraint(
                min_count=mins.get(cid, 0),
                max_count=maxs.get(cid) if cid in maxs else None,
            )
    return constraints


def train(args: argparse.Namespace) -> None:
    """Run architect training with the given CLI arguments."""
    # --- Meta config ---
    if args.meta:
        meta_path = Path(args.meta)
        if not meta_path.exists():
            print(f"ERROR: Meta config not found: {meta_path}", file=sys.stderr)
            sys.exit(1)
        with open(meta_path, "r", encoding="utf-8") as f:
            meta_config = json.load(f)
        print(f"Meta config: {meta_path}")
    else:
        meta_config = build_default_meta_config()
        print(
            f"Meta config: built from deck_library.json "
            f"({len(meta_config.get('archetypes', {}))} archetypes)"
        )

    # --- Base deck ---
    try:
        base_deck = resolve_base_deck(args.archetype)
    except (ValueError, FileNotFoundError) as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        sys.exit(1)
    print(f"Base deck:   {args.archetype} ({len(base_deck)} cards)")

    # --- Extra cards ---
    extra_cards: Optional[List[str]] = None
    if args.extra_cards:
        extra_cards = [c.strip() for c in args.extra_cards.split(",") if c.strip()]
        print(f"Extra cards: {len(extra_cards)} added to pool")

    # --- Custom pool ---
    custom_pool: Optional[List[str]] = None
    if args.pool_file:
        pool_path = Path(args.pool_file)
        if not pool_path.exists():
            print(f"ERROR: Pool file not found: {pool_path}", file=sys.stderr)
            sys.exit(1)
        with open(pool_path, "r", encoding="utf-8") as f:
            custom_pool = json.load(f)
        print(f"Custom pool: {len(custom_pool)} cards from {pool_path}")

    # --- Card constraints ---
    card_constraints = _build_constraints(args)
    if card_constraints:
        print(f"Constraints: {len(card_constraints)} cards constrained")

    if getattr(args, "arch", "dqn") == "attention_v2":
        results = train_attention_v2(
            archetype_name=args.archetype,
            base_deck=base_deck,
            meta_config=meta_config,
            pilot_policy_path=args.pilot,
            output_dir=args.output_dir,
            episodes=args.episodes,
            games_per_eval=args.games_per_eval,
            max_swaps=args.max_swaps,
            reward_amplification=args.reward_amp,
            extra_cards=extra_cards,
            custom_pool=custom_pool,
            card_constraints=card_constraints,
            use_restricted_list=args.use_restricted_list,
            use_hmr=bool(getattr(args, "hmr", True)),
            hmr_k=int(getattr(args, "hmr_k", 16)),
            warm_start_prior=getattr(args, "warm_start_prior", None),
            surrogate_model_path=getattr(args, "surrogate_model", None),
            pilot_encoder_path=getattr(args, "pilot_encoder", None),
            seed=args.seed if args.seed is not None else 42,
        )
    else:
        # --- Create legacy DQN optimizer ---
        optimizer = MetaOptimizer(
            archetype_name=args.archetype,
            base_deck=base_deck,
            meta_config=meta_config,
            pilot_policy_path=args.pilot,
            output_dir=args.output_dir,
            extra_cards=extra_cards,
            custom_pool=custom_pool,
            card_constraints=card_constraints,
            use_restricted_list=args.use_restricted_list,
            training_gate=True,  # rule 34: this CLI trains
        )

        # --- Train ---
        print(f"\nStarting architect training...")
        print(f"  Episodes:       {args.episodes}")
        print(f"  Games/eval:     {args.games_per_eval}")
        print(f"  Max swaps:      {args.max_swaps}")
        print(f"  Workers:        {args.workers}")
        print(f"  Pilot:          {args.pilot}")
        print(f"  Reward amp:     {args.reward_amp}")
        print(f"  Checkpoint:     every {args.checkpoint_freq} episodes")
        if args.seed is not None:
            print(f"  Seed:           {args.seed}")
        print()

        results = optimizer.train(
            episodes=args.episodes,
            games_per_eval=args.games_per_eval,
            max_swaps=args.max_swaps,
            n_workers=args.workers,
            reward_amplification=args.reward_amp,
            checkpoint_freq=args.checkpoint_freq,
            seed=args.seed,
        )

    # --- Summary ---
    print()
    print("=== Architect Training Complete ===")
    print(f"Archetype:    {args.archetype}")
    print(f"Episodes:     {results.get('episodes', args.episodes)}")
    print(f"Base WR:      {results.get('base_win_rate', 0):.3f}")
    print(f"Final WR:     {results.get('final_win_rate', 0):.3f}")
    print(f"Best WR:      {results.get('best_win_rate', 0):.3f}")
    print(f"Pilot:        {args.pilot}")
    print(f"Output:       {results.get('output_dir', args.output_dir)}")


def train_attention_v2(
    *,
    archetype_name: str,
    base_deck: List[str],
    meta_config: dict,
    pilot_policy_path: str = "greedy",
    output_dir: str = "architect_runs",
    episodes: int = 100,
    games_per_eval: int = 20,
    max_swaps: int = 6,
    reward_amplification: float = 10.0,
    extra_cards: Optional[List[str]] = None,
    custom_pool: Optional[List[str]] = None,
    card_constraints: Optional[Dict[str, CardConstraint]] = None,
    use_restricted_list: bool = False,
    use_hmr: bool = True,
    hmr_k: int = 16,
    warm_start_prior: Optional[str] = None,
    surrogate_model_path: Optional[str] = None,
    pilot_encoder_path: Optional[str] = None,
    seed: int = 42,
) -> dict:
    """Train a ``MetaAttentionSwapPolicy`` with optional Hindsight Meta Replay (Rule 34 gated)."""
    import math
    from datetime import datetime, timezone

    import numpy as np

    from digimon_gym.agents.architect_admission import card_admissibility, require_training_gate
    from digimon_gym.agents.architect_card_features import CardFeatureBank
    from digimon_gym.agents.architect_curve import split_deck_counts
    from digimon_gym.agents.architect_field import FieldBuilderConfig, build_field_from_library
    from digimon_gym.agents.architect_hmr import (
        HindsightMetaReplayBuffer,
        MetaIndependentMatchupStore,
        SwapTransitionRecord,
    )
    from digimon_gym.agents.architect_policy import MetaAttentionDQNAgent, build_policy_state
    from digimon_gym.agents.architect_pool import CandidatePool
    from digimon_gym.agents.architect_search import FieldDeckScorer, counts_to_deck_list
    from digimon_gym.agents.architect_simulator import DeckSimulator
    from digimon_gym.agents.architect_surrogate import PairwiseMatchupSurrogate
    from digimon_gym.agents.gauntlet import validate_admissible_deck

    require_training_gate()
    validate_admissible_deck(
        list(base_deck), card_admissibility(), label=f"architect_v2 base deck {archetype_name!r}"
    )

    rng = np.random.default_rng(seed)
    ts = datetime.now(timezone.utc).strftime("%Y%m%d_%H%M%S")
    run_dir = Path(output_dir) / f"{archetype_name}_attn_v2_{ts}"
    run_dir.mkdir(parents=True, exist_ok=True)

    bank = CardFeatureBank(pilot_model_path=pilot_encoder_path or (
        pilot_policy_path if pilot_policy_path.endswith((".onnx", ".pt", ".zip")) else None
    ))
    pool = CandidatePool(
        base_deck,
        archetype_name,
        extra_cards=extra_cards,
        custom_pool=custom_pool,
        card_constraints=card_constraints,
        use_restricted_list=use_restricted_list,
        training_gate=True,
    )
    field_snap = build_field_from_library(
        exclude_archetypes=[archetype_name],
        config=FieldBuilderConfig(training_gate=True, walkin_prior=1.0, min_plays=0),
    )

    surrogate = (
        PairwiseMatchupSurrogate.load(surrogate_model_path)
        if surrogate_model_path and Path(surrogate_model_path).is_file()
        else None
    )
    scorer = FieldDeckScorer(
        feature_bank=bank,
        field_snapshot=field_snap,
        surrogate=surrogate,
        pilot_id=pilot_policy_path,
    )

    if warm_start_prior and Path(warm_start_prior).is_file():
        agent = MetaAttentionDQNAgent.load(warm_start_prior)
    else:
        agent = MetaAttentionDQNAgent()
    agent.policy.provenance = bank.provenance()

    hmr_buf = HindsightMetaReplayBuffer(
        hmr_k=hmr_k if use_hmr else 1,
        reward_amplification=reward_amplification,
        seed=seed,
    )
    matchup_store = MetaIndependentMatchupStore(run_dir / "matchup_cache.sqlite")

    sim = (
        None
        if surrogate is not None
        else DeckSimulator(
            pilot_policy_path=pilot_policy_path,
            opponent_policy="greedy",
            games_per_eval=games_per_eval,
            max_turns=160,
            n_workers=1,
            seed=seed,
        )
    )

    base_main_counts, egg_counts = split_deck_counts(base_deck, cards_db=bank.cards_db)
    egg_list = counts_to_deck_list(egg_counts)

    def _eval_wr_by_arch(m_counts: Dict[str, int]):
        if sim is not None:
            rep = sim.evaluate_deck_detailed(
                egg_list + counts_to_deck_list(m_counts), field_snap, collect_card_telemetry=False
            )
            matchup_store.record_eval_report(
                egg_list + counts_to_deck_list(m_counts), field_snap, rep
            )
            return rep.weighted_wr, {k: m.wr for k, m in rep.matchups.items()}, rep
        w_wr, _unc, per_arch = scorer.score_deck(m_counts, egg_counts)
        return w_wr, per_arch, None

    base_wr, base_by_arch, base_rep = _eval_wr_by_arch(base_main_counts)
    best_wr = base_wr
    best_deck = list(base_deck)
    last_wr = base_wr

    for _ep in range(episodes):
        cur_counts = dict(base_main_counts)
        cur_wr, cur_by_arch, cur_rep = base_wr, dict(base_by_arch), base_rep

        for step_i in range(max_swaps):
            state = build_policy_state(
                pool=pool,
                deck_counts=cur_counts,
                egg_counts=egg_counts,
                field_snapshot=field_snap,
                feature_bank=bank,
                step=step_i,
                max_swaps=max_swaps,
                baseline_diagnostics=cur_rep,
            )
            action = agent.select_action(state, deterministic=False, rng=rng)
            if action == 0:
                hmr_buf.add(
                    SwapTransitionRecord(
                        deck_before=dict(cur_counts),
                        deck_after=dict(cur_counts),
                        egg_counts=dict(egg_counts),
                        action_id=0,
                        step=step_i,
                        max_swaps=max_swaps,
                        done=True,
                        wr_before_by_arch=dict(cur_by_arch),
                        wr_after_by_arch=dict(cur_by_arch),
                        field_snapshot=field_snap,
                        diag_before=cur_rep,
                        diag_after=cur_rep,
                    )
                )
                break

            decoded = pool.decode_action(action)
            if decoded is None:
                break
            rem_id, add_id = decoded
            nxt_counts = dict(cur_counts)
            nxt_counts[rem_id] = nxt_counts.get(rem_id, 0) - 1
            if nxt_counts[rem_id] <= 0:
                nxt_counts.pop(rem_id, None)
            nxt_counts[add_id] = nxt_counts.get(add_id, 0) + 1

            nxt_wr, nxt_by_arch, nxt_rep = _eval_wr_by_arch(nxt_counts)
            done = (step_i + 1) >= max_swaps
            hmr_buf.add(
                SwapTransitionRecord(
                    deck_before=dict(cur_counts),
                    deck_after=dict(nxt_counts),
                    egg_counts=dict(egg_counts),
                    action_id=action,
                    step=step_i,
                    max_swaps=max_swaps,
                    done=done,
                    wr_before_by_arch=dict(cur_by_arch),
                    wr_after_by_arch=dict(nxt_by_arch),
                    field_snapshot=field_snap,
                    diag_before=cur_rep,
                    diag_after=nxt_rep,
                )
            )
            cur_counts, cur_wr, cur_by_arch, cur_rep = nxt_counts, nxt_wr, nxt_by_arch, nxt_rep
            if cur_wr > best_wr:
                best_wr = cur_wr
                best_deck = egg_list + counts_to_deck_list(cur_counts)

            batch = hmr_buf.sample_batch(batch_size=16, pool=pool, feature_bank=bank)
            agent.train_on_transitions(batch)

        last_wr = cur_wr
        agent.decay_epsilon()

    agent.save(run_dir / "architect_attention_v2.pt", metadata={"archetype": archetype_name})
    (run_dir / "candidate_pool.json").write_text(
        json.dumps(pool.to_json(), indent=2), encoding="utf-8"
    )
    meta_out = {
        "archetype": archetype_name,
        "arch": "attention_v2",
        "episodes": episodes,
        "base_win_rate": float(base_wr),
        "final_win_rate": float(last_wr),
        "best_win_rate": float(best_wr),
        "optimized_deck": best_deck,
        "output_dir": str(run_dir),
        "provenance": bank.provenance(),
    }
    (run_dir / "metadata.json").write_text(json.dumps(meta_out, indent=2), encoding="utf-8")
    matchup_store.close()
    return meta_out


def main() -> None:
    """Parse CLI arguments and launch training."""
    parser = argparse.ArgumentParser(
        description="Train an architect agent to optimize a deck for a target meta.",
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )

    parser.add_argument(
        "--archetype",
        required=True,
        help="Archetype name as it appears in deck_library.json",
    )
    parser.add_argument(
        "--meta",
        default=None,
        help="Path to meta config JSON (default: built from deck_library.json global stats)",
    )
    parser.add_argument(
        "--pilot",
        default="greedy",
        help='Pilot policy path or "greedy" (default: greedy)',
    )
    parser.add_argument(
        "--episodes",
        type=int,
        default=200,
        help="Number of training episodes (default: 200)",
    )
    parser.add_argument(
        "--games-per-eval",
        type=int,
        default=50,
        help="Games per win-rate evaluation (default: 50)",
    )
    parser.add_argument(
        "--max-swaps",
        type=int,
        default=10,
        help="Max card swaps per episode (default: 10)",
    )
    parser.add_argument(
        "--workers",
        type=int,
        default=1,
        help="Parallel simulation workers (default: 1)",
    )
    parser.add_argument(
        "--output-dir",
        default="architect_runs",
        help="Output directory for results (default: architect_runs)",
    )
    parser.add_argument(
        "--extra-cards",
        default=None,
        help="Comma-separated extra card IDs for the pool",
    )
    parser.add_argument(
        "--pool-file",
        default=None,
        help="Path to custom pool JSON file (list of card IDs)",
    )
    parser.add_argument(
        "--reward-amp",
        type=float,
        default=10.0,
        help="Reward amplification constant b (default: 10.0)",
    )
    parser.add_argument(
        "--checkpoint-freq",
        type=int,
        default=50,
        help="Checkpoint every N episodes (default: 50)",
    )
    parser.add_argument(
        "--seed",
        type=int,
        default=None,
        help="Random seed for reproducibility",
    )
    parser.add_argument(
        "--lock-cards",
        default=None,
        help="Lock cards at exact count (CARD:N,CARD:N,...)",
    )
    parser.add_argument(
        "--min-counts",
        default=None,
        help="Minimum copies per card (CARD:N,CARD:N,...)",
    )
    parser.add_argument(
        "--max-counts",
        default=None,
        help="Maximum copies per card, capped at 4 (CARD:N,CARD:N,...)",
    )
    parser.add_argument(
        "--use-restricted-list",
        action="store_true",
        help="Enforce official ban/restricted list",
    )
    parser.add_argument(
        "--arch",
        choices=("dqn", "attention_v2"),
        default="dqn",
        help="Architect policy architecture (default: dqn; attention_v2 enables Architect v2)",
    )
    parser.add_argument(
        "--hmr",
        action="store_true",
        default=True,
        help="Enable Hindsight Meta Replay when --arch attention_v2 (default: enabled)",
    )
    parser.add_argument(
        "--hmr-k",
        type=int,
        default=16,
        help="Number of synthetic meta weight vectors per HMR transition (default: 16)",
    )
    parser.add_argument(
        "--warm-start-prior",
        default=None,
        help="Optional generalist MetaAttentionSwapPolicy .pt checkpoint to fine-tune",
    )
    parser.add_argument(
        "--surrogate-model",
        default=None,
        help="Optional PairwiseMatchupSurrogate .pt for fast surrogate rollouts",
    )
    parser.add_argument(
        "--pilot-encoder",
        default=None,
        help="Optional v3 .onnx/.pt/.zip pilot path for frozen SharedCardEncoder table",
    )
    parser.add_argument(
        "--verbose",
        action="store_true",
        help="Enable debug logging",
    )

    args = parser.parse_args()

    logging.basicConfig(
        level=logging.DEBUG if args.verbose else logging.INFO,
        format="%(asctime)s [%(levelname)s] %(name)s: %(message)s",
    )

    train(args)


if __name__ == "__main__":
    main()
