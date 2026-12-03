"""Apples-to-apples throughput & time-saved benchmark:
Legacy `standard_lite_v2` flat LSTM (384 & 192, dual-graph ONNX) vs.
Compact native `standard_v3` (`5,890` floats) Entity-Attention Pointer LSTM (single-graph ONNX).

Measures:
  1. Rust `get_board_tensor` build latency (`us/call`, `calls/s`) on real EX13 states
  2. Shard disk/RAM footprint per 100k positions (`MB`) & `.npy` read/write speed
  3. 1-thread CPU ONNX inference throughput (`dec/s`) at `B=1` and `B=4` for:
     - Policy-only (Architect Tier-1)
     - Combined policy+value (MCTS leaf evaluation)
  4. Distillation epoch wall-time (`s/epoch`) on CPU and CUDA (if available)
  5. Live Rust release `digimon-engine-cli selfplay` MCTS throughput (`320` sims / `4` worlds)
     on real EX13 decks, plus extrapolated wall-time savings for a 1,500-game generation on 16-core `ccx43`.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any

import numpy as np
import onnxruntime as ort
import torch

CODE_ROOT = Path(__file__).resolve().parents[1]
REPO_ROOT = CODE_ROOT.parent
if str(CODE_ROOT) not in sys.path:
    sys.path.insert(0, str(CODE_ROOT))

from digimon_engine import ACTION_SPACE_SIZE, RustHeadlessGame
from digimon_gym.agents.azero_lstm_distill import distill_lstm
from digimon_gym.agents.maskable_recurrent import MaskableRecurrentPPO
from digimon_gym.tensor_profiles import get_tensor_profile
from model_contract import current_contract


def _load_ex13_decks(decks_path: Path) -> list[list[str]]:
    raw = json.loads(decks_path.read_text(encoding="utf-8"))
    out: list[list[str]] = []
    for entry in raw:
        if isinstance(entry, list):
            out.append(entry)
        elif isinstance(entry, dict) and "cards" in entry:
            out.append(entry["cards"])
    return out


def _make_synthetic_shards(
    root: Path, profile: str, *, n_games: int = 40, steps_per_seat: int = 25, seed: int = 0
) -> Path:
    rng = np.random.default_rng(seed)
    layout = get_tensor_profile(profile)
    obs_dim = int(layout.tensor_size)
    contract = current_contract(profile)

    sd = root / "shard-000"
    sd.mkdir(parents=True, exist_ok=True)
    rows = n_games * 2 * steps_per_seat
    obs = np.zeros((rows, obs_dim), dtype=np.float32)
    sec_map = {s.name: s.offset for s in layout.sections}
    perm_off = sec_map["permanent_slots"]
    hand_off = sec_map["own_hand"]
    top_off = 4 if int(layout.tensor_version) >= 3 else 8
    obs[:, perm_off] = 1.0
    obs[:, perm_off + top_off] = 3.0
    obs[:, hand_off] = 1.0
    obs[:, hand_off + 1] = 5.0

    offsets = [0]
    actions: list[int] = []
    visits: list[float] = []
    z = np.zeros(rows, dtype=np.float32)
    mover = np.zeros(rows, dtype=np.uint8)
    game_id = np.zeros(rows, dtype=np.int32)

    idx = 0
    for g in range(n_games):
        w = g % 2
        for m in (0, 1):
            for _ in range(steps_per_seat):
                actions.extend([0, 61, 62])
                visits.extend([10.0, 4.0, 2.0] if m == w else [2.0, 4.0, 10.0])
                offsets.append(len(actions))
                z[idx] = 1.0 if m == w else -1.0
                mover[idx] = m
                game_id[idx] = g
                idx += 1

    np.save(sd / "obs.npy", obs)
    np.save(sd / "policy_offsets.npy", np.asarray(offsets, dtype=np.int64))
    np.save(sd / "policy_actions.npy", np.asarray(actions, dtype=np.int32))
    np.save(sd / "policy_visits.npy", np.asarray(visits, dtype=np.float32))
    np.save(sd / "policy_weight.npy", np.ones(rows, dtype=np.float32))
    np.save(sd / "root_q.npy", rng.uniform(-0.8, 0.8, size=rows).astype(np.float32))
    np.save(sd / "sec_margin.npy", rng.uniform(-1.0, 1.0, size=rows).astype(np.float32))
    np.save(sd / "turns_remaining.npy", rng.uniform(0.0, 1.0, size=rows).astype(np.float32))
    np.save(sd / "opp_archetype_id.npy", rng.integers(0, 6, size=rows, dtype=np.int32))
    np.save(sd / "z.npy", z)
    np.save(sd / "terminated.npy", np.ones(rows, dtype=np.uint8))
    np.save(sd / "mover.npy", mover)
    np.save(sd / "game_id.npy", game_id)

    manifest = {
        "schema": "selfplay-shards-v1",
        "observation_profile": profile,
        "obs_dim": obs_dim,
        "action_dim": int(ACTION_SPACE_SIZE),
        "value_target": "terminal_outcome",
        "model_contract": contract,
        "information": {"regime": "open_decklist", "knowledge_schema": 2},
        "shards": [{"dir": "shard-000", "rows": rows}],
    }
    (root / "manifest.json").write_text(json.dumps(manifest, indent=2), encoding="utf-8")
    return root


def _bench_tensor_build(decks: list[list[str]], n_calls: int = 2000) -> dict[str, Any]:
    results: dict[str, Any] = {}
    for prof in ("standard_lite_v2", "standard_lite_deck_v2", "standard_v3"):
        g = RustHeadlessGame(decks[0], decks[1], seed=42, observation_profile=prof)
        g.skip_mulligan()
        # Advance 12 legal moves so board/hand/trash/deck are populated realistically
        for _ in range(12):
            if g.is_game_over:
                break
            mask = np.asarray(g.get_action_mask(), dtype=np.float32)
            legal = np.flatnonzero(mask > 0.5)
            if len(legal) == 0:
                break
            g.step(int(legal[0]))
        # Warmup
        for _ in range(50):
            _ = g.get_board_tensor(1)
        t0 = time.perf_counter()
        for _ in range(n_calls):
            arr = g.get_board_tensor(1)
        dt = time.perf_counter() - t0
        results[prof] = {
            "tensor_size": len(arr),
            "us_per_call": round((dt / n_calls) * 1e6, 2),
            "calls_per_sec": round(n_calls / dt, 1),
            "shard_mb_per_100k_rows": round((100_000 * len(arr) * 4) / (1024 * 1024), 1),
        }
    return results


def _bench_onnx_session(
    actor_path: Path,
    value_path: Path | None,
    obs_dim: int,
    hidden_size: int,
    batch: int,
    n_iters: int,
) -> dict[str, float]:
    so = ort.SessionOptions()
    so.intra_op_num_threads = 1
    so.inter_op_num_threads = 1
    actor_sess = ort.InferenceSession(str(actor_path), sess_options=so, providers=["CPUExecutionProvider"])
    val_sess = (
        ort.InferenceSession(str(value_path), sess_options=so, providers=["CPUExecutionProvider"])
        if value_path is not None and value_path.exists()
        else None
    )
    actor_outs = [o.name for o in actor_sess.get_outputs()]
    inline_value = "value" in actor_outs

    obs = np.zeros((batch, obs_dim), dtype=np.float32)
    h = np.zeros((1, batch, hidden_size), dtype=np.float32)
    c = np.zeros((1, batch, hidden_size), dtype=np.float32)
    feed = {"obs": obs, "h_in": h, "c_in": c}

    # Policy-only benchmark (Architect Tier-1)
    pol_outs = ["logits", "h_out", "c_out"]
    for _ in range(10):
        actor_sess.run(pol_outs, feed)
    t0 = time.perf_counter()
    for _ in range(n_iters):
        actor_sess.run(pol_outs, feed)
    dt_pol = time.perf_counter() - t0
    pol_dec_s = (n_iters * batch) / dt_pol

    # Combined policy+value benchmark (MCTS leaf eval)
    if inline_value:
        pv_outs = ["logits", "value", "h_out", "c_out"]
        for _ in range(10):
            actor_sess.run(pv_outs, feed)
        t0 = time.perf_counter()
        for _ in range(n_iters):
            actor_sess.run(pv_outs, feed)
        dt_pv = time.perf_counter() - t0
    else:
        assert val_sess is not None
        for _ in range(10):
            actor_sess.run(pol_outs, feed)
            val_sess.run(["value", "h_out", "c_out"], feed)
        t0 = time.perf_counter()
        for _ in range(n_iters):
            actor_sess.run(pol_outs, feed)
            val_sess.run(["value", "h_out", "c_out"], feed)
        dt_pv = time.perf_counter() - t0
    pv_dec_s = (n_iters * batch) / dt_pv
    return {
        "policy_only_dec_per_s": round(pol_dec_s, 1),
        "mcts_policy_value_dec_per_s": round(pv_dec_s, 1),
    }


def _bench_live_mcts(
    cli_bin: Path,
    decks_path: Path,
    model_path: Path,
    out_dir: Path,
    games: int,
    sims: int,
    worlds: int,
    reduced_sims: int | None = None,
    full_search_fraction: float | None = None,
    macro_substeps: int = 0,
) -> dict[str, Any]:
    t0 = time.perf_counter()
    cmd = [
        str(cli_bin),
        "selfplay",
        "--decks",
        str(decks_path),
        "--model",
        str(model_path),
        "--games",
        str(games),
        "--sims",
        str(sims),
        "--worlds",
        str(worlds),
        "--eval-batch-size",
        "4",
        "--seed",
        "20261128",
        "--out",
        str(out_dir),
    ]
    if reduced_sims is not None:
        cmd.extend(["--reduced-sims", str(reduced_sims)])
    if full_search_fraction is not None:
        cmd.extend(["--full-search-fraction", str(full_search_fraction)])
    if macro_substeps > 0:
        cmd.extend(["--macro-substeps", str(macro_substeps), "--macro-substep-min-prior", "0.85"])
    res = subprocess.run(cmd, capture_output=True, text=True)
    dt = time.perf_counter() - t0
    if res.returncode != 0:
        raise RuntimeError(f"CLI selfplay failed ({res.returncode}):\n{res.stderr[-1000:]}")
    manifest = json.loads((out_dir / "manifest.json").read_text(encoding="utf-8"))
    rows = sum(int(s["rows"]) for s in manifest.get("shards", []))
    shard_bytes = sum(p.stat().st_size for p in out_dir.rglob("*.npy"))
    return {
        "games": games,
        "sims": sims,
        "worlds": worlds,
        "elapsed_s": round(dt, 2),
        "sec_per_game_1core": round(dt / max(games, 1), 2),
        "est_games_per_hr_16cores": round((games / dt) * 3600.0 * 16.0, 1),
        "est_1500_games_hr_16cores": round((1500.0 / ((games / dt) * 3600.0 * 16.0)), 2),
        "rows_emitted": rows,
        "shard_kb": round(shard_bytes / 1024.0, 1),
        "bytes_per_row": round(shard_bytes / max(rows, 1), 1),
    }


def main() -> int:
    ap = argparse.ArgumentParser(description="Benchmark legacy v2 flat LSTM vs compact standard_v3 Entity LSTM")
    ap.add_argument("--decks", type=Path, default=Path("data/training_pools/ex13-small3/decks.json"))
    ap.add_argument("--cli-bin", type=Path, default=None)
    ap.add_argument("--mcts-games", type=int, default=4)
    ap.add_argument("--mcts-sims", type=int, default=320)
    ap.add_argument("--mcts-reduced-sims", type=int, default=64)
    ap.add_argument("--mcts-full-search-fraction", type=float, default=0.25)
    ap.add_argument("--mcts-worlds", type=int, default=4)
    ap.add_argument("--mcts-macro-substeps", type=int, default=16)
    ap.add_argument("--out", type=Path, default=None)
    args = ap.parse_args()

    cli_bin = args.cli_bin
    if cli_bin is None:
        roots = []
        cargo_target = os.environ.get("CARGO_TARGET_DIR")
        if cargo_target:
            roots.append(Path(cargo_target))
        roots.append(REPO_ROOT / "target")
        for troot in roots:
            for rel in ("release/digimon-engine-cli.exe", "release/digimon-engine-cli"):
                cand = troot / rel
                if cand.exists():
                    cli_bin = cand
                    break
            if cli_bin is not None:
                break

    decks = _load_ex13_decks(args.decks)
    report: dict[str, Any] = {"cuda_available": torch.cuda.is_available()}

    print("[1/5] Benchmarking Rust tensor construction latency...", flush=True)
    report["tensor_build"] = _bench_tensor_build(decks, n_calls=2000)

    with tempfile.TemporaryDirectory(prefix="digimon_v3_bench_") as td:
        root = Path(td)
        print("[2/5] Creating 2,000-row synthetic shards & exporting models...", flush=True)
        sh_v2 = _make_synthetic_shards(root / "shards_v2", "standard_lite_v2", n_games=40, steps_per_seat=25)
        sh_v3 = _make_synthetic_shards(root / "shards_v3", "standard_v3", n_games=40, steps_per_seat=25)

        specs = [
            (
                "v2_flat_lstm384",
                sh_v2,
                "standard_lite_v2",
                dict(policy_kind="mlp_lstm", lstm_hidden_size=384, net_arch=[384, 384], features_dim=384),
            ),
            (
                "v2_flat_lstm192",
                sh_v2,
                "standard_lite_v2",
                dict(policy_kind="mlp_lstm", lstm_hidden_size=192, net_arch=[192, 192], features_dim=192),
            ),
            (
                "v3_entity_d128_h192",
                sh_v3,
                "standard_v3",
                dict(
                    policy_kind="entity",
                    d_model=128,
                    card_dim=48,
                    n_heads=4,
                    n_attn_layers=1,
                    ffn_dim=256,
                    lstm_hidden_size=192,
                ),
            ),
        ]

        models_info: dict[str, Any] = {}
        onnx_paths: dict[str, Path] = {}
        for name, sh_dir, prof, kwargs in specs:
            zpath = root / f"{name}.zip"
            opath = root / f"{name}.onnx"
            t0 = time.perf_counter()
            distill_lstm(
                shard_dirs=[sh_dir],
                out=zpath,
                epochs=2,
                seq_batch_size=16,
                lr=3e-4,
                holdout_fraction=0.2,
                device="cpu",
                seed=7,
                export_onnx=opath,
                **kwargs,
            )
            cpu_2ep = time.perf_counter() - t0

            cuda_2ep = None
            if torch.cuda.is_available():
                t0 = time.perf_counter()
                distill_lstm(
                    shard_dirs=[sh_dir],
                    out=root / f"{name}_cuda.zip",
                    epochs=2,
                    seq_batch_size=16,
                    lr=3e-4,
                    holdout_fraction=0.2,
                    device="cuda",
                    seed=7,
                    **kwargs,
                )
                cuda_2ep = time.perf_counter() - t0

            m = MaskableRecurrentPPO.load(str(zpath), device="cpu")
            n_total = sum(p.numel() for p in m.policy.parameters())
            n_infer = sum(p.numel() for nm, p in m.policy.named_parameters() if not nm.startswith("aux_"))
            val_onnx = opath.with_suffix(".value.onnx")
            total_onnx_bytes = opath.stat().st_size + (val_onnx.stat().st_size if val_onnx.exists() else 0)
            obs_dim = int(get_tensor_profile(prof).tensor_size)
            h_size = int(kwargs["lstm_hidden_size"])

            print(f"[3/5] Benchmarking 1-thread CPU ONNX for {name}...", flush=True)
            b1 = _bench_onnx_session(opath, val_onnx if val_onnx.exists() else None, obs_dim, h_size, batch=1, n_iters=150)
            b4 = _bench_onnx_session(opath, val_onnx if val_onnx.exists() else None, obs_dim, h_size, batch=4, n_iters=100)

            models_info[name] = {
                "profile": prof,
                "obs_dim": obs_dim,
                "single_graph": not val_onnx.exists(),
                "total_params": n_total,
                "inference_params": n_infer,
                "onnx_total_mb": round(total_onnx_bytes / (1024 * 1024), 2),
                "cpu_distill_s_per_epoch_2k_rows": round(cpu_2ep / 2.0, 2),
                "cuda_distill_s_per_epoch_2k_rows": round(cuda_2ep / 2.0, 2) if cuda_2ep is not None else None,
                "onnx_cpu_1t_b1": b1,
                "onnx_cpu_1t_b4": b4,
            }
            onnx_paths[name] = opath

        report["models"] = models_info

        if cli_bin is not None and cli_bin.exists():
            print(f"[4/5] Benchmarking live release Rust MCTS self-play ({cli_bin})...", flush=True)
            mcts_res: dict[str, Any] = {}
            for name in ("v2_flat_lstm384", "v2_flat_lstm192", "v3_entity_d128_h192"):
                mcts_res[name] = _bench_live_mcts(
                    cli_bin,
                    args.decks,
                    onnx_paths[name],
                    root / f"mcts_{name}",
                    games=args.mcts_games,
                    sims=args.mcts_sims,
                    worlds=args.mcts_worlds,
                    reduced_sims=args.mcts_reduced_sims,
                    full_search_fraction=args.mcts_full_search_fraction,
                    macro_substeps=args.mcts_macro_substeps,
                )
            report["live_mcts_selfplay"] = mcts_res
        else:
            report["live_mcts_selfplay"] = {"skipped": "release digimon-engine-cli not found"}

    print("[5/5] Benchmark complete!\n", flush=True)
    text = json.dumps(report, indent=2)
    print(text)
    if args.out is not None:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(text + "\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
