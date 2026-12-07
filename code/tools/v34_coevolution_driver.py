"""v3.4 Deep-Search 3L-wide Mastery Campaign Orchestrator (ccx53 32-core + local RTX 4070).

Supports all three phases documented in docs/runbooks/v34-deep-search-3l-mastery.md:
  1. `bootstrap`  — Phase 0 offline 3L-wide Gen-0 distillation on local GPU
                    (v3.3 searched shards + human DCGO/Aegis shards + verified puzzles).
  2. `coevolve`   — Phase 1 32-core ccx53 deep-search (640 sims / 8 worlds /
                    --full-search-strategic-phases) co-evolution with local RTX 4070
                    distillation and Breeding/Mulligan-protected challenger specialists.
  3. `specialist` — Phase 2 dedicated AlphaZero searched specialist loop (2-3 gens)
                    for one flagship archetype, followed by optional Breeding/Mulligan-KL
                    protected PPO sharpening + critic re-calibration + paired CRN gate.

Use `--dry-run` in any mode to verify all paths, SSH commands, and hyperparameters
before launching cloud compute.
"""
from __future__ import annotations

import argparse
import gc
import json
import os
import shlex
import shutil
import subprocess
import sys
import tarfile
import time
from pathlib import Path
from typing import Any

import torch

_REPO_CODE = Path(__file__).resolve().parents[1]
if str(_REPO_CODE) not in sys.path:
    sys.path.insert(0, str(_REPO_CODE))

from digimon_gym.agents.azero_lstm_distill import distill_lstm  # noqa: E402
from tools.eval_specialist_gate import evaluate_paired_heldout_gate  # noqa: E402
from tools.run_v3_hybrid_campaign import _quick_policy_vs_greedy_eval  # noqa: E402


def slugify(name: str) -> str:
    return name.lower().replace("(", "").replace(")", "").replace(" ", "-")


def _ssh_base(host: str, ssh_key: Path) -> list[str]:
    return [
        "ssh",
        "-n",
        "-i",
        str(ssh_key),
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=15",
        "-o",
        "ServerAliveInterval=30",
        host,
    ]


def _run_ssh(host: str, ssh_key: Path, remote_script: str, *, dry_run: bool = False) -> None:
    cmd = _ssh_base(host, ssh_key) + [remote_script]
    if dry_run:
        print(f"[dry-run ssh] {remote_script}")
        return
    subprocess.run(cmd, check=True, stdin=subprocess.DEVNULL)


def _scp_to(host: str, ssh_key: Path, local_paths: list[Path], remote_dir: str, *, dry_run: bool = False) -> None:
    cmd = [
        "scp",
        "-i",
        str(ssh_key),
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=15",
    ] + [str(p) for p in local_paths] + [f"{host}:{remote_dir}"]
    if dry_run:
        print(f"[dry-run scp ->] {[p.name for p in local_paths]} -> {host}:{remote_dir}")
        return
    subprocess.run(cmd, check=True, stdin=subprocess.DEVNULL)


def _scp_from(host: str, ssh_key: Path, remote_path: str, local_path: Path, *, dry_run: bool = False) -> None:
    if dry_run:
        print(f"[dry-run scp <-] {host}:{remote_path} -> {local_path}")
        return
    local_path.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(
        [
            "scp",
            "-i",
            str(ssh_key),
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=15",
            f"{host}:{remote_path}",
            str(local_path),
        ],
        check=True,
        stdin=subprocess.DEVNULL,
    )


def _collect_shard_dirs(roots: list[Path]) -> list[Path]:
    found: list[Path] = []
    for r in roots:
        if not r.exists():
            continue
        if (r / "manifest.json").is_file():
            found.append(r)
        else:
            procs = sorted(p for p in r.glob("proc*") if (p / "manifest.json").is_file())
            if procs:
                found.extend(procs)
            else:
                found.extend(sorted(p.parent for p in r.rglob("manifest.json")))
    return found


def run_bootstrap(args: argparse.Namespace) -> int:
    """Phase 0: Offline 3L-wide Gen-0 distillation on local GPU ($0 cloud compute)."""
    work = args.work_dir
    models_dir = work / "models"
    models_dir.mkdir(parents=True, exist_ok=True)
    out_zip = models_dir / "v34_gen0.zip"
    out_onnx = models_dir / "v34_gen0.onnx"

    shard_dirs = _collect_shard_dirs(list(args.bootstrap_shards))
    extra_dirs = _collect_shard_dirs(list(args.extra_shards))
    print(
        f"[v3.4:bootstrap] 3L-wide ({args.n_attn_layers}L, d={args.d_model}, ffn={args.ffn_dim}, "
        f"heads={args.n_heads}, H={args.lstm_hidden_size}) -> {out_zip}\n"
        f"  primary_shards={len(shard_dirs)} | extra_shards={len(extra_dirs)} | device={args.device}",
        flush=True,
    )
    if args.dry_run:
        return 0
    if not shard_dirs:
        raise SystemExit("No primary shard directories found under --bootstrap-shards.")

    t0 = time.time()
    summary = distill_lstm(
        shard_dirs=shard_dirs,
        out=out_zip,
        export_onnx=out_onnx,
        policy_kind="entity",
        d_model=args.d_model,
        card_dim=48,
        n_heads=args.n_heads,
        n_attn_layers=args.n_attn_layers,
        ffn_dim=args.ffn_dim,
        lstm_hidden_size=args.lstm_hidden_size,
        epochs=args.bootstrap_epochs,
        seq_batch_size=args.seq_batch_size,
        lr=args.bootstrap_lr,
        cosine_lr=True,
        weight_decay=3e-4,
        value_label_smoothing=0.05,
        consistency_coef=0.25,
        q_mix=args.q_mix,
        holdout_fraction=0.15,
        extra_shards=extra_dirs or None,
        max_extra_shard_share=0.20,
        device=args.device,
        seed=args.seed,
    )
    greedy = _quick_policy_vs_greedy_eval(
        out_onnx,
        decks_json=args.heldout_decks,
        profile="standard_v3",
        games=40,
        seed=args.seed + 777,
    )
    meta = {
        "phase": "bootstrap_gen0",
        "elapsed_seconds": round(time.time() - t0, 1),
        "distill": summary,
        "vs_greedy": greedy,
    }
    (work / "gen0_summary.json").write_text(json.dumps(meta, indent=2) + "\n", encoding="utf-8")
    print(
        f"[v3.4:bootstrap] Complete in {meta['elapsed_seconds']}s | vs Greedy: {greedy}",
        flush=True,
    )
    return 0


def _build_remote_selfplay_cmd(
    args: argparse.Namespace,
    *,
    gen: int,
    games: int,
    selfplay_prob: float,
    legacy_share: float,
    remote_decks_json: str,
    remote_model_onnx: str | None = None,
    out_subdir: str | None = None,
    tar_name: str | None = None,
) -> str:
    parts = [
        "python3",
        f"{args.remote_repo}/code/tools/run_remote_selfplay_gen.py",
        "--work-dir",
        args.remote_work,
        "--gen",
        str(gen),
        "--seed",
        str(args.seed),
        "--decks-json",
        remote_decks_json,
        "--heldout-decks-json",
        args.remote_heldout_decks,
        "--cli-bin",
        f"{args.remote_repo}/target/release/digimon-engine-cli",
        "--cards-json",
        f"{args.remote_repo}/data/cards.json",
        "--games",
        str(games),
        "--workers",
        str(args.workers),
        "--sims",
        str(args.sims),
        "--worlds",
        str(args.worlds),
        "--eval-batch-size",
        str(args.eval_batch_size),
        "--reduced-sims",
        str(args.reduced_sims),
        "--cheap-sims",
        str(args.cheap_sims),
        "--full-search-fraction",
        str(args.full_search_fraction),
        "--selfplay-prob",
        str(selfplay_prob),
        "--legacy-share",
        str(legacy_share),
        "--d-model",
        str(args.d_model),
        "--ffn-dim",
        str(args.ffn_dim),
        "--n-heads",
        str(args.n_heads),
        "--n-attn-layers",
        str(args.n_attn_layers),
        "--lstm-hidden-size",
        str(args.lstm_hidden_size),
    ]
    if args.full_search_strategic_phases:
        parts.append("--full-search-strategic-phases")
    else:
        parts.append("--no-full-search-strategic-phases")
    if getattr(args, "generalist_league_weight", 1.0) != 1.0:
        parts += ["--generalist-league-weight", str(args.generalist_league_weight)]
    if remote_model_onnx:
        parts += ["--model-onnx", remote_model_onnx]
    if out_subdir:
        parts += ["--out-subdir", out_subdir]
    if tar_name:
        parts += ["--tar-name", tar_name]
    return " ".join(shlex.quote(p) for p in parts)


def run_coevolve(args: argparse.Namespace) -> int:
    """Phase 1: 32-core ccx53 deep-search co-evolution + local RTX 4070 distillation."""
    work = args.work_dir
    models_dir = work / "models"
    extra_dirs = _collect_shard_dirs(list(args.extra_shards))

    _run_ssh(args.host, args.ssh_key, f"mkdir -p {shlex.quote(args.remote_work)}/models {shlex.quote(args.remote_work)}/live_league", dry_run=args.dry_run)

    start_model = models_dir / f"v34_gen{args.start_gen - 1}.onnx"
    start_files = [
        models_dir / f"v34_gen{args.start_gen - 1}.zip",
        start_model,
        models_dir / f"v34_gen{args.start_gen - 1}.meta.json",
        models_dir / f"v34_gen{args.start_gen - 1}.onnx.meta.json",
    ]
    if not args.dry_run:
        missing = [str(p) for p in start_files if not p.is_file()]
        if missing:
            raise FileNotFoundError(f"Missing starting checkpoint files: {missing}")
    _scp_to(args.host, args.ssh_key, start_files, f"{args.remote_work}/models/", dry_run=args.dry_run)

    for gen in range(args.start_gen, args.end_gen + 1):
        gen_zip = models_dir / f"v34_gen{gen}.zip"
        gen_onnx = models_dir / f"v34_gen{gen}.onnx"
        summary_path = work / f"gen{gen}" / "summary.json"
        if not args.dry_run and summary_path.is_file() and gen_zip.is_file() and gen_onnx.is_file():
            print(f"[v3.4:gen{gen}] Already complete, skipping.", flush=True)
            continue

        print(f"\n================ [v3.4 DEEP-SEARCH CO-EVO] GEN {gen}/{args.end_gen} ================", flush=True)
        remote_cmd = _build_remote_selfplay_cmd(
            args,
            gen=gen,
            games=args.games_per_gen,
            selfplay_prob=args.selfplay_prob,
            legacy_share=args.legacy_share,
            remote_decks_json=args.remote_decks,
        )
        _run_ssh(args.host, args.ssh_key, remote_cmd, dry_run=args.dry_run)

        tar_name = f"gen{gen}_shards.tar.gz"
        local_tar = work / tar_name
        _scp_from(args.host, args.ssh_key, f"{args.remote_work}/{tar_name}", local_tar, dry_run=args.dry_run)
        if not args.dry_run:
            with tarfile.open(local_tar, "r:gz") as tf:
                tf.extractall(path=work)
            local_tar.unlink(missing_ok=True)
        _run_ssh(args.host, args.ssh_key, f"rm -f {shlex.quote(args.remote_work)}/{tar_name}", dry_run=args.dry_run)

        win_start = max(1, gen - args.window_gens + 1)
        window_procs: list[Path] = []
        n_cur_gens = gen - win_start + 1
        seed_roots = list(getattr(args, "seed_window_shards", []) or [])
        seed_need = max(0, args.window_gens - n_cur_gens)
        if seed_need > 0 and seed_roots:
            chosen_seeds = seed_roots[-seed_need:]
            for sr in chosen_seeds:
                window_procs.extend(_collect_shard_dirs([sr]))
            print(
                f"[v3.4:gen{gen}] Warm-seeded {len(chosen_seeds)} prior gen(s) into window "
                f"({len(window_procs)} seed shard dirs + gens {win_start}..{gen})",
                flush=True,
            )
        for gw in range(win_start, gen + 1):
            window_procs.extend(sorted((work / f"gen{gw}" / "shards").glob("proc*")))

        prev_zip = models_dir / f"v34_gen{gen - 1}.zip"
        if args.dry_run:
            print(
                f"[dry-run distill] gen={gen} window={win_start}..{gen} init_from={prev_zip.name} "
                f"extra_shards={len(extra_dirs)} -> {gen_zip.name}"
            )
        else:
            t0 = time.time()
            distill_sum = distill_lstm(
                shard_dirs=window_procs,
                out=gen_zip,
                export_onnx=gen_onnx,
                init_from=prev_zip,
                policy_kind="entity",
                d_model=args.d_model,
                card_dim=48,
                n_heads=args.n_heads,
                n_attn_layers=args.n_attn_layers,
                ffn_dim=args.ffn_dim,
                lstm_hidden_size=args.lstm_hidden_size,
                epochs=args.distill_epochs,
                seq_batch_size=args.seq_batch_size,
                lr=args.distill_lr,
                cosine_lr=True,
                weight_decay=3e-4,
                value_label_smoothing=0.05,
                consistency_coef=0.25,
                q_mix=args.q_mix,
                kl_anchor_coef=args.kl_anchor_coef,
                holdout_fraction=0.15,
                extra_shards=extra_dirs or None,
                max_extra_shard_share=0.15,
                device=args.device,
                seed=args.seed + gen,
            )
            greedy = _quick_policy_vs_greedy_eval(
                gen_onnx,
                decks_json=args.heldout_decks,
                profile="standard_v3",
                games=40,
                seed=args.seed + gen * 31,
            )
            (work / f"gen{gen}" / "summary.json").write_text(
                json.dumps(
                    {"gen": gen, "distill_seconds": round(time.time() - t0, 1), "distill": distill_sum, "vs_greedy": greedy},
                    indent=2,
                )
                + "\n",
                encoding="utf-8",
            )
            gc.collect()
            if torch.cuda.is_available():
                torch.cuda.empty_cache()

        push_files = [
            gen_zip,
            gen_onnx,
            models_dir / f"v34_gen{gen}.meta.json",
            models_dir / f"v34_gen{gen}.onnx.meta.json",
        ]
        _scp_to(args.host, args.ssh_key, push_files, f"{args.remote_work}/models/", dry_run=args.dry_run)

    return 0


def run_specialist_loop(args: argparse.Namespace) -> int:
    """Phase 2: Dedicated AlphaZero searched specialist loop + Breeding/Mulligan-protected PPO sharpen."""
    if not args.archetype:
        raise SystemExit("--archetype is required in specialist mode.")
    sl = slugify(args.archetype)
    spec_work = args.work_dir / "specialists" / sl
    spec_models = spec_work / "models"
    spec_models.mkdir(parents=True, exist_ok=True)
    extra_dirs = _collect_shard_dirs(list(args.extra_shards))

    base_zip = args.base_checkpoint or (args.work_dir / "models" / f"v34_gen{args.end_gen}.zip")
    base_onnx = base_zip.with_suffix(".onnx")
    if not args.dry_run and (not base_zip.is_file() or not base_onnx.is_file()):
        raise FileNotFoundError(f"Base generalist missing: {base_zip} / {base_onnx}")

    cur_zip = base_zip
    cur_onnx = base_onnx
    all_iter_procs: list[Path] = []
    remote_spec_dir = f"{args.remote_work}/specialists/{sl}"
    _run_ssh(args.host, args.ssh_key, f"mkdir -p {shlex.quote(remote_spec_dir)}/models", dry_run=args.dry_run)

    for it in range(1, args.specialist_iters + 1):
        print(f"\n================ [v3.4 SPECIALIST:{args.archetype}] ITER {it}/{args.specialist_iters} ================", flush=True)
        remote_onnx = f"{remote_spec_dir}/models/{sl}_iter{it - 1}.onnx"
        push = [cur_onnx, Path(f"{cur_onnx}.meta.json")]
        _scp_to(args.host, args.ssh_key, push, f"{remote_spec_dir}/models/", dry_run=args.dry_run)
        if not args.dry_run and cur_onnx.name != f"{sl}_iter{it - 1}.onnx":
            _run_ssh(
                args.host,
                args.ssh_key,
                f"cp {shlex.quote(remote_spec_dir)}/models/{shlex.quote(cur_onnx.name)} {shlex.quote(remote_onnx)} "
                f"&& cp {shlex.quote(remote_spec_dir)}/models/{shlex.quote(cur_onnx.name)}.meta.json {shlex.quote(remote_onnx)}.meta.json",
                dry_run=args.dry_run,
            )

        sub = f"specialists/{sl}/iter{it}"
        tar_name = f"spec_{sl}_iter{it}_shards.tar.gz"
        remote_cmd = _build_remote_selfplay_cmd(
            args,
            gen=it,
            games=args.specialist_games_per_iter,
            selfplay_prob=0.10,
            legacy_share=0.90,
            remote_decks_json=args.remote_decks,
            remote_model_onnx=remote_onnx,
            out_subdir=sub,
            tar_name=tar_name,
        )
        _run_ssh(args.host, args.ssh_key, remote_cmd, dry_run=args.dry_run)

        local_tar = spec_work / tar_name
        _scp_from(args.host, args.ssh_key, f"{args.remote_work}/{tar_name}", local_tar, dry_run=args.dry_run)
        if not args.dry_run:
            with tarfile.open(local_tar, "r:gz") as tf:
                tf.extractall(path=args.work_dir)
            local_tar.unlink(missing_ok=True)
        _run_ssh(args.host, args.ssh_key, f"rm -f {shlex.quote(args.remote_work)}/{tar_name}", dry_run=args.dry_run)

        iter_shards = sorted((spec_work / f"iter{it}" / "shards").glob("proc*"))
        all_iter_procs.extend(iter_shards)
        next_zip = spec_models / f"{sl}_iter{it}.zip"
        next_onnx = spec_models / f"{sl}_iter{it}.onnx"

        if args.dry_run:
            print(f"[dry-run specialist distill] iter={it} init_from={cur_zip.name} -> {next_zip.name}")
        else:
            distill_lstm(
                shard_dirs=all_iter_procs,
                out=next_zip,
                export_onnx=next_onnx,
                init_from=cur_zip,
                policy_kind="entity",
                d_model=args.d_model,
                card_dim=48,
                n_heads=args.n_heads,
                n_attn_layers=args.n_attn_layers,
                ffn_dim=args.ffn_dim,
                lstm_hidden_size=args.lstm_hidden_size,
                epochs=args.distill_epochs,
                seq_batch_size=args.seq_batch_size,
                lr=3e-5,
                cosine_lr=True,
                weight_decay=3e-4,
                value_label_smoothing=0.05,
                consistency_coef=0.25,
                q_mix=args.q_mix,
                kl_anchor_coef=0.02,
                holdout_fraction=0.10,
                extra_shards=extra_dirs or None,
                max_extra_shard_share=0.20,
                device=args.device,
                seed=args.seed + 500 + it,
            )
            gc.collect()
            if torch.cuda.is_available():
                torch.cuda.empty_cache()

        cur_zip = next_zip
        cur_onnx = next_onnx

    # Optional Breeding/Mulligan-KL-protected PPO sharpening + critic re-calibration
    final_onnx = cur_onnx
    if args.ppo_sharpen_steps > 0:
        ppo_dir = spec_work / "ppo_sharpen"
        ppo_cmd = [
            sys.executable,
            "-m",
            "digimon_gym.agents.pilot_training",
            "--lstm",
            "--policy-kind",
            "entity",
            "--tensor-profile",
            "standard_v3",
            "--init-from",
            str(cur_zip),
            "--kl-anchor-checkpoint",
            str(cur_zip),
            "--kl-coef",
            "0.04",
            "--breeding-kl-mult",
            str(args.breeding_kl_mult),
            "--mulligan-kl-mult",
            str(args.mulligan_kl_mult),
            "--binary-phase-ent-coef",
            str(args.binary_phase_ent_coef),
            "--timesteps",
            str(args.ppo_sharpen_steps),
            "--save-dir",
            str(ppo_dir),
            "--device",
            args.device,
            "--seed",
            str(args.seed + 900),
        ]
        if args.dry_run:
            print(f"[dry-run PPO sharpen] {' '.join(ppo_cmd)}")
        else:
            env = {**os.environ, "PYTHONPATH": str(_REPO_CODE)}
            subprocess.run(ppo_cmd, check=True, env=env)
            ppo_zips = sorted(ppo_dir.glob("*.zip"), key=lambda p: p.stat().st_mtime, reverse=True)
            if ppo_zips:
                cal_zip = spec_models / f"{sl}_sharpened_calibrated.zip"
                cal_onnx = spec_models / f"{sl}_sharpened_calibrated.onnx"
                distill_lstm(
                    shard_dirs=all_iter_procs,
                    out=cal_zip,
                    export_onnx=cal_onnx,
                    init_from=ppo_zips[0],
                    policy_kind="entity",
                    d_model=args.d_model,
                    card_dim=48,
                    n_heads=args.n_heads,
                    n_attn_layers=args.n_attn_layers,
                    ffn_dim=args.ffn_dim,
                    lstm_hidden_size=args.lstm_hidden_size,
                    epochs=3,
                    seq_batch_size=args.seq_batch_size,
                    lr=3e-4,
                    q_mix=args.q_mix,
                    calibrate_critic_only=True,
                    device=args.device,
                    seed=args.seed + 950,
                )
                final_onnx = cal_onnx

    # Paired CRN promotion gate against incumbent
    if args.league_dir and not args.dry_run:
        inc_onnx = args.league_dir / f"{sl}_spec.onnx"
        if inc_onnx.is_file():
            promote, gate = evaluate_paired_heldout_gate(
                archetype=args.archetype,
                candidate_onnx=final_onnx,
                incumbent_onnx=inc_onnx,
                heldout_decks_json=args.heldout_decks,
                league_dir=args.league_dir,
                fallback_decks_json=args.decks,
                fallback_opponent_onnx=base_onnx,
                games_per_opponent=2,
                mirror_pairs=10,
                seed=args.seed + 9000,
            )
            (spec_work / "ab_gate.json").write_text(json.dumps(gate, indent=2) + "\n", encoding="utf-8")
            print(f"[v3.4:specialist:{args.archetype}] gate promote={promote} ({gate.get('decision_reason')})", flush=True)

    return 0


def build_parser() -> argparse.ArgumentParser:
    ap = argparse.ArgumentParser(description="v3.4 Deep-Search 3L-wide Co-Evolution & Mastery Driver.")
    ap.add_argument("--mode", choices=("bootstrap", "coevolve", "specialist"), required=True)
    ap.add_argument("--work-dir", type=Path, required=True)
    ap.add_argument("--decks", type=Path, required=True)
    ap.add_argument("--heldout-decks", type=Path, required=True)
    ap.add_argument("--league-dir", type=Path, default=None)
    ap.add_argument("--bootstrap-shards", type=Path, nargs="*", default=[])
    ap.add_argument("--seed-window-shards", type=Path, nargs="*", default=[], help="Ordered (oldest->newest) prior-gen shard roots used to fill early sliding-window slots until window-gens fills with new gens.")
    ap.add_argument("--extra-shards", type=Path, nargs="*", default=[])
    ap.add_argument("--base-checkpoint", type=Path, default=None)
    ap.add_argument("--archetype", type=str, default=None)

    # Remote ccx53 settings
    ap.add_argument("--host", default="root@178.156.213.65")
    ap.add_argument("--ssh-key", type=Path, default=Path.home() / ".ssh" / "digimon_deploy")
    ap.add_argument("--remote-repo", default="/opt/digimon-work/repo")
    ap.add_argument("--remote-work", default="/opt/digimon-work/v3.4-3l-deep")
    ap.add_argument("--remote-decks", default="/opt/digimon-work/pools/ex13-superwide-20261127/decks.json")
    ap.add_argument("--remote-heldout-decks", default="/opt/digimon-work/pools/ex13-superwide-20261127/heldout_decks.json")

    # 3L-wide architecture defaults
    ap.add_argument("--n-attn-layers", type=int, default=3)
    ap.add_argument("--d-model", type=int, default=192)
    ap.add_argument("--ffn-dim", type=int, default=384)
    ap.add_argument("--n-heads", type=int, default=6)
    ap.add_argument("--lstm-hidden-size", type=int, default=256)

    # 32-core deep-search defaults
    ap.add_argument("--workers", type=int, default=32)
    ap.add_argument("--games-per-gen", type=int, default=1000)
    ap.add_argument("--sims", type=int, default=640)
    ap.add_argument("--worlds", type=int, default=8)
    ap.add_argument("--eval-batch-size", type=int, default=8)
    ap.add_argument("--reduced-sims", type=int, default=64)
    ap.add_argument("--cheap-sims", type=int, default=64)
    ap.add_argument("--full-search-fraction", type=float, default=0.25)
    ap.add_argument("--full-search-strategic-phases", action="store_true", default=True)
    ap.add_argument("--no-full-search-strategic-phases", dest="full_search_strategic_phases", action="store_false")
    ap.add_argument("--selfplay-prob", type=float, default=0.45)
    ap.add_argument("--legacy-share", type=float, default=0.40)
    ap.add_argument("--generalist-league-weight", type=float, default=1.0, help="Relative weight multiplier for non-specialist generalist models in live_league/.")

    # Distillation & PPO defaults
    ap.add_argument("--start-gen", type=int, default=1)
    ap.add_argument("--end-gen", type=int, default=10)
    ap.add_argument("--window-gens", type=int, default=3)
    ap.add_argument("--bootstrap-epochs", type=int, default=6)
    ap.add_argument("--bootstrap-lr", type=float, default=1e-4)
    ap.add_argument("--distill-epochs", type=int, default=4)
    ap.add_argument("--distill-lr", type=float, default=4e-5)
    ap.add_argument("--seq-batch-size", type=int, default=8)
    ap.add_argument("--q-mix", type=float, default=0.45)
    ap.add_argument("--kl-anchor-coef", type=float, default=0.03)
    ap.add_argument("--specialist-iters", type=int, default=3)
    ap.add_argument("--specialist-games-per-iter", type=int, default=500)
    ap.add_argument("--ppo-sharpen-steps", type=int, default=80_000)
    ap.add_argument("--breeding-kl-mult", type=float, default=4.0)
    ap.add_argument("--mulligan-kl-mult", type=float, default=4.0)
    ap.add_argument("--binary-phase-ent-coef", type=float, default=0.03)

    ap.add_argument("--device", default="cuda")
    ap.add_argument("--seed", type=int, default=3400)
    ap.add_argument("--dry-run", action="store_true", default=False)
    return ap


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    if args.mode == "bootstrap":
        return run_bootstrap(args)
    if args.mode == "coevolve":
        return run_coevolve(args)
    return run_specialist_loop(args)


if __name__ == "__main__":
    raise SystemExit(main())
