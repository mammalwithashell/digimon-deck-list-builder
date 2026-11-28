"""A/B benchmark for specialist distillation, KL-anchored PPO, and compact student LSTMs.

Reuses already-collected self-play shards + `extra_shards` (zero new search cost) to compare:
  1. `baseline`: existing 384-unit distilled specialist checkpoint (if supplied)
  2. `kl_distill_384`: cooler LR + larger seq batch + masked forward KL anchor to warm-start
  3. `kl_distill_384_ppo`: Arm 2 followed by KL-anchored MaskableRecurrentPPO
  4. `student_<H>` (e.g. 192 / 128): cross-architecture compact student LSTM distilled from the
     384-unit teacher + search shards + extra_shards (and optionally hardened with KL-PPO)

Reports:
  - ONNX single-step inference latency & throughput (decisions/sec, Architect inner-loop metric)
  - Distillation held-out best epoch, policy CE, value MSE
  - Seat-balanced policy-only win rate vs Gen-0 base ONNX
  - Optional `search_exam --seeds 4` pass counts on archetype exams
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import time
from pathlib import Path
from typing import Any, Optional

import numpy as np

REPO_ROOT = Path(__file__).resolve().parents[3]
if str(REPO_ROOT / "code") not in sys.path:
    sys.path.insert(0, str(REPO_ROOT / "code"))


def benchmark_onnx_throughput(onnx_path: Path, warmup: int = 40, steps: int = 400) -> dict[str, Any]:
    """Measure single-step recurrent ONNX inference latency (Architect hot-loop proxy)."""
    import onnxruntime as ort

    sess_opts = ort.SessionOptions()
    sess_opts.intra_op_num_threads = 1
    sess_opts.inter_op_num_threads = 1
    sess = ort.InferenceSession(str(onnx_path), sess_options=sess_opts, providers=["CPUExecutionProvider"])
    inputs = {inp.name: inp for inp in sess.get_inputs()}
    obs_dim = int(inputs["obs"].shape[-1])
    h_shape = [1 if (d is None or isinstance(d, str)) else int(d) for d in inputs["h_in"].shape]
    c_shape = [1 if (d is None or isinstance(d, str)) else int(d) for d in inputs["c_in"].shape]

    obs = np.zeros((1, obs_dim), dtype=np.float32)
    h = np.zeros(h_shape, dtype=np.float32)
    c = np.zeros(c_shape, dtype=np.float32)
    out_names = [o.name for o in sess.get_outputs()]

    for _ in range(warmup):
        res = sess.run(out_names, {"obs": obs, "h_in": h, "c_in": c})
        if len(res) >= 3:
            h, c = res[-2], res[-1]

    t0 = time.perf_counter()
    for _ in range(steps):
        res = sess.run(out_names, {"obs": obs, "h_in": h, "c_in": c})
        if len(res) >= 3:
            h, c = res[-2], res[-1]
    dt = time.perf_counter() - t0
    size_mb = onnx_path.stat().st_size / (1024 * 1024)
    return {
        "onnx": str(onnx_path),
        "size_mb": round(size_mb, 2),
        "hidden_size": int(h_shape[-1]),
        "steps": steps,
        "elapsed_sec": round(dt, 4),
        "ms_per_step": round((dt / steps) * 1000.0, 3),
        "decisions_per_sec": round(steps / dt, 1),
    }


def eval_policy_h2h_vs_base(
    cand_onnx: Path,
    base_onnx: Path,
    deck1: list[str],
    opp_decks: list[list[str]],
    *,
    pairs: int = 40,
    seed: int = 2026,
) -> dict[str, Any]:
    """Seat-balanced policy-only head-to-head (cand plays archetype vs base playing field)."""
    import digimon_engine
    from digimon_gym.inference.onnx_policy import OnnxLstmPolicy

    cand = OnnxLstmPolicy(str(cand_onnx))
    base = OnnxLstmPolicy(str(base_onnx))
    wins = losses = draws = 0
    total_decisions = 0
    t0 = time.perf_counter()

    for pair_idx in range(pairs):
        opp_deck = opp_decks[pair_idx % len(opp_decks)]
        for seat in (1, 2):
            d1, d2 = (deck1, opp_deck) if seat == 1 else (opp_deck, deck1)
            game = digimon_engine.RustHeadlessGame(
                d1,
                d2,
                verbose=False,
                seed=seed + pair_idx * 17 + seat,
                observation_profile="standard_lite_v2",
            )
            cand.reset()
            base.reset()
            steps = 0
            while not game.is_game_over and steps < 1200:
                cur = game.current_player_id
                obs = np.asarray(game.get_board_tensor(cur), dtype=np.float32)
                mask = np.asarray(game.get_action_mask(), dtype=np.float32)
                legal = np.flatnonzero(mask > 0.5)
                if len(legal) == 0:
                    break
                if len(legal) == 1:
                    action = int(legal[0])
                else:
                    actor = cand if cur == seat else base
                    action = int(actor.predict(obs, mask))
                    total_decisions += 1
                game.step(action)
                steps += 1
            winner = game.winner_id
            if winner == seat:
                wins += 1
            elif winner is None:
                draws += 1
            else:
                losses += 1

    total = wins + losses + draws
    wr = (wins + 0.5 * draws) / max(total, 1)
    dt = time.perf_counter() - t0
    return {
        "games": total,
        "wins": wins,
        "losses": losses,
        "draws": draws,
        "score": round(wr, 4),
        "elapsed_sec": round(dt, 2),
        "decisions": total_decisions,
    }


def run_search_exams(
    exam_bin: Path,
    model_onnx: Path,
    exam_paths: list[Path],
    *,
    seeds: int = 4,
) -> list[dict[str, Any]]:
    out: list[dict[str, Any]] = []
    for ex in exam_paths:
        cmd = [str(exam_bin), str(ex), "--model", str(model_onnx), "--seeds", str(seeds)]
        res = subprocess.run(cmd, capture_output=True, text=True)
        passed = res.returncode == 0
        out.append({"exam": ex.name, "passed": passed, "rc": res.returncode, "tail": res.stdout.strip().splitlines()[-3:]})
    return out


def run_kl_ppo_stage(
    *,
    init_zip: Path,
    base_zip: Path,
    arch_name: str,
    arch_deck: list[str],
    opp_deck_map: dict[str, list[list[str]]],
    out_dir: Path,
    run_name: str,
    hidden_size: int,
    timesteps: int,
    n_envs: int,
    kl_coef: float,
    lr: float,
    device: str,
    seed: int,
) -> tuple[Path, Path]:
    """Run KL-anchored MaskableRecurrentPPO anchored to `init_zip` vs `base_zip`."""
    import shutil
    from digimon_gym.agents.gauntlet import DeckEntry, GeneralistDeckPool
    from digimon_gym.agents.opponent_pool import OpponentEntry as PpoOpponentEntry, OpponentPool
    from digimon_gym.agents.pilot_training import train as ppo_train
    from digimon_gym.agents.training_config import TrainingConfig
    from digimon_gym.tensor_profiles import get_tensor_profile
    from tools.export_onnx import export_lstm

    out_dir.mkdir(parents=True, exist_ok=True)
    pool_path = out_dir / "ppo_opponent_pool.json"
    ppo_pool = OpponentPool(
        manifest_path=pool_path,
        entries=[
            PpoOpponentEntry(
                name="base_gen0",
                weights_path=str(base_zip.resolve()),
                algorithm="lstm",
                win_rate_vs_pool=0.5,
                games_played=100,
            )
        ],
    )
    ppo_pool.save()

    opp_pool = GeneralistDeckPool(
        archetypes={
            name: [
                DeckEntry(deck_id=f"{name}_{i}", archetype_name=name, card_ids=cards, source="benchmark")
                for i, cards in enumerate(lists)
            ]
            for name, lists in opp_deck_map.items()
        }
    )

    n_steps = 1024
    cfg = TrainingConfig(
        algorithm="lstm",
        timesteps=timesteps,
        seed=seed,
        n_envs=n_envs,
        vec_env_backend="subproc" if n_envs > 1 else "dummy",
        learning_rate=lr,
        lr_schedule="linear",
        n_steps=n_steps,
        batch_size=n_steps,
        n_epochs=4,
        gamma=0.995,
        gae_lambda=0.95,
        clip_range=0.2,
        ent_coef=0.005,
        vf_coef=0.5,
        max_grad_norm=0.5,
        lstm_hidden_size=hidden_size,
        net_arch=[hidden_size, hidden_size],
        opponent="pool",
        opponent_pool_manifest=str(pool_path),
        opponent_pool_mode="pfsp",
        eval_freq=max(timesteps * 2, 1_000_000),
        eval_episodes=10,
        anchored_eval_freq=0,
        checkpoint_every=0,
        init_from=str(init_zip.resolve()),
        kl_anchor_checkpoint=str(init_zip.resolve()),
        kl_coef=kl_coef,
        auto_advance_forced=True,
        generalist=False,
        models_dir=str(out_dir / "models"),
        tensorboard_log=str(out_dir / "tb"),
        run_name=run_name,
        tensor_profile="standard_lite_v2",
        record_games="off",
        mulligan_log="off",
        eval_game_log="off",
        match_format="single",
        reward_profile_override="terminal_strategic_v1",
    )
    ppo_train(
        cfg=cfg,
        deck1=arch_deck,
        generalist_opponent_pool=opp_pool,
        device=device,
        verbose=1,
    )
    final_zip = out_dir / "models" / run_name / "final.zip"
    final_meta = out_dir / "models" / run_name / "final.meta.json"
    out_zip = out_dir / "model.zip"
    out_onnx = out_dir / "model.onnx"
    shutil.copy2(final_zip, out_zip)
    if final_meta.exists():
        shutil.copy2(final_meta, out_zip.with_suffix(".meta.json"))
    export_lstm(str(out_zip), str(out_onnx), get_tensor_profile("standard_lite_v2"))
    return out_zip, out_onnx


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    p.add_argument("--archetype", required=True)
    p.add_argument("--shards", type=Path, nargs="+", required=True)
    p.add_argument("--extra-shards", type=Path, nargs="*", default=[])
    p.add_argument("--base-zip", type=Path, required=True, help="Gen 0 / teacher 384-unit .zip")
    p.add_argument("--base-onnx", type=Path, required=True, help="Gen 0 base .onnx for policy H2H")
    p.add_argument("--baseline-onnx", type=Path, default=None, help="Existing Gen 2 .onnx baseline")
    p.add_argument("--decks-json", type=Path, required=True)
    p.add_argument("--out-dir", type=Path, required=True)
    p.add_argument("--student-hidden-sizes", type=int, nargs="*", default=[192, 128])
    p.add_argument("--epochs", type=int, default=4)
    p.add_argument("--lr", type=float, default=4e-5)
    p.add_argument("--student-lr", type=float, default=3e-4)
    p.add_argument("--seq-batch-size", type=int, default=32)
    p.add_argument("--kl-anchor-coef", type=float, default=0.03)
    p.add_argument("--student-kl-coef", type=float, default=0.10)
    p.add_argument("--eval-pairs", type=int, default=40)
    p.add_argument("--run-ppo", action="store_true", help="also run KL-anchored MaskableRecurrentPPO after distillation")
    p.add_argument("--reuse-distilled", action="store_true", help="reuse existing distilled model.zip/model.onnx in out-dir")
    p.add_argument("--ppo-timesteps", type=int, default=120000)
    p.add_argument("--ppo-n-envs", type=int, default=8)
    p.add_argument("--ppo-kl-coef", type=float, default=0.03)
    p.add_argument("--ppo-lr", type=float, default=1e-4)
    p.add_argument("--exam-bin", type=Path, default=None)
    p.add_argument("--exams", type=Path, nargs="*", default=[])
    p.add_argument("--device", default="cpu")
    p.add_argument("--seed", type=int, default=2026)
    return p


def main(argv: Optional[list[str]] = None) -> int:
    from digimon_gym.agents.azero_lstm_distill import distill_lstm

    args = build_parser().parse_args(argv)
    args.out_dir.mkdir(parents=True, exist_ok=True)
    decks_raw = json.loads(args.decks_json.read_text(encoding="utf-8"))
    opp_deck_map: dict[str, list[list[str]]] = {}
    if isinstance(decks_raw, list):
        arch_decks = [
            entry["cards"]
            for entry in decks_raw
            if str(entry.get("name", "")).split(":", 1)[0] == args.archetype
        ]
        if not arch_decks:
            raise KeyError(f"Archetype {args.archetype!r} not found in {args.decks_json}")
        arch_deck = arch_decks[0]
        opp_decks = []
        for entry in decks_raw:
            aname = str(entry.get("name", "")).split(":", 1)[0]
            if aname != args.archetype:
                opp_decks.append(entry["cards"])
                opp_deck_map.setdefault(aname, []).append(entry["cards"])
    else:
        deck_map = decks_raw["decks"] if isinstance(decks_raw, dict) and "decks" in decks_raw else decks_raw
        arch_deck = deck_map[args.archetype]
        opp_decks = [cards for name, cards in deck_map.items() if name != args.archetype]
        for name, cards in deck_map.items():
            if name != args.archetype:
                opp_deck_map[name] = [cards]

    report: dict[str, Any] = {
        "archetype": args.archetype,
        "base_throughput": benchmark_onnx_throughput(args.base_onnx),
        "arms": {},
    }

    def _record_arm(name: str, onnx_path: Path, distill_summary: Optional[dict] = None) -> None:
        tp = benchmark_onnx_throughput(onnx_path)
        h2h = eval_policy_h2h_vs_base(
            onnx_path, args.base_onnx, arch_deck, opp_decks, pairs=args.eval_pairs, seed=args.seed
        )
        exams = (
            run_search_exams(args.exam_bin, onnx_path, list(args.exams))
            if (args.exam_bin and args.exams)
            else []
        )
        sel = (distill_summary or {}).get("selection") or {}
        report["arms"][name] = {
            "throughput": tp,
            "speedup_vs_base": round(tp["decisions_per_sec"] / max(report["base_throughput"]["decisions_per_sec"], 1e-6), 2),
            "policy_h2h_vs_base": h2h,
            "distill_best_epoch": sel.get("best_epoch"),
            "distill_heldout": sel.get("selected"),
            "search_exams": exams,
        }
        print(
            f"[{args.archetype}] {name:18s} | {tp['decisions_per_sec']:6.1f} dec/s "
            f"({report['arms'][name]['speedup_vs_base']:.2f}x) | "
            f"policy H2H vs base: {h2h['score']:.3f} ({h2h['wins']}-{h2h['losses']}-{h2h['draws']}) | "
            f"best_ep={sel.get('best_epoch')}",
            flush=True,
        )

    if args.baseline_onnx and args.baseline_onnx.exists():
        _record_arm("baseline_gen2", args.baseline_onnx)

    # Arm B: 384-unit cooler LR + KL-anchored distill
    kl_dir = args.out_dir / "kl_distill_384"
    kl_zip = kl_dir / "model.zip"
    kl_onnx = kl_dir / "model.onnx"
    kl_sum: Optional[dict] = None
    if not (args.reuse_distilled and kl_zip.exists() and kl_onnx.exists()):
        kl_sum = distill_lstm(
            shard_dirs=list(args.shards),
            extra_shards=list(args.extra_shards),
            out=kl_zip,
            init_from=args.base_zip,
            kl_anchor_coef=args.kl_anchor_coef,
            epochs=args.epochs,
            seq_batch_size=args.seq_batch_size,
            lr=args.lr,
            consistency_coef=0.25,
            weight_decay=3e-4,
            value_label_smoothing=0.1,
            holdout_fraction=0.2,
            device=args.device,
            seed=args.seed,
            export_onnx=kl_onnx,
        )
    _record_arm("kl_distill_384", kl_onnx, kl_sum)

    if args.run_ppo:
        _, kl_ppo_onnx = run_kl_ppo_stage(
            init_zip=kl_zip,
            base_zip=args.base_zip,
            arch_name=args.archetype,
            arch_deck=arch_deck,
            opp_deck_map=opp_deck_map,
            out_dir=args.out_dir / "kl_distill_384_ppo",
            run_name="kl_distill_384_ppo",
            hidden_size=384,
            timesteps=args.ppo_timesteps,
            n_envs=args.ppo_n_envs,
            kl_coef=args.ppo_kl_coef,
            lr=args.ppo_lr,
            device=args.device,
            seed=args.seed + 3000,
        )
        _record_arm("kl_distill_384_ppo", kl_ppo_onnx)

    # Arm D: Compact student LSTMs (cross-architecture distillation from 384 teacher)
    for hidden in args.student_hidden_sizes:
        st_dir = args.out_dir / f"student_lstm_{hidden}"
        st_zip = st_dir / "model.zip"
        st_onnx = st_dir / "model.onnx"
        st_sum: Optional[dict] = None
        if not (args.reuse_distilled and st_zip.exists() and st_onnx.exists()):
            st_sum = distill_lstm(
                shard_dirs=list(args.shards),
                extra_shards=list(args.extra_shards),
                out=st_zip,
                lstm_hidden_size=hidden,
                features_dim=hidden,
                net_arch=[hidden, hidden],
                kl_anchor_from=kl_zip,
                kl_anchor_coef=args.student_kl_coef,
                epochs=max(args.epochs, 6),
                seq_batch_size=args.seq_batch_size,
                lr=args.student_lr,
                consistency_coef=0.25,
                weight_decay=3e-4,
                value_label_smoothing=0.1,
                holdout_fraction=0.2,
                device=args.device,
                seed=args.seed + hidden,
                export_onnx=st_onnx,
            )
        _record_arm(f"student_lstm_{hidden}", st_onnx, st_sum)

        if args.run_ppo:
            _, st_ppo_onnx = run_kl_ppo_stage(
                init_zip=st_zip,
                base_zip=args.base_zip,
                arch_name=args.archetype,
                arch_deck=arch_deck,
                opp_deck_map=opp_deck_map,
                out_dir=args.out_dir / f"student_lstm_{hidden}_ppo",
                run_name=f"student_lstm_{hidden}_ppo",
                hidden_size=hidden,
                timesteps=args.ppo_timesteps,
                n_envs=args.ppo_n_envs,
                kl_coef=args.ppo_kl_coef,
                lr=args.ppo_lr,
                device=args.device,
                seed=args.seed + 3000 + hidden,
            )
            _record_arm(f"student_lstm_{hidden}_ppo", st_ppo_onnx)

    out_json = args.out_dir / "benchmark_report.json"
    out_json.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(f"Wrote benchmark report to {out_json}", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
