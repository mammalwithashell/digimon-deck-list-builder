"""Run a 26x26 Head-to-Head specialist round-robin matrix (no mirrors) locally
and compare against human meta stats from data/deck_library.json.

Produces:
- Full 26x26 matchup win-rate matrix (325 unique pairs x games_per_pair, balanced P1/P2)
- Per-archetype behavioral telemetry (turns, promote rate, attacks, plays, digivolves,
  memory passed, effect activations, P1 vs P2 split)
- Side-by-side comparison against human DigiLab meta share & conversion rate
- Focused diagnostic breakdowns (e.g., TS Jupitermon and Royal Knights)
"""

from __future__ import annotations

import argparse
import json
import time
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor, as_completed
from pathlib import Path
from typing import Any

import numpy as np

# Worker-local globals (populated once per worker process)
_POLICIES: dict[str, Any] = {}
_DECKS: dict[str, list[list[str]]] = {}


def _init_worker(onnx_map: dict[str, str], decks_map: dict[str, list[list[str]]]) -> None:
    global _POLICIES, _DECKS
    from digimon_gym.inference.onnx_policy import OnnxLstmPolicy

    _DECKS = decks_map
    _POLICIES = {}
    for slug, path in onnx_map.items():
        _POLICIES[slug] = OnnxLstmPolicy(path)


def _play_pair(task: tuple[str, str, int, int]) -> dict[str, Any]:
    """Play `games_per_pair` games (balanced P1/P2) between slug_a and slug_b."""
    import digimon_engine

    slug_a, slug_b, games_per_pair, base_seed = task
    pol_a = _POLICIES[slug_a]
    pol_b = _POLICIES[slug_b]
    decks_a = _DECKS[slug_a]
    decks_b = _DECKS[slug_b]

    wins_a = 0
    wins_b = 0
    draws = 0
    p1_wins = 0
    p2_wins = 0

    stats = {
        slug_a: defaultdict(float),
        slug_b: defaultdict(float),
    }

    for g_idx in range(games_per_pair):
        # Alternate sides: even -> A=P1, B=P2; odd -> B=P1, A=P2
        if g_idx % 2 == 0:
            p1_slug, p2_slug = slug_a, slug_b
            p1_pol, p2_pol = pol_a, pol_b
            d1 = decks_a[(g_idx // 2) % len(decks_a)]
            d2 = decks_b[(g_idx // 2) % len(decks_b)]
        else:
            p1_slug, p2_slug = slug_b, slug_a
            p1_pol, p2_pol = pol_b, pol_a
            d1 = decks_b[(g_idx // 2) % len(decks_b)]
            d2 = decks_a[(g_idx // 2) % len(decks_a)]

        g = digimon_engine.RustHeadlessGame(d1, d2, False, False, False, base_seed + g_idx, "standard_v3")
        p1_pol.reset()
        p2_pol.reset()

        steps = 0
        max_steps = 600
        while not g.is_game_over and steps < max_steps:
            rl = g.get_rl_state()
            pid = int(rl["current_player_id"])
            phase = str(rl["phase"])
            prev_turn = int(rl["turn_count"])
            cur_slug = p1_slug if pid == 1 else p2_slug
            pol = p1_pol if pid == 1 else p2_pol

            mask = np.asarray(g.get_action_mask(), dtype=np.float32)
            obs = np.asarray(g.get_board_tensor(pid), dtype=np.float32)
            act = int(pol.predict(obs, mask, deterministic=True))

            st = stats[cur_slug]
            if phase == "Breeding":
                if act == 60:
                    st["hatches"] += 1
                elif act == 61:
                    st["promotes"] += 1
                else:
                    st["stays"] += 1
            elif phase == "Main":
                if act == 62:
                    st["passes"] += 1
                elif 0 <= act < 30:
                    st["plays"] += 1
                elif 100 <= act < 400:
                    st["attacks"] += 1
                elif 400 <= act < 1000:
                    st["digivolves"] += 1
                else:
                    st["effects"] += 1

            g.step(act)
            steps += 1
            rl_after = g.get_rl_state()
            if int(rl_after["turn_count"]) > prev_turn:
                st["mem_passed_sum"] += abs(int(rl_after["memory"]))
                st["turns_ended"] += 1

        rl_end = g.get_rl_state()
        w = g.winner_id
        turns = int(rl_end["turn_count"])
        for sl in (p1_slug, p2_slug):
            stats[sl]["games"] += 1
            stats[sl]["turns_sum"] += turns
        stats[p1_slug]["p1_games"] += 1
        stats[p2_slug]["p2_games"] += 1
        stats[p1_slug]["end_sec_sum"] += int(rl_end["p1_security"])
        stats[p2_slug]["end_sec_sum"] += int(rl_end["p2_security"])
        stats[p1_slug]["end_dp_sum"] += int(rl_end["p1_total_dp"])
        stats[p2_slug]["end_dp_sum"] += int(rl_end["p2_total_dp"])

        if not g.is_game_over or w not in (1, 2):
            draws += 1
            stats[p1_slug]["truncs"] += 1
            stats[p2_slug]["truncs"] += 1
        else:
            winner_slug = p1_slug if w == 1 else p2_slug
            if w == 1:
                p1_wins += 1
                stats[p1_slug]["p1_wins"] += 1
            else:
                p2_wins += 1
                stats[p2_slug]["p2_wins"] += 1
            if winner_slug == slug_a:
                wins_a += 1
            else:
                wins_b += 1

    return {
        "a": slug_a,
        "b": slug_b,
        "wins_a": wins_a,
        "wins_b": wins_b,
        "draws": draws,
        "p1_wins": p1_wins,
        "p2_wins": p2_wins,
        "stats": {k: dict(v) for k, v in stats.items()},
    }


def load_human_meta(deck_library_path: Path) -> dict[str, dict[str, Any]]:
    if not deck_library_path.exists():
        return {}
    lib = json.loads(deck_library_path.read_text(encoding="utf-8"))
    archs = lib.get("archetypes") or {}
    out: dict[str, dict[str, Any]] = {}
    for name, info in archs.items():
        st = info.get("stats") or info
        out[name] = {
            "times_played": st.get("times_played") or st.get("digilab_times_played") or 0,
            "meta_share": st.get("meta_share") or st.get("digilab_meta_share") or 0.0,
            "conversion_rate": st.get("conversion_rate") or st.get("digilab_conversion_rate") or 0.0,
            "win_rate": st.get("win_rate") or st.get("digilab_win_rate"),
            "top_cut": st.get("top_cut") or st.get("top_cuts") or 0,
        }
    return out


def slugify(name: str) -> str:
    return name.lower().replace("(", "").replace(")", "").replace(" ", "-")


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--phase3-dir", type=Path, default=Path(r"C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3-ex13-entity\phase3_specialists"))
    ap.add_argument("--heldout-decks", type=Path, default=Path(r"C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3-ex13-entity\pools\heldout_decks.json"))
    ap.add_argument("--deck-library", type=Path, default=Path("data/deck_library.json"))
    ap.add_argument("--games-per-pair", type=int, default=4)
    ap.add_argument("--workers", type=int, default=12)
    ap.add_argument("--out", type=Path, default=Path(r"C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3-ex13-entity\specialist_h2h_matrix.json"))
    args = ap.parse_args()

    t0 = time.time()
    p3_state = json.loads((args.phase3_dir / "phase3_state.json").read_text(encoding="utf-8"))
    arch_names: list[str] = sorted(p3_state["target_archetypes"])
    slug_to_name = {slugify(n): n for n in arch_names}

    onnx_map: dict[str, str] = {}
    for slug in sorted(slug_to_name.keys()):
        ox = args.phase3_dir / "specialists" / slug / f"{slug}_v3_spec.onnx"
        if not ox.exists():
            raise FileNotFoundError(ox)
        onnx_map[slug] = str(ox)

    heldout = json.loads(args.heldout_decks.read_text(encoding="utf-8"))
    decks_map: dict[str, list[list[str]]] = defaultdict(list)
    for d in heldout:
        raw_name = str(d.get("archetype_name") or d.get("name") or "")
        aname = raw_name.split(":")[0]
        sl = slugify(aname)
        if sl in onnx_map:
            decks_map[sl].append(list(d["cards"]))

    slugs = sorted(onnx_map.keys())
    tasks = []
    seed = 9000
    for i in range(len(slugs)):
        for j in range(i + 1, len(slugs)):
            tasks.append((slugs[i], slugs[j], args.games_per_pair, seed))
            seed += 100

    total_games = len(tasks) * args.games_per_pair
    print(f"Launching 26x26 no-mirror round-robin: {len(tasks)} pairs x {args.games_per_pair} games = {total_games} games ({args.workers} workers)...")

    matrix: dict[str, dict[str, dict[str, int]]] = {s: {} for s in slugs}
    agg_stats: dict[str, defaultdict[str, float]] = {s: defaultdict(float) for s in slugs}
    total_p1_w, total_p2_w, total_draws = 0, 0, 0
    done_pairs = 0

    with ProcessPoolExecutor(max_workers=args.workers, initializer=_init_worker, initargs=(onnx_map, dict(decks_map))) as ex:
        futs = [ex.submit(_play_pair, t) for t in tasks]
        for fut in as_completed(futs):
            res = fut.result()
            a, b = res["a"], res["b"]
            wa, wb, dr = res["wins_a"], res["wins_b"], res["draws"]
            matrix[a][b] = {"w": wa, "l": wb, "d": dr}
            matrix[b][a] = {"w": wb, "l": wa, "d": dr}
            total_p1_w += res["p1_wins"]
            total_p2_w += res["p2_wins"]
            total_draws += dr
            for sl, st in res["stats"].items():
                for k, v in st.items():
                    agg_stats[sl][k] += v
            done_pairs += 1
            if done_pairs % 65 == 0 or done_pairs == len(tasks):
                print(f"  progress: {done_pairs}/{len(tasks)} pairs ({time.time()-t0:.1f}s)", flush=True)

    human_meta = load_human_meta(args.deck_library)

    # Build leaderboard
    rows = []
    for sl in slugs:
        name = slug_to_name[sl]
        w = sum(v["w"] for v in matrix[sl].values())
        l = sum(v["l"] for v in matrix[sl].values())
        d = sum(v["d"] for v in matrix[sl].values())
        g_tot = max(1, w + l + d)
        st = agg_stats[sl]
        hm = human_meta.get(name) or {}
        # Best and worst matchups
        mu_sorted = sorted(
            [(slug_to_name[opp], v["w"] / max(1, v["w"] + v["l"] + v["d"]), f"{v['w']}-{v['l']}") for opp, v in matrix[sl].items()],
            key=lambda x: x[1],
            reverse=True,
        )
        rows.append({
            "slug": sl,
            "archetype": name,
            "wins": w,
            "losses": l,
            "draws": d,
            "wr": round(w / g_tot, 4),
            "p1_wr": round(st["p1_wins"] / max(1, st["p1_games"]), 3),
            "p2_wr": round(st["p2_wins"] / max(1, st["p2_games"]), 3),
            "avg_turns": round(st["turns_sum"] / g_tot, 1),
            "promote_rate": round(st["promotes"] / max(1, st["promotes"] + st["stays"]), 3),
            "attacks_pg": round(st["attacks"] / g_tot, 2),
            "plays_pg": round(st["plays"] / g_tot, 2),
            "digivolves_pg": round(st["digivolves"] / g_tot, 2),
            "effects_pg": round(st["effects"] / g_tot, 2),
            "mem_passed": round(st["mem_passed_sum"] / max(1, st["turns_ended"]), 2),
            "end_sec": round(st["end_sec_sum"] / g_tot, 2),
            "human_meta_share": round(float(hm.get("meta_share") or 0.0), 4),
            "human_conv_rate": round(float(hm.get("conversion_rate") or 0.0), 4),
            "human_times_played": int(hm.get("times_played") or 0),
            "best_matchups": mu_sorted[:4],
            "worst_matchups": mu_sorted[-4:],
        })

    rows.sort(key=lambda r: r["wr"], reverse=True)
    elapsed = round(time.time() - t0, 1)
    payload = {
        "elapsed_s": elapsed,
        "games_total": total_games,
        "games_per_pair": args.games_per_pair,
        "p1_win_rate": round(total_p1_w / max(1, total_p1_w + total_p2_w), 4),
        "draws": total_draws,
        "leaderboard": rows,
        "matrix": matrix,
    }
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(payload, indent=2), encoding="utf-8")

    print(f"\n=== 26x26 SPECIALIST H2H LEADERBOARD ({total_games} games in {elapsed}s, P1 WR={payload['p1_win_rate']*100:.1f}%, draws={total_draws}) ===")
    print(f"{'#':>2} {'Archetype':25s} | {'W-L':7s} {'WR':6s} | {'P1/P2':9s} | {'Trn':4s} {'Atk':4s} {'Ply':4s} {'Evo':4s} {'Eff':4s} {'Mem':4s} | {'HumShare':8s} {'HumConv':7s}")
    for i, r in enumerate(rows, 1):
        wl = f"{r['wins']}-{r['losses']}"
        p12 = f"{int(r['p1_wr']*100):2d}/{int(r['p2_wr']*100):2d}"
        print(
            f"{i:2d} {r['archetype']:25s} | {wl:7s} {r['wr']*100:5.1f}% | {p12:9s} | "
            f"{r['avg_turns']:4.1f} {r['attacks_pg']:4.1f} {r['plays_pg']:4.1f} {r['digivolves_pg']:4.1f} {r['effects_pg']:4.1f} {r['mem_passed']:4.2f} | "
            f"{r['human_meta_share']*100:6.2f}%  {r['human_conv_rate']*100:5.1f}%"
        )
    print(f"\nSaved full matrix -> {args.out}")


if __name__ == "__main__":
    main()
