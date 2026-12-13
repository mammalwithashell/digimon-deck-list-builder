"""Reusable deep-search high-N MCTS archetype matchup matrix runner (local + Hetzner + RunPod fleet).

Features:
- Unites local RTX 4070 (`gpu_eval_server.py`), Hetzner dedicated CPU nodes (`hcloud`),
  and RunPod high-vCPU GPU pods behind a dynamic work-stealing fleet coordinator.
- Append-only resumable `pairs.jsonl`: top up any matrix from `4g` -> `12g` -> `20g` -> `40g`
  per pair with zero wasted games and deterministic non-overlapping paired play/draw seeds.
- Automatic dark-mode heatmap PNG, Meta Tier List with Wilson 95% confidence intervals,
  delta vs any `--compare-json` baseline matrix, and full pairwise record table.

Usage (local RTX 4070 smoke test):
    PYTHONPATH=code python -u code/tools/run_matchup_matrix.py \\
      --model E:/digimon-runs/v3.5-4l-test/models/v34_gen10.onnx \\
      --decks E:/digimon-runs/v3.4-3l-deep/pools/decks_bt27_exact_mirage.json \\
      --sims 160 --worlds 4 --reduced-sims 32 --games-per-pair 4 \\
      --local-gpu-workers 14 --out-dir E:/digimon-runs/v3.5-4l-test/matrix_smoke

Usage (mixed fleet deep-search high-N):
    PYTHONPATH=code python -u code/tools/run_matchup_matrix.py \\
      --model E:/digimon-runs/v3.5-4l-test/models/v34_gen10.onnx \\
      --decks E:/digimon-runs/v3.4-3l-deep/pools/decks_bt27_exact_mirage.json \\
      --sims 640 --worlds 6 --reduced-sims 64 --games-per-pair 20 \\
      --local-gpu-workers 14 --hetzner ccx63:1 --runpod 2 \\
      --out-dir E:/digimon-runs/v3.5-4l-test/matrix_640x6_20g
"""

from __future__ import annotations

import argparse
import concurrent.futures
import hashlib
import json
import math
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
from collections import defaultdict
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple

CODE_ROOT = Path(__file__).resolve().parents[1]
if str(CODE_ROOT) not in sys.path:
    sys.path.insert(0, str(CODE_ROOT))

from tools.fleet_coordinator import (
    bootstrap_fleet_hosts,
    run_work_queue,
    sync_files_to_fleet,
)
from tools.fleet_hosts import (
    FleetGuard,
    FleetHost,
    LocalGpuServerHandle,
    provision_fleet,
    start_remote_gpu_server,
)

BT27_ARCHS = {"Chronicle", "Examon", "Glowing Dawn", "Jesmon", "MirageGaogamon", "Rose Rave", "Virus Busters"}

SHORT_NAMES = {
    "TS Mervamon": "Merva",
    "Toho Braves": "Toho",
    "Royal Knights": "RK",
    "Metal Empire": "MEmp",
    "SW": "SW",
    "Examon": "Exam*",
    "Gallantmon": "Gall",
    "TS Plutomon": "Pluto",
    "TS Gear Forest": "GearF",
    "Virus Busters": "VB*",
    "Medusamon": "Medu",
    "ShineGreymon Data Squad": "Shine",
    "TS Jupitermon": "Jupit",
    "Adventure Omni": "AdvOm",
    "Dynasmon": "Dynas",
    "Jesmon": "Jes*",
    "Rose Rave": "RoseR*",
    "Three Musketeers": "3Musk",
    "Chronomon": "ChrnM",
    "Imperialdramon (UG)": "ImpUG",
    "Chronicle": "Chron*",
    "TS Vulcanusmon": "Vulc",
    "Glowing Dawn": "GDawn*",
    "UlforceVeedramon": "Ulf",
    "MirageGaogamon": "Mirag*",
    "Light Hybrid": "LHyb",
    "Galacticmon": "Galac",
}


def _sha256(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def wilson_ci_95(wins: float, total: int, z: float = 1.96) -> Tuple[float, float]:
    """Return 95% Wilson score confidence interval (lo, hi) in [0, 1]."""
    if total <= 0:
        return 0.0, 1.0
    p = max(0.0, min(1.0, wins / total))
    denom = 1.0 + (z * z) / total
    center = (p + (z * z) / (2.0 * total)) / denom
    margin = (z * math.sqrt((p * (1.0 - p) + (z * z) / (4.0 * total)) / total)) / denom
    return max(0.0, center - margin), min(1.0, center + margin)


@dataclass(frozen=True)
class PairSlice:
    pair_idx: int
    arch_a: str
    arch_b: str
    slice_idx: int
    games: int
    seed: int

    @property
    def key(self) -> Tuple[str, str, int]:
        return (self.arch_a, self.arch_b, self.slice_idx)


@dataclass
class SliceResult:
    pair_idx: int
    arch_a: str
    arch_b: str
    slice_idx: int
    games: int
    seed: int
    wins_a: int
    wins_b: int
    draws: int
    truncated: int
    host_id: str = ""
    elapsed_s: float = 0.0


def load_decks_grouped(decks_path: Path, max_archetypes: Optional[int] = None) -> Dict[str, List[Dict[str, Any]]]:
    raw = json.loads(decks_path.read_text(encoding="utf-8"))
    if isinstance(raw, dict):
        raw = raw.get("decks", list(raw.values()))
    by_arch: Dict[str, List[Dict[str, Any]]] = defaultdict(list)
    for idx, d in enumerate(raw):
        arch = d["name"].split(":")[0]
        by_arch[arch].append({"name": f"{arch}:sha256:{idx:04d}", "cards": d["cards"]})
    archs = sorted(by_arch.keys())
    if max_archetypes is not None and max_archetypes > 0:
        archs = archs[:max_archetypes]
    return {a: by_arch[a] for a in archs}


def discover_specialist_map(league_dir: Path) -> Dict[str, Path]:
    """Scan `<league_dir>/*_spec.onnx` and map `specialist_archetype -> onnx_path`."""
    mapping: Dict[str, Path] = {}
    if not league_dir.is_dir():
        return mapping
    for p in sorted(league_dir.glob("*.onnx")):
        if not p.is_file() or p.name.endswith(".value.onnx"):
            continue
        meta_p = Path(f"{p}.meta.json")
        if not meta_p.is_file():
            continue
        meta = json.loads(meta_p.read_text(encoding="utf-8"))
        arch = meta.get("specialist_archetype")
        if isinstance(arch, str) and arch.strip():
            mapping[arch.strip()] = p.resolve()
    return mapping


def plan_missing_slices(
    archs: Sequence[str],
    *,
    games_per_pair: int,
    games_per_slice: int,
    base_seed: int,
    completed_keys: set[Tuple[str, str, int]],
    row_archetypes: Optional[Sequence[str]] = None,
) -> List[PairSlice]:
    """Deterministically plan all `(a, b, slice_idx)` work slices not yet in `completed_keys`.

    When `row_archetypes` is provided, only unordered pairs `(a, b)` where at least one
    archetype belongs to `row_archetypes` are planned (supporting rectangular `R × N`
    matrices such as 8 Wave-1 Specialists vs the full 27-archetype field).
    """
    if games_per_pair <= 0 or games_per_pair % 2 != 0:
        raise ValueError(f"--games-per-pair must be a positive even integer (got {games_per_pair})")
    if games_per_slice <= 0 or games_per_slice % 2 != 0:
        raise ValueError(f"--games-per-slice must be a positive even integer (got {games_per_slice})")

    row_set = set(row_archetypes) if row_archetypes else None
    slices: List[PairSlice] = []
    pair_idx = 0
    for i in range(len(archs)):
        for j in range(i + 1, len(archs)):
            a, b = archs[i], archs[j]
            if row_set is not None and a not in row_set and b not in row_set:
                pair_idx += 1
                continue
            rem = games_per_pair
            s_idx = 0
            while rem > 0:
                g_here = min(games_per_slice, rem)
                if (a, b, s_idx) not in completed_keys:
                    # Distinct deterministic seed per (pair, slice) so topping up 4g->12g->20g never repeats deals.
                    seed = base_seed + pair_idx * 997 + s_idx * 100_003
                    slices.append(PairSlice(pair_idx, a, b, s_idx, g_here, seed))
                rem -= g_here
                s_idx += 1
            pair_idx += 1
    return slices


def load_completed_jsonl(jsonl_path: Path) -> List[SliceResult]:
    if not jsonl_path.is_file():
        return []
    out: List[SliceResult] = []
    seen: set[Tuple[str, str, int]] = set()
    for line in jsonl_path.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if not line:
            continue
        row = json.loads(line)
        key = (row["arch_a"], row["arch_b"], int(row["slice_idx"]))
        if key in seen:
            continue
        seen.add(key)
        out.append(SliceResult(**row))
    return out


# ---------------------------------------------------------------------------
# Worker-side execution (invoked locally OR over SSH on remote hosts)
# ---------------------------------------------------------------------------

def execute_slices_locally(
    *,
    cli_bin: Path,
    cards_json: Path,
    decks_json: Path,
    model_onnx: Path,
    dummy_onnx: Path,
    slices: Sequence[PairSlice],
    sims: int,
    worlds: int,
    reduced_sims: int,
    decision_cap: int,
    workers: int,
    eval_server_addr: Optional[str],
    host_id: str,
    specialist_map: Optional[Dict[str, Path]] = None,
) -> List[SliceResult]:
    """Run a batch of `PairSlice` items using `workers` parallel `digimon-engine-cli` processes."""
    by_arch = load_decks_grouped(decks_json)
    spec_map: Dict[str, Path] = {k: Path(v) for k, v in (specialist_map or {}).items()}
    sha_cache: Dict[Path, Tuple[str, str, str]] = {}

    def _hashes(p: Path) -> Tuple[str, str, str]:
        rp = p.resolve()
        if rp not in sha_cache:
            meta_p = Path(f"{rp}.meta.json")
            prof = "standard_v3"
            if meta_p.is_file():
                try:
                    m_obj = json.loads(meta_p.read_text(encoding="utf-8"))
                    if isinstance(m_obj.get("observation_profile"), str) and m_obj["observation_profile"].strip():
                        prof = m_obj["observation_profile"].strip()
                except Exception:
                    pass
            sha_cache[rp] = (_sha256(rp), _sha256(meta_p), prof)
        return sha_cache[rp]

    dummy_sha, dummy_meta_sha, dummy_prof = _hashes(dummy_onnx)
    work = Path(tempfile.mkdtemp(prefix="digimon_mat_"))

    def _run_one(sl: PairSlice) -> SliceResult:
        t0 = time.perf_counter()
        sdir = work / f"p{sl.pair_idx:03d}_s{sl.slice_idx:02d}"
        sdir.mkdir(parents=True, exist_ok=True)
        pair_decks = sdir / "decks.json"
        pair_decks.write_text(json.dumps(by_arch[sl.arch_a] + by_arch[sl.arch_b]), encoding="utf-8")

        model_a = spec_map.get(sl.arch_a, model_onnx)
        model_b = spec_map.get(sl.arch_b, model_onnx)
        sha_a, _, prof_a = _hashes(model_a)
        sha_b, meta_sha_b, prof_b = _hashes(model_b)

        opp_path = sdir / "opp.json"
        if sha_a == sha_b:
            opp_payload = {
                "schema": "search-opponent-pool-v1",
                "selfplay_probability": 1.0,
                "learner_decks": [sl.arch_a],
                "opponents": [
                    {
                        "id": "dummy_unused",
                        "path": str(dummy_onnx),
                        "sha256": dummy_sha,
                        "metadata_sha256": dummy_meta_sha,
                        "weight": 1.0,
                        "mode": "search",
                        "observation_profile": dummy_prof,
                    }
                ],
            }
        else:
            opp_payload = {
                "schema": "search-opponent-pool-v1",
                "selfplay_probability": 0.0,
                "learner_decks": [sl.arch_a],
                "opponents": [
                    {
                        "id": f"opp_{sl.pair_idx}",
                        "path": str(model_b),
                        "sha256": sha_b,
                        "metadata_sha256": meta_sha_b,
                        "weight": 1.0,
                        "mode": "search",
                        "observation_profile": prof_b,
                    }
                ],
            }
        opp_path.write_text(json.dumps(opp_payload), encoding="utf-8")
        env = os.environ.copy()
        if eval_server_addr:
            env["DIGIMON_EVAL_SERVER"] = eval_server_addr
        else:
            env.pop("DIGIMON_EVAL_SERVER", None)

        cmd = [
            str(cli_bin),
            "selfplay",
            "--cards-json", str(cards_json),
            "--decks", str(pair_decks),
            "--tensor-profile", prof_a,
            "--model", str(model_a),
            "--opponent-pool", str(opp_path),
            "--games", str(sl.games),
            "--game-start", str(sl.slice_idx * sl.games),
            "--sims", str(sims),
            "--worlds", str(worlds),
            "--eval-batch-size", str(worlds),
            "--reduced-sims", str(reduced_sims),
            "--full-search-strategic-phases",
            "--temperature-decisions", "0",
            "--root-noise-epsilon", "0.0",
            "--decision-cap", str(decision_cap),
            "--seed", str(sl.seed),
            "--out", str(sdir / "out"),
        ]
        res = subprocess.run(cmd, env=env, capture_output=True, text=True)
        if res.returncode != 0:
            raise RuntimeError(f"slice {sl.arch_a} vs {sl.arch_b} #{sl.slice_idx} failed:\n{res.stderr[-800:]}")
        mf = json.loads((sdir / "out" / "manifest.json").read_text(encoding="utf-8"))
        aw = bw = dr = tr = 0
        for g in mf.get("opponent_games", []):
            ls = g.get("learner_seat")
            w = g.get("winner")
            if g.get("truncated"):
                tr += 1
            if w is None or ls is None:
                dr += 1
            elif w == ls:
                aw += 1
            else:
                bw += 1
        shutil.rmtree(sdir, ignore_errors=True)
        return SliceResult(
            pair_idx=sl.pair_idx,
            arch_a=sl.arch_a,
            arch_b=sl.arch_b,
            slice_idx=sl.slice_idx,
            games=sl.games,
            seed=sl.seed,
            wins_a=aw,
            wins_b=bw,
            draws=dr,
            truncated=tr,
            host_id=host_id,
            elapsed_s=round(time.perf_counter() - t0, 2),
        )

    try:
        with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, workers)) as ex:
            return list(ex.map(_run_one, slices))
    finally:
        shutil.rmtree(work, ignore_errors=True)


# ---------------------------------------------------------------------------
# Aggregation + Heatmap PNG + Markdown Report Builder
# ---------------------------------------------------------------------------

def build_matrix_outputs(
    *,
    archs: Sequence[str],
    results: Sequence[SliceResult],
    out_dir: Path,
    model_label: str,
    sims: int,
    worlds: int,
    reduced_sims: int,
    games_per_pair: int,
    fleet_report_dict: Optional[Dict[str, Any]] = None,
    compare_json: Optional[Path] = None,
    compare_label: str = "baseline",
    row_archetypes: Optional[Sequence[str]] = None,
    specialist_archetypes: Optional[Sequence[str]] = None,
) -> Tuple[Path, Path, Path]:
    """Aggregate `SliceResult`s into `matrix.json`, `heatmap.png`, and `report.md`."""
    import matplotlib

    matplotlib.use("Agg")
    import matplotlib.pyplot as plt
    import numpy as np

    out_dir.mkdir(parents=True, exist_ok=True)
    matrix: Dict[str, Dict[str, Dict[str, int]]] = {a: {} for a in archs}
    totals: Dict[str, List[int]] = {a: [0, 0, 0] for a in archs}
    total_trunc = 0
    total_games = 0

    for a in archs:
        for b in archs:
            if a != b:
                matrix[a][b] = {"w": 0, "l": 0, "d": 0}

    for r in results:
        if r.arch_a not in matrix or r.arch_b not in matrix:
            continue
        matrix[r.arch_a][r.arch_b]["w"] += r.wins_a
        matrix[r.arch_a][r.arch_b]["l"] += r.wins_b
        matrix[r.arch_a][r.arch_b]["d"] += r.draws
        matrix[r.arch_b][r.arch_a]["w"] += r.wins_b
        matrix[r.arch_b][r.arch_a]["l"] += r.wins_a
        matrix[r.arch_b][r.arch_a]["d"] += r.draws
        totals[r.arch_a][0] += r.wins_a
        totals[r.arch_a][1] += r.wins_b
        totals[r.arch_a][2] += r.draws
        totals[r.arch_b][0] += r.wins_b
        totals[r.arch_b][1] += r.wins_a
        totals[r.arch_b][2] += r.draws
        total_trunc += r.truncated
        total_games += r.wins_a + r.wins_b + r.draws

    spec_set = set(specialist_archetypes or [])
    row_target = list(row_archetypes) if row_archetypes else list(archs)
    is_rect = bool(row_archetypes) and len(row_target) < len(archs)

    ranking = []
    for a in row_target:
        w, l, d = totals[a]
        g = w + l + d
        eff_w = w + 0.5 * d
        wr = eff_w / max(1, g)
        ci_lo, ci_hi = wilson_ci_95(eff_w, g)
        ranking.append(
            {
                "archetype": a,
                "specialist": a in spec_set,
                "wins": w,
                "losses": l,
                "draws": d,
                "games": g,
                "win_rate": round(wr, 4),
                "ci95_low": round(ci_lo, 4),
                "ci95_high": round(ci_hi, 4),
            }
        )
    ranking.sort(key=lambda r: (-r["win_rate"], -r["wins"], r["archetype"]))

    json_path = out_dir / "matrix.json"
    payload = {
        "model": model_label,
        "sims": sims,
        "worlds": worlds,
        "reduced_sims": reduced_sims,
        "games_per_pair": games_per_pair,
        "total_games": total_games,
        "truncated_games": total_trunc,
        "row_archetypes": row_target,
        "specialist_archetypes": sorted(spec_set),
        "fleet": fleet_report_dict or {},
        "ranking": ranking,
        "matrix": matrix,
    }
    json_path.write_text(json.dumps(payload, indent=2), encoding="utf-8")

    # Compare baseline if provided
    cmp_by_arch: Dict[str, Tuple[int, float]] = {}
    if compare_json is not None and compare_json.is_file():
        cmp_raw = json.loads(compare_json.read_text(encoding="utf-8"))
        for idx, r in enumerate(cmp_raw.get("ranking", []), 1):
            cmp_by_arch[r["archetype"]] = (idx, float(r["win_rate"]))

    # Render crisp dark-mode heatmap PNG (supports both square N×N and rectangular R×C!)
    row_order = [r["archetype"] for r in ranking]
    if is_rect:
        # Columns: row specialists first (in rank order), then remaining field sorted by baseline WR (or field WR)
        rem_cols = [a for a in archs if a not in set(row_order)]
        rem_cols.sort(
            key=lambda a: (
                -(cmp_by_arch[a][1] if a in cmp_by_arch else (totals[a][0] / max(1, sum(totals[a])))),
                a,
            )
        )
        col_order = row_order + rem_cols
    else:
        col_order = list(row_order)

    n_rows, n_cols = len(row_order), len(col_order)
    grid = np.full((n_rows, n_cols), np.nan, dtype=float)
    labels = [["" for _ in range(n_cols)] for _ in range(n_rows)]
    for i, a in enumerate(row_order):
        for j, b in enumerate(col_order):
            if a == b:
                labels[i][j] = "—"
                continue
            cell = matrix[a][b]
            w, l, d = cell["w"], cell["l"], cell["d"]
            g = w + l + d
            grid[i, j] = (w + 0.5 * d) / max(1, g) if g > 0 else np.nan
            labels[i][j] = f"{w}-{l}" if d == 0 else f"{w}-{l}-{d}"

    plt.rcParams.update({"figure.facecolor": "#0f172a", "axes.facecolor": "#1e293b", "text.color": "#f8fafc"})
    fig_w = max(10, min(22, 4.2 + 0.60 * n_cols))
    fig_h = max(5.8 if is_rect else 8.5, min(17, 2.8 + 0.52 * n_rows))
    fig, ax = plt.subplots(figsize=(fig_w, fig_h), dpi=150)
    cmap = plt.cm.RdYlGn.copy()
    cmap.set_bad(color="#1e293b")
    im = ax.imshow(grid, cmap=cmap, vmin=0.0, vmax=1.0, aspect="auto")

    row_labels = [
        f"{i+1:2d}. {a}{' [SPEC]' if a in spec_set else ''}{' [BT27]' if a in BT27_ARCHS else ''} ({ranking[i]['win_rate']*100:.1f}%)"
        for i, a in enumerate(row_order)
    ]
    col_labels = [
        f"{SHORT_NAMES.get(a, a[:6])}{'*S' if (is_rect and a in spec_set) else ''}"
        for a in col_order
    ]
    ax.set_xticks(np.arange(n_cols))
    ax.set_yticks(np.arange(n_rows))
    ax.set_xticklabels(col_labels, rotation=45, ha="right", fontsize=9, fontweight="bold", color="#e2e8f0")
    ax.set_yticklabels(row_labels, fontsize=9, fontweight="bold", color="#e2e8f0")
    ax.tick_params(top=True, bottom=True, labeltop=True, labelbottom=True)

    font_sz = 7.4 if n_cols >= 20 else 9.0
    for i in range(n_rows):
        for j in range(n_cols):
            val = grid[i, j]
            txt = labels[i][j]
            color = "#64748b" if np.isnan(val) else ("#0f172a" if 0.25 <= val <= 0.75 else "#ffffff")
            ax.text(j, i, txt, ha="center", va="center", fontsize=font_sz, fontweight="bold", color=color)

    ax.set_xticks(np.arange(-0.5, n_cols, 1), minor=True)
    ax.set_yticks(np.arange(-0.5, n_rows, 1), minor=True)
    ax.grid(which="minor", color="#0f172a", linestyle="-", linewidth=0.9)
    if is_rect and len(row_order) < n_cols:
        ax.axvline(len(row_order) - 0.5, color="#38bdf8", linewidth=2.0, linestyle="--")
    ax.tick_params(which="minor", bottom=False, left=False, top=False)

    cbar = fig.colorbar(im, ax=ax, fraction=0.022, pad=0.02)
    cbar.set_label(f"Row Archetype Win Rate ({sims}/{worlds} MCTS, {games_per_pair}g/pair)", color="#e2e8f0", fontsize=10)
    cbar.ax.yaxis.set_tick_params(color="#e2e8f0")
    plt.setp(plt.getp(cbar.ax.axes, "yticklabels"), color="#e2e8f0")

    g_per_arch = max((r["games"] for r in ranking), default=0)
    dim_str = f"{n_rows}×{n_cols}"
    ax.set_title(
        f"{model_label} — {dim_str} MCTS Matchup Matrix ({sims}/{worlds}, {total_games:,} Paired Games, {g_per_arch}g/Row)",
        fontsize=13,
        fontweight="bold",
        color="#f8fafc",
        pad=32,
    )
    png_path = out_dir / "heatmap.png"
    fig.tight_layout()
    fig.savefig(png_path, dpi=150, bbox_inches="tight", facecolor=fig.get_facecolor())
    plt.close(fig)

    def tier_of(wr: float) -> str:
        if wr >= 0.68:
            return "S"
        if wr >= 0.58:
            return "A"
        if wr >= 0.48:
            return "B"
        if wr >= 0.38:
            return "C"
        return "D"

    md_path = out_dir / "report.md"
    lines = [
        f"# {model_label} — {dim_str} Deep-Search MCTS Matchup Matrix (`{sims}/{worlds}`, `{games_per_pair}g`/pair)",
        "",
        f"- **Protocol:** `{sims}/{worlds}` MCTS (`--reduced-sims {reduced_sims}`, `--full-search-strategic-phases`, zero root noise, deterministic argmax, paired play/draw), **`{total_games:,}`** total games (`{g_per_arch}`/row archetype), **`{total_trunc}`** truncated.",
    ]
    if spec_set:
        lines.append(
            f"- **Specialist Pilots ({len(spec_set)}):** {', '.join(sorted(spec_set))} (all remaining field decks piloted by generalist `{model_label}`)."
        )
    if fleet_report_dict:
        el = fleet_report_dict.get("elapsed_seconds", 0.0)
        rate = fleet_report_dict.get("fleet_units_per_hr", 0.0)
        cost = fleet_report_dict.get("estimated_cloud_cost_usd", 0.0)
        lines.append(
            f"- **Fleet Run:** `{el:.1f}s` (`{el/60.0:.1f} min`), **`{rate:,.0f} games/hr`**, est. cloud cost **`\\${cost:.2f}`**."
        )
    lines += [
        "",
        "## Visual Heatmap (Row vs Column)",
        "",
        f"![{model_label} {dim_str} Matchup Matrix]({png_path.as_posix()})",
        "",
        f"## Overall Meta Tier List ({g_per_arch} MCTS Games per Archetype)",
        "",
    ]

    if cmp_by_arch:
        lines.append(
            f"| Rank | Tier | Archetype | Record (W-L-D) | Win Rate | 95% Wilson CI | vs `{compare_label}` | Dominant Matchups (>=70%) | Tough Matchups (<=30%) |"
        )
        lines.append("|---:|:---:|---|---:|---:|---:|---:|---|---|")
    else:
        lines.append(
            "| Rank | Tier | Archetype | Record (W-L-D) | Win Rate | 95% Wilson CI | Dominant Matchups (>=70%) | Tough Matchups (<=30%) |"
        )
        lines.append("|---:|:---:|---|---:|---:|---:|---|---|")

    for idx, r in enumerate(ranking, 1):
        a = r["archetype"]
        badge = (" `[SPEC]`" if a in spec_set else "") + (" `[BT27]`" if a in BT27_ARCHS else "")
        ci_s = f"`{r['ci95_low']*100:.1f}–{r['ci95_high']*100:.1f}%`"
        dom = [
            SHORT_NAMES.get(b, b[:6])
            for b in col_order
            if b != a and (matrix[a][b]["w"] + matrix[a][b]["l"] > 0)
            and matrix[a][b]["w"] / (matrix[a][b]["w"] + matrix[a][b]["l"]) >= 0.70
        ]
        strug = [
            SHORT_NAMES.get(b, b[:6])
            for b in col_order
            if b != a and (matrix[a][b]["w"] + matrix[a][b]["l"] > 0)
            and matrix[a][b]["w"] / (matrix[a][b]["w"] + matrix[a][b]["l"]) <= 0.30
        ]
        dom_s = ", ".join(dom[:6]) + (f" (+{len(dom)-6})" if len(dom) > 6 else "") if dom else "—"
        strug_s = ", ".join(strug[:6]) + (f" (+{len(strug)-6})" if len(strug) > 6 else "") if strug else "—"
        if cmp_by_arch:
            if a in cmp_by_arch:
                old_rk, old_wr = cmp_by_arch[a]
                d_wr = (r["win_rate"] - old_wr) * 100.0
                if is_rect:
                    delta_s = f"`{d_wr:+.1f}%` (was `{old_wr*100:.1f}%` #{old_rk})"
                else:
                    d_rk = old_rk - idx
                    delta_s = f"`{d_wr:+.1f}%` ({d_rk:+d})" if d_rk != 0 else f"`{d_wr:+.1f}%` (0)"
            else:
                delta_s = "—"
            lines.append(
                f"| {idx} | **{tier_of(r['win_rate'])}** | **{a}**{badge} | `{r['wins']}-{r['losses']}-{r['draws']}` | "
                f"**{r['win_rate']*100:.1f}%** | {ci_s} | {delta_s} | {dom_s} | {strug_s} |"
            )
        else:
            lines.append(
                f"| {idx} | **{tier_of(r['win_rate'])}** | **{a}**{badge} | `{r['wins']}-{r['losses']}-{r['draws']}` | "
                f"**{r['win_rate']*100:.1f}%** | {ci_s} | {dom_s} | {strug_s} |"
            )

    if fleet_report_dict and fleet_report_dict.get("hosts"):
        lines += [
            "",
            "## Fleet Host Telemetry",
            "",
            "| Host | Kind | Workers | Games Done | Speed (g/hr) | Rate (\\$/hr) | Failures |",
            "|---|---|---:|---:|---:|---:|---:|",
        ]
        for h in fleet_report_dict["hosts"].values():
            lines.append(
                f"| `{h['host_id']}` | {h['kind']} | {h['workers']} | {h['completed_units']:,} | "
                f"{h['units_per_hr']:,.0f} | \\${h['cost_per_hr']:.3f} | {h['failures']} |"
            )

    lines += [
        "",
        f"## Full {dim_str} Pairwise Record Table (Row W-L vs Column)",
        "",
        "| Row \\ Col | " + " | ".join(SHORT_NAMES.get(b, b[:6]) for b in col_order) + " |",
        "|---|" + "|".join("---:" for _ in col_order) + "|",
    ]
    for i, a in enumerate(row_order):
        lines.append(f"| **{SHORT_NAMES.get(a, a[:6])}** | " + " | ".join(labels[i]) + " |")

    md_path.write_text("\n".join(lines) + "\n", encoding="utf-8")
    return json_path, png_path, md_path


# ---------------------------------------------------------------------------
# CLI Entrypoints (Coordinator + Worker-Batch Mode)
# ---------------------------------------------------------------------------

def _run_worker_batch_mode(args: argparse.Namespace) -> int:
    slices_raw = json.loads(Path(args.worker_batch_json).read_text(encoding="utf-8"))
    slices = [PairSlice(**s) for s in slices_raw]
    spec_map: Optional[Dict[str, Path]] = None
    if args.specialist_map_json and Path(args.specialist_map_json).is_file():
        raw_map = json.loads(Path(args.specialist_map_json).read_text(encoding="utf-8"))
        spec_map = {k: Path(v) for k, v in raw_map.items()}
    res = execute_slices_locally(
        cli_bin=args.cli_bin,
        cards_json=args.cards_json,
        decks_json=args.decks,
        model_onnx=args.model,
        dummy_onnx=args.dummy_model,
        slices=slices,
        sims=args.sims,
        worlds=args.worlds,
        reduced_sims=args.reduced_sims,
        decision_cap=args.decision_cap,
        workers=args.workers,
        eval_server_addr=args.eval_server or None,
        host_id=args.host_id,
        specialist_map=spec_map,
    )
    print("__SLICE_RESULTS_BEGIN__")
    print(json.dumps([asdict(r) for r in res]))
    print("__SLICE_RESULTS_END__", flush=True)
    return 0


def _resolve_dummy_model(model_onnx: Path) -> Path:
    """Pick any sibling `.onnx` (with `.onnx.meta.json`) that doesn't alias `model_onnx`."""
    candidates = sorted(
        p for p in model_onnx.parent.glob("*.onnx")
        if p.resolve() != model_onnx.resolve()
        and not p.name.endswith(".value.onnx")
        and Path(f"{p}.meta.json").is_file()
    )
    if candidates:
        return candidates[-1]
    raise FileNotFoundError(
        f"Need at least one sibling .onnx + .meta.json in {model_onnx.parent} for dummy opponent manifest"
    )


def main(argv: Optional[Sequence[str]] = None) -> int:
    ap = argparse.ArgumentParser(description="Multi-host deep-search high-N MCTS matchup matrix evaluator.")
    ap.add_argument("--model", type=Path, required=True, help="Target .onnx model (with companion .zip for GPU hosts).")
    ap.add_argument("--dummy-model", type=Path, default=None, help="Unused dummy .onnx required by opponent manifest.")
    ap.add_argument("--decks", type=Path, required=True, help="Pool decks JSON (e.g., decks_bt27_exact_mirage.json).")
    ap.add_argument("--out-dir", type=Path, default=None, help="Output directory for pairs.jsonl, matrix.json, heatmap.png, report.md.")
    ap.add_argument("--label", type=str, default=None, help="Display label for report title (defaults to model stem).")
    ap.add_argument("--max-archetypes", type=int, default=None, help="Optional cap on archetypes (for quick smoke tests).")
    ap.add_argument("--specialist-league-dir", type=Path, default=None, help="Optional directory of specialist .onnx models (auto-routed by `specialist_archetype` in .onnx.meta.json).")
    ap.add_argument("--specialist-zip-dirs", type=Path, nargs="*", default=[], help="Optional directories containing companion .zip checkpoints for specialists on GPU hosts.")
    ap.add_argument("--row-archetypes", nargs="*", default=None, help="Optional subset of row archetypes for a rectangular R×N matrix (e.g., 8 Wave-1 Specialists vs full 27-deck field).")
    ap.add_argument("--remote-gpu-max-slots", type=int, default=32, help="Hard CUDA-graph resident slot cap on remote GPU hosts.")
    ap.add_argument("--local-gpu-max-slots", type=int, default=32, help="Hard CUDA-graph resident slot cap on local GPU host.")
    ap.add_argument("--min-batch-slices", type=int, default=4, help="Minimum slices per batch to avoid tiny tail trips.")

    # Search & sample size
    ap.add_argument("--sims", type=int, default=640)
    ap.add_argument("--worlds", type=int, default=6)
    ap.add_argument("--reduced-sims", type=int, default=64)
    ap.add_argument("--decision-cap", type=int, default=800)
    ap.add_argument("--games-per-pair", type=int, default=20, help="Even number of paired play/draw games per archetype pair.")
    ap.add_argument("--games-per-slice", type=int, default=4, help="Granularity of work slices (even integer, default 4).")
    ap.add_argument("--seed", type=int, default=99000)
    ap.add_argument("--resume", action="store_true", default=True, help="Resume / top up existing pairs.jsonl (default: True).")
    ap.add_argument("--no-resume", dest="resume", action="store_false")
    ap.add_argument("--compare-json", type=Path, default=None, help="Optional baseline matrix.json for delta column.")
    ap.add_argument("--compare-label", type=str, default="baseline")

    # Fleet configuration
    ap.add_argument("--local-gpu-workers", type=int, default=14, help="Local RTX 4070 Rust workers (0 = disable local).")
    ap.add_argument("--local-cli-bin", type=Path, default=Path(r"E:\cargo-target\mlp_lstm_model_distillation\release\digimon-engine-cli.exe"))
    ap.add_argument("--hetzner", type=str, default=None, help="Hetzner spec, e.g. 'ccx63:1' or 'ccx53:2'.")
    ap.add_argument("--hetzner-location", type=str, default="hel1")
    ap.add_argument("--runpod", type=int, default=0, help="Number of high-vCPU RunPod GPU pods to provision.")
    ap.add_argument("--runpod-min-vcpu", type=int, default=24)
    ap.add_argument("--runpod-max-price", type=float, default=1.25)
    ap.add_argument("--ssh-key", type=Path, default=Path.home() / ".ssh" / "digimon_deploy")
    ap.add_argument("--ssh-pub-key", type=Path, default=Path.home() / ".ssh" / "digimon_deploy.pub")
    ap.add_argument("--prebuilt-linux-cli", type=Path, default=None, help="Optional prebuilt Linux digimon-engine-cli path.")
    ap.add_argument("--prebuilt-linux-wheel", type=Path, default=None, help="Optional prebuilt Linux digimon_engine .whl path.")
    ap.add_argument("--keep-cloud", action="store_true", default=False, help="Keep provisioned cloud nodes alive after exit (debug only).")

    # Internal worker-batch mode (invoked on remote hosts via SSH)
    ap.add_argument("--worker-batch-json", type=Path, default=None)
    ap.add_argument("--cli-bin", type=Path, default=None)
    ap.add_argument("--cards-json", type=Path, default=None)
    ap.add_argument("--workers", type=int, default=16)
    ap.add_argument("--eval-server", type=str, default="")
    ap.add_argument("--host-id", type=str, default="worker")
    ap.add_argument("--specialist-map-json", type=Path, default=None)
    args = ap.parse_args(argv)

    if args.worker_batch_json is not None:
        return _run_worker_batch_mode(args)

    if args.out_dir is None:
        raise SystemExit("--out-dir is required in coordinator mode.")

    args.out_dir.mkdir(parents=True, exist_ok=True)
    dummy_model = args.dummy_model or _resolve_dummy_model(args.model)
    by_arch = load_decks_grouped(args.decks, max_archetypes=args.max_archetypes)
    archs = sorted(by_arch.keys())
    row_archs = list(args.row_archetypes) if args.row_archetypes else None
    if row_archs:
        bad = [a for a in row_archs if a not in by_arch]
        if bad:
            raise SystemExit(f"Unknown --row-archetypes not in deck pool: {bad}")

    spec_map: Dict[str, Path] = {}
    if args.specialist_league_dir is not None:
        raw_spec = discover_specialist_map(args.specialist_league_dir)
        spec_map = {a: p for a, p in raw_spec.items() if a in by_arch}
        print(f"[matrix] Specialist pilots loaded ({len(spec_map)}): {sorted(spec_map.keys())}", flush=True)

    jsonl_path = args.out_dir / "pairs.jsonl"

    existing_results = load_completed_jsonl(jsonl_path) if args.resume else []
    if not args.resume and jsonl_path.is_file():
        jsonl_path.unlink()
    completed_keys = {(r.arch_a, r.arch_b, r.slice_idx) for r in existing_results}
    pending_slices = plan_missing_slices(
        archs,
        games_per_pair=args.games_per_pair,
        games_per_slice=args.games_per_slice,
        base_seed=args.seed,
        completed_keys=completed_keys,
        row_archetypes=row_archs,
    )
    if row_archs:
        r_set = set(row_archs)
        n_pairs = sum(1 for i in range(len(archs)) for j in range(i + 1, len(archs)) if archs[i] in r_set or archs[j] in r_set)
    else:
        n_pairs = len(archs) * (len(archs) - 1) // 2
    total_target_games = n_pairs * args.games_per_pair
    done_games_already = sum(r.games for r in existing_results)
    print(
        f"[matrix] {len(row_archs) if row_archs else len(archs)}×{len(archs)} archetypes ({n_pairs} pairs) x {args.games_per_pair}g = "
        f"{total_target_games:,}g | {args.sims}/{args.worlds} (reduced={args.reduced_sims}) | "
        f"resuming {done_games_already:,}g, remaining {sum(s.games for s in pending_slices):,}g ({len(pending_slices)} slices)",
        flush=True,
    )

    fleet_report_dict: Optional[Dict[str, Any]] = None
    all_results: List[SliceResult] = list(existing_results)

    if pending_slices:
        with FleetGuard(keep_cloud=args.keep_cloud) as guard:
            hosts = provision_fleet(
                guard,
                local_gpu_workers=args.local_gpu_workers,
                local_cli_bin=args.local_cli_bin,
                local_work_dir=args.out_dir / "_local_work",
                hetzner_spec=args.hetzner,
                hetzner_location=args.hetzner_location,
                runpod_count=args.runpod,
                runpod_min_vcpu=args.runpod_min_vcpu,
                runpod_max_price=args.runpod_max_price,
                ssh_key_path=args.ssh_key,
                ssh_pub_key_path=args.ssh_pub_key,
                run_tag="matrix",
            )
            if not hosts:
                raise SystemExit("No fleet hosts enabled (set --local-gpu-workers > 0, --hetzner, or --runpod).")

            # 1. Bootstrap remote Linux hosts (single portable compile + parallel upload)
            bootstrap_fleet_hosts(
                hosts,
                prebuilt_linux_cli=args.prebuilt_linux_cli,
                prebuilt_linux_wheel=args.prebuilt_linux_wheel,
            )

            # 2. Collect model + specialist + dummy + decks files to sync to remote hosts
            model_files = [
                args.model,
                Path(f"{args.model}.meta.json"),
                dummy_model,
                Path(f"{dummy_model}.meta.json"),
            ]
            local_zip_dirs: List[Path] = [args.model.parent] + [Path(d) for d in (args.specialist_zip_dirs or [])]
            if args.specialist_league_dir is not None:
                local_zip_dirs.append(args.specialist_league_dir)

            def _find_zip_for(onnx_p: Path) -> Optional[Path]:
                cand = onnx_p.with_suffix(".zip")
                if cand.is_file():
                    return cand
                for zd in local_zip_dirs:
                    c2 = zd / f"{onnx_p.stem}.zip"
                    if c2.is_file():
                        return c2
                return None

            for base_m in (args.model, dummy_model):
                zp = _find_zip_for(base_m)
                if zp is not None:
                    model_files.append(zp)
            for sp_onnx in spec_map.values():
                model_files.append(sp_onnx)
                model_files.append(Path(f"{sp_onnx}.meta.json"))
                zp = _find_zip_for(sp_onnx)
                if zp is not None:
                    model_files.append(zp)
            # Deduplicate preserving order
            uniq_model_files = list(dict.fromkeys(p.resolve() for p in model_files if p.is_file()))
            sync_files_to_fleet(hosts, uniq_model_files, "models")
            sync_files_to_fleet(hosts, [args.decks.resolve()], "pools")

            # Upload per-host specialist_map.json if specialist routing is enabled
            if spec_map:
                for h in hosts:
                    if not h.is_local:
                        rmap = {a: f"{h.work_dir}/models/{p.name}" for a, p in spec_map.items()}
                        tmp_map = args.out_dir / f".spec_map_{h.id}.json"
                        tmp_map.write_text(json.dumps(rmap, indent=2), encoding="utf-8")
                        try:
                            h.upload_files([tmp_map], f"{h.work_dir}/models")
                            h.run_ssh(
                                f"mv -f {shlex.quote(h.work_dir + '/models/' + tmp_map.name)} {shlex.quote(h.work_dir + '/models/specialist_map.json')}",
                                check=True,
                                timeout=30,
                            )
                        finally:
                            tmp_map.unlink(missing_ok=True)

            # 3. Start local & remote GPU eval servers
            buckets_str = f"{args.worlds},{args.worlds*2},{args.worlds*3},{args.worlds*4},{args.worlds*6},{args.worlds*8},64,96,128,192"
            local_hosts = [h for h in hosts if h.is_local and h.use_gpu_server]
            if local_hosts:
                uniq_local_zdirs = list(dict.fromkeys(d.resolve() for d in local_zip_dirs if d.is_dir()))
                guard.local_gpu = LocalGpuServerHandle(
                    port=local_hosts[0].gpu_port,
                    dtype=local_hosts[0].gpu_dtype,
                    buckets=buckets_str,
                    model_dirs=uniq_local_zdirs,
                    preload=[args.model],
                    max_slots=args.local_gpu_max_slots,
                )
                guard.local_gpu.start()

            remote_gpu_hosts = [h for h in hosts if not h.is_local and h.use_gpu_server]
            if remote_gpu_hosts:
                dropped_ids: set[str] = set()
                with concurrent.futures.ThreadPoolExecutor(max_workers=len(remote_gpu_hosts)) as ex:
                    fut_map = {
                        ex.submit(
                            start_remote_gpu_server,
                            h,
                            model_dirs=[f"{h.work_dir}/models"],
                            preload=[f"{h.work_dir}/models/{args.model.name}"],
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

            # 4. Execute dynamic work-stealing queue across the entire fleet!
            def _execute_batch(host: FleetHost, batch: Sequence[PairSlice]) -> List[SliceResult]:
                if host.is_local:
                    return execute_slices_locally(
                        cli_bin=Path(host.cli_bin),
                        cards_json=Path(host.cards_json),
                        decks_json=args.decks,
                        model_onnx=args.model,
                        dummy_onnx=dummy_model,
                        slices=batch,
                        sims=args.sims,
                        worlds=args.worlds,
                        reduced_sims=args.reduced_sims,
                        decision_cap=args.decision_cap,
                        workers=host.workers,
                        eval_server_addr=f"127.0.0.1:{host.gpu_port}" if host.use_gpu_server else None,
                        host_id=host.id,
                        specialist_map=spec_map or None,
                    )
                # Remote Linux host: write batch JSON, invoke run_matchup_matrix.py --worker-batch-json
                batch_tag = f"b_{batch[0].pair_idx}_{batch[0].slice_idx}_{int(time.time()*1000) % 100000}"
                local_bjson = args.out_dir / f".{batch_tag}.json"
                local_bjson.write_text(json.dumps([asdict(s) for s in batch]), encoding="utf-8")
                try:
                    host.upload_files([local_bjson], f"{host.work_dir}/batches")
                finally:
                    local_bjson.unlink(missing_ok=True)
                remote_bjson = f"{host.work_dir}/batches/{local_bjson.name}"
                eval_srv = f"127.0.0.1:{host.gpu_port}" if host.use_gpu_server else ""
                cmd_parts = [
                    f"PYTHONPATH={shlex.quote(host.repo_dir + '/code')}",
                    "python3", "-u", f"{host.repo_dir}/code/tools/run_matchup_matrix.py",
                    "--worker-batch-json", remote_bjson,
                    "--cli-bin", host.cli_bin,
                    "--cards-json", host.cards_json,
                    "--decks", f"{host.work_dir}/pools/{args.decks.name}",
                    "--model", f"{host.work_dir}/models/{args.model.name}",
                    "--dummy-model", f"{host.work_dir}/models/{dummy_model.name}",
                    "--sims", str(args.sims),
                    "--worlds", str(args.worlds),
                    "--reduced-sims", str(args.reduced_sims),
                    "--decision-cap", str(args.decision_cap),
                    "--workers", str(host.workers),
                    "--host-id", host.id,
                ]
                if spec_map:
                    cmd_parts += ["--specialist-map-json", f"{host.work_dir}/models/specialist_map.json"]
                if eval_srv:
                    cmd_parts += ["--eval-server", eval_srv]
                remote_cmd = " ".join(
                    cmd_parts[:1] + [shlex.quote(p) for p in cmd_parts[1:]]
                ) + f"; rc=$?; rm -f {shlex.quote(remote_bjson)}; exit $rc"
                res = host.run_ssh(remote_cmd, check=False, timeout=1800)
                if res.returncode != 0:
                    raise RuntimeError(f"remote worker rc={res.returncode}: {res.stderr[-600:] or res.stdout[-600:]}")
                s_mark = "__SLICE_RESULTS_BEGIN__"
                e_mark = "__SLICE_RESULTS_END__"
                if s_mark not in res.stdout or e_mark not in res.stdout:
                    raise RuntimeError(f"missing results markers from {host.id}: {res.stdout[-400:]}")
                raw_json = res.stdout.split(s_mark, 1)[1].split(e_mark, 1)[0].strip()
                return [SliceResult(**r) for r in json.loads(raw_json)]

            def _on_result(_host: FleetHost, _sl: PairSlice, r: SliceResult) -> None:
                all_results.append(r)
                with jsonl_path.open("a", encoding="utf-8") as f:
                    f.write(json.dumps(asdict(r)) + "\n")

            report = run_work_queue(
                hosts,
                pending_slices,
                _execute_batch,
                on_result=_on_result,
                item_units_fn=lambda sl: sl.games,
                host_batch_size_fn=lambda h: max(4, h.workers),
                min_batch_items=args.min_batch_slices,
                max_host_failures=2,
                max_item_retries=3,
                log_interval_s=20.0,
                unit_label="games",
            )
            fleet_report_dict = report.to_dict()

    label = args.label or args.model.stem
    j_path, p_path, m_path = build_matrix_outputs(
        archs=archs,
        results=all_results,
        out_dir=args.out_dir,
        model_label=label,
        sims=args.sims,
        worlds=args.worlds,
        reduced_sims=args.reduced_sims,
        games_per_pair=args.games_per_pair,
        fleet_report_dict=fleet_report_dict,
        compare_json=args.compare_json,
        compare_label=args.compare_label,
        row_archetypes=row_archs,
        specialist_archetypes=sorted(spec_map.keys()) if spec_map else None,
    )
    print(f"[matrix] Done! Wrote:\n  JSON:    {j_path}\n  Heatmap: {p_path}\n  Report:  {m_path}", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
