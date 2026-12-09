"""Phase-3 Local RTX-4070 / GPU Specialist Orchestrator for `standard_v3` Entity models.

Forks fast KL-anchored `MaskableRecurrentPPO` specialists from a converged `v3`
Generalist (`v3_gen6.{zip,onnx}`) across all archetypes in a frozen `decks.json`
pool, then runs:
  1. In-archetype flex-variant expansion (`p1_snapshot.json`) + full meta opponent
     pool (`p2_snapshot.json`) so every specialist practices candidate tech swaps.
  2. Archetype-matched verified Studio puzzle curriculum (`PuzzleResetWrapper`).
  3. KL-anchored `MaskableRecurrentPPO` on CUDA (`AutoAdvanceForcedWrapper`,
     `terminal_strategic_v1`, `kl_coef=0.03`, linear LR decay).
  4. Fast CUDA `--calibrate-critic-only` re-calibration on recent search shards
     + single-graph ONNX export (`<slug>.onnx` + `.onnx.meta.json`).
  5. Stage-A paired policy-only screen on unseen `heldout_decks.json` vs. the
     base `v3` generalist, flagging any lagging archetype for a targeted `ccx43`
     600-game MCTS burst.

Fully resumable per archetype and safe to run with `--concurrency 1` or `2`.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path
from typing import Any, Optional

import numpy as np

REPO_ROOT = Path(__file__).resolve().parents[2]
CODE_ROOT = REPO_ROOT / "code"
if str(CODE_ROOT) not in sys.path:
    sys.path.insert(0, str(CODE_ROOT))


def slugify_archetype(name: str) -> str:
    slug = re.sub(r"[^a-z0-9]+", "-", name.strip().lower()).strip("-")
    return slug or "archetype"


def _atomic_json(path: Path, payload: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(path.suffix + ".tmp")
    tmp.write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    tmp.replace(path)


def _deck_archetype(name: str) -> str:
    return name.split(":sha256:", 1)[0].strip()


def _load_grouped_decks(decks_json: Path) -> dict[str, list[dict[str, Any]]]:
    raw = json.loads(decks_json.read_text(encoding="utf-8"))
    grouped: dict[str, list[dict[str, Any]]] = {}
    for entry in raw:
        arch = _deck_archetype(str(entry["name"]))
        grouped.setdefault(arch, []).append(
            {
                "name": str(entry["name"]),
                "cards": [str(c) for c in entry["cards"]],
            }
        )
    return grouped


def _split_eggs_and_main(cards: list[str]) -> tuple[list[str], list[str]]:
    from digimon_engine import CardDatabase, CardKind

    db = CardDatabase()
    eggs: list[str] = []
    main: list[str] = []
    for cid in cards:
        ent = db.get_card(cid)
        if ent is not None and ent.card_kind == CardKind.DigiEgg:
            eggs.append(cid)
        else:
            main.append(cid)
    return eggs, main


def _generate_in_archetype_flex_variants(
    arch_decks: list[dict[str, Any]],
    *,
    n_variants: int,
    seed: int,
) -> list[list[str]]:
    """Build legal 50-card flex-swap variants strictly from cards seen across the
    archetype's own admitted lists (preserving eggs, 50 main cards, and max copy caps)."""
    if n_variants <= 0 or not arch_decks:
        return []
    rng = np.random.default_rng(seed)
    parsed: list[tuple[list[str], dict[str, int]]] = []
    max_cap: dict[str, int] = {}
    all_main_cards: set[str] = set()
    for d in arch_decks:
        eggs, main = _split_eggs_and_main(d["cards"])
        counts: dict[str, int] = {}
        for cid in main:
            counts[cid] = counts.get(cid, 0) + 1
            all_main_cards.add(cid)
        for cid, cnt in counts.items():
            # Respect whatever maximum copy count appears in admitted tournament lists
            # (automatically honors 1-of restricted cards without needing extra rules).
            max_cap[cid] = max(max_cap.get(cid, 0), min(4, cnt))
        parsed.append((eggs, counts))

    if len(all_main_cards) <= 1:
        return []

    seen_hashes: set[str] = set()
    for eggs, counts in parsed:
        flat = sorted(eggs) + sorted(c for c, n in counts.items() for _ in range(n))
        seen_hashes.add(hashlib.sha256(",".join(flat).encode()).hexdigest())

    # Identify core (same count in every list) vs flex cards
    flex_cards = [
        cid
        for cid in sorted(all_main_cards)
        if len({counts.get(cid, 0) for _, counts in parsed}) > 1
    ]
    if len(flex_cards) < 2:
        flex_cards = sorted(all_main_cards)

    variants: list[list[str]] = []
    attempts = 0
    max_attempts = max(64, n_variants * 20)
    while len(variants) < n_variants and attempts < max_attempts:
        attempts += 1
        base_eggs, base_counts = parsed[int(rng.integers(0, len(parsed)))]
        cur = dict(base_counts)
        swaps = int(rng.integers(1, 4))  # 1 to 3 single-card swaps
        for _ in range(swaps):
            removable = [c for c in flex_cards if cur.get(c, 0) > 0]
            addable = [c for c in flex_cards if cur.get(c, 0) < max_cap.get(c, 4)]
            if not removable or not addable:
                break
            rem = removable[int(rng.integers(0, len(removable)))]
            cand_add = [c for c in addable if c != rem]
            if not cand_add:
                break
            add = cand_add[int(rng.integers(0, len(cand_add)))]
            cur[rem] -= 1
            if cur[rem] == 0:
                del cur[rem]
            cur[add] = cur.get(add, 0) + 1

        main_flat = [c for c in sorted(cur) for _ in range(cur[c])]
        if len(main_flat) != 50:
            continue
        full = list(base_eggs) + main_flat
        digest = hashlib.sha256(",".join(sorted(full)).encode()).hexdigest()
        if digest in seen_hashes:
            continue
        seen_hashes.add(digest)
        variants.append(full)

    return variants


def _write_pool_snapshot(
    out_path: Path,
    archetypes_to_decks: dict[str, list[list[str]]],
) -> Path:
    from digimon_gym.agents.gauntlet import DeckEntry, GeneralistDeckPool, stable_deck_id

    arch_entries: dict[str, list[DeckEntry]] = {}
    for arch, decks in sorted(archetypes_to_decks.items()):
        entries: list[DeckEntry] = []
        seen_ids: set[str] = set()
        for cards in decks:
            did = stable_deck_id(cards)
            if did in seen_ids:
                continue
            seen_ids.add(did)
            entries.append(
                DeckEntry(
                    deck_id=did,
                    archetype_name=arch,
                    card_ids=list(cards),
                    source="v3_phase3_pool",
                )
            )
        arch_entries[arch] = entries
    pool = GeneralistDeckPool(archetypes=arch_entries)
    pool.write_snapshot(out_path)
    return out_path


def _stage_archetype_puzzles(
    puzzle_dir: Optional[Path],
    arch_name: str,
    dest_dir: Path,
) -> Optional[Path]:
    if puzzle_dir is None or not puzzle_dir.is_dir():
        return None
    slug = slugify_archetype(arch_name)
    # Handle known slug variants (e.g. "imperialdramon-ug" -> "imperialdramon")
    tokens = [slug]
    if slug.endswith("-ug"):
        tokens.append(slug[:-3])
    if slug.startswith("ts-"):
        tokens.append(slug[3:])
    if slug == "shinegreymon-data-squad":
        tokens.append("shinegreymon")

    matched: list[Path] = []
    for p in sorted(puzzle_dir.rglob("*.json")):
        stem = p.stem.lower()
        if any(f"-{tok}-" in stem or stem.startswith(f"{tok}-") or stem.endswith(f"-{tok}") or f"ex13-{tok}" in stem for tok in tokens):
            matched.append(p)
    if not matched:
        return None
    dest_dir.mkdir(parents=True, exist_ok=True)
    for src in matched:
        shutil.copy2(src, dest_dir / src.name)
    return dest_dir


def _run_stage_a_paired_screen(
    *,
    arch_name: str,
    spec_onnx: Path,
    base_onnx: Path,
    heldout_grouped: dict[str, list[dict[str, Any]]],
    train_grouped: dict[str, list[dict[str, Any]]],
    games: int,
    seed: int,
) -> dict[str, Any]:
    """Paired policy-only screen: specialist vs base_onnx piloting `arch_name`
    on unseen `heldout_decks.json` against `base_onnx` piloting the rest of the meta."""
    from digimon_engine import RustHeadlessGame
    from digimon_gym.inference.onnx_policy import load_onnx_policy

    arch_lists = heldout_grouped.get(arch_name) or train_grouped.get(arch_name) or []
    opp_pool_lists = [
        d["cards"]
        for a, dlist in sorted(heldout_grouped.items())
        if a != arch_name
        for d in dlist
    ]
    if not opp_pool_lists:
        opp_pool_lists = [
            d["cards"]
            for a, dlist in sorted(train_grouped.items())
            if a != arch_name
            for d in dlist
        ]
    if not arch_lists or not opp_pool_lists or games <= 0:
        return {"games": 0, "spec_wr": 0.5, "base_wr": 0.5, "paired_diff": 0.0}

    spec_pol = load_onnx_policy(str(spec_onnx), model_type="auto")
    base_pol = load_onnx_policy(str(base_onnx), model_type="auto")
    opp_pol = load_onnx_policy(str(base_onnx), model_type="auto")
    prof = str(spec_pol.contract["observation_profile"])

    rng = np.random.default_rng(seed)
    n_pairs = max(1, games // 2)
    schedules: list[tuple[list[str], list[str], int, int]] = []
    for p_idx in range(n_pairs):
        a_deck = arch_lists[int(rng.integers(0, len(arch_lists)))]["cards"]
        o_deck = opp_pool_lists[int(rng.integers(0, len(opp_pool_lists)))]
        g_seed = int(seed + p_idx * 97 + 13)
        schedules.append((a_deck, o_deck, 1, g_seed))
        schedules.append((a_deck, o_deck, 2, g_seed + 1))

    def _play_one(cand_pol, a_deck: list[str], o_deck: list[str], cand_seat: int, g_seed: int) -> float:
        d1, d2 = (a_deck, o_deck) if cand_seat == 1 else (o_deck, a_deck)
        if hasattr(cand_pol, "reset"):
            cand_pol.reset()
        if hasattr(opp_pol, "reset"):
            opp_pol.reset()
        game = RustHeadlessGame(d1, d2, seed=g_seed, observation_profile=prof)
        steps = 0
        while not game.is_game_over and steps < 600:
            pid = game.current_player_id
            mask = game.get_action_mask()
            valid = np.flatnonzero(mask > 0.5)
            if len(valid) == 1:
                action = int(valid[0])
            else:
                obs = game.get_board_tensor(pid)
                if pid == cand_seat:
                    action = int(cand_pol.predict(obs, mask))
                else:
                    action = int(opp_pol.predict(obs, mask))
            game.step(action)
            steps += 1
        if not game.is_game_over or game.winner_id not in (1, 2):
            return 0.5
        return 1.0 if game.winner_id == cand_seat else 0.0

    t0 = time.monotonic()
    spec_scores = [_play_one(spec_pol, *sch) for sch in schedules]
    base_scores = [_play_one(base_pol, *sch) for sch in schedules]
    elapsed = time.monotonic() - t0
    spec_wr = float(np.mean(spec_scores))
    base_wr = float(np.mean(base_scores))
    diff = spec_wr - base_wr
    spec_wins = sum(1 for s in spec_scores if s > 0.75)
    base_wins = sum(1 for s in base_scores if s > 0.75)
    return {
        "games": len(schedules),
        "spec_wins": spec_wins,
        "base_wins": base_wins,
        "spec_wr": round(spec_wr, 4),
        "base_wr": round(base_wr, 4),
        "paired_diff": round(diff, 4),
        "elapsed_seconds": round(elapsed, 2),
    }


def _build_env(concurrency: int) -> dict[str, str]:
    env = dict(os.environ)
    sep = ";" if os.name == "nt" else ":"
    parts = [p for p in env.get("PYTHONPATH", "").split(sep) if p]
    if str(CODE_ROOT) not in parts:
        env["PYTHONPATH"] = sep.join([str(CODE_ROOT)] + parts)
    env["PYTHONUNBUFFERED"] = "1"
    env["DIGIMON_LEAGUE_CONCURRENCY"] = str(max(1, concurrency))
    return env


def _run_subprocess(cmd: list[str], *, env: dict[str, str], log_path: Path, label: str) -> float:
    log_path.parent.mkdir(parents=True, exist_ok=True)
    t0 = time.monotonic()
    with open(log_path, "w", encoding="utf-8") as fh:
        fh.write(f"$ {' '.join(cmd)}\n\n")
        fh.flush()
        res = subprocess.run(cmd, env=env, stdout=fh, stderr=subprocess.STDOUT)
    elapsed = time.monotonic() - t0
    if res.returncode != 0:
        tail = log_path.read_text(encoding="utf-8", errors="replace").splitlines()[-25:]
        raise RuntimeError(
            f"[{label}] exited with code {res.returncode} after {elapsed:.1f}s:\n"
            + "\n".join(tail)
        )
    return elapsed


def _train_one_specialist(
    *,
    arch_name: str,
    arch_index: int,
    args: argparse.Namespace,
    work_dir: Path,
    train_grouped: dict[str, list[dict[str, Any]]],
    heldout_grouped: dict[str, list[dict[str, Any]]],
    p2_snapshot_path: Path,
    policy_pool_path: Path,
    calib_proc_dirs: list[Path],
    state_lock: threading.Lock,
    state: dict[str, Any],
    state_path: Path,
) -> dict[str, Any]:
    slug = slugify_archetype(arch_name)
    spec_dir = work_dir / "specialists" / slug
    spec_dir.mkdir(parents=True, exist_ok=True)
    out_zip = spec_dir / f"{slug}_v3_spec.zip"
    out_onnx = spec_dir / f"{slug}_v3_spec.onnx"
    summary_path = spec_dir / "summary.json"

    if summary_path.is_file() and out_onnx.is_file() and Path(f"{out_onnx}.meta.json").is_file():
        existing = json.loads(summary_path.read_text(encoding="utf-8"))
        print(f"[{slug}] resuming past completed specialist (diff={existing.get('stage_a', {}).get('paired_diff')})", flush=True)
        return existing

    t_all = time.monotonic()
    arch_decks = train_grouped[arch_name]
    base_cards = [d["cards"] for d in arch_decks]
    flex_variants = _generate_in_archetype_flex_variants(
        arch_decks,
        n_variants=args.flex_variants,
        seed=args.seed + arch_index * 1009,
    )
    p1_snapshot = _write_pool_snapshot(
        spec_dir / "p1_snapshot.json",
        {arch_name: base_cards + flex_variants},
    )
    staged_puzzles = _stage_archetype_puzzles(
        Path(args.puzzle_dir) if args.puzzle_dir else None,
        arch_name,
        spec_dir / "puzzles",
    )

    print(
        f"[{slug}] START ({len(base_cards)} base + {len(flex_variants)} flex variants, "
        f"puzzles={len(list(staged_puzzles.glob('*.json'))) if staged_puzzles else 0}, "
        f"steps={args.timesteps:,}, n_envs={args.n_envs}, device={args.device})",
        flush=True,
    )

    base_meta_p = Path(args.base_zip).with_suffix(".meta.json")
    base_lstm_h = 192
    if base_meta_p.is_file():
        try:
            base_lstm_h = int(json.loads(base_meta_p.read_text(encoding="utf-8")).get("lstm_hidden_size", 192))
        except Exception:
            base_lstm_h = 192

    env = _build_env(args.concurrency)
    ppo_save_dir = spec_dir / "ppo"
    ppo_cmd = [
        sys.executable,
        "-m",
        "digimon_gym.agents.pilot_training",
        "--lstm",
        "--lstm-hidden-size",
        str(base_lstm_h),
        "--init-from",
        str(Path(args.base_zip).resolve()),
        "--kl-anchor-checkpoint",
        str(Path(args.base_zip).resolve()),
        "--kl-coef",
        str(args.kl_coef),
        "--breeding-kl-mult",
        str(args.breeding_kl_mult),
        "--ent-coef",
        str(args.ent_coef),
        "--auto-advance-forced",
        "--reward-profile",
        "terminal_strategic_v1",
        "--match-format",
        "single",
        "--tensor-profile",
        "standard_v3",
        "--generalist",
        "--curriculum-pool",
        str(p1_snapshot.resolve()),
        "--opponent-curriculum-pool",
        str(p2_snapshot_path.resolve()),
        "--opponent",
        "pool",
        "--opponent-pool-manifest",
        str(policy_pool_path.resolve()),
        "--timesteps",
        str(args.timesteps),
        "--n-steps",
        str(args.n_steps),
        "--lr",
        str(args.lr),
        "--lr-schedule",
        "linear",
        "--eval-freq",
        "0",
        "--anchored-eval-freq",
        "0",
        "--mulligan-log",
        "off",
        "--eval-game-log",
        "off",
        "--save-dir",
        str(ppo_save_dir.resolve()),
        "--log-dir",
        str((spec_dir / "tb").resolve()),
        "--set",
        f"n_envs={args.n_envs}",
        "--set",
        f"n_epochs={args.n_epochs}",
        "--set",
        f"device={args.device}",
        "--set",
        f"seed={args.seed + arch_index * 31}",
        "--set",
        f"run_name={slug}",
    ]
    if staged_puzzles is not None:
        ppo_cmd += [
            "--studio-puzzles-dir",
            str(staged_puzzles.resolve()),
            "--puzzle-prob",
            str(args.puzzle_prob),
        ]

    ppo_s = _run_subprocess(ppo_cmd, env=env, log_path=spec_dir / "ppo.log", label=f"{slug}:ppo")

    # Locate saved final.zip from pilot_training
    cand_zips = sorted(ppo_save_dir.rglob("final.zip"), key=lambda p: p.stat().st_mtime, reverse=True)
    if not cand_zips:
        cand_zips = sorted(ppo_save_dir.rglob("*.zip"), key=lambda p: p.stat().st_mtime, reverse=True)
    if not cand_zips:
        raise FileNotFoundError(f"[{slug}] pilot_training completed but no .zip found under {ppo_save_dir}")
    ppo_zip = cand_zips[0]

    # Critic re-calibration (if calib shards supplied) + single-graph ONNX export
    calib_s = 0.0
    if calib_proc_dirs:
        calib_cmd = [
            sys.executable,
            "-m",
            "digimon_gym.agents.azero_lstm_distill",
            "--shards",
            *[str(p.resolve()) for p in calib_proc_dirs],
            "--init-from",
            str(ppo_zip.resolve()),
            "--out",
            str(out_zip.resolve()),
            "--export-onnx",
            str(out_onnx.resolve()),
            "--policy-kind",
            "entity",
            "--calibrate-critic-only",
            "--epochs",
            str(args.calib_epochs),
            "--seq-batch-size",
            "12",
            "--lr",
            "3e-4",
            "--q-mix",
            "0.40",
            "--holdout-fraction",
            "0.15",
            "--device",
            args.device,
            "--seed",
            str(args.seed + arch_index),
            "--summary-out",
            str((spec_dir / "calib_summary.json").resolve()),
        ]
        calib_s = _run_subprocess(calib_cmd, env=env, log_path=spec_dir / "calib.log", label=f"{slug}:calib")
    else:
        shutil.copy2(ppo_zip, out_zip)
        if ppo_zip.with_suffix(".meta.json").is_file():
            shutil.copy2(ppo_zip.with_suffix(".meta.json"), out_zip.with_suffix(".meta.json"))
        exp_cmd = [
            sys.executable,
            str((REPO_ROOT / "code" / "tools" / "export_onnx.py").resolve()),
            "--type",
            "lstm",
            "--input",
            str(out_zip.resolve()),
            "--output",
            str(out_onnx.resolve()),
            "--tensor-profile",
            "standard_v3",
        ]
        calib_s = _run_subprocess(exp_cmd, env=env, log_path=spec_dir / "export.log", label=f"{slug}:export")

    # Stage-A paired policy screen on unseen heldout_decks.json
    stage_a = _run_stage_a_paired_screen(
        arch_name=arch_name,
        spec_onnx=out_onnx,
        base_onnx=Path(args.base_onnx).resolve(),
        heldout_grouped=heldout_grouped,
        train_grouped=train_grouped,
        games=args.stage_a_games,
        seed=args.seed + arch_index * 7919,
    )

    total_s = time.monotonic() - t_all
    diff = float(stage_a.get("paired_diff", 0.0))
    summary = {
        "archetype": arch_name,
        "slug": slug,
        "base_decks": len(base_cards),
        "flex_variants": len(flex_variants),
        "timesteps": int(args.timesteps),
        "ppo_seconds": round(ppo_s, 1),
        "calib_export_seconds": round(calib_s, 1),
        "total_seconds": round(total_s, 1),
        "stage_a": stage_a,
        "promoted_stage_a": bool(diff >= 0.0),
        "needs_search_burst": bool(diff < 0.02),
        "model_zip": str(out_zip.resolve()),
        "model_onnx": str(out_onnx.resolve()),
        "completed_unix": time.time(),
    }
    _atomic_json(summary_path, summary)
    with state_lock:
        state["specialists"][slug] = summary
        if slug not in state["completed"]:
            state["completed"].append(slug)
        _atomic_json(state_path, state)

    print(
        f"[{slug}] DONE in {total_s/60.0:.1f}m (ppo={ppo_s/60.0:.1f}m, calib={calib_s:.0f}s) | "
        f"Stage-A vs base: {stage_a['spec_wr']:.3f} vs {stage_a['base_wr']:.3f} "
        f"(diff={diff:+.3f}, burst={summary['needs_search_burst']})",
        flush=True,
    )
    return summary


def main(argv: Optional[list[str]] = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--work-dir", type=Path, required=True)
    ap.add_argument("--base-zip", type=Path, required=True)
    ap.add_argument("--base-onnx", type=Path, required=True)
    ap.add_argument("--opponent-onnx", type=Path, nargs="+", required=True)
    ap.add_argument("--decks", type=Path, required=True)
    ap.add_argument("--heldout-decks", type=Path, required=True)
    ap.add_argument("--puzzle-dir", type=Path, default=None)
    ap.add_argument("--calib-shards-dir", type=Path, default=None,
                    help="Parent directory containing `proc*` search shards for CUDA critic re-calibration.")
    ap.add_argument("--calib-max-procs", type=int, default=120,
                    help="Max `proc*` dirs to sample for fast critic calibration (default: 120 ≈ 480 games).")
    ap.add_argument("--calib-epochs", type=int, default=2)
    ap.add_argument("--archetypes", type=str, default=None,
                    help="Optional comma-separated subset of archetype names (default: all in --decks).")
    ap.add_argument("--timesteps", type=int, default=300_000)
    ap.add_argument("--n-envs", type=int, default=12)
    ap.add_argument("--n-steps", type=int, default=256)
    ap.add_argument("--n-epochs", type=int, default=4)
    ap.add_argument("--lr", type=float, default=5e-5)
    ap.add_argument("--kl-coef", type=float, default=0.03)
    ap.add_argument("--breeding-kl-mult", type=float, default=1.0)
    ap.add_argument("--ent-coef", type=float, default=0.01)
    ap.add_argument("--flex-variants", type=int, default=8)
    ap.add_argument("--puzzle-prob", type=float, default=0.10)
    ap.add_argument("--stage-a-games", type=int, default=80)
    ap.add_argument("--concurrency", type=int, default=1)
    ap.add_argument("--device", type=str, default="cuda")
    ap.add_argument("--seed", type=int, default=2026)
    args = ap.parse_args(argv)

    work_dir = args.work_dir.resolve()
    work_dir.mkdir(parents=True, exist_ok=True)
    train_grouped = _load_grouped_decks(args.decks)
    heldout_grouped = _load_grouped_decks(args.heldout_decks)

    all_archs = sorted(train_grouped.keys())
    if args.archetypes:
        requested = [a.strip() for a in args.archetypes.split(",") if a.strip()]
        target_archs = [a for a in requested if a in train_grouped]
        missing = [a for a in requested if a not in train_grouped]
        if missing:
            raise ValueError(f"Requested archetypes not found in {args.decks}: {missing}")
    else:
        target_archs = all_archs

    # Shared P2 meta opponent pool snapshot (all decks in --decks)
    p2_snapshot_path = _write_pool_snapshot(
        work_dir / "p2_meta_snapshot.json",
        {a: [d["cards"] for d in dlist] for a, dlist in train_grouped.items()},
    )

    # Shared OpponentPool v1 manifest (ONNX opponents run on CPU inside SubprocVecEnv)
    from digimon_gym.agents.opponent_pool import OpponentEntry, OpponentPool

    policy_pool_path = work_dir / "opponent_policy_pool.json"
    opp_entries = [
        OpponentEntry(
            name=p.stem,
            weights_path=str(p.resolve()),
            algorithm="lstm",
            win_rate_vs_pool=0.5,
            games_played=0,
        )
        for p in args.opponent_onnx
    ]
    OpponentPool(manifest_path=policy_pool_path, entries=opp_entries).save()

    # Sample calibration shard proc dirs deterministically if provided
    calib_proc_dirs: list[Path] = []
    if args.calib_shards_dir is not None and args.calib_shards_dir.is_dir():
        all_procs = sorted(p for p in args.calib_shards_dir.glob("proc*") if (p / "manifest.json").is_file())
        if all_procs:
            step = max(1, len(all_procs) // max(1, args.calib_max_procs))
            calib_proc_dirs = all_procs[::step][: args.calib_max_procs]

    state_path = work_dir / "phase3_state.json"
    if state_path.is_file():
        state = json.loads(state_path.read_text(encoding="utf-8"))
    else:
        state = {
            "schema": "v3-phase3-specialists-v1",
            "status": "running",
            "started_unix": time.time(),
            "base_zip": str(args.base_zip.resolve()),
            "base_onnx": str(args.base_onnx.resolve()),
            "target_archetypes": target_archs,
            "completed": [],
            "specialists": {},
        }
    state["status"] = "running"
    _atomic_json(state_path, state)
    state_lock = threading.Lock()

    print(
        f"[phase3] launching {len(target_archs)} specialist(s) on device={args.device} "
        f"(concurrency={args.concurrency}, steps={args.timesteps:,}, calib_procs={len(calib_proc_dirs)})",
        flush=True,
    )

    t0 = time.monotonic()
    if args.concurrency <= 1:
        for idx, arch in enumerate(target_archs):
            _train_one_specialist(
                arch_name=arch,
                arch_index=idx,
                args=args,
                work_dir=work_dir,
                train_grouped=train_grouped,
                heldout_grouped=heldout_grouped,
                p2_snapshot_path=p2_snapshot_path,
                policy_pool_path=policy_pool_path,
                calib_proc_dirs=calib_proc_dirs,
                state_lock=state_lock,
                state=state,
                state_path=state_path,
            )
    else:
        with ThreadPoolExecutor(max_workers=args.concurrency) as ex:
            futs = [
                ex.submit(
                    _train_one_specialist,
                    arch_name=arch,
                    arch_index=idx,
                    args=args,
                    work_dir=work_dir,
                    train_grouped=train_grouped,
                    heldout_grouped=heldout_grouped,
                    p2_snapshot_path=p2_snapshot_path,
                    policy_pool_path=policy_pool_path,
                    calib_proc_dirs=calib_proc_dirs,
                    state_lock=state_lock,
                    state=state,
                    state_path=state_path,
                )
                for idx, arch in enumerate(target_archs)
            ]
            for fut in as_completed(futs):
                fut.result()

    state["status"] = "completed"
    state["total_elapsed_seconds"] = round(time.monotonic() - t0, 1)
    state["completed_unix"] = time.time()
    _atomic_json(state_path, state)

    promoted = [s for s in state["specialists"].values() if s.get("promoted_stage_a")]
    bursts = [s["archetype"] for s in state["specialists"].values() if s.get("needs_search_burst")]
    print(
        f"[phase3] COMPLETE ({len(target_archs)} specialists in {state['total_elapsed_seconds']/3600.0:.2f} hr) | "
        f"Stage-A promoted: {len(promoted)}/{len(target_archs)} | "
        f"Flagged for search burst ({len(bursts)}): {bursts}",
        flush=True,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
