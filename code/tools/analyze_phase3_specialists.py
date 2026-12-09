"""Comprehensive 3-part analysis suite for Phase-3 `standard_v3` specialists.

Runs on a multi-core CPU box (e.g. Hetzner `ccx43`) with zero GPU needed:
  Part A: Policy-only paired unseen held-out showdown (`v3_spec` vs `v3_gen6` vs
          promoted `v2` specialist / `base.onnx`) + behavioral telemetry
          (mean turns, digivolves/game, direct plays/game, promote_rate).
  Part B: Tactical `search_exam` pass-rate audit (`qa/search-exams/ex13-*.json`)
          comparing `v3_spec` vs `v3_gen6` vs `base.onnx`.
  Part C: Full `320/4` PIMC-MCTS searched H2H (`v3_spec` vs `base.onnx` on
          unseen `heldout_decks.json`).
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import time
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor, as_completed
from pathlib import Path
from typing import Any, Optional

import numpy as np

REPO_ROOT = Path(__file__).resolve().parents[2]
CODE_ROOT = REPO_ROOT / "code"
if str(CODE_ROOT) not in sys.path:
    sys.path.insert(0, str(CODE_ROOT))


def slugify(name: str) -> str:
    return re.sub(r"[^a-z0-9]+", "-", name.strip().lower()).strip("-")


def _atomic_json(path: Path, payload: Any) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(path.suffix + ".tmp")
    tmp.write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    tmp.replace(path)


def _load_grouped_decks(path: Path) -> dict[str, list[list[str]]]:
    raw = json.loads(path.read_text(encoding="utf-8"))
    out: dict[str, list[list[str]]] = {}
    for entry in raw:
        arch = str(entry["name"]).split(":sha256:", 1)[0].strip()
        out.setdefault(arch, []).append([str(c) for c in entry["cards"]])
    return out


def _find_v2_champion(v2_dir: Path, slug: str) -> tuple[str, Path]:
    for tag in ("gen2", "gen1"):
        cand = v2_dir / f"{slug}_{tag}.onnx"
        if cand.is_file():
            return f"v2_{tag}", cand
    return "base_r2", v2_dir / "base.onnx"


def _eval_one_policy_arch(task: dict[str, Any]) -> dict[str, Any]:
    """Worker function: evaluates v3_spec, v3_gen6, and v2_champ on identical
    unseen held-out seeds against `base.onnx` piloting the rest of the meta."""
    os.environ["ORT_INTRA_OP_NUM_THREADS"] = "1"
    os.environ["ORT_INTER_OP_NUM_THREADS"] = "1"
    from digimon_engine import RustHeadlessGame
    from digimon_gym.inference.onnx_policy import load_onnx_policy

    arch = task["arch"]
    slug = task["slug"]
    arch_lists = task["arch_lists"]
    opp_lists = task["opp_lists"]
    games = int(task["games"])
    seed = int(task["seed"])
    base_onnx = task["base_onnx"]

    opp_pol = load_onnx_policy(base_onnx, model_type="auto")
    opp_prof = str(opp_pol.contract["observation_profile"])

    rng = np.random.default_rng(seed)
    n_pairs = max(1, games // 2)
    schedules: list[tuple[list[str], list[str], int, int]] = []
    for p_idx in range(n_pairs):
        a_deck = arch_lists[int(rng.integers(0, len(arch_lists)))]
        o_deck = opp_lists[int(rng.integers(0, len(opp_lists)))]
        g_seed = int(seed + p_idx * 101 + 7)
        schedules.append((a_deck, o_deck, 1, g_seed))
        schedules.append((a_deck, o_deck, 2, g_seed + 1))

    def _run_pilot(model_path: str) -> dict[str, Any]:
        pol = load_onnx_policy(model_path, model_type="auto")
        cand_prof = str(pol.contract["observation_profile"])
        wins = losses = draws = 0
        total_turns = 0
        total_digivolves = 0
        total_plays = 0
        total_attacks = 0
        promote_taken = 0
        promote_opps = 0

        for a_deck, o_deck, cand_seat, g_seed in schedules:
            d1, d2 = (a_deck, o_deck) if cand_seat == 1 else (o_deck, a_deck)
            if hasattr(pol, "reset"):
                pol.reset()
            if hasattr(opp_pol, "reset"):
                opp_pol.reset()
            game = RustHeadlessGame(d1, d2, seed=g_seed, observation_profile=cand_prof)
            steps = 0
            while not game.is_game_over and steps < 600:
                pid = game.current_player_id
                mask = game.get_action_mask()
                valid = np.flatnonzero(mask > 0.5)
                if len(valid) == 1:
                    action = int(valid[0])
                else:
                    if pid == cand_seat:
                        obs = game.get_board_tensor(pid)
                        action = int(pol.predict(obs, mask))
                        # Behavioral telemetry on candidate's non-forced decisions
                        if mask[61] > 0.5 and mask[62] > 0.5:
                            promote_opps += 1
                            if action == 61:
                                promote_taken += 1
                        if 400 <= action < 1000:
                            total_digivolves += 1
                        elif 0 <= action < 30:
                            total_plays += 1
                        elif 100 <= action < 325:
                            total_attacks += 1
                    else:
                        if opp_prof != cand_prof:
                            obs = game.get_board_tensor_for_profile(pid, opp_prof)
                        else:
                            obs = game.get_board_tensor(pid)
                        action = int(opp_pol.predict(obs, mask))
                game.step(action)
                steps += 1
            total_turns += int(getattr(game, "turn_count", 0))
            if not game.is_game_over or game.winner_id not in (1, 2):
                draws += 1
            elif game.winner_id == cand_seat:
                wins += 1
            else:
                losses += 1
        n = max(1, wins + losses + draws)
        return {
            "games": n,
            "wins": wins,
            "losses": losses,
            "draws": draws,
            "wr": round((wins + 0.5 * draws) / n, 4),
            "mean_turns": round(total_turns / n, 2),
            "digivolves_per_game": round(total_digivolves / n, 2),
            "plays_per_game": round(total_plays / n, 2),
            "attacks_per_game": round(total_attacks / n, 2),
            "promote_rate": round(promote_taken / max(1, promote_opps), 3),
            "promote_opps": promote_opps,
        }

    t0 = time.monotonic()
    res_v3s = _run_pilot(task["v3_spec_onnx"])
    res_v3g = _run_pilot(task["v3_gen6_onnx"])
    res_v2c = _run_pilot(task["v2_champ_onnx"])
    return {
        "archetype": arch,
        "slug": slug,
        "v2_champ_label": task["v2_champ_label"],
        "v3_spec": res_v3s,
        "v3_gen6": res_v3g,
        "v2_champ": res_v2c,
        "diff_vs_v3gen6": round(res_v3s["wr"] - res_v3g["wr"], 4),
        "diff_vs_v2champ": round(res_v3s["wr"] - res_v2c["wr"], 4),
        "elapsed_s": round(time.monotonic() - t0, 1),
    }


def _match_exams_for_slug(exams_dir: Path, slug: str) -> list[Path]:
    tokens = [slug]
    if slug.endswith("-ug"):
        tokens.append(slug[:-3])
    if slug.startswith("ts-"):
        tokens.append(slug[3:])
    if slug == "shinegreymon-data-squad":
        tokens.append("shinegreymon")
    out: list[Path] = []
    for p in sorted(exams_dir.glob("*.json")):
        stem = p.stem.lower()
        if any(f"-{t}-" in stem or stem.startswith(f"{t}-") or stem.endswith(f"-{t}") or f"ex13-{t}" in stem for t in tokens):
            out.append(p)
    return out


def _run_one_search_exam(
    exam_bin: Path,
    exam_json: Path,
    model_onnx: Path,
    out_json: Path,
    seeds: int,
) -> dict[str, Any]:
    out_json.parent.mkdir(parents=True, exist_ok=True)
    cmd = [
        str(exam_bin),
        str(exam_json),
        "--model",
        str(model_onnx),
        "--seeds",
        str(seeds),
        "--simulations",
        "320",
        "--worlds",
        "4",
        "--macro-substeps",
        "16",
        "--macro-substep-min-prior",
        "0.85",
        "--json",
        str(out_json),
    ]
    res = subprocess.run(cmd, capture_output=True, text=True)
    if res.returncode != 0 or not out_json.is_file():
        return {"exam": exam_json.stem, "error": (res.stderr or res.stdout)[-300:], "passed": 0, "total": seeds}
    data = json.loads(out_json.read_text(encoding="utf-8"))
    passes = data.get("passes") or []
    total = int(data.get("seeds", seeds))
    if isinstance(passes, list) and passes:
        vals = [int(p["passed"]) if isinstance(p, dict) else int(p) for p in passes]
        passed = min(vals)
    else:
        passed = 0
    return {"exam": exam_json.stem, "passed": passed, "total": total}


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--models-dir", type=Path, required=True)
    ap.add_argument("--v3-gen6", type=Path, required=True)
    ap.add_argument("--v2-dir", type=Path, required=True)
    ap.add_argument("--heldout-decks", type=Path, required=True)
    ap.add_argument("--exams-dir", type=Path, required=True)
    ap.add_argument("--exam-bin", type=Path, required=True)
    ap.add_argument("--cli-bin", type=Path, required=True)
    ap.add_argument("--cards-json", type=Path, required=True)
    ap.add_argument("--out-dir", type=Path, required=True)
    ap.add_argument("--policy-games", type=int, default=40)
    ap.add_argument("--exam-seeds", type=int, default=4)
    ap.add_argument("--search-games", type=int, default=40)
    ap.add_argument("--workers", type=int, default=16)
    args = ap.parse_args()

    out_dir = args.out_dir.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    heldout = _load_grouped_decks(args.heldout_decks)
    slug_to_arch = {slugify(a): a for a in heldout}

    spec_files = sorted(args.models_dir.glob("*_v3_spec.onnx"))
    specs: list[tuple[str, str, Path]] = []
    for p in spec_files:
        slug = p.name[: -len("_v3_spec.onnx")]
        arch = slug_to_arch.get(slug)
        if arch:
            specs.append((arch, slug, p))

    print(f"[analysis] found {len(specs)} uploaded v3 specialists to analyze", flush=True)

    # ------------------------------------------------------------------
    # PART A: Policy-only Showdown + Behavioral Telemetry (vs base.onnx)
    # ------------------------------------------------------------------
    base_onnx = args.v2_dir / "base.onnx"
    policy_out = out_dir / "policy_showdown.json"
    if policy_out.is_file() and len(json.loads(policy_out.read_text(encoding="utf-8")).get("rows", [])) == len(specs):
        print(f"\n=== PART A: reusing existing {policy_out} ({len(specs)} archetypes) ===", flush=True)
    else:
        policy_tasks = []
        for idx, (arch, slug, spec_p) in enumerate(specs):
            v2_label, v2_p = _find_v2_champion(args.v2_dir, slug)
            opp_lists = [d for a, dlist in sorted(heldout.items()) if a != arch for d in dlist]
            policy_tasks.append(
                {
                    "arch": arch,
                    "slug": slug,
                    "arch_lists": heldout[arch],
                    "opp_lists": opp_lists,
                    "games": args.policy_games,
                    "seed": 20261201 + idx * 997,
                    "v3_spec_onnx": str(spec_p.resolve()),
                    "v3_gen6_onnx": str(args.v3_gen6.resolve()),
                    "v2_champ_onnx": str(v2_p.resolve()),
                    "v2_champ_label": v2_label,
                    "base_onnx": str(base_onnx.resolve()),
                }
            )

        print(f"\n=== PART A: Policy-Only Showdown ({args.policy_games} unseen games/arch x 3 pilots) ===", flush=True)
        t_a = time.monotonic()
        policy_rows: list[dict[str, Any]] = []
        with ProcessPoolExecutor(max_workers=min(args.workers, len(policy_tasks) or 1)) as ex:
            futs = [ex.submit(_eval_one_policy_arch, t) for t in policy_tasks]
            for fut in as_completed(futs):
                r = fut.result()
                policy_rows.append(r)
                print(
                    f"  [policy] {r['archetype']:24s} | v3_spec={r['v3_spec']['wr']*100:5.1f}% "
                    f"v3_gen6={r['v3_gen6']['wr']*100:5.1f}% {r['v2_champ_label']}={r['v2_champ']['wr']*100:5.1f}% | "
                    f"vs_v2={r['diff_vs_v2champ']*100:+5.1f}% | evo={r['v3_spec']['digivolves_per_game']:.1f} "
                    f"prom={r['v3_spec']['promote_rate']*100:4.0f}% (gen6:{r['v3_gen6']['promote_rate']*100:4.0f}%)",
                    flush=True,
                )
        policy_rows.sort(key=lambda r: r["archetype"])
        mean_v3s = float(np.mean([r["v3_spec"]["wr"] for r in policy_rows])) if policy_rows else 0.0
        mean_v3g = float(np.mean([r["v3_gen6"]["wr"] for r in policy_rows])) if policy_rows else 0.0
        mean_v2c = float(np.mean([r["v2_champ"]["wr"] for r in policy_rows])) if policy_rows else 0.0
        beat_v2 = sum(1 for r in policy_rows if r["v3_spec"]["wr"] > r["v2_champ"]["wr"])
        tie_v2 = sum(1 for r in policy_rows if r["v3_spec"]["wr"] == r["v2_champ"]["wr"])
        _atomic_json(
            policy_out,
            {
                "elapsed_s": round(time.monotonic() - t_a, 1),
                "games_per_arch": args.policy_games,
                "mean_v3_spec_wr": round(mean_v3s, 4),
                "mean_v3_gen6_wr": round(mean_v3g, 4),
                "mean_v2_champ_wr": round(mean_v2c, 4),
                "beat_v2_champ": beat_v2,
                "tie_v2_champ": tie_v2,
                "total": len(policy_rows),
                "rows": policy_rows,
            },
        )
        print(
            f"[PART A DONE in {time.monotonic()-t_a:.1f}s] MEAN WR vs base.onnx field: "
            f"v3_spec={mean_v3s*100:.1f}% vs v2_champ={mean_v2c*100:.1f}% vs v3_gen6={mean_v3g*100:.1f}% "
            f"(v3_spec beat/tied v2_champ on {beat_v2}+{tie_v2}/{len(policy_rows)} decks)",
            flush=True,
        )

    # ------------------------------------------------------------------
    # PART B: Tactical search_exam Audit (v3_spec vs v3_gen6 vs base)
    # ------------------------------------------------------------------
    print(f"\n=== PART B: Tactical search_exam Audit (seeds={args.exam_seeds}) ===", flush=True)
    t_b = time.monotonic()
    exam_jobs = []
    for arch, slug, spec_p in specs:
        matched = _match_exams_for_slug(args.exams_dir, slug)
        for ex_p in matched:
            for tag, m_p in [("v3_spec", spec_p), ("v3_gen6", args.v3_gen6), ("base_r2", base_onnx)]:
                out_j = out_dir / "exams" / slug / f"{ex_p.stem}__{tag}.json"
                exam_jobs.append((arch, slug, ex_p, tag, m_p, out_j))

    exam_by_arch: dict[str, dict[str, list[dict[str, Any]]]] = {}
    with ThreadPoolExecutor(max_workers=args.workers) as ex:
        fut_map = {
            ex.submit(_run_one_search_exam, args.exam_bin, ex_p, m_p, out_j, args.exam_seeds): (arch, slug, tag)
            for arch, slug, ex_p, tag, m_p, out_j in exam_jobs
        }
        for fut in as_completed(fut_map):
            arch, slug, tag = fut_map[fut]
            res = fut.result()
            exam_by_arch.setdefault(arch, {}).setdefault(tag, []).append(res)

    exam_summary_rows = []
    tot_pass = {"v3_spec": 0, "v3_gen6": 0, "base_r2": 0}
    tot_seeds = {"v3_spec": 0, "v3_gen6": 0, "base_r2": 0}
    for arch in sorted(exam_by_arch):
        row: dict[str, Any] = {"archetype": arch}
        for tag in ("v3_spec", "v3_gen6", "base_r2"):
            items = exam_by_arch[arch].get(tag, [])
            p_sum = sum(i["passed"] for i in items)
            t_sum = sum(i["total"] for i in items)
            tot_pass[tag] += p_sum
            tot_seeds[tag] += t_sum
            row[tag] = {"passed": p_sum, "total": t_sum, "exams": items}
        exam_summary_rows.append(row)
        print(
            f"  [exam] {arch:24s} | v3_spec={row['v3_spec']['passed']}/{row['v3_spec']['total']} "
            f"v3_gen6={row['v3_gen6']['passed']}/{row['v3_gen6']['total']} "
            f"base_r2={row['base_r2']['passed']}/{row['base_r2']['total']}",
            flush=True,
        )
    _atomic_json(
        out_dir / "search_exam_audit.json",
        {
            "elapsed_s": round(time.monotonic() - t_b, 1),
            "totals": {
                tag: {
                    "passed": tot_pass[tag],
                    "total": tot_seeds[tag],
                    "rate": round(tot_pass[tag] / max(1, tot_seeds[tag]), 4),
                }
                for tag in ("v3_spec", "v3_gen6", "base_r2")
            },
            "rows": exam_summary_rows,
        },
    )
    print(
        f"[PART B DONE in {time.monotonic()-t_b:.1f}s] TOTAL EXAM SEEDS: "
        f"v3_spec={tot_pass['v3_spec']}/{tot_seeds['v3_spec']} ({tot_pass['v3_spec']/max(1,tot_seeds['v3_spec'])*100:.1f}%) | "
        f"v3_gen6={tot_pass['v3_gen6']}/{tot_seeds['v3_gen6']} ({tot_pass['v3_gen6']/max(1,tot_seeds['v3_gen6'])*100:.1f}%) | "
        f"base_r2={tot_pass['base_r2']}/{tot_seeds['base_r2']} ({tot_pass['base_r2']/max(1,tot_seeds['base_r2'])*100:.1f}%)",
        flush=True,
    )

    # ------------------------------------------------------------------
    # PART C: Full 320/4 Searched H2H (v3_spec vs base.onnx on heldout)
    # ------------------------------------------------------------------
    if args.search_games > 0:
        from tools.run_v3_hybrid_campaign import build_cross_profile_opponent_manifest
        from tools.selfplay_scheduler import run_queue

        print(f"\n=== PART C: 320/4 Searched H2H ({args.search_games} unseen games/arch vs base.onnx) ===", flush=True)
        t_c = time.monotonic()
        search_rows = []
        for idx, (arch, slug, spec_p) in enumerate(specs):
            sdir = out_dir / "search_h2h" / slug
            s_sum = sdir / "result.json"
            if s_sum.is_file():
                r = json.loads(s_sum.read_text(encoding="utf-8"))
                search_rows.append(r)
                continue
            sdir.mkdir(parents=True, exist_ok=True)
            pool_p = sdir / "pool.json"
            build_cross_profile_opponent_manifest(
                out_path=pool_p,
                selfplay_probability=0.0,
                v3_history=[],
                frozen_v2_league=[("base_r2", base_onnx, "search", 1.0)],
                legacy_share=1.0,
                learner_decks=[arch],
            )
            cmd = [
                str(args.cli_bin),
                "selfplay",
                "--cards-json",
                str(args.cards_json),
                "--decks",
                str(args.heldout_decks),
                "--tensor-profile",
                "standard_v3",
                "--model",
                str(spec_p.resolve()),
                "--opponent-pool",
                str(pool_p.resolve()),
                "--sims",
                "320",
                "--worlds",
                "4",
                "--eval-batch-size",
                "4",
                "--mode",
                "pimc",
                "--temperature-decisions",
                "0",
                "--root-noise-epsilon",
                "0",
                "--decision-cap",
                "1200",
                "--macro-substeps",
                "16",
                "--macro-substep-min-prior",
                "0.85",
                "--information-regime",
                "open_decklist",
            ]
            t0 = time.monotonic()
            procs = run_queue(
                command=cmd,
                gen_dir=sdir,
                games=args.search_games,
                workers=args.workers,
                chunk_games=4,
                seed=20261210 + idx * 1009,
                identity={"search_h2h": slug},
                resume=False,
                max_retries=1,
            )
            dt = time.monotonic() - t0
            wins = losses = draws = truncs = 0
            for p in procs:
                m = json.loads((p / "manifest.json").read_text())
                truncs += int(m.get("truncated_games", 0))
                for rec in m.get("opponent_games", []):
                    ls = rec.get("learner_seat")
                    w = rec.get("winner")
                    if rec.get("truncated") or w not in (0, 1):
                        draws += 1
                    elif w == ls:
                        wins += 1
                    else:
                        losses += 1
            tot = max(1, wins + losses + draws)
            wr = (wins + 0.5 * draws) / tot
            r = {
                "archetype": arch,
                "slug": slug,
                "games": tot,
                "wins": wins,
                "losses": losses,
                "draws": draws,
                "truncated": truncs,
                "wr_vs_base": round(wr, 4),
                "elapsed_s": round(dt, 1),
            }
            _atomic_json(s_sum, r)
            search_rows.append(r)
            print(f"  [320/4] {arch:24s}: {wins}-{losses}-{draws} ({wr*100:5.1f}%) in {dt:.0f}s", flush=True)
            _atomic_json(
                out_dir / "search_h2h.json",
                {
                    "elapsed_s": round(time.monotonic() - t_c, 1),
                    "mean_wr_vs_base": round(float(np.mean([x["wr_vs_base"] for x in search_rows])), 4),
                    "rows": sorted(search_rows, key=lambda x: x["archetype"]),
                },
            )
        print(
            f"[PART C DONE in {time.monotonic()-t_c:.1f}s] MEAN 320/4 WR vs base.onnx: "
            f"{float(np.mean([x['wr_vs_base'] for x in search_rows]))*100:.1f}%",
            flush=True,
        )

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
