"""Phased clean-slate `standard_v3` Entity-Attention Hybrid Campaign Orchestrator.

Implements the 4-phase curriculum in
`docs/superpowers/specs/2026-11-28-entity-v3-hybrid-distillation-design.md`:

  Pre-flight : `puzzle-lab fuzz-tensor --profile standard_v3 --fail-on-collision`
  Phase 0    : Clean habit bootstrap (`extra_shards` teaching puzzles + clean
               `mixed_v2`/`tamer_first` heuristic games; ZERO legacy v2 imitation)
               -> EntityAttentionRecurrentPolicy `v3_gen0.{zip,onnx}`
  Phase 1    : Pure `v3` Generalist Foundation (Gens 1..phase1_gens):
               Search (`320/4`, `root_q` + aux sidecars)
               -> KL-anchored sequence distill (`q_mix=0.40`, `cosine_lr`)
               -> Optional fast KL-anchored PPO + critic-only re-calibration
               -> Graduation Gate (`greedy >= 0.95`, `dev_v1 >= 0.70`)
  Phase 2    : Delayed Frozen Legacy `v2` League (Gens phase1_gens+1..total_gens):
               Cross-profile Seat-B sparring against frozen `standard_lite_v2`
               champions (ramped 15% -> 30%, PFSP-weighted; never teacher-distilled)
               + Two-stage adaptive SPRT promotion gate.
  Phase 3    : Optional cheap PPO specialist forks (`DeckPoolWrapper` over
               `CandidatePool`) hardened for Architect `.onnx` simulation.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import re
import subprocess
import sys
import time
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any, Optional

REPO_ROOT = Path(__file__).resolve().parents[2]
CODE_ROOT = REPO_ROOT / "code"
if str(CODE_ROOT) not in sys.path:
    sys.path.insert(0, str(CODE_ROOT))


@dataclass
class V3CampaignConfig:
    work_dir: Path
    decks_json: Path
    heldout_decks_json: Optional[Path] = None
    puzzle_dir: Optional[Path] = None
    warmstart_shards: list[Path] = field(default_factory=list)
    frozen_v2_models: list[Path] = field(default_factory=list)
    frozen_league_dir: Optional[Path] = None
    tensor_profile: str = "standard_v3"
    # EntityAttentionRecurrentPolicy sizing (cache-resident CPU speed target)
    d_model: int = 128
    card_dim: int = 48
    n_heads: int = 4
    n_attn_layers: int = 1
    ffn_dim: int = 256
    lstm_hidden_size: int = 192
    # Phase counts & game budgets
    bootstrap_games: int = 400
    bootstrap_sims: int = 64
    bootstrap_worlds: int = 2
    phase1_gens: int = 3
    total_gens: int = 6
    games_per_gen: int = 1500
    sims: int = 320
    reduced_sims: int = 64
    cheap_sims: int = 64
    full_search_fraction: float = 0.25
    worlds: int = 4
    eval_batch_size: int = 4
    full_search_strategic_phases: bool = False
    macro_substeps: int = 16
    macro_substep_min_prior: float = 0.85
    decision_cap: int = 1200
    workers: int = 8
    chunk_games: int = 4
    worker_timeout_seconds: float = 7200.0
    replay_window: int = 3
    puzzle_permutations: int = 16
    # Distillation hyperparameters (PR #817 empirical defaults)
    gen0_epochs: int = 8
    gen0_lr: float = 3e-4
    finetune_epochs: int = 4
    finetune_lr: float = 4e-5
    seq_batch_size: int = 32
    holdout_fraction: float = 0.20
    weight_decay: float = 3e-4
    value_label_smoothing: float = 0.05
    consistency_coef: float = 0.25
    q_mix: float = 0.40
    kl_anchor_coef: float = 0.03
    max_extra_shard_share: float = 0.10
    # Phase 1 PPO exploration + critic re-calibration guard
    phase1_ppo_steps: int = 300_000
    phase1_ppo_kl_coef: float = 0.03
    # Graduation thresholds (Phase 1 -> Phase 2)
    grad_min_greedy_wr: float = 0.95
    grad_min_dev_wr: float = 0.70
    # Phase 2 delayed legacy league schedule
    legacy_share_initial: float = 0.15
    legacy_share_mature: float = 0.30
    selfplay_probability: float = 0.50
    # Two-stage adaptive SPRT gate
    stage_a_policy_games: int = 200
    stage_a_reject_wr: float = 0.43
    stage_b_batch_games: int = 20
    stage_b_max_games: int = 80
    stage_b_promote_diff: float = 0.10
    stage_b_reject_diff: float = -0.075
    warm_start_revert_threshold: float = -0.075
    eval_games: int = 40
    device: str = "cpu"
    seed: int = 2026
    cli_bin: Optional[Path] = None
    cards_json: Optional[Path] = None
    resume: bool = False
    skip_fuzz_gate: bool = False
    dry_run: bool = False


def _sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def pfsp_weight(learner_wr: float, p: float = 2.0, floor: float = 0.05) -> float:
    """Prioritized Fictitious Self-Play weight: focus on opponents that beat learner."""
    clamped = min(1.0, max(0.0, float(learner_wr)))
    return max(floor, (1.0 - clamped) ** p)


_SPECIALIST_SUFFIX_RE = re.compile(
    r"^(?:(?:2l|3l|1l|v\d+(?:r\d+)?)-)?(?:spec(?:ialist)?|p\d+|ppo|gen\d+|r\d+)(?:-(?:spec(?:ialist)?|p\d+|ppo|gen\d+|r\d+))*$"
)


def _slugify_archetype(name: str) -> str:
    return re.sub(r"[^a-z0-9]+", "-", name.strip().lower()).strip("-")


def load_deck_archetypes(decks_json: Path) -> list[str]:
    """Return sorted unique archetype names (prefix before `:sha256:`) from a decks JSON."""
    if not decks_json.is_file():
        return []
    raw = json.loads(decks_json.read_text(encoding="utf-8"))
    names: list[str] = []
    if isinstance(raw, list):
        for item in raw:
            if isinstance(item, dict):
                n = item.get("name") or item.get("archetype")
                if isinstance(n, str) and n.strip():
                    names.append(n.split(":sha256:", 1)[0].strip())
    elif isinstance(raw, dict):
        deck_map = raw.get("decks", raw)
        if isinstance(deck_map, dict):
            for k in deck_map:
                if isinstance(k, str) and k.strip():
                    names.append(k.split(":sha256:", 1)[0].strip())
    return sorted({n for n in names if n})


def infer_opponent_decks(
    opp_id: str,
    onnx_path: Path,
    available_archetypes: list[str],
    *,
    exclude_archetypes: Optional[list[str]] = None,
) -> Optional[list[str]]:
    """Infer archetype lock(s) for a specialist opponent model, or None for generalists.

    Checks `.onnx.meta.json` first (`opponent_decks` / `specialist_archetypes` /
    `specialist_archetype` / `archetype`), then falls back to matching the
    opponent ID against slugified archetype names from `available_archetypes`.
    """
    excluded = set(exclude_archetypes or [])
    avail_set = set(available_archetypes)

    meta_path = Path(f"{onnx_path}.meta.json")
    if meta_path.is_file():
        try:
            meta = json.loads(meta_path.read_text(encoding="utf-8"))
        except Exception:
            meta = {}
        for key in ("opponent_decks", "specialist_archetypes"):
            val = meta.get(key)
            if isinstance(val, list):
                picked = [
                    str(a).strip()
                    for a in val
                    if isinstance(a, str)
                    and a.strip()
                    and str(a).strip() not in excluded
                    and (not avail_set or str(a).strip() in avail_set)
                ]
                if picked:
                    return picked
        for key in ("specialist_archetype", "archetype"):
            val = meta.get(key)
            if isinstance(val, str) and val.strip():
                arch = val.strip()
                if arch not in excluded and (not avail_set or arch in avail_set):
                    return [arch]

    if not available_archetypes:
        return None

    norm_id = _slugify_archetype(opp_id)
    if not norm_id:
        return None
    slug_map = sorted(
        ((_slugify_archetype(arch), arch) for arch in available_archetypes if arch not in excluded),
        key=lambda kv: len(kv[0]),
        reverse=True,
    )
    for slug, arch in slug_map:
        if not slug:
            continue
        if norm_id == slug:
            return [arch]
        if norm_id.startswith(slug + "-"):
            rest = norm_id[len(slug) + 1 :]
            if _SPECIALIST_SUFFIX_RE.match(rest):
                return [arch]
    return None


def build_cross_profile_opponent_manifest(
    *,
    out_path: Path,
    selfplay_probability: float,
    v3_history: list[tuple[str, Path, str, float]],
    frozen_v2_league: list[tuple[str, Path, str, float]],
    legacy_share: float,
    learner_decks: Optional[list[str]] = None,
    exclude_sha256: Optional[str] = None,
    available_archetypes: Optional[list[str]] = None,
) -> Path:
    """Build a `search-opponent-pool-v1` manifest mixing `v3` and frozen `v2` opponents.

    Each tuple is `(id, onnx_path, mode, pfsp_raw_weight)` where `mode` is
    `"search"` or `"policy_lstm"`. Frozen `v2` models carry their own
    `observation_profile` from their `.onnx.meta.json` sidecar so Rust selfplay
    builds Seat-B tensors in `v2` while Seat A trains strictly in `standard_v3`.
    When `available_archetypes` is supplied, specialist models in `frozen_v2_league`
    are automatically locked via `decks: [archetype]` so they only pilot their
    trained deck even in generalist mode (`learner_decks=None`).
    """
    entries: list[dict[str, Any]] = []
    seen_hashes: set[str] = set()
    if exclude_sha256:
        seen_hashes.add(exclude_sha256)
    archetypes = list(available_archetypes or [])

    def _detect_profile(onnx_path: Path) -> str:
        meta_path = Path(f"{onnx_path}.meta.json")
        if meta_path.is_file():
            meta = json.loads(meta_path.read_text(encoding="utf-8"))
            prof = meta.get("observation_profile")
            if isinstance(prof, str) and prof.strip():
                return prof.strip()
        return "standard_lite_v2"

    def _filter_group(
        group: list[tuple[str, Path, str, float]],
    ) -> list[tuple[str, Path, str, float, str, str]]:
        kept: list[tuple[str, Path, str, float, str, str]] = []
        for opp_id, onnx_path, mode, raw_w in group:
            if onnx_path.name.endswith(".value.onnx") or not onnx_path.is_file():
                continue
            meta_path = Path(f"{onnx_path}.meta.json")
            if not meta_path.is_file():
                continue
            digest = _sha256_file(onnx_path)
            if digest in seen_hashes:
                continue
            seen_hashes.add(digest)
            kept.append((opp_id, onnx_path, mode, raw_w, digest, _sha256_file(meta_path)))
        return kept

    def _add_group(
        group: list[tuple[str, Path, str, float, str, str]],
        target_mass: float,
        *,
        infer_specialist_decks: bool = False,
    ) -> None:
        if not group or target_mass <= 0.0:
            return
        resolved_items: list[tuple[str, Path, str, float, str, str, Optional[list[str]]]] = []
        for opp_id, onnx_path, mode, raw_w, digest, meta_digest in group:
            inferred: Optional[list[str]] = None
            if infer_specialist_decks:
                unfiltered = infer_opponent_decks(
                    opp_id,
                    onnx_path,
                    archetypes,
                    exclude_archetypes=None,
                )
                inferred = infer_opponent_decks(
                    opp_id,
                    onnx_path,
                    archetypes,
                    exclude_archetypes=learner_decks,
                )
                # If this opponent is a specialist whose only archetype(s) were
                # excluded because they overlap learner_decks, omit it instead
                # of letting a specialist pilot arbitrary non-trained decks.
                if unfiltered and not inferred:
                    continue
            resolved_items.append((opp_id, onnx_path, mode, raw_w, digest, meta_digest, inferred))
        if not resolved_items:
            return
        total_raw = sum(max(1e-6, w) for _, _, _, w, _, _, _ in resolved_items)
        for opp_id, onnx_path, mode, raw_w, digest, meta_digest, inferred in resolved_items:
            entry: dict[str, Any] = {
                "id": opp_id,
                "path": str(onnx_path.resolve()),
                "sha256": digest,
                "metadata_sha256": meta_digest,
                "weight": float(target_mass * max(1e-6, raw_w) / total_raw),
                "mode": mode,
                "observation_profile": _detect_profile(onnx_path),
            }
            if inferred:
                entry["decks"] = inferred
            entries.append(entry)

    v3_kept = _filter_group(v3_history)
    v2_kept = _filter_group(frozen_v2_league) if legacy_share > 0.0 else []
    has_legacy = bool(v2_kept) and legacy_share > 0.0
    if has_legacy and v3_kept:
        _add_group(v3_kept, 1.0 - legacy_share, infer_specialist_decks=False)
        _add_group(v2_kept, legacy_share, infer_specialist_decks=True)
    elif has_legacy:
        _add_group(v2_kept, 1.0, infer_specialist_decks=True)
    else:
        _add_group(v3_kept, 1.0, infer_specialist_decks=False)

    payload: dict[str, Any] = {
        "schema": "search-opponent-pool-v1",
        "selfplay_probability": float(selfplay_probability),
        "opponents": entries,
    }
    if learner_decks:
        payload["learner_decks"] = list(learner_decks)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    return out_path


def evaluate_sprt_gate_decision(
    *,
    stage_a_wr: Optional[float],
    stage_a_reject_wr: float,
    challenger_wins: int,
    champion_wins: int,
    pairs_played: int,
    max_pairs: int,
    promote_diff: float = 0.10,
    reject_diff: float = -0.075,
    warm_start_revert_threshold: float = -0.075,
) -> dict[str, Any]:
    """Decide whether a two-stage adaptive gate should stop, continue, promote, or revert."""
    if stage_a_wr is not None and stage_a_wr < stage_a_reject_wr:
        return {
            "status": "decided",
            "promote": False,
            "keep_warm_start": False,
            "reason": f"stage_a_policy_screen_failed ({stage_a_wr:.3f} < {stage_a_reject_wr:.3f})",
            "diff": float(stage_a_wr - 0.5),
        }

    if pairs_played <= 0:
        return {"status": "continue", "promote": False, "keep_warm_start": True, "diff": 0.0}

    diff = (challenger_wins - champion_wins) / float(pairs_played)
    if diff >= promote_diff:
        return {
            "status": "decided",
            "promote": True,
            "keep_warm_start": True,
            "reason": f"early_promote (diff={diff:+.3f} >= {promote_diff:+.3f} @ {pairs_played} pairs)",
            "diff": diff,
        }
    if diff <= reject_diff:
        return {
            "status": "decided",
            "promote": False,
            "keep_warm_start": diff > warm_start_revert_threshold,
            "reason": f"early_reject (diff={diff:+.3f} <= {reject_diff:+.3f} @ {pairs_played} pairs)",
            "diff": diff,
        }
    if pairs_played >= max_pairs:
        return {
            "status": "decided",
            "promote": diff > 0.0,
            "keep_warm_start": diff > warm_start_revert_threshold,
            "reason": f"max_pairs_reached (diff={diff:+.3f} @ {pairs_played} pairs)",
            "diff": diff,
        }
    return {
        "status": "continue",
        "promote": False,
        "keep_warm_start": True,
        "reason": f"inconclusive (diff={diff:+.3f} @ {pairs_played}/{max_pairs} pairs)",
        "diff": diff,
    }


def _python_env(*, threads: Optional[int] = None) -> dict[str, str]:
    env = dict(os.environ)
    code_str = str(CODE_ROOT)
    cur_pp = env.get("PYTHONPATH", "")
    sep = ";" if os.name == "nt" else ":"
    parts = [p for p in cur_pp.split(sep) if p]
    if code_str not in parts:
        env["PYTHONPATH"] = sep.join([code_str] + parts)
    if threads is not None:
        t = str(max(1, int(threads)))
        env["OMP_NUM_THREADS"] = t
        env["MKL_NUM_THREADS"] = t
        env["OPENBLAS_NUM_THREADS"] = t
        env["ORT_INTRA_OP_NUM_THREADS"] = t
        env["ORT_INTER_OP_NUM_THREADS"] = "1"
        env["RAYON_NUM_THREADS"] = t
    return env


def _run_cmd(
    cmd: list[str],
    *,
    dry_run: bool,
    log_label: str,
    env: Optional[dict[str, str]] = None,
) -> float:
    print(f"[{log_label}] $ {' '.join(cmd)}", flush=True)
    if dry_run:
        return 0.0
    t0 = time.monotonic()
    res = subprocess.run(cmd, env=env)
    elapsed = time.monotonic() - t0
    if res.returncode != 0:
        raise RuntimeError(f"[{log_label}] command exited with code {res.returncode}")
    print(f"[{log_label}] completed in {elapsed:.1f}s", flush=True)
    return elapsed


def _resolve_cli_bin(cfg: V3CampaignConfig) -> Path:
    if cfg.cli_bin is not None:
        return cfg.cli_bin
    roots: list[Path] = []
    cargo_target = os.environ.get("CARGO_TARGET_DIR")
    if cargo_target:
        roots.append(Path(cargo_target))
    roots.append(REPO_ROOT / "target")
    for troot in roots:
        for rel in (
            "release/digimon-engine-cli.exe",
            "release/digimon-engine-cli",
            "debug/digimon-engine-cli.exe",
            "debug/digimon-engine-cli",
        ):
            cand = troot / rel
            if cand.is_file():
                return cand
    return Path("digimon-engine-cli")


def _resolve_cards_json(cfg: V3CampaignConfig) -> Path:
    if cfg.cards_json is not None:
        return cfg.cards_json
    return REPO_ROOT / "data" / "cards.json"


def run_preflight_fuzzer_gate(cfg: V3CampaignConfig) -> None:
    if cfg.skip_fuzz_gate:
        print("[preflight] skipping fuzz-tensor gate (--skip-fuzz-gate)", flush=True)
        return
    cmd = [
        sys.executable,
        "-m",
        "tools.puzzle_lab",
        "fuzz-tensor",
        "--profile",
        cfg.tensor_profile,
        "--fail-on-collision",
    ]
    _run_cmd(cmd, dry_run=cfg.dry_run, log_label="preflight:fuzz-tensor", env=_python_env())


def build_distill_command(
    cfg: V3CampaignConfig,
    *,
    shards: list[Path],
    extra_shards: list[Path],
    out_zip: Path,
    out_onnx: Path,
    init_from: Optional[Path],
    epochs: int,
    lr: float,
    kl_anchor_coef: float,
    q_mix: float,
    calibrate_critic_only: bool = False,
    summary_out: Optional[Path] = None,
    seed: int,
) -> list[str]:
    cmd = [
        sys.executable,
        "-m",
        "digimon_gym.agents.azero_lstm_distill",
        "--shards",
        *[str(s) for s in shards],
        "--out",
        str(out_zip),
        "--export-onnx",
        str(out_onnx),
        "--policy-kind",
        "entity",
        "--d-model",
        str(cfg.d_model),
        "--card-dim",
        str(cfg.card_dim),
        "--n-heads",
        str(cfg.n_heads),
        "--n-attn-layers",
        str(cfg.n_attn_layers),
        "--ffn-dim",
        str(cfg.ffn_dim),
        "--lstm-hidden-size",
        str(cfg.lstm_hidden_size),
        "--epochs",
        str(epochs),
        "--seq-batch-size",
        str(cfg.seq_batch_size),
        "--holdout-fraction",
        str(cfg.holdout_fraction),
        "--lr",
        str(lr),
        "--cosine-lr",
        "--weight-decay",
        str(cfg.weight_decay),
        "--value-label-smoothing",
        str(cfg.value_label_smoothing),
        "--consistency-coef",
        str(cfg.consistency_coef),
        "--q-mix",
        str(q_mix),
        "--device",
        cfg.device,
        "--seed",
        str(seed),
    ]
    if init_from is not None:
        cmd += ["--init-from", str(init_from)]
    if kl_anchor_coef > 0.0 and init_from is not None and not calibrate_critic_only:
        cmd += ["--kl-anchor-coef", str(kl_anchor_coef)]
    if extra_shards and not calibrate_critic_only:
        cmd += [
            "--extra-shards",
            *[str(e) for e in extra_shards],
            "--max-extra-shard-share",
            str(cfg.max_extra_shard_share),
        ]
    if calibrate_critic_only:
        cmd.append("--calibrate-critic-only")
    if summary_out is not None:
        cmd += ["--summary-out", str(summary_out)]
    return cmd


def _quick_policy_vs_greedy_eval(
    onnx_path: Path,
    decks_json: Path,
    *,
    profile: str,
    games: int,
    seed: int,
    max_decisions: int = 800,
) -> dict[str, Any]:
    """Fast policy-only ONNX vs built-in greedy sanity check (seat-balanced)."""
    if games <= 0:
        return {"skipped": True}
    import numpy as np
    from digimon_engine import RustHeadlessGame
    from digimon_gym.inference.onnx_policy import OnnxLstmPolicy

    raw_decks = json.loads(decks_json.read_text(encoding="utf-8"))
    decks: list[list[str]] = [
        list(d["cards"] if isinstance(d, dict) else d) for d in raw_decks
    ]
    if not decks:
        return {"skipped": True, "reason": "empty_decks"}

    policy = OnnxLstmPolicy(str(onnx_path))
    rng = np.random.default_rng(seed)
    wins = 0
    losses = 0
    draws = 0
    t0 = time.monotonic()

    for g_idx in range(games):
        d1 = decks[int(rng.integers(0, len(decks)))]
        d2 = decks[int(rng.integers(0, len(decks)))]
        model_seat = 1 if (g_idx % 2 == 0) else 2
        game = RustHeadlessGame(
            d1, d2, seed=int(seed + g_idx), observation_profile=profile
        )
        policy.reset()
        decisions = 0
        while not game.is_game_over and decisions < max_decisions:
            pid = int(game.current_player_id)
            if pid == model_seat:
                obs = np.asarray(game.get_board_tensor(pid), dtype=np.float32)
                mask = (np.asarray(game.get_action_mask()) > 0.5).astype(np.int8)
                action = int(policy.predict(obs, mask))
            else:
                action = int(game.greedy_action())
            game.step(action)
            decisions += 1
        if game.is_game_over and game.winner_id is not None:
            if int(game.winner_id) == model_seat:
                wins += 1
            else:
                losses += 1
        else:
            draws += 1

    elapsed = time.monotonic() - t0
    wr = (wins + 0.5 * draws) / max(1, games)
    return {
        "games": int(games),
        "wins": int(wins),
        "losses": int(losses),
        "draws": int(draws),
        "win_rate": round(float(wr), 4),
        "elapsed_seconds": round(elapsed, 2),
    }


def _run_scheduled_selfplay(
    cfg: V3CampaignConfig,
    *,
    gen_dir: Path,
    games: int,
    sims: int,
    worlds: int,
    reduced_sims: int,
    cheap_sims: int,
    full_search_fraction: float,
    seed: int,
    model_onnx: Optional[Path],
    uniform: bool,
    opponent_pool: Optional[Path] = None,
    include_forced_selection_value: bool = True,
) -> tuple[list[Path], dict[str, Any]]:
    """Run multi-core bounded dynamic self-play via `selfplay_scheduler.run_queue`."""
    from tools.run_selfplay_generation import quarantine_truncations
    from tools.selfplay_scheduler import atomic_json, run_queue, sha256

    cli = _resolve_cli_bin(cfg)
    cards = _resolve_cards_json(cfg)
    cmd = [
        str(cli),
        "--pool",
        "implemented",
        "--cards-json",
        str(cards),
        "selfplay",
        "--decks",
        str(cfg.decks_json),
        "--tensor-profile",
        cfg.tensor_profile,
        "--sims",
        str(sims),
        "--worlds",
        str(worlds),
        "--eval-batch-size",
        str(cfg.eval_batch_size),
        "--mode",
        "pimc",
        "--temperature-decisions",
        "16",
        "--decision-cap",
        str(cfg.decision_cap),
        "--shard-rows",
        "4096",
        "--information-regime",
        "open_decklist",
    ]
    if reduced_sims > 0:
        cmd += ["--reduced-sims", str(reduced_sims)]
    if full_search_fraction < 1.0:
        cmd += [
            "--full-search-fraction",
            str(full_search_fraction),
            "--cheap-sims",
            str(cheap_sims),
        ]
    if cfg.macro_substeps > 0 and not uniform:
        cmd += ["--macro-substeps", str(cfg.macro_substeps)]
        if cfg.macro_substep_min_prior > 0.0:
            cmd += ["--macro-substep-min-prior", str(cfg.macro_substep_min_prior)]
    if include_forced_selection_value:
        cmd.append("--include-forced-selection-value")
    if cfg.full_search_strategic_phases:
        cmd.append("--full-search-strategic-phases")
    if uniform:
        cmd.append("--uniform")
    else:
        assert model_onnx is not None
        cmd += ["--model", str(model_onnx)]
    if opponent_pool is not None:
        cmd += ["--opponent-pool", str(opponent_pool)]

    assets: dict[str, Path] = {
        "engine": cli,
        "decks": cfg.decks_json,
        "cards": cards,
        "mechanics": cards.parent / "mechanics_readiness.json",
        "admissibility": cards.parent / "card_admissibility.json",
    }
    if model_onnx is not None and not uniform:
        assets["model"] = model_onnx
        assets["model_meta"] = Path(f"{model_onnx}.meta.json")
    if opponent_pool is not None:
        assets["opponent_pool"] = opponent_pool

    identity = {
        "assets": {k: sha256(p) if p.is_file() else None for k, p in assets.items()},
        "search": {
            "tensor_profile": cfg.tensor_profile,
            "sims": sims,
            "reduced_sims": reduced_sims,
            "cheap_sims": cheap_sims,
            "full_search_fraction": full_search_fraction,
            "worlds": worlds,
            "eval_batch_size": cfg.eval_batch_size,
            "decision_cap": cfg.decision_cap,
            "macro_substeps": 0 if uniform else cfg.macro_substeps,
            "macro_substep_min_prior": 0.0 if uniform else cfg.macro_substep_min_prior,
            "include_forced_selection_value": include_forced_selection_value,
            "full_search_strategic_phases": cfg.full_search_strategic_phases,
            "uniform": uniform,
        },
    }
    resume_queue = (gen_dir / "schedule.json").exists()
    t0 = time.monotonic()
    proc_dirs = run_queue(
        command=cmd,
        gen_dir=gen_dir,
        games=games,
        workers=cfg.workers,
        chunk_games=cfg.chunk_games,
        seed=seed,
        identity=identity,
        resume=resume_queue,
        max_retries=1,
        worker_timeout_seconds=cfg.worker_timeout_seconds,
        env=_python_env(threads=1),
    )
    elapsed = time.monotonic() - t0

    quarantined = quarantine_truncations(proc_dirs)
    if quarantined:
        atomic_json(gen_dir / "quarantined_truncations.json", {"games": quarantined})
        print(
            f"[selfplay] quarantined {len(quarantined)} decision-capped game(s) in {gen_dir.name}",
            flush=True,
        )

    total_rows = 0
    total_truncated = 0
    total_decisions = 0
    for pdir in proc_dirs:
        m = json.loads((pdir / "manifest.json").read_text(encoding="utf-8"))
        total_rows += int(m.get("rows", 0))
        total_truncated += int(m.get("truncated_games", 0))
        total_decisions += int(m.get("decisions_total", 0))

    stats = {
        "games": int(games),
        "rows": int(total_rows),
        "decisions_total": int(total_decisions),
        "truncated_games": int(total_truncated),
        "quarantined_games": int(len(quarantined)),
        "elapsed_seconds": round(elapsed, 2),
        "games_per_hour": round((games / max(1e-6, elapsed)) * 3600.0, 2),
        "rows_per_second": round(total_rows / max(1e-6, elapsed), 2),
        "proc_dirs": len(proc_dirs),
    }
    return proc_dirs, stats


def execute_campaign(cfg: V3CampaignConfig) -> dict[str, Any]:
    """Run the phased `standard_v3` Entity-Attention campaign live on N workers."""
    from tools.emit_puzzle_shards import emit_puzzle_shards
    from tools.selfplay_scheduler import atomic_json

    work = cfg.work_dir
    models_dir = work / "models"
    models_dir.mkdir(parents=True, exist_ok=True)
    state_path = work / "campaign_state.json"

    campaign_t0 = time.monotonic()
    state: dict[str, Any] = {
        "schema": "v3-hybrid-campaign-state-v1",
        "status": "running",
        "started_unix": time.time(),
        "tensor_profile": cfg.tensor_profile,
        "workers": cfg.workers,
        "phase1_gens": cfg.phase1_gens,
        "total_gens": cfg.total_gens,
        "games_per_gen": cfg.games_per_gen,
        "completed_generations": [],
        "phase0": None,
        "generations": {},
    }
    atomic_json(state_path, state)

    # ------------------------------------------------------------------
    # Phase 0A: Compile teaching puzzles -> extra_shards_v3 (standard_v3)
    # ------------------------------------------------------------------
    extra_shards_dir = work / "extra_shards_v3"
    extra_list: list[Path] = []
    puzzle_summary: Optional[dict[str, Any]] = None
    if cfg.puzzle_dir is not None:
        extra_manifest = extra_shards_dir / "manifest.json"
        if extra_manifest.is_file():
            puzzle_summary = json.loads(extra_manifest.read_text(encoding="utf-8"))
            print(
                f"[phase0:puzzles] reusing existing {extra_shards_dir} "
                f"({puzzle_summary.get('puzzles')} puzzles, {puzzle_summary.get('rows')} rows)",
                flush=True,
            )
        else:
            print(
                f"[phase0:puzzles] compiling {cfg.puzzle_dir} -> {extra_shards_dir} "
                f"(profile={cfg.tensor_profile}, perms={cfg.puzzle_permutations})",
                flush=True,
            )
            t_puz = time.monotonic()
            puzzle_summary = emit_puzzle_shards(
                puzzles_or_exams=[cfg.puzzle_dir],
                out_dir=extra_shards_dir,
                permutations_per_puzzle=cfg.puzzle_permutations,
                observation_profile=cfg.tensor_profile,
                seed=cfg.seed,
                skip_invalid=True,
            )
            print(
                f"[phase0:puzzles] emitted {puzzle_summary['rows']} rows from "
                f"{puzzle_summary['puzzles']} puzzles ({puzzle_summary['avoid_edges']} avoid edges, "
                f"skipped={len(puzzle_summary.get('skipped_puzzles', []))}) in "
                f"{time.monotonic() - t_puz:.1f}s",
                flush=True,
            )
        extra_list = [extra_shards_dir]

    # ------------------------------------------------------------------
    # Phase 0B: Clean bootstrap self-play + optional human warm-start -> v3_gen0
    # ------------------------------------------------------------------
    gen0_dir = work / "gen0_bootstrap"
    gen0_zip = models_dir / "v3_gen0.zip"
    gen0_onnx = models_dir / "v3_gen0.onnx"
    gen0_summary_path = gen0_dir / "summary.json"
    distill_threads = min(max(1, cfg.workers), 16)

    if gen0_summary_path.is_file() and gen0_onnx.is_file() and gen0_zip.is_file():
        phase0_summary = json.loads(gen0_summary_path.read_text(encoding="utf-8"))
        print(f"[phase0] resuming past completed clean_bootstrap ({gen0_onnx})", flush=True)
    else:
        print(
            f"=== PHASE 0: Clean Bootstrap ({cfg.bootstrap_games} uniform games, "
            f"{len(cfg.warmstart_shards)} warm-start shard dir(s), {cfg.workers} workers) ===",
            flush=True,
        )
        proc_dirs_0, sp0_stats = _run_scheduled_selfplay(
            cfg,
            gen_dir=gen0_dir,
            games=cfg.bootstrap_games,
            sims=cfg.bootstrap_sims,
            worlds=cfg.bootstrap_worlds,
            reduced_sims=min(32, cfg.bootstrap_sims),
            cheap_sims=min(32, cfg.bootstrap_sims),
            full_search_fraction=0.5,
            seed=cfg.seed,
            model_onnx=None,
            uniform=True,
            opponent_pool=None,
            include_forced_selection_value=True,
        )
        print(
            f"[phase0:selfplay] {sp0_stats['games']} games, {sp0_stats['rows']} rows in "
            f"{sp0_stats['elapsed_seconds']}s ({sp0_stats['games_per_hour']:.1f} games/hr)",
            flush=True,
        )

        # Human warm-start shards are pooled ONLY here in Phase 0, never in Phase 1+!
        valid_ws = [p for p in cfg.warmstart_shards if (p / "manifest.json").is_file()]
        gen0_shards = valid_ws + proc_dirs_0
        distill0_summary_path = gen0_dir / "distill_summary.json"
        distill0_cmd = build_distill_command(
            cfg,
            shards=gen0_shards,
            extra_shards=extra_list,
            out_zip=gen0_zip,
            out_onnx=gen0_onnx,
            init_from=None,
            epochs=cfg.gen0_epochs,
            lr=cfg.gen0_lr,
            kl_anchor_coef=0.0,
            q_mix=0.0,
            summary_out=distill0_summary_path,
            seed=cfg.seed,
        )
        distill0_s = _run_cmd(
            distill0_cmd,
            dry_run=False,
            log_label="phase0:distill",
            env=_python_env(threads=distill_threads),
        )
        eval0 = _quick_policy_vs_greedy_eval(
            gen0_onnx,
            cfg.decks_json,
            profile=cfg.tensor_profile,
            games=cfg.eval_games,
            seed=cfg.seed + 777,
        )
        print(f"[phase0:eval] vs greedy: {eval0}", flush=True)
        phase0_summary = {
            "phase": 0,
            "name": "clean_bootstrap",
            "selfplay": sp0_stats,
            "warmstart_shards": [str(p) for p in valid_ws],
            "puzzles": (
                {
                    "puzzles": puzzle_summary.get("puzzles"),
                    "rows": puzzle_summary.get("rows"),
                    "avoid_edges": puzzle_summary.get("avoid_edges"),
                }
                if puzzle_summary
                else None
            ),
            "distill_seconds": round(distill0_s, 2),
            "distill_summary": (
                json.loads(distill0_summary_path.read_text(encoding="utf-8"))
                if distill0_summary_path.is_file()
                else None
            ),
            "eval_vs_greedy": eval0,
            "model_zip": str(gen0_zip),
            "model_onnx": str(gen0_onnx),
            "completed_unix": time.time(),
        }
        atomic_json(gen0_summary_path, phase0_summary)

    state["phase0"] = phase0_summary
    atomic_json(state_path, state)

    # ------------------------------------------------------------------
    # Phase 1 (Pure v3) & Phase 2 (Delayed Frozen v2 League)
    # ------------------------------------------------------------------
    def _resolve_league_models() -> list[Path]:
        seen: set[Path] = set()
        out: list[Path] = []
        candidates: list[Path] = list(cfg.frozen_v2_models)
        if cfg.frozen_league_dir is not None and cfg.frozen_league_dir.is_dir():
            candidates.extend(sorted(cfg.frozen_league_dir.glob("*.onnx")))
        for p in candidates:
            if (
                p.is_file()
                and not p.name.endswith(".value.onnx")
                and Path(f"{p}.meta.json").is_file()
            ):
                rp = p.resolve()
                if rp not in seen:
                    seen.add(rp)
                    out.append(p)
        return out

    available_archetypes = load_deck_archetypes(cfg.decks_json)
    v3_checkpoints: list[tuple[str, Path]] = [("v3_gen0", gen0_onnx)]
    prev_zip, prev_onnx = gen0_zip, gen0_onnx
    gen_shard_dirs: dict[int, list[Path]] = {}
    observed_gen_durations: list[float] = []

    for gen in range(1, cfg.total_gens + 1):
        frozen_v2_primary = _resolve_league_models()
        in_phase2 = gen > cfg.phase1_gens
        legacy_share = 0.0
        if in_phase2 and frozen_v2_primary:
            legacy_share = (
                cfg.legacy_share_initial
                if gen == cfg.phase1_gens + 1
                else cfg.legacy_share_mature
            )
        gen_dir = work / f"gen{gen}"
        gen_zip = models_dir / f"v3_gen{gen}.zip"
        gen_onnx = models_dir / f"v3_gen{gen}.onnx"
        gen_summary_path = gen_dir / "summary.json"

        if gen_summary_path.is_file() and gen_onnx.is_file() and gen_zip.is_file():
            existing_sum = json.loads(gen_summary_path.read_text(encoding="utf-8"))
            gen_shard_dirs[gen] = sorted((gen_dir / "shards").glob("proc*"))
            v3_checkpoints.append((f"v3_gen{gen}", gen_onnx))
            prev_zip, prev_onnx = gen_zip, gen_onnx
            state["generations"][f"gen{gen}"] = existing_sum
            if gen not in state["completed_generations"]:
                state["completed_generations"].append(gen)
            if "total_seconds" in existing_sum:
                observed_gen_durations.append(float(existing_sum["total_seconds"]))
            print(f"[gen{gen}] resuming past completed generation ({gen_onnx})", flush=True)
            continue

        gen_t0 = time.monotonic()
        phase_num = 2 if in_phase2 else 1
        print(
            f"=== PHASE {phase_num} / GEN {gen}/{cfg.total_gens} "
            f"(games={cfg.games_per_gen}, workers={cfg.workers}, legacy_share={legacy_share:.2f}) ===",
            flush=True,
        )

        # Build opponent pool manifest:
        #   - Phase 1 Gen 1: pure selfplay (no legacy v2, no prior search gens yet)
        #   - Phase 1 Gen 2+: 60% selfplay + 40% rolling v3 history
        #   - Phase 2: selfplay_probability + rolling v3 history + delayed frozen v2 league
        opp_pool_path: Optional[Path] = None
        current_sha = _sha256_file(prev_onnx)
        v3_hist_entries = [
            (cid, cpath, "search", 1.0)
            for cid, cpath in v3_checkpoints[-5:]
            if cpath.resolve() != prev_onnx.resolve()
        ]
        v2_entries = (
            [(p.stem, p, "search", 1.0) for p in frozen_v2_primary]
            if legacy_share > 0.0
            else []
        )
        if v3_hist_entries or v2_entries:
            sp_prob = cfg.selfplay_probability if in_phase2 else 0.60
            opp_pool_path = gen_dir / "opponent_pool.json"
            build_cross_profile_opponent_manifest(
                out_path=opp_pool_path,
                selfplay_probability=sp_prob,
                v3_history=v3_hist_entries,
                frozen_v2_league=v2_entries,
                legacy_share=legacy_share,
                exclude_sha256=current_sha,
                available_archetypes=available_archetypes,
            )
            loaded_pool = json.loads(opp_pool_path.read_text(encoding="utf-8"))
            if not loaded_pool.get("opponents"):
                opp_pool_path = None
            else:
                locked_n = sum(1 for o in loaded_pool["opponents"] if o.get("decks"))
                print(
                    f"[gen{gen}:opponents] {len(loaded_pool['opponents'])} opponent(s) "
                    f"({locked_n} archetype-locked), "
                    f"selfplay_prob={sp_prob:.2f}, legacy_share={legacy_share:.2f}",
                    flush=True,
                )

        proc_dirs, sp_stats = _run_scheduled_selfplay(
            cfg,
            gen_dir=gen_dir,
            games=cfg.games_per_gen,
            sims=cfg.sims,
            worlds=cfg.worlds,
            reduced_sims=cfg.reduced_sims,
            cheap_sims=cfg.cheap_sims,
            full_search_fraction=cfg.full_search_fraction,
            seed=cfg.seed + gen * 100_000,
            model_onnx=prev_onnx,
            uniform=False,
            opponent_pool=opp_pool_path,
            include_forced_selection_value=True,
        )
        gen_shard_dirs[gen] = proc_dirs
        print(
            f"[gen{gen}:selfplay] {sp_stats['games']} games, {sp_stats['rows']} rows, "
            f"trunc={sp_stats['truncated_games']} in {sp_stats['elapsed_seconds']}s "
            f"({sp_stats['games_per_hour']:.1f} games/hr)",
            flush=True,
        )

        # Sliding window strictly over Phase 1+ MCTS search gens (never Phase 0 warmstart!)
        win_start = max(1, gen - cfg.replay_window + 1)
        window_proc_dirs: list[Path] = []
        for g_w in range(win_start, gen + 1):
            window_proc_dirs.extend(gen_shard_dirs.get(g_w, []))

        distill_summary_path = gen_dir / "distill_summary.json"
        distill_cmd = build_distill_command(
            cfg,
            shards=window_proc_dirs,
            extra_shards=extra_list,
            out_zip=gen_zip,
            out_onnx=gen_onnx,
            init_from=prev_zip,
            epochs=cfg.finetune_epochs,
            lr=cfg.finetune_lr,
            kl_anchor_coef=cfg.kl_anchor_coef,
            q_mix=cfg.q_mix,
            summary_out=distill_summary_path,
            seed=cfg.seed + gen,
        )
        distill_s = _run_cmd(
            distill_cmd,
            dry_run=False,
            log_label=f"gen{gen}:distill",
            env=_python_env(threads=distill_threads),
        )
        eval_res = _quick_policy_vs_greedy_eval(
            gen_onnx,
            cfg.decks_json,
            profile=cfg.tensor_profile,
            games=cfg.eval_games,
            seed=cfg.seed + gen * 1000 + 777,
        )
        print(f"[gen{gen}:eval] vs greedy: {eval_res}", flush=True)

        gen_elapsed = time.monotonic() - gen_t0
        observed_gen_durations.append(gen_elapsed)
        avg_gen_s = sum(observed_gen_durations) / len(observed_gen_durations)
        remaining_gens = cfg.total_gens - gen
        eta_rem_s = avg_gen_s * remaining_gens

        gen_summary = {
            "phase": phase_num,
            "generation": gen,
            "legacy_opponents_enabled": bool(in_phase2 and frozen_v2_primary),
            "legacy_opponent_share": legacy_share,
            "replay_window_gens": list(range(win_start, gen + 1)),
            "replay_proc_dirs": len(window_proc_dirs),
            "selfplay": sp_stats,
            "distill_seconds": round(distill_s, 2),
            "distill_summary": (
                json.loads(distill_summary_path.read_text(encoding="utf-8"))
                if distill_summary_path.is_file()
                else None
            ),
            "eval_vs_greedy": eval_res,
            "total_seconds": round(gen_elapsed, 2),
            "eta_remaining_seconds": round(eta_rem_s, 1),
            "model_zip": str(gen_zip),
            "model_onnx": str(gen_onnx),
            "completed_unix": time.time(),
        }
        atomic_json(gen_summary_path, gen_summary)

        v3_checkpoints.append((f"v3_gen{gen}", gen_onnx))
        prev_zip, prev_onnx = gen_zip, gen_onnx
        state["generations"][f"gen{gen}"] = gen_summary
        state["completed_generations"].append(gen)
        state["latest_model_zip"] = str(gen_zip)
        state["latest_model_onnx"] = str(gen_onnx)
        state["eta_remaining_seconds"] = round(eta_rem_s, 1)
        atomic_json(state_path, state)
        print(
            f"[gen{gen}] COMPLETE in {gen_elapsed/60.0:.1f} min | "
            f"ETA remaining ({remaining_gens} gens): {eta_rem_s/3600.0:.2f} hr",
            flush=True,
        )

    state["status"] = "completed"
    state["total_elapsed_seconds"] = round(time.monotonic() - campaign_t0, 2)
    state["completed_unix"] = time.time()
    atomic_json(state_path, state)
    print(
        f"[v3-campaign] ALL {cfg.total_gens} GENERATIONS COMPLETE in "
        f"{state['total_elapsed_seconds']/3600.0:.2f} hr -> {prev_onnx}",
        flush=True,
    )
    return state


def generate_campaign_plan(cfg: V3CampaignConfig) -> dict[str, Any]:
    """Emit a deterministic executable campaign manifest for inspection or execution."""
    cli = _resolve_cli_bin(cfg)
    work = cfg.work_dir
    plan: dict[str, Any] = {
        "schema": "v3-hybrid-campaign-plan-v1",
        "config": {k: (str(v) if isinstance(v, Path) else [str(x) for x in v] if isinstance(v, list) else v) for k, v in asdict(cfg).items()},
        "phases": [],
    }

    # Phase 0: Clean bootstrap (optional human Aegis/DCGO warm-start shards +
    # puzzles + heuristic teacher -> v3_gen0). Human warm-start shards are ONLY
    # used in Phase 0 and NEVER pooled into Phase 1+ MCTS replay windows.
    extra_shards_dir = work / "extra_shards_v3"
    extra_list = [extra_shards_dir] if cfg.puzzle_dir is not None else []
    gen0_shards = work / "shards" / "gen0_bootstrap"
    gen0_input_shards = list(cfg.warmstart_shards) + [gen0_shards]
    gen0_zip = work / "models" / "v3_gen0.zip"
    gen0_onnx = work / "models" / "v3_gen0.onnx"
    plan["phases"].append(
        {
            "phase": 0,
            "name": "clean_bootstrap",
            "legacy_opponents_enabled": False,
            "warmstart_shards": [str(p) for p in cfg.warmstart_shards],
            "outputs": {"zip": str(gen0_zip), "onnx": str(gen0_onnx), "shards": str(gen0_shards)},
            "distill_cmd": build_distill_command(
                cfg,
                shards=gen0_input_shards,
                extra_shards=extra_list,
                out_zip=gen0_zip,
                out_onnx=gen0_onnx,
                init_from=None,
                epochs=cfg.gen0_epochs,
                lr=cfg.gen0_lr,
                kl_anchor_coef=0.0,
                q_mix=0.0,
                seed=cfg.seed,
            ),
        }
    )

    shard_history: list[Path] = []
    prev_zip, prev_onnx = gen0_zip, gen0_onnx
    for gen in range(1, cfg.total_gens + 1):
        in_phase2 = gen > cfg.phase1_gens
        legacy_share = 0.0
        if in_phase2 and cfg.frozen_v2_models:
            legacy_share = (
                cfg.legacy_share_initial
                if gen == cfg.phase1_gens + 1
                else cfg.legacy_share_mature
            )

        gen_shards = work / "shards" / f"gen{gen}"
        shard_history.append(gen_shards)
        window = shard_history[-cfg.replay_window :]
        gen_zip = work / "models" / f"v3_gen{gen}.zip"
        gen_onnx = work / "models" / f"v3_gen{gen}.onnx"

        selfplay_cmd = [
            str(cli),
            "selfplay",
            "--model",
            str(prev_onnx),
            "--decks",
            str(cfg.decks_json),
            "--tensor-profile",
            cfg.tensor_profile,
            "--games",
            str(cfg.games_per_gen),
            "--sims",
            str(cfg.sims),
            "--reduced-sims",
            str(cfg.reduced_sims),
            "--cheap-sims",
            str(cfg.cheap_sims),
            "--full-search-fraction",
            str(cfg.full_search_fraction),
            "--worlds",
            str(cfg.worlds),
            "--eval-batch-size",
            str(cfg.eval_batch_size),
            "--macro-substeps",
            str(cfg.macro_substeps),
            "--macro-substep-min-prior",
            str(cfg.macro_substep_min_prior),
            "--seed",
            str(cfg.seed + gen * 10_000),
            "--out",
            str(gen_shards),
        ]
        distill_cmd = build_distill_command(
            cfg,
            shards=window,
            extra_shards=extra_list,
            out_zip=gen_zip,
            out_onnx=gen_onnx,
            init_from=prev_zip,
            epochs=cfg.finetune_epochs,
            lr=cfg.finetune_lr,
            kl_anchor_coef=cfg.kl_anchor_coef,
            q_mix=cfg.q_mix,
            seed=cfg.seed + gen,
        )

        phase_entry: dict[str, Any] = {
            "phase": 2 if in_phase2 else 1,
            "generation": gen,
            "name": f"phase2_legacy_league_gen{gen}" if in_phase2 else f"phase1_foundation_gen{gen}",
            "legacy_opponents_enabled": bool(in_phase2 and cfg.frozen_v2_models),
            "legacy_opponent_share": legacy_share,
            "selfplay_cmd": selfplay_cmd,
            "distill_cmd": distill_cmd,
            "outputs": {"zip": str(gen_zip), "onnx": str(gen_onnx), "shards": str(gen_shards)},
        }

        # Phase 1 optional fast KL-PPO + mandatory critic-only re-calibration guard
        if not in_phase2 and cfg.phase1_ppo_steps > 0:
            ppo_zip = work / "models" / f"v3_gen{gen}_ppo.zip"
            cal_zip = work / "models" / f"v3_gen{gen}_cal.zip"
            cal_onnx = work / "models" / f"v3_gen{gen}_cal.onnx"
            phase_entry["ppo_and_recalibrate"] = {
                "ppo_steps": cfg.phase1_ppo_steps,
                "kl_coef": cfg.phase1_ppo_kl_coef,
                "ppo_zip": str(ppo_zip),
                "recalibrate_cmd": build_distill_command(
                    cfg,
                    shards=window,
                    extra_shards=[],
                    out_zip=cal_zip,
                    out_onnx=cal_onnx,
                    init_from=ppo_zip,
                    epochs=2,
                    lr=1e-4,
                    kl_anchor_coef=0.0,
                    q_mix=cfg.q_mix,
                    calibrate_critic_only=True,
                    seed=cfg.seed + gen * 100,
                ),
            }
            prev_zip, prev_onnx = cal_zip, cal_onnx
        else:
            prev_zip, prev_onnx = gen_zip, gen_onnx

        plan["phases"].append(phase_entry)

    return plan


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(description="Phased clean-slate standard_v3 Entity-Attention hybrid campaign")
    p.add_argument("--work-dir", type=Path, required=True)
    p.add_argument("--decks", type=Path, required=True)
    p.add_argument("--heldout-decks", type=Path, default=None)
    p.add_argument("--puzzle-dir", type=Path, default=None)
    p.add_argument("--puzzle-permutations", type=int, default=16)
    p.add_argument(
        "--warmstart-shards",
        type=Path,
        nargs="*",
        default=[],
        help="Optional Phase-0 human Aegis/DCGO standard_v3 shard dirs (never pooled into Phase 1+ search replay)",
    )
    p.add_argument("--frozen-v2-league", type=Path, nargs="*", default=[])
    p.add_argument(
        "--frozen-league-dir",
        type=Path,
        default=None,
        help="Optional directory of opponent .onnx models re-scanned at the start of every generation (allows hot-adding newly promoted specialists mid-campaign).",
    )
    p.add_argument("--d-model", type=int, default=128)
    p.add_argument("--ffn-dim", type=int, default=256)
    p.add_argument("--n-heads", type=int, default=4)
    p.add_argument("--n-attn-layers", type=int, default=1)
    p.add_argument("--lstm-hidden-size", type=int, default=192)
    p.add_argument("--bootstrap-games", type=int, default=400)
    p.add_argument("--bootstrap-sims", type=int, default=64)
    p.add_argument("--bootstrap-worlds", type=int, default=2)
    p.add_argument("--phase1-gens", type=int, default=3)
    p.add_argument("--total-gens", type=int, default=6)
    p.add_argument("--games-per-gen", type=int, default=1500)
    p.add_argument("--sims", type=int, default=320)
    p.add_argument("--worlds", type=int, default=4)
    p.add_argument("--eval-batch-size", type=int, default=4)
    p.add_argument("--full-search-strategic-phases", action="store_true", default=False)
    p.add_argument("--workers", type=int, default=8)
    p.add_argument("--chunk-games", type=int, default=4)
    p.add_argument("--decision-cap", type=int, default=1200)
    p.add_argument("--eval-games", type=int, default=40)
    p.add_argument("--phase1-ppo-steps", type=int, default=300_000)
    p.add_argument("--cli-bin", type=Path, default=None)
    p.add_argument("--cards-json", type=Path, default=None)
    p.add_argument("--device", default="cpu")
    p.add_argument("--seed", type=int, default=2026)
    p.add_argument("--resume", action="store_true", default=False)
    p.add_argument("--skip-fuzz-gate", action="store_true", default=False)
    p.add_argument("--dry-run", action="store_true", default=False)
    return p


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    cfg = V3CampaignConfig(
        work_dir=args.work_dir,
        decks_json=args.decks,
        heldout_decks_json=args.heldout_decks,
        puzzle_dir=args.puzzle_dir,
        puzzle_permutations=args.puzzle_permutations,
        warmstart_shards=list(args.warmstart_shards),
        frozen_v2_models=list(args.frozen_v2_league),
        frozen_league_dir=args.frozen_league_dir,
        d_model=args.d_model,
        ffn_dim=args.ffn_dim,
        n_heads=args.n_heads,
        n_attn_layers=args.n_attn_layers,
        lstm_hidden_size=args.lstm_hidden_size,
        bootstrap_games=args.bootstrap_games,
        bootstrap_sims=args.bootstrap_sims,
        bootstrap_worlds=args.bootstrap_worlds,
        phase1_gens=args.phase1_gens,
        total_gens=args.total_gens,
        games_per_gen=args.games_per_gen,
        sims=args.sims,
        worlds=args.worlds,
        eval_batch_size=args.eval_batch_size,
        full_search_strategic_phases=args.full_search_strategic_phases,
        workers=args.workers,
        chunk_games=args.chunk_games,
        decision_cap=args.decision_cap,
        eval_games=args.eval_games,
        phase1_ppo_steps=args.phase1_ppo_steps,
        cli_bin=args.cli_bin,
        cards_json=args.cards_json,
        device=args.device,
        seed=args.seed,
        resume=args.resume,
        skip_fuzz_gate=args.skip_fuzz_gate,
        dry_run=args.dry_run,
    )
    run_preflight_fuzzer_gate(cfg)
    plan = generate_campaign_plan(cfg)
    cfg.work_dir.mkdir(parents=True, exist_ok=True)
    plan_path = cfg.work_dir / "v3-campaign-plan.json"
    plan_path.write_text(json.dumps(plan, indent=2) + "\n", encoding="utf-8")
    print(f"[v3-campaign] wrote plan ({len(plan['phases'])} phases) -> {plan_path}", flush=True)
    if cfg.dry_run:
        return 0
    execute_campaign(cfg)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
