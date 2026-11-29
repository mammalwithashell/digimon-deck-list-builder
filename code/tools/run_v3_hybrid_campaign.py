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
import subprocess
import sys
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
    phase1_gens: int = 3
    total_gens: int = 6
    games_per_gen: int = 1500
    sims: int = 320
    reduced_sims: int = 64
    cheap_sims: int = 64
    full_search_fraction: float = 0.25
    worlds: int = 4
    eval_batch_size: int = 4
    macro_substeps: int = 16
    macro_substep_min_prior: float = 0.85
    workers: int = 8
    replay_window: int = 3
    # Distillation hyperparameters (PR #817 empirical defaults)
    gen0_epochs: int = 8
    gen0_lr: float = 3e-4
    finetune_epochs: int = 4
    finetune_lr: float = 4e-5
    seq_batch_size: int = 32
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
    device: str = "cpu"
    seed: int = 2026
    cli_bin: Optional[Path] = None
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


def build_cross_profile_opponent_manifest(
    *,
    out_path: Path,
    selfplay_probability: float,
    v3_history: list[tuple[str, Path, str, float]],
    frozen_v2_league: list[tuple[str, Path, str, float]],
    legacy_share: float,
    learner_decks: Optional[list[str]] = None,
) -> Path:
    """Build a `search-opponent-pool-v1` manifest mixing `v3` and frozen `v2` opponents.

    Each tuple is `(id, onnx_path, mode, pfsp_raw_weight)` where `mode` is
    `"search"` or `"policy_lstm"`. Frozen `v2` models carry their own
    `observation_profile` from their `.onnx.meta.json` sidecar so Rust selfplay
    builds Seat-B tensors in `v2` while Seat A trains strictly in `standard_v3`.
    """
    entries: list[dict[str, Any]] = []

    def _detect_profile(onnx_path: Path) -> str:
        meta_path = Path(f"{onnx_path}.meta.json")
        if meta_path.is_file():
            meta = json.loads(meta_path.read_text(encoding="utf-8"))
            prof = meta.get("observation_profile")
            if isinstance(prof, str) and prof.strip():
                return prof.strip()
        return "standard_lite_v2"

    def _add_group(group: list[tuple[str, Path, str, float]], target_mass: float) -> None:
        if not group or target_mass <= 0.0:
            return
        total_raw = sum(max(1e-6, w) for _, _, _, w in group)
        for opp_id, onnx_path, mode, raw_w in group:
            meta_path = Path(f"{onnx_path}.meta.json")
            entry: dict[str, Any] = {
                "id": opp_id,
                "path": str(onnx_path.resolve()),
                "sha256": _sha256_file(onnx_path),
                "metadata_sha256": _sha256_file(meta_path),
                "weight": float(target_mass * max(1e-6, raw_w) / total_raw),
                "mode": mode,
                "observation_profile": _detect_profile(onnx_path),
            }
            entries.append(entry)

    has_legacy = bool(frozen_v2_league) and legacy_share > 0.0
    if has_legacy and v3_history:
        _add_group(v3_history, 1.0 - legacy_share)
        _add_group(frozen_v2_league, legacy_share)
    elif has_legacy:
        _add_group(frozen_v2_league, 1.0)
    else:
        _add_group(v3_history, 1.0)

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


def _run_cmd(cmd: list[str], *, dry_run: bool, log_label: str) -> None:
    print(f"[{log_label}] $ {' '.join(cmd)}", flush=True)
    if dry_run:
        return
    res = subprocess.run(cmd)
    if res.returncode != 0:
        raise RuntimeError(f"[{log_label}] command exited with code {res.returncode}")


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
    _run_cmd(cmd, dry_run=cfg.dry_run, log_label="preflight:fuzz-tensor")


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
    return cmd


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
    p.add_argument(
        "--warmstart-shards",
        type=Path,
        nargs="*",
        default=[],
        help="Optional Phase-0 human Aegis/DCGO standard_v3 shard dirs (never pooled into Phase 1+ search replay)",
    )
    p.add_argument("--frozen-v2-league", type=Path, nargs="*", default=[])
    p.add_argument("--d-model", type=int, default=128)
    p.add_argument("--n-attn-layers", type=int, default=1)
    p.add_argument("--lstm-hidden-size", type=int, default=192)
    p.add_argument("--phase1-gens", type=int, default=3)
    p.add_argument("--total-gens", type=int, default=6)
    p.add_argument("--games-per-gen", type=int, default=1500)
    p.add_argument("--phase1-ppo-steps", type=int, default=300_000)
    p.add_argument("--device", default="cpu")
    p.add_argument("--seed", type=int, default=2026)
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
        warmstart_shards=list(args.warmstart_shards),
        frozen_v2_models=list(args.frozen_v2_league),
        d_model=args.d_model,
        n_attn_layers=args.n_attn_layers,
        lstm_hidden_size=args.lstm_hidden_size,
        phase1_gens=args.phase1_gens,
        total_gens=args.total_gens,
        games_per_gen=args.games_per_gen,
        phase1_ppo_steps=args.phase1_ppo_steps,
        device=args.device,
        seed=args.seed,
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
    print(
        "[v3-campaign] plan validated and written; execute phases via generated commands or cloud runner.",
        flush=True,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
