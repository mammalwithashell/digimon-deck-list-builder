"""Lockstep multi-host fleet specialist league trainer (v3.5+).

Trains a chosen subset of archetypes (or all 27) from a strong generalist base
(e.g. `v3.5 gen10`) across N lockstep co-evolution rounds using our heterogeneous
mixed fleet (`Local RTX 4070 + Hetzner ccx53 + RunPod GPU pods`):

1. Builds a balanced pure-BT27 deck pool (canonicalizing `*:bt27` decks so every
   archetype has uniform representation and 100% current BT27 lists).
2. Seeds a dedicated `<work-dir>/live_league` with the generalist base + pruned
   historical league models (and companion `.zip` checkpoints for GPU eval servers).
3. For each lockstep round `1..N`:
   - Iterates through the selected archetypes in wave order (keeping the active
     specialist pinned in slot 0 of `gpu_eval_server.py` to avoid VRAM thrashing).
   - Runs `games_per_round` deep-search (`960/6`) games via `run_work_queue` with
     `OpponentManifest.learner_decks = [arch]` (learner always pilots `arch`
     against the 26 other archetypes piloted by promoted specialists + generalists).
   - Stops local GPU server, distills locally on RTX 4070 over cumulative shards
     (`rounds 1..r`), exports compact `.onnx`, and tags `specialist_archetype` in
     the `.onnx.meta.json` sidecar.
   - Runs a fast local paired CRN promotion gate (field CRN vs incumbent + direct
     mirror vs incumbent + field CRN vs generalist base).
   - Promotes winning checkpoints into `live_league/` under versioned filenames
     (`{slug}_r{r}_spec.{onnx,zip,.onnx.meta.json}`), replacing older specialist
     versions for that archetype so `gpu_eval_server.py` always loads fresh weights.
   - Syncs all newly promoted specialists to remote hosts before the next round
     begins so Round `r+1` spars against every upgraded Round `r` specialist.
4. Tears down all cloud hosts cleanly via `FleetGuard` on exit, error, or
   `<work-dir>/STOP_AFTER_ROUND`, and writes `specialist_report.md` + `progress.json`.
"""
from __future__ import annotations

import argparse
import concurrent.futures
import gc
import json
import math
import os
import shlex
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
from collections import defaultdict
from pathlib import Path
from typing import Any, Optional

import numpy as np
import onnxruntime as ort
import torch

_REPO_CODE = Path(__file__).resolve().parents[1]
if str(_REPO_CODE) not in sys.path:
    sys.path.insert(0, str(_REPO_CODE))

import digimon_engine  # noqa: E402
from digimon_gym.agents.azero_lstm_distill import distill_lstm  # noqa: E402
from tools.fleet_coordinator import (  # noqa: E402
    bootstrap_fleet_hosts,
    run_work_queue,
    sync_files_to_fleet,
)
from tools.fleet_hosts import (  # noqa: E402
    FleetGuard,
    FleetHost,
    LocalGpuServerHandle,
    provision_fleet,
    start_remote_gpu_server,
)
from tools.v34_coevolution_driver import _collect_shard_dirs, slugify  # noqa: E402


DEFAULT_STRATIFIED_8 = [
    "TS Mervamon",
    "Royal Knights",
    "Toho Braves",
    "Virus Busters",
    "Examon",
    "Chronicle",
    "MirageGaogamon",
    "Galacticmon",
]


def build_pure_bt27_deck_pool(src_decks_json: Path, out_decks_json: Path) -> list[str]:
    """Canonicalize a deck pool so BT27 archetypes use strictly their `:bt27` lists.

    Each archetype in the output has the same entry count (max list count, typically 4)
    so opponent deck sampling is uniform across all non-learner archetypes.
    Returns the sorted list of canonical archetype names.
    """
    raw = json.loads(src_decks_json.read_text(encoding="utf-8"))
    by_base: dict[str, dict[str, list[dict[str, Any]]]] = defaultdict(lambda: {"bt27": [], "base": []})
    for entry in raw:
        name = str(entry["name"])
        prefix = name.split(":sha256:")[0]
        suffix = name[len(prefix):]
        if prefix.endswith(":bt27"):
            base_arch = prefix[:-5]
            by_base[base_arch]["bt27"].append({"name": f"{base_arch}{suffix}", "cards": entry["cards"]})
        else:
            by_base[prefix]["base"].append({"name": name, "cards": entry["cards"]})

    chosen: dict[str, list[dict[str, Any]]] = {}
    for arch, buckets in sorted(by_base.items()):
        chosen[arch] = buckets["bt27"] if buckets["bt27"] else buckets["base"]

    target_per_arch = max(len(v) for v in chosen.values())
    out_entries: list[dict[str, Any]] = []
    for arch in sorted(chosen):
        lst = chosen[arch]
        for idx in range(target_per_arch):
            item = lst[idx % len(lst)]
            out_entries.append({"name": item["name"], "cards": item["cards"]})

    out_decks_json.parent.mkdir(parents=True, exist_ok=True)
    out_decks_json.write_text(json.dumps(out_entries, indent=2) + "\n", encoding="utf-8")
    return sorted(chosen.keys())


def tag_specialist_meta(onnx_path: Path, archetype: str) -> Path:
    """Attach `specialist_archetype` to `<model>.onnx.meta.json` so league locking is exact."""
    meta_path = Path(f"{onnx_path}.meta.json")
    meta = json.loads(meta_path.read_text(encoding="utf-8"))
    meta["specialist_archetype"] = archetype
    meta["specialist_archetypes"] = [archetype]
    meta_path.write_text(json.dumps(meta, indent=2) + "\n", encoding="utf-8")
    return meta_path


class _CpuOnnxLstm:
    """Minimal single-threaded CPU ONNX LSTM runner for fast local CRN gates."""

    def __init__(self, path: str) -> None:
        opts = ort.SessionOptions()
        opts.intra_op_num_threads = 1
        opts.inter_op_num_threads = 1
        self.sess = ort.InferenceSession(path, sess_options=opts, providers=["CPUExecutionProvider"])
        shapes = {i.name: i.shape for i in self.sess.get_inputs()}
        self.h_dim = int(shapes["h_in"][-1])
        self.out_names = [o.name for o in self.sess.get_outputs()]
        self.h_idx = self.out_names.index("h_out")
        self.c_idx = self.out_names.index("c_out")
        self.reset()

    def reset(self) -> None:
        self.h = np.zeros((1, 1, self.h_dim), dtype=np.float32)
        self.c = np.zeros((1, 1, self.h_dim), dtype=np.float32)

    def predict(self, obs: np.ndarray, mask: np.ndarray) -> int:
        outs = self.sess.run(None, {"obs": obs[None, :], "h_in": self.h, "c_in": self.c})
        logits = outs[0][0]
        self.h = outs[self.h_idx]
        self.c = outs[self.c_idx]
        masked = np.where(mask, logits, -1e9)
        return int(np.argmax(masked))


def _elo_from_wr(wr: float) -> float:
    if wr <= 0.0:
        return -400.0
    if wr >= 1.0:
        return 400.0
    return round(400.0 * math.log10(wr / (1.0 - wr)), 1)


def _play_single_game(
    pol_p1: _CpuOnnxLstm,
    pol_p2: _CpuOnnxLstm,
    deck1: list[str],
    deck2: list[str],
    seed: int,
) -> int:
    """Play one game with 1-indexed player IDs. Returns winner (1 or 2, or 0 for draw/trunc)."""
    pol_p1.reset()
    pol_p2.reset()
    g = digimon_engine.RustHeadlessGame(deck1, deck2, False, False, False, int(seed), "standard_v3")
    steps = 0
    while not g.is_game_over and steps < 1200:
        pid = int(g.current_player_id)
        obs, mask = g.get_board_tensor_and_mask(pid)
        obs_arr = np.asarray(obs, dtype=np.float32)
        mask_arr = np.asarray(mask, dtype=np.float32) > 0.5
        act = (pol_p1 if pid == 1 else pol_p2).predict(obs_arr, mask_arr)
        g.step(act)
        steps += 1
    w = int(g.winner_id) if g.is_game_over else 0
    return w if w in (1, 2) else 0


def _gate_worker(task: dict[str, Any]) -> dict[str, int]:
    """Run a slice of paired CRN field + mirror games in an isolated CPU process."""
    cand = _CpuOnnxLstm(task["cand_onnx"])
    inc = _CpuOnnxLstm(task["inc_onnx"])
    base = _CpuOnnxLstm(task["base_onnx"]) if task["base_onnx"] != task["inc_onnx"] else inc
    field_opp = _CpuOnnxLstm(task["field_opp_onnx"])

    res = {
        "cand_field_w": 0, "cand_field_l": 0, "cand_field_d": 0,
        "inc_field_w": 0, "inc_field_l": 0, "inc_field_d": 0,
        "base_field_w": 0, "base_field_l": 0, "base_field_d": 0,
        "mirror_inc_w": 0, "mirror_inc_l": 0, "mirror_inc_d": 0,
        "mirror_base_w": 0, "mirror_base_l": 0, "mirror_base_d": 0,
    }

    for item in task["field_games"]:
        arch_deck = item["arch_deck"]
        opp_deck = item["opp_deck"]
        seed = int(item["seed"])
        seat = int(item["seat"])  # 1 or 2

        for key, pol in (("cand", cand), ("inc", inc), ("base", base)):
            if key == "base" and base is inc:
                continue
            if seat == 1:
                w = _play_single_game(pol, field_opp, arch_deck, opp_deck, seed)
                won = (w == 1)
                lost = (w == 2)
            else:
                w = _play_single_game(field_opp, pol, opp_deck, arch_deck, seed)
                won = (w == 2)
                lost = (w == 1)
            if won:
                res[f"{key}_field_w"] += 1
            elif lost:
                res[f"{key}_field_l"] += 1
            else:
                res[f"{key}_field_d"] += 1
        if base is inc:
            res["base_field_w"] = res["inc_field_w"]
            res["base_field_l"] = res["inc_field_l"]
            res["base_field_d"] = res["inc_field_d"]

    for item in task["mirror_games"]:
        d1 = item["deck1"]
        d2 = item["deck2"]
        seed = int(item["seed"])
        # Paired play/draw mirror vs incumbent
        for swap in (False, True):
            w = _play_single_game(cand if not swap else inc, inc if not swap else cand, d1, d2, seed + (1 if swap else 0))
            cand_seat = 1 if not swap else 2
            if w == cand_seat:
                res["mirror_inc_w"] += 1
            elif w in (1, 2):
                res["mirror_inc_l"] += 1
            else:
                res["mirror_inc_d"] += 1
        if base is inc:
            res["mirror_base_w"] = res["mirror_inc_w"]
            res["mirror_base_l"] = res["mirror_inc_l"]
            res["mirror_base_d"] = res["mirror_inc_d"]
        else:
            for swap in (False, True):
                w = _play_single_game(cand if not swap else base, base if not swap else cand, d1, d2, seed + 10000 + (1 if swap else 0))
                cand_seat = 1 if not swap else 2
                if w == cand_seat:
                    res["mirror_base_w"] += 1
                elif w in (1, 2):
                    res["mirror_base_l"] += 1
                else:
                    res["mirror_base_d"] += 1

    return res


def _run_gate_task_subprocess(task: dict[str, Any], *, timeout: int = 300) -> dict[str, int] | None:
    """Run one gate task inside a completely isolated Python subprocess so a Rust panic never kills the coordinator."""
    with tempfile.TemporaryDirectory(prefix="spec_gate_") as td:
        in_path = Path(td) / "task.json"
        out_path = Path(td) / "res.json"
        in_path.write_text(json.dumps(task), encoding="utf-8")
        env = os.environ.copy()
        env["PYTHONPATH"] = str(_REPO_CODE)
        res = subprocess.run(
            [sys.executable, "-u", str(Path(__file__).resolve()), "--gate-worker-json", str(in_path), "--gate-worker-out", str(out_path)],
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=timeout,
        )
        if res.returncode != 0 or not out_path.is_file():
            return None
        return json.loads(out_path.read_text(encoding="utf-8"))


def _run_gate_task_safe(task: dict[str, Any]) -> dict[str, int]:
    """Execute a gate chunk in an isolated subprocess; on a hard crash, binary-bisect to isolate the bad seed fast."""
    res = _run_gate_task_subprocess(task)
    if res is not None:
        return res

    f_games = list(task.get("field_games", []))
    m_games = list(task.get("mirror_games", []))
    total = len(f_games) + len(m_games)
    if total <= 1:
        agg: dict[str, int] = defaultdict(int)
        if f_games:
            fg = f_games[0]
            print(f"[gate] WARNING: isolated engine crash on field seed={fg.get('seed')} seat={fg.get('seat')}; counting as draw.", flush=True)
            agg["cand_field_d"] += 1
            agg["inc_field_d"] += 1
            agg["base_field_d"] += 1
        elif m_games:
            mg = m_games[0]
            print(f"[gate] WARNING: isolated engine crash on mirror seed={mg.get('seed')}; counting pair as draw.", flush=True)
            agg["mirror_inc_d"] += 2
            agg["mirror_base_d"] += 2
        return dict(agg)

    # Split field/mirror first, or split the non-empty list in half
    if f_games and m_games:
        halves = [
            {**task, "field_games": f_games, "mirror_games": []},
            {**task, "field_games": [], "mirror_games": m_games},
        ]
    elif len(f_games) > 1:
        mid = len(f_games) // 2
        halves = [
            {**task, "field_games": f_games[:mid], "mirror_games": []},
            {**task, "field_games": f_games[mid:], "mirror_games": []},
        ]
    else:
        mid = len(m_games) // 2
        halves = [
            {**task, "field_games": [], "mirror_games": m_games[:mid]},
            {**task, "field_games": [], "mirror_games": m_games[mid:]},
        ]

    agg_out: dict[str, int] = defaultdict(int)
    for h_task in halves:
        for k, v in _run_gate_task_safe(h_task).items():
            agg_out[k] += v
    return dict(agg_out)


def evaluate_specialist_crn_gate(
    *,
    archetype: str,
    cand_onnx: Path,
    inc_onnx: Path,
    base_onnx: Path,
    decks_json: Path,
    field_games: int = 80,
    mirror_pairs: int = 20,
    seed: int = 77000,
    workers: int = 4,
) -> tuple[bool, dict[str, Any]]:
    """Run paired CRN field + mirror evaluation to gate specialist promotion.

    Both Candidate and Incumbent play the exact same `(arch_deck, opp_deck, seed, seat)`
    against `base_onnx` (generalist field pilot) across all 26 other archetypes, plus
    paired play/draw mirrors against Incumbent (and Base).
    """
    t0 = time.time()
    raw = json.loads(decks_json.read_text(encoding="utf-8"))
    arch_decks = [e["cards"] for e in raw if e["name"].split(":sha256:")[0] == archetype]
    opp_by_arch: dict[str, list[list[str]]] = defaultdict(list)
    for e in raw:
        a = e["name"].split(":sha256:")[0]
        if a != archetype:
            opp_by_arch[a].append(e["cards"])
    opp_archs = sorted(opp_by_arch.keys())
    rng = np.random.default_rng(seed)

    # Stratified field schedule: cycle through all 26 opponent archetypes evenly, paired P1/P2
    f_items: list[dict[str, Any]] = []
    n_pairs = field_games // 2
    for idx in range(n_pairs):
        oa = opp_archs[idx % len(opp_archs)]
        a_deck = arch_decks[int(rng.integers(len(arch_decks)))]
        o_deck = opp_by_arch[oa][int(rng.integers(len(opp_by_arch[oa])))]
        base_s = seed + idx * 4
        f_items.append({"arch_deck": a_deck, "opp_deck": o_deck, "seed": base_s, "seat": 1})
        f_items.append({"arch_deck": a_deck, "opp_deck": o_deck, "seed": base_s + 1, "seat": 2})

    m_items: list[dict[str, Any]] = []
    for idx in range(mirror_pairs):
        d1 = arch_decks[int(rng.integers(len(arch_decks)))]
        d2 = arch_decks[int(rng.integers(len(arch_decks)))]
        m_items.append({"deck1": d1, "deck2": d2, "seed": seed + 50_000 + idx * 4})

    w_cnt = max(1, min(workers, len(f_items)))
    tasks = []
    for wi in range(w_cnt):
        tasks.append(
            {
                "cand_onnx": str(cand_onnx),
                "inc_onnx": str(inc_onnx),
                "base_onnx": str(base_onnx),
                "field_opp_onnx": str(base_onnx),
                "field_games": f_items[wi::w_cnt],
                "mirror_games": m_items[wi::w_cnt],
            }
        )

    agg: dict[str, int] = defaultdict(int)
    with concurrent.futures.ThreadPoolExecutor(max_workers=w_cnt) as ex:
        for partial in ex.map(_run_gate_task_safe, tasks):
            for k, v in partial.items():
                agg[k] += v

    def _wr(w: int, l: int, d: int) -> float:
        tot = w + l + d
        return (w + 0.5 * d) / tot if tot > 0 else 0.5

    cand_f_wr = _wr(agg["cand_field_w"], agg["cand_field_l"], agg["cand_field_d"])
    inc_f_wr = _wr(agg["inc_field_w"], agg["inc_field_l"], agg["inc_field_d"])
    base_f_wr = _wr(agg["base_field_w"], agg["base_field_l"], agg["base_field_d"])
    mir_inc_wr = _wr(agg["mirror_inc_w"], agg["mirror_inc_l"], agg["mirror_inc_d"])
    mir_base_wr = _wr(agg["mirror_base_w"], agg["mirror_base_l"], agg["mirror_base_d"])

    field_diff = (agg["cand_field_w"] - agg["inc_field_w"]) + 0.5 * (agg["cand_field_d"] - agg["inc_field_d"])
    mirror_diff = agg["mirror_inc_w"] - agg["mirror_inc_l"]
    combined_diff = field_diff + 0.5 * mirror_diff
    promote = bool(combined_diff > 0.0 and field_diff >= -2.0)

    reason = (
        f"field {agg['cand_field_w']}-{agg['cand_field_l']} ({cand_f_wr*100:.1f}%) vs inc "
        f"{agg['inc_field_w']}-{agg['inc_field_l']} ({inc_f_wr*100:.1f}%, diff={field_diff:+.1f}); "
        f"mirror vs inc {agg['mirror_inc_w']}-{agg['mirror_inc_l']} ({mir_inc_wr*100:.1f}%, {_elo_from_wr(mir_inc_wr):+.1f} Elo); "
        f"vs base field {cand_f_wr*100:.1f}% vs {base_f_wr*100:.1f}% ({(cand_f_wr-base_f_wr)*100:+.1f}pp), "
        f"mirror vs base {agg['mirror_base_w']}-{agg['mirror_base_l']} ({_elo_from_wr(mir_base_wr):+.1f} Elo)"
    )

    report = {
        "archetype": archetype,
        "promote": promote,
        "decision_reason": reason,
        "field_games": len(f_items),
        "mirror_games": len(m_items) * 2,
        "cand_field": {"w": agg["cand_field_w"], "l": agg["cand_field_l"], "d": agg["cand_field_d"], "wr": round(cand_f_wr, 4)},
        "inc_field": {"w": agg["inc_field_w"], "l": agg["inc_field_l"], "d": agg["inc_field_d"], "wr": round(inc_f_wr, 4)},
        "base_field": {"w": agg["base_field_w"], "l": agg["base_field_l"], "d": agg["base_field_d"], "wr": round(base_f_wr, 4)},
        "mirror_vs_inc": {
            "w": agg["mirror_inc_w"], "l": agg["mirror_inc_l"], "d": agg["mirror_inc_d"],
            "wr": round(mir_inc_wr, 4), "elo": _elo_from_wr(mir_inc_wr),
        },
        "mirror_vs_base": {
            "w": agg["mirror_base_w"], "l": agg["mirror_base_l"], "d": agg["mirror_base_d"],
            "wr": round(mir_base_wr, 4), "elo": _elo_from_wr(mir_base_wr),
        },
        "field_wr_delta_vs_inc_pp": round((cand_f_wr - inc_f_wr) * 100.0, 2),
        "field_wr_delta_vs_base_pp": round((cand_f_wr - base_f_wr) * 100.0, 2),
        "elapsed_seconds": round(time.time() - t0, 1),
    }
    return promote, report


def _stage_initial_league(
    *,
    base_onnx: Path,
    base_zip: Path,
    seed_league_dir: Optional[Path],
    league_zip_dirs: list[Path],
    dst_league_dir: Path,
    dst_league_zips_dir: Path,
    gpu_only_league: bool = False,
) -> tuple[list[Path], list[Path]]:
    """Populate specialist campaign `live_league/` and `live_league_zips/`.

    When `gpu_only_league=True`, only seed models from `seed_league_dir` that have a
    matching `.zip` checkpoint in `league_zip_dirs` so 100% of opponent games execute
    on GPU eval servers (avoiding slow legacy CPU-only `.onnx` fallbacks).
    """
    dst_league_dir.mkdir(parents=True, exist_ok=True)
    dst_league_zips_dir.mkdir(parents=True, exist_ok=True)

    # Copy base generalist into live_league as `v35_gen10_base`
    base_stem = "v35_gen10_base"
    shutil.copy2(base_onnx, dst_league_dir / f"{base_stem}.onnx")
    shutil.copy2(Path(f"{base_onnx}.meta.json"), dst_league_dir / f"{base_stem}.onnx.meta.json")
    shutil.copy2(base_zip, dst_league_zips_dir / f"{base_stem}.zip")

    def _find_zip(stem: str) -> Optional[Path]:
        for zdir in league_zip_dirs:
            if not zdir.is_dir():
                continue
            cand = zdir / f"{stem}.zip"
            if cand.is_file():
                return cand
        return None

    if seed_league_dir and seed_league_dir.is_dir():
        for p in sorted(seed_league_dir.glob("*.onnx")):
            if not p.is_file() or p.name.endswith(".value.onnx"):
                continue
            meta_p = Path(f"{p}.meta.json")
            if not meta_p.is_file():
                continue
            cand_zip = _find_zip(p.stem)
            if gpu_only_league and cand_zip is None:
                continue
            dst_onnx = dst_league_dir / p.name
            dst_meta = dst_league_dir / meta_p.name
            if not dst_onnx.exists():
                shutil.copy2(p, dst_onnx)
            if not dst_meta.exists():
                shutil.copy2(meta_p, dst_meta)
            if cand_zip is not None:
                dst_zip = dst_league_zips_dir / cand_zip.name
                if not dst_zip.exists():
                    shutil.copy2(cand_zip, dst_zip)

    if gpu_only_league:
        # Remove any legacy CPU-only .onnx files already present in dst_league_dir that lack a .zip companion
        for existing in list(dst_league_dir.glob("*.onnx")):
            if existing.name.endswith(".value.onnx"):
                continue
            if not (dst_league_zips_dir / f"{existing.stem}.zip").is_file():
                existing.unlink(missing_ok=True)
                Path(f"{existing}.meta.json").unlink(missing_ok=True)

    l_files = sorted(
        p for p in dst_league_dir.iterdir()
        if p.is_file() and (p.name.endswith(".onnx") or p.name.endswith(".onnx.meta.json"))
    )
    l_zips = sorted(p for p in dst_league_zips_dir.glob("*.zip") if p.is_file())
    return l_files, l_zips


def _promote_specialist_to_league(
    *,
    slug: str,
    round_idx: int,
    cand_onnx: Path,
    cand_zip: Path,
    league_dir: Path,
    league_zips_dir: Path,
    hosts: list[FleetHost],
) -> tuple[Path, Path, Path]:
    """Install versioned `{slug}_r{r}_spec.*` into league and remove older versions for `slug`."""
    # Remove any older specialist files for this slug locally and on remote hosts
    old_patterns = [f"{slug}_spec.*", f"{slug}_r*_spec.*"]
    for pat in old_patterns:
        for old in list(league_dir.glob(pat)) + list(league_zips_dir.glob(pat)):
            old.unlink(missing_ok=True)
    for h in hosts:
        if not h.is_local:
            h.run_ssh(
                f"rm -f {shlex.quote(h.work_dir)}/live_league/{shlex.quote(slug)}_spec.* "
                f"{shlex.quote(h.work_dir)}/live_league/{shlex.quote(slug)}_r*_spec.* "
                f"{shlex.quote(h.work_dir)}/live_league_zips/{shlex.quote(slug)}_spec.* "
                f"{shlex.quote(h.work_dir)}/live_league_zips/{shlex.quote(slug)}_r*_spec.*",
                check=False,
                timeout=30,
            )

    stem = f"{slug}_r{round_idx}_spec"
    dst_onnx = league_dir / f"{stem}.onnx"
    dst_meta = league_dir / f"{stem}.onnx.meta.json"
    dst_zip = league_zips_dir / f"{stem}.zip"
    shutil.copy2(cand_onnx, dst_onnx)
    shutil.copy2(Path(f"{cand_onnx}.meta.json"), dst_meta)
    shutil.copy2(cand_zip, dst_zip)
    return dst_onnx, dst_meta, dst_zip


def _write_markdown_report(work: Path, progress: dict[str, Any]) -> Path:
    lines = [
        "# v3.5 Lockstep Fleet Specialist League Report",
        "",
        f"- **Base Generalist:** `{progress['base_model']}`",
        f"- **Archetypes ({len(progress['archetypes'])}):** {', '.join(progress['archetypes'])}",
        f"- **Protocol:** `{progress['rounds']}` lockstep rounds × `{progress['games_per_round']}` games (`{progress['sims']}/{progress['worlds']}` MCTS), cumulative distillation + paired CRN promotion gate.",
        f"- **Total Self-Play Games:** `{progress['total_selfplay_games']:,}` | **Est. Self-Play Cloud Cost:** `\\${progress['total_cloud_cost_usd']:.2f}`",
        "",
        "## Final Specialist Summary (vs `v3.5 gen10` Baseline)",
        "",
        "| Archetype | Promoted Round | Base Field WR | Final Field WR | Field Delta | Mirror vs `v3.5 gen10` | Final Heldout CE / MSE |",
        "|---|---:|---:|---:|---:|---:|---:|",
    ]
    for arch in progress["archetypes"]:
        st = progress["specialists"].get(arch, {})
        rounds_data = st.get("rounds", {})
        best_r = st.get("promoted_round", 0)
        # Show promoted round metrics if promoted, else latest completed round
        show_r = str(best_r) if best_r > 0 and str(best_r) in rounds_data else (max(rounds_data.keys(), key=int) if rounds_data else None)
        if show_r and show_r in rounds_data:
            rd = rounds_data[show_r]
            g = rd.get("gate", {})
            d = rd.get("distill_selected", {})
            bf = g.get("base_field", {}).get("wr", 0.0) * 100.0
            cf = g.get("cand_field", {}).get("wr", 0.0) * 100.0
            df = g.get("field_wr_delta_vs_base_pp", 0.0)
            mb = g.get("mirror_vs_base", {})
            mb_str = f"`{mb.get('w',0)}-{mb.get('l',0)}` (`{mb.get('elo',0.0):+.1f} Elo`)"
            ce_str = f"`{d.get('policy_ce', 0.0):.4f}` / `{d.get('value_mse', 0.0):.4f}`"
            pr_str = f"**R{best_r}**" if best_r > 0 else "Base (`gen10`)"
            lines.append(f"| **{arch}** | {pr_str} | `{bf:.1f}%` | `{cf:.1f}%` | **`{df:+.1f}pp`** | {mb_str} | {ce_str} |")
        else:
            lines.append(f"| **{arch}** | — | — | — | — | — | — |")

    lines += [
        "",
        "## Per-Round Progression",
        "",
        "| Round | Archetype | Games | Speed (g/hr) | Cloud Cost | CE (`init→sel`) | MSE (`init→sel`) | Field vs Base | Mirror vs Inc | Promoted? |",
        "|---:|---|---:|---:|---:|---:|---:|---:|---:|:---:|",
    ]
    for r_idx in range(1, progress["rounds"] + 1):
        for arch in progress["archetypes"]:
            rd = progress["specialists"].get(arch, {}).get("rounds", {}).get(str(r_idx))
            if not rd:
                continue
            fl = rd.get("fleet", {})
            di = rd.get("distill_initial", {})
            ds = rd.get("distill_selected", {})
            g = rd.get("gate", {})
            mi = g.get("mirror_vs_inc", {})
            lines.append(
                f"| R{r_idx} | {arch} | {fl.get('total_units', 0)} | {fl.get('fleet_units_per_hr', 0):.0f} | "
                f"\\${fl.get('estimated_cloud_cost_usd', 0):.2f} | "
                f"`{di.get('policy_ce',0):.4f}→{ds.get('policy_ce',0):.4f}` | "
                f"`{di.get('value_mse',0):.4f}→{ds.get('value_mse',0):.4f}` | "
                f"`{g.get('field_wr_delta_vs_base_pp', 0):+.1f}pp` | "
                f"`{mi.get('w',0)}-{mi.get('l',0)}` (`{mi.get('elo',0):+.1f}`) | "
                f"{'YES' if g.get('promote') else 'no'} |"
            )

    out = work / "specialist_report.md"
    out.write_text("\n".join(lines) + "\n", encoding="utf-8")
    return out


def build_parser() -> argparse.ArgumentParser:
    ap = argparse.ArgumentParser(description="Lockstep multi-host fleet specialist league trainer.")
    ap.add_argument("--work-dir", type=Path, default=None)
    ap.add_argument("--base-checkpoint", type=Path, default=None, help="Starting generalist .zip (sibling .onnx & .onnx.meta.json required).")
    ap.add_argument("--decks", type=Path, default=None, help="Source deck pool JSON.")
    ap.add_argument("--heldout-decks", type=Path, default=None, help="Heldout deck pool JSON.")
    ap.add_argument("--gate-worker-json", type=Path, default=None, help=argparse.SUPPRESS)
    ap.add_argument("--gate-worker-out", type=Path, default=None, help=argparse.SUPPRESS)
    ap.add_argument("--seed-league-dir", type=Path, default=None, help="Existing pruned live_league/ directory to seed opponents.")
    ap.add_argument("--gpu-only-league", action="store_true", default=False, help="Drop legacy CPU-only .onnx models from seed league; keep only GPU-batched (.zip) models for ~2x faster self-play.")
    ap.add_argument("--remote-gpu-max-slots", type=int, default=24, help="Hard CUDA-graph resident slot cap on remote RunPod GPU eval servers.")
    ap.add_argument("--local-gpu-max-slots", type=int, default=20, help="Hard CUDA-graph resident slot cap on local GPU eval server.")
    ap.add_argument("--min-batch-slices", type=int, default=4, help="Minimum 4-game slices per host batch to avoid tiny startup-dominated tail trips.")
    ap.add_argument("--fleet-league-zip-dirs", type=Path, nargs="*", default=[])
    ap.add_argument("--extra-shards", type=Path, nargs="*", default=[])
    ap.add_argument("--archetypes", nargs="*", default=None, help="Explicit subset of archetypes to specialize.")
    ap.add_argument("--all-archetypes", action="store_true", default=False, help="Specialize all canonical archetypes in the pool.")
    ap.add_argument("--no-canonicalize-bt27", action="store_true", default=False)

    # Lockstep campaign hyperparameters
    ap.add_argument("--rounds", type=int, default=3)
    ap.add_argument("--games-per-round", type=int, default=400)
    ap.add_argument("--sims", type=int, default=960)
    ap.add_argument("--worlds", type=int, default=6)
    ap.add_argument("--eval-batch-size", type=int, default=8)
    ap.add_argument("--reduced-sims", type=int, default=96)
    ap.add_argument("--cheap-sims", type=int, default=96)
    ap.add_argument("--full-search-fraction", type=float, default=0.35)
    ap.add_argument("--generalist-league-weight", type=float, default=6.0)
    ap.add_argument("--distill-epochs", type=int, default=4)
    ap.add_argument("--distill-lr", type=float, default=2.5e-5)
    ap.add_argument("--seq-batch-size", type=int, default=8)
    ap.add_argument("--q-mix", type=float, default=0.50)
    ap.add_argument("--kl-anchor-coef", type=float, default=0.025)
    ap.add_argument("--gate-field-games", type=int, default=80)
    ap.add_argument("--gate-mirror-pairs", type=int, default=20)
    ap.add_argument("--gate-workers", type=int, default=4)

    # Model architecture (v3.5 4L-wide defaults)
    ap.add_argument("--n-attn-layers", type=int, default=4)
    ap.add_argument("--d-model", type=int, default=192)
    ap.add_argument("--ffn-dim", type=int, default=384)
    ap.add_argument("--n-heads", type=int, default=6)
    ap.add_argument("--lstm-hidden-size", type=int, default=256)
    ap.add_argument("--device", default="cuda")
    ap.add_argument("--seed", type=int, default=4100)

    # Fleet provisioning flags
    ap.add_argument("--fleet-local-gpu-workers", type=int, default=14)
    ap.add_argument("--fleet-local-cli-bin", type=Path, default=Path(r"E:\cargo-target\mlp_lstm_model_distillation\release\digimon-engine-cli.exe"))
    ap.add_argument("--fleet-hetzner", type=str, default=None)
    ap.add_argument("--fleet-hetzner-location", type=str, default="hel1")
    ap.add_argument("--fleet-runpod", type=int, default=0)
    ap.add_argument("--fleet-runpod-min-vcpu", type=int, default=16)
    ap.add_argument("--fleet-runpod-max-price", type=float, default=1.00)
    ap.add_argument("--ssh-key", type=Path, default=Path.home() / ".ssh" / "digimon_deploy")
    ap.add_argument("--fleet-ssh-pub-key", type=Path, default=Path.home() / ".ssh" / "digimon_deploy.pub")
    ap.add_argument("--fleet-prebuilt-linux-cli", type=Path, default=None)
    ap.add_argument("--fleet-prebuilt-linux-wheel", type=Path, default=None)
    ap.add_argument("--fleet-keep-cloud", action="store_true", default=False)
    return ap


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    if args.gate_worker_json is not None:
        task = json.loads(args.gate_worker_json.read_text(encoding="utf-8"))
        out = _gate_worker(task)
        args.gate_worker_out.write_text(json.dumps(out), encoding="utf-8")
        return 0
    for req_name in ("work_dir", "base_checkpoint", "decks", "heldout_decks"):
        if getattr(args, req_name) is None:
            raise SystemExit(f"--{req_name.replace('_', '-')} is required.")
    work = args.work_dir.resolve()
    work.mkdir(parents=True, exist_ok=True)
    stop_sentinel = work / "STOP_AFTER_ROUND"

    base_zip = args.base_checkpoint.resolve()
    base_onnx = base_zip.with_suffix(".onnx")
    base_meta = Path(f"{base_onnx}.meta.json")
    for p in (base_zip, base_onnx, base_meta):
        if not p.is_file():
            raise FileNotFoundError(f"Missing base checkpoint asset: {p}")

    # 1. Build pure-BT27 canonical deck pool
    pools_dir = work / "pools"
    pools_dir.mkdir(parents=True, exist_ok=True)
    if args.no_canonicalize_bt27:
        decks_json = pools_dir / args.decks.name
        shutil.copy2(args.decks, decks_json)
        raw = json.loads(decks_json.read_text(encoding="utf-8"))
        all_archs = sorted({e["name"].split(":sha256:")[0] for e in raw})
    else:
        decks_json = pools_dir / "decks_bt27_pure27.json"
        all_archs = build_pure_bt27_deck_pool(args.decks, decks_json)

    if args.all_archetypes:
        archetypes = list(all_archs)
    elif args.archetypes:
        archetypes = list(args.archetypes)
    else:
        archetypes = list(DEFAULT_STRATIFIED_8)

    missing_archs = [a for a in archetypes if a not in all_archs]
    if missing_archs:
        raise SystemExit(f"Unknown archetypes not in deck pool: {missing_archs}\nAvailable: {all_archs}")

    print(f"[specialists] Target archetypes ({len(archetypes)}): {archetypes}", flush=True)
    extra_dirs = _collect_shard_dirs(list(args.extra_shards))

    # 2. Seed specialist league
    league_dir = work / "live_league"
    league_zips_dir = work / "live_league_zips"
    models_dir = work / "models"
    models_dir.mkdir(parents=True, exist_ok=True)
    league_files, league_zips = _stage_initial_league(
        base_onnx=base_onnx,
        base_zip=base_zip,
        seed_league_dir=args.seed_league_dir,
        league_zip_dirs=list(args.fleet_league_zip_dirs or []),
        dst_league_dir=league_dir,
        dst_league_zips_dir=league_zips_dir,
        gpu_only_league=args.gpu_only_league,
    )
    print(f"[specialists] Staged live_league: {len(league_files)//2} ONNX models ({len(league_zips)} GPU-batched .zip, gpu_only={args.gpu_only_league})", flush=True)
    # Copy base checkpoint into models_dir so round-1 workers always find it
    shutil.copy2(base_onnx, models_dir / base_onnx.name)
    shutil.copy2(base_meta, models_dir / base_meta.name)
    shutil.copy2(base_zip, models_dir / base_zip.name)

    progress_path = work / "progress.json"
    if progress_path.is_file():
        progress = json.loads(progress_path.read_text(encoding="utf-8"))
    else:
        progress = {
            "base_model": str(base_onnx),
            "archetypes": archetypes,
            "rounds": args.rounds,
            "games_per_round": args.games_per_round,
            "sims": args.sims,
            "worlds": args.worlds,
            "total_selfplay_games": 0,
            "total_cloud_cost_usd": 0.0,
            "specialists": {
                a: {
                    "slug": slugify(a),
                    "promoted_round": 0,
                    "active_zip": str(base_zip),
                    "active_onnx": str(base_onnx),
                    "rounds": {},
                }
                for a in archetypes
            },
        }
        progress_path.write_text(json.dumps(progress, indent=2) + "\n", encoding="utf-8")

    with FleetGuard(keep_cloud=args.fleet_keep_cloud) as guard:
        hosts = provision_fleet(
            guard,
            local_gpu_workers=args.fleet_local_gpu_workers,
            local_cli_bin=args.fleet_local_cli_bin,
            local_work_dir=work / "_fleet_local",
            hetzner_spec=args.fleet_hetzner,
            hetzner_location=args.fleet_hetzner_location,
            runpod_count=args.fleet_runpod,
            runpod_min_vcpu=args.fleet_runpod_min_vcpu,
            runpod_max_price=args.fleet_runpod_max_price,
            ssh_key_path=args.ssh_key,
            ssh_pub_key_path=args.fleet_ssh_pub_key,
            run_tag="spec",
        )
        if not hosts:
            raise SystemExit("No fleet hosts enabled.")

        bootstrap_fleet_hosts(
            hosts,
            prebuilt_linux_cli=args.fleet_prebuilt_linux_cli,
            prebuilt_linux_wheel=args.fleet_prebuilt_linux_wheel,
        )

        # Sync pools, base model, all currently active specialist models (for clean resume), and initial league once
        init_model_sync = [models_dir / base_onnx.name, models_dir / base_meta.name, models_dir / base_zip.name]
        for st in progress["specialists"].values():
            for p_str in (st.get("active_onnx"), st.get("active_zip")):
                if p_str:
                    p = Path(p_str)
                    if p.is_file():
                        init_model_sync.append(p)
                        mp = Path(f"{p}.meta.json")
                        if mp.is_file():
                            init_model_sync.append(mp)
        init_model_sync = list(dict.fromkeys(p.resolve() for p in init_model_sync if p.is_file()))
        sync_files_to_fleet(hosts, [decks_json, args.heldout_decks.resolve()], "pools")
        sync_files_to_fleet(hosts, init_model_sync, "models")
        sync_files_to_fleet(hosts, league_files, "live_league")
        if league_zips:
            sync_files_to_fleet(hosts, league_zips, "live_league_zips")

        buckets_str = f"{args.worlds},{args.worlds*2},{args.worlds*3},{args.worlds*4},{args.worlds*6},{args.worlds*8},64,96,128,192"
        remote_gpu_hosts = [h for h in hosts if not h.is_local and h.use_gpu_server]
        if remote_gpu_hosts:
            dropped_ids: set[str] = set()
            with concurrent.futures.ThreadPoolExecutor(max_workers=len(remote_gpu_hosts)) as ex:
                fut_map = {
                    ex.submit(
                        start_remote_gpu_server,
                        h,
                        model_dirs=[f"{h.work_dir}/models", f"{h.work_dir}/live_league_zips"],
                        preload=[f"{h.work_dir}/models/{base_onnx.name}"],
                        buckets=buckets_str,
                        max_slots=args.remote_gpu_max_slots,
                    ): h
                    for h in remote_gpu_hosts
                }
                for f, h in fut_map.items():
                    try:
                        f.result()
                    except Exception as exc:
                        print(f"[fleet] WARNING: dropping unhealthy GPU host {h.id} ({exc}); continuing with healthy fleet.", flush=True)
                        guard.terminate_host(h)
                        dropped_ids.add(h.id)
            if dropped_ids:
                hosts = [h for h in hosts if h.id not in dropped_ids]
                if not hosts:
                    raise SystemExit("All fleet hosts failed during GPU eval server startup.")

        local_gpu_hosts = [h for h in hosts if h.is_local and h.use_gpu_server]
        if local_gpu_hosts:
            guard.local_gpu = LocalGpuServerHandle(
                port=local_gpu_hosts[0].gpu_port,
                dtype=local_gpu_hosts[0].gpu_dtype,
                buckets=buckets_str,
                model_dirs=[models_dir, league_zips_dir],
                max_slots=args.local_gpu_max_slots,
            )

        lr_schedule = [args.distill_lr, args.distill_lr * 0.80, args.distill_lr * 0.60]

        for r_idx in range(1, args.rounds + 1):
            print(f"\n==================== [FLEET SPECIALISTS] LOCKSTEP ROUND {r_idx}/{args.rounds} ====================", flush=True)
            round_promotions: list[tuple[str, Path, Path]] = []

            for a_idx, arch in enumerate(archetypes):
                st = progress["specialists"][arch]
                sl = st["slug"]
                if str(r_idx) in st["rounds"]:
                    # On resume mid-round, ensure already-promoted winners from this round enter the lockstep barrier
                    if st.get("promoted_round") == r_idx and not (league_dir / f"{sl}_r{r_idx}_spec.onnx").is_file():
                        round_promotions.append((sl, Path(st["active_onnx"]), Path(st["active_zip"])))
                    print(f"[R{r_idx}:{arch}] Already complete, skipping.", flush=True)
                    continue

                cur_zip = Path(st["active_zip"])
                cur_onnx = Path(st["active_onnx"])
                # Ensure active model is in models_dir & synced on remote hosts
                if cur_onnx.parent != models_dir:
                    shutil.copy2(cur_onnx, models_dir / cur_onnx.name)
                    shutil.copy2(Path(f"{cur_onnx}.meta.json"), models_dir / f"{cur_onnx.name}.meta.json")
                    shutil.copy2(cur_zip, models_dir / cur_zip.name)
                    cur_onnx = models_dir / cur_onnx.name
                    cur_zip = models_dir / cur_zip.name

                is_same_as_base = (cur_onnx.resolve() == (models_dir / base_onnx.name).resolve())
                # Round 1 (cur == base): 40% selfplay (base vs base on 26 other decks) + 60% league.
                # Rounds 2+ (cur != base): 0% selfplay so base generalist & promoted specialists pilot all opponent decks!
                sp_prob = 0.40 if is_same_as_base else 0.0

                spec_round_dir = work / "specialists" / sl / f"r{r_idx}"
                shards_dir = spec_round_dir / "shards"
                shards_dir.mkdir(parents=True, exist_ok=True)

                chunk_games = 4
                n_chunks = max(1, (args.games_per_round + chunk_games - 1) // chunk_games)
                existing_ids = {p.name for p in shards_dir.glob("proc*")}
                pending_chunk_ids = [ci for ci in range(n_chunks) if f"proc{ci * chunk_games:08d}" not in existing_ids]

                print(f"\n--- [R{r_idx}/{args.rounds} | {a_idx+1}/{len(archetypes)}] {arch} (init={cur_onnx.name}, sp_prob={sp_prob:.2f}) ---", flush=True)

                sp_report_dict: dict[str, Any] = {}
                if pending_chunk_ids:
                    if guard.local_gpu is not None:
                        guard.local_gpu.start(preload_override=[cur_onnx])

                    def _exec_spec_batch(host: FleetHost, chunk_ids: list[int]) -> list[int]:
                        first_ci = chunk_ids[0]
                        batch_games = len(chunk_ids) * chunk_games
                        batch_seed = args.seed + r_idx * 1_000_000 + a_idx * 20_000 + first_ci * 997
                        sub_name = f"sp_{sl}_r{r_idx}_b{first_ci:04d}"
                        tar_name = f"{sub_name}.tar.gz"

                        if host.is_local:
                            env = os.environ.copy()
                            env["PYTHONPATH"] = str(_REPO_CODE)
                            cmd = [
                                sys.executable, "-u", str(_REPO_CODE / "tools" / "run_remote_selfplay_gen.py"),
                                "--work-dir", str(work),
                                "--gen", str(r_idx),
                                "--seed", str(batch_seed),
                                "--decks-json", str(decks_json),
                                "--heldout-decks-json", str(args.heldout_decks),
                                "--cli-bin", host.cli_bin,
                                "--cards-json", host.cards_json,
                                "--model-onnx", str(cur_onnx),
                                "--league-dir", str(league_dir),
                                "--learner-decks", arch,
                                "--no-v3-history",
                                "--games", str(batch_games),
                                "--workers", str(host.workers),
                                "--sims", str(args.sims),
                                "--worlds", str(args.worlds),
                                "--eval-batch-size", str(args.eval_batch_size),
                                "--reduced-sims", str(args.reduced_sims),
                                "--cheap-sims", str(args.cheap_sims),
                                "--full-search-fraction", str(args.full_search_fraction),
                                "--full-search-strategic-phases",
                                "--selfplay-prob", str(sp_prob),
                                "--legacy-share", "1.0",
                                "--generalist-league-weight", str(args.generalist_league_weight),
                                "--d-model", str(args.d_model),
                                "--ffn-dim", str(args.ffn_dim),
                                "--n-heads", str(args.n_heads),
                                "--n-attn-layers", str(args.n_attn_layers),
                                "--lstm-hidden-size", str(args.lstm_hidden_size),
                                "--out-subdir", sub_name,
                                "--no-tar",
                            ]
                            if host.use_gpu_server:
                                cmd += ["--eval-server", f"127.0.0.1:{host.gpu_port}"]
                            res = subprocess.run(cmd, env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True)
                            if res.returncode != 0:
                                raise RuntimeError(f"local spec selfplay failed:\n{res.stderr[-800:] or res.stdout[-800:]}")
                            src_shards = sorted((work / sub_name / "shards").glob("proc*"))
                            for ci, sp in zip(chunk_ids, src_shards):
                                dst = shards_dir / f"proc{ci * chunk_games:08d}"
                                if dst.exists():
                                    shutil.rmtree(dst)
                                shutil.move(str(sp), str(dst))
                            shutil.rmtree(work / sub_name, ignore_errors=True)
                            return list(chunk_ids)

                        # Remote Linux host (Hetzner CPU or RunPod GPU)
                        parts = [
                            "python3", "-u", f"{host.repo_dir}/code/tools/run_remote_selfplay_gen.py",
                            "--work-dir", host.work_dir,
                            "--gen", str(r_idx),
                            "--seed", str(batch_seed),
                            "--decks-json", f"{host.work_dir}/pools/{decks_json.name}",
                            "--heldout-decks-json", f"{host.work_dir}/pools/{args.heldout_decks.name}",
                            "--cli-bin", host.cli_bin,
                            "--cards-json", host.cards_json,
                            "--model-onnx", f"{host.work_dir}/models/{cur_onnx.name}",
                            "--league-dir", f"{host.work_dir}/live_league",
                            "--learner-decks", arch,
                            "--no-v3-history",
                            "--games", str(batch_games),
                            "--workers", str(host.workers),
                            "--sims", str(args.sims),
                            "--worlds", str(args.worlds),
                            "--eval-batch-size", str(args.eval_batch_size),
                            "--reduced-sims", str(args.reduced_sims),
                            "--cheap-sims", str(args.cheap_sims),
                            "--full-search-fraction", str(args.full_search_fraction),
                            "--full-search-strategic-phases",
                            "--selfplay-prob", str(sp_prob),
                            "--legacy-share", "1.0",
                            "--generalist-league-weight", str(args.generalist_league_weight),
                            "--d-model", str(args.d_model),
                            "--ffn-dim", str(args.ffn_dim),
                            "--n-heads", str(args.n_heads),
                            "--n-attn-layers", str(args.n_attn_layers),
                            "--lstm-hidden-size", str(args.lstm_hidden_size),
                            "--out-subdir", sub_name,
                            "--tar-name", tar_name,
                        ]
                        if host.use_gpu_server:
                            parts += ["--eval-server", f"127.0.0.1:{host.gpu_port}"]
                        rcmd = f"PYTHONPATH={shlex.quote(host.repo_dir + '/code')} " + " ".join(shlex.quote(p) for p in parts)
                        res = host.run_ssh(rcmd, check=False, timeout=2400)
                        if res.returncode != 0:
                            raise RuntimeError(f"remote spec selfplay rc={res.returncode}: {res.stderr[-800:] or res.stdout[-800:]}")

                        with tempfile.TemporaryDirectory(prefix=f"fl_{sub_name}_") as td:
                            local_tar = Path(td) / tar_name
                            host.download_file(f"{host.work_dir}/{tar_name}", local_tar)
                            host.run_ssh(
                                f"rm -rf {shlex.quote(host.work_dir + '/' + sub_name)} {shlex.quote(host.work_dir + '/' + tar_name)}",
                                check=False,
                                timeout=60,
                            )
                            with tarfile.open(local_tar, "r:gz") as tf:
                                tf.extractall(path=Path(td))
                            src_shards = sorted((Path(td) / sub_name / "shards").glob("proc*"))
                            for ci, sp in zip(chunk_ids, src_shards):
                                dst = shards_dir / f"proc{ci * chunk_games:08d}"
                                if dst.exists():
                                    shutil.rmtree(dst)
                                shutil.move(str(sp), str(dst))
                        return list(chunk_ids)

                    sp_report = run_work_queue(
                        hosts,
                        pending_chunk_ids,
                        _exec_spec_batch,
                        item_units_fn=lambda _ci: chunk_games,
                        host_batch_size_fn=lambda h: max(4, min(h.workers, 24)),
                        min_batch_items=args.min_batch_slices,
                        max_host_failures=2,
                        max_item_retries=3,
                        log_interval_s=20.0,
                        unit_label="games",
                    )
                    sp_report_dict = sp_report.to_dict()
                    (spec_round_dir / "fleet_selfplay_stats.json").write_text(
                        json.dumps(sp_report_dict, indent=2) + "\n", encoding="utf-8"
                    )
                    progress["total_selfplay_games"] += int(sp_report.total_units)
                    progress["total_cloud_cost_usd"] = round(
                        progress["total_cloud_cost_usd"] + float(sp_report.estimated_cloud_cost_usd), 3
                    )
                    print(
                        f"[R{r_idx}:{arch}:fleet] {sp_report.total_units} games in {sp_report.elapsed_seconds:.1f}s "
                        f"({sp_report.fleet_units_per_hr:.0f} g/hr, est cloud ${sp_report.estimated_cloud_cost_usd:.2f})",
                        flush=True,
                    )

                # Stop local GPU eval server before local RTX 4070 distillation
                if guard.local_gpu is not None:
                    guard.local_gpu.stop()

                # Cumulative shards across rounds 1..r_idx for this archetype
                cum_procs: list[Path] = []
                for rw in range(1, r_idx + 1):
                    cum_procs.extend(sorted((work / "specialists" / sl / f"r{rw}" / "shards").glob("proc*")))

                cand_zip = models_dir / f"{sl}_r{r_idx}.zip"
                cand_onnx = models_dir / f"{sl}_r{r_idx}.onnx"
                lr_cur = lr_schedule[min(r_idx - 1, len(lr_schedule) - 1)]

                t_d0 = time.time()
                distill_sum = distill_lstm(
                    shard_dirs=cum_procs,
                    out=cand_zip,
                    export_onnx=cand_onnx,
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
                    lr=lr_cur,
                    cosine_lr=True,
                    weight_decay=3e-4,
                    value_label_smoothing=0.05,
                    consistency_coef=0.25,
                    q_mix=args.q_mix,
                    kl_anchor_coef=args.kl_anchor_coef,
                    holdout_fraction=0.12,
                    extra_shards=extra_dirs or None,
                    max_extra_shard_share=0.12,
                    device=args.device,
                    seed=args.seed + r_idx * 100 + a_idx,
                )
                tag_specialist_meta(cand_onnx, arch)
                distill_sec = round(time.time() - t_d0, 1)
                gc.collect()
                if torch.cuda.is_available():
                    torch.cuda.empty_cache()

                # Fast local paired CRN promotion gate
                promote, gate = evaluate_specialist_crn_gate(
                    archetype=arch,
                    cand_onnx=cand_onnx,
                    inc_onnx=cur_onnx,
                    base_onnx=models_dir / base_onnx.name,
                    decks_json=decks_json,
                    field_games=args.gate_field_games,
                    mirror_pairs=args.gate_mirror_pairs,
                    seed=args.seed + 70_000 + r_idx * 1000 + a_idx * 50,
                    workers=args.gate_workers,
                )
                print(
                    f"[R{r_idx}:{arch}:gate] promote={promote} ({gate['decision_reason']}) [{gate['elapsed_seconds']}s]",
                    flush=True,
                )

                if promote:
                    round_promotions.append((sl, cand_onnx, cand_zip))
                    st["promoted_round"] = r_idx
                    st["active_zip"] = str(cand_zip)
                    st["active_onnx"] = str(cand_onnx)

                sel = distill_sum.get("selection", {})
                st["rounds"][str(r_idx)] = {
                    "distill_seconds": distill_sec,
                    "lr": lr_cur,
                    "distill_initial": sel.get("initial", {}),
                    "distill_selected": sel.get("selected", {}),
                    "best_epoch": sel.get("best_epoch"),
                    "fleet": sp_report_dict,
                    "gate": gate,
                    "cand_onnx": str(cand_onnx),
                    "cand_zip": str(cand_zip),
                }
                progress_path.write_text(json.dumps(progress, indent=2) + "\n", encoding="utf-8")
                _write_markdown_report(work, progress)

            # Lockstep barrier: promote all Round r_idx winners into live_league together & sync to fleet
            if round_promotions:
                round_promoted_league: list[Path] = []
                round_promoted_zips: list[Path] = []
                round_active_models: list[Path] = []
                for sl_p, p_onnx, p_zip in round_promotions:
                    l_onnx, l_meta, l_zip = _promote_specialist_to_league(
                        slug=sl_p,
                        round_idx=r_idx,
                        cand_onnx=p_onnx,
                        cand_zip=p_zip,
                        league_dir=league_dir,
                        league_zips_dir=league_zips_dir,
                        hosts=hosts,
                    )
                    round_promoted_league.extend([l_onnx, l_meta])
                    round_promoted_zips.append(l_zip)
                    round_active_models.extend([p_onnx, Path(f"{p_onnx}.meta.json"), p_zip])
                if r_idx < args.rounds:
                    sync_files_to_fleet(hosts, round_active_models, "models")
                    sync_files_to_fleet(hosts, round_promoted_league, "live_league")
                    sync_files_to_fleet(hosts, round_promoted_zips, "live_league_zips")

            if stop_sentinel.is_file():
                print(f"[specialists] Found {stop_sentinel.name} after Round {r_idx}; stopping cleanly.", flush=True)
                break

    report_path = _write_markdown_report(work, progress)
    print(f"\n[specialists] Done! Report saved to {report_path}", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
