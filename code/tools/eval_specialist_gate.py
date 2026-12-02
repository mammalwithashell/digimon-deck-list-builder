"""Paired heldout field + mirror specialist promotion gate (Common Random Numbers).

Evaluates a challenger specialist against an archetype's incumbent champion on:
  1. Paired Heldout Field A/B: both candidate and incumbent pilot the archetype's
     unseen heldout decklists against all other archetypes' unseen heldout
     decklists, each piloted by its archetype-locked league champion, under
     identical `(seed, my_deck, opp_deck, opp_model, seat)` conditions.
  2. Paired Heldout Mirror: both models play paired play/draw mirrors on the
     archetype's unseen heldout decklists as a secondary sanity check.

Matching `(seed, deck, opp_deck, opp_model, seat)` cancels draw luck and seat
bias, letting promotion decisions score paired discordant flips alongside
overall heldout field win rate.
"""
from __future__ import annotations

import argparse
import json
import math
import os
import time
from concurrent.futures import ProcessPoolExecutor, as_completed
from pathlib import Path
from typing import Any, Optional

import numpy as np

from tools.run_v3_hybrid_campaign import _slugify_archetype, infer_opponent_decks


def _extract_archetype_name(entry: dict[str, Any]) -> str:
    raw = str(
        entry.get("archetype_name")
        or entry.get("archetype")
        or entry.get("name")
        or ""
    ).strip()
    if ":sha256:" in raw:
        raw = raw.split(":sha256:", 1)[0].strip()
    elif ":" in raw:
        raw = raw.split(":", 1)[0].strip()
    return raw


def load_decks_by_archetype(decks_json: Path) -> dict[str, list[list[str]]]:
    """Load decklists grouped by canonical archetype name (preserving order)."""
    if not decks_json.is_file():
        return {}
    raw = json.loads(decks_json.read_text(encoding="utf-8"))
    grouped: dict[str, list[list[str]]] = {}
    if isinstance(raw, list):
        for item in raw:
            if not isinstance(item, dict):
                continue
            arch = _extract_archetype_name(item)
            cards = item.get("cards")
            if arch and isinstance(cards, list) and cards:
                grouped.setdefault(arch, []).append([str(c) for c in cards])
    elif isinstance(raw, dict):
        deck_map = raw.get("decks", raw)
        if isinstance(deck_map, dict):
            for k, v in deck_map.items():
                arch = str(k).split(":sha256:", 1)[0].split(":", 1)[0].strip()
                cards = v.get("cards") if isinstance(v, dict) else v
                if arch and isinstance(cards, list) and cards:
                    grouped.setdefault(arch, []).append([str(c) for c in cards])
    return grouped


def resolve_archetype_key(target: str, available: list[str]) -> Optional[str]:
    """Find canonical archetype key in `available` matching `target` by exact or slug match."""
    if target in available:
        return target
    target_slug = _slugify_archetype(target)
    for name in available:
        if _slugify_archetype(name) == target_slug:
            return name
    return None


def resolve_league_champions(
    league_dir: Optional[Path],
    available_archetypes: list[str],
    *,
    fallback_opponent: Optional[Path] = None,
) -> dict[str, Path]:
    """Map each archetype in `available_archetypes` to its locked champion ONNX path."""
    resolved: dict[str, Path] = {}
    if league_dir is not None and league_dir.is_dir():
        candidates = sorted(
            p for p in league_dir.glob("*.onnx")
            if p.is_file() and not p.name.endswith(".value.onnx")
        )
        for onnx_path in candidates:
            locked = infer_opponent_decks(onnx_path.stem, onnx_path, available_archetypes)
            if locked and len(locked) == 1:
                resolved.setdefault(locked[0], onnx_path)
    if fallback_opponent is not None and fallback_opponent.is_file():
        for arch in available_archetypes:
            resolved.setdefault(arch, fallback_opponent)
    return resolved


def mcnemar_exact_two_sided(cand_only_wins: int, inc_only_wins: int) -> float:
    """Exact two-sided binomial McNemar p-value for paired discordant flips."""
    b = max(0, int(cand_only_wins))
    c = max(0, int(inc_only_wins))
    n = b + c
    if n == 0:
        return 1.0
    k = min(b, c)
    tail = sum(math.comb(n, i) for i in range(k + 1)) / (2 ** n)
    return min(1.0, 2.0 * tail)


def build_paired_field_schedule(
    archetype: str,
    my_decks: list[list[str]],
    opp_decks_by_arch: dict[str, list[list[str]]],
    opp_models_by_arch: dict[str, Path],
    *,
    games_per_opponent: int = 2,
    seed: int = 81000,
) -> list[dict[str, Any]]:
    """Build deterministic Common-Random-Numbers paired field matchups.

    Each entry defines one `(seed, my_deck, opp_deck, opp_model, seat)` pairing
    played identically by BOTH candidate and incumbent.
    """
    if not my_decks:
        raise ValueError(f"No heldout/fallback decklists found for archetype {archetype!r}")
    target_slug = _slugify_archetype(archetype)
    opp_archs = sorted(
        a for a in opp_decks_by_arch
        if _slugify_archetype(a) != target_slug and opp_decks_by_arch[a] and a in opp_models_by_arch
    )
    if not opp_archs:
        raise ValueError(f"No opponent archetypes with both decklists and champions available for {archetype!r}")

    schedule: list[dict[str, Any]] = []
    idx = 0
    for opp_i, opp_arch in enumerate(opp_archs):
        o_decks = opp_decks_by_arch[opp_arch]
        o_model = str(opp_models_by_arch[opp_arch])
        for g_i in range(max(1, int(games_per_opponent))):
            seat = 1 if (g_i % 2 == 0) else 2
            my_deck = my_decks[(opp_i + g_i // 2) % len(my_decks)]
            opp_deck = o_decks[(g_i // 2) % len(o_decks)]
            game_seed = int(seed + opp_i * 101 + g_i * 17)
            schedule.append({
                "idx": idx,
                "opp_arch": opp_arch,
                "seat": seat,
                "seed": game_seed,
                "my_deck": my_deck,
                "opp_deck": opp_deck,
                "opp_model": o_model,
            })
            idx += 1
    return schedule


def decide_specialist_promotion(
    *,
    field_wins_cand: int,
    field_wins_inc: int,
    field_games: int,
    mirror_wins_cand: int = 0,
    mirror_wins_inc: int = 0,
    mirror_games: int = 0,
    min_field_wr_delta: float = 0.0,
    mirror_floor: float = 0.30,
) -> tuple[bool, str]:
    """Decide whether candidate beats incumbent on paired heldout field + mirror guardrail."""
    fg = max(1, int(field_games))
    wr_cand = field_wins_cand / fg
    wr_inc = field_wins_inc / fg
    wr_delta = wr_cand - wr_inc

    if mirror_games > 0:
        mirror_wr = mirror_wins_cand / mirror_games
        if mirror_wr < mirror_floor:
            return (
                False,
                f"mirror_floor_breach (mirror_wr={mirror_wr:.3f} < {mirror_floor:.3f}, field_delta={wr_delta:+.3f})",
            )

    if field_wins_cand > field_wins_inc and wr_delta > min_field_wr_delta:
        return (
            True,
            f"field_win ({field_wins_cand}/{fg} vs {field_wins_inc}/{fg}, delta={wr_delta:+.3f})",
        )

    if field_wins_cand == field_wins_inc and min_field_wr_delta <= 0.0 and mirror_games > 0:
        if mirror_wins_cand > mirror_wins_inc:
            return (
                True,
                f"field_tie_mirror_tiebreak (field={field_wins_cand}/{fg}, mirror={mirror_wins_cand}-{mirror_wins_inc})",
            )
        return (
            False,
            f"field_tie_mirror_not_won (field={field_wins_cand}/{fg}, mirror={mirror_wins_cand}-{mirror_wins_inc})",
        )

    return (
        False,
        f"field_not_won ({field_wins_cand}/{fg} vs {field_wins_inc}/{fg}, delta={wr_delta:+.3f})",
    )


def _play_single_game(
    p1_policy: Any,
    p2_policy: Any,
    deck1: list[str],
    deck2: list[str],
    *,
    seed: int,
    profile: str,
    max_steps: int,
) -> int:
    """Return winner_id (1 or 2), or 0 for draw/cap."""
    import digimon_engine

    g = digimon_engine.RustHeadlessGame(deck1, deck2, False, False, False, int(seed), profile)
    p1_policy.reset()
    p2_policy.reset()
    steps = 0
    while not g.is_game_over and steps < max_steps:
        pid = int(g.current_player_id)
        obs, mask = g.get_board_tensor_and_mask(pid)
        pol = p1_policy if pid == 1 else p2_policy
        act = int(pol.predict(np.asarray(obs, dtype=np.float32), np.asarray(mask, dtype=np.float32), deterministic=True))
        g.step(act)
        steps += 1
    if not g.is_game_over or g.winner_id not in (1, 2):
        return 0
    return int(g.winner_id)


def _paired_field_worker(
    args_tuple: tuple[str, str, list[dict[str, Any]], str, int],
) -> list[dict[str, Any]]:
    """Run a chunk of Common-Random-Numbers paired field matchups with cached ONNX sessions."""
    os.environ.setdefault("OMP_NUM_THREADS", "1")
    os.environ.setdefault("MKL_NUM_THREADS", "1")
    os.environ.setdefault("OPENBLAS_NUM_THREADS", "1")
    from digimon_gym.inference.onnx_policy import OnnxLstmPolicy

    cand_onnx, inc_onnx, tasks, profile, max_steps = args_tuple
    cache: dict[str, Any] = {}

    def get_policy(path: str) -> Any:
        pol = cache.get(path)
        if pol is None:
            pol = OnnxLstmPolicy(path)
            cache[path] = pol
        return pol

    p_cand = get_policy(cand_onnx)
    p_inc = get_policy(inc_onnx)

    results: list[dict[str, Any]] = []
    for t in tasks:
        p_opp = get_policy(t["opp_model"])
        seat = int(t["seat"])
        sd = int(t["seed"])
        if seat == 1:
            d1, d2 = t["my_deck"], t["opp_deck"]
            w_cand_raw = _play_single_game(p_cand, p_opp, d1, d2, seed=sd, profile=profile, max_steps=max_steps)
            w_inc_raw = _play_single_game(p_inc, p_opp, d1, d2, seed=sd, profile=profile, max_steps=max_steps)
        else:
            d1, d2 = t["opp_deck"], t["my_deck"]
            w_cand_raw = _play_single_game(p_opp, p_cand, d1, d2, seed=sd, profile=profile, max_steps=max_steps)
            w_inc_raw = _play_single_game(p_opp, p_inc, d1, d2, seed=sd, profile=profile, max_steps=max_steps)

        cand_outcome = "draw" if w_cand_raw == 0 else ("win" if w_cand_raw == seat else "loss")
        inc_outcome = "draw" if w_inc_raw == 0 else ("win" if w_inc_raw == seat else "loss")
        results.append({
            "idx": t["idx"],
            "opp_arch": t["opp_arch"],
            "seat": seat,
            "seed": sd,
            "cand": cand_outcome,
            "inc": inc_outcome,
        })
    return results


def _mirror_worker(
    args_tuple: tuple[str, str, list[list[str]], list[int], str, int],
) -> tuple[int, int, int]:
    os.environ.setdefault("OMP_NUM_THREADS", "1")
    os.environ.setdefault("MKL_NUM_THREADS", "1")
    os.environ.setdefault("OPENBLAS_NUM_THREADS", "1")
    from digimon_gym.inference.onnx_policy import OnnxLstmPolicy

    cand_onnx, inc_onnx, decks_list, seeds, profile, max_steps = args_tuple
    p_cand = OnnxLstmPolicy(cand_onnx)
    p_inc = OnnxLstmPolicy(inc_onnx)
    w_cand = w_inc = draws = 0
    for idx, sd in enumerate(seeds):
        dk = decks_list[idx % len(decks_list)]
        for side in (0, 1):
            p1, p2 = (p_cand, p_inc) if side == 0 else (p_inc, p_cand)
            winner = _play_single_game(p1, p2, dk, dk, seed=sd + side, profile=profile, max_steps=max_steps)
            if winner == 0:
                draws += 1
            elif (winner == 1 and side == 0) or (winner == 2 and side == 1):
                w_cand += 1
            else:
                w_inc += 1
    return w_cand, w_inc, draws


def evaluate_paired_heldout_gate(
    *,
    archetype: str,
    candidate_onnx: Path,
    incumbent_onnx: Path,
    heldout_decks_json: Path,
    league_dir: Optional[Path] = None,
    fallback_decks_json: Optional[Path] = None,
    fallback_opponent_onnx: Optional[Path] = None,
    games_per_opponent: int = 2,
    mirror_pairs: int = 10,
    min_field_wr_delta: float = 0.0,
    mirror_floor: float = 0.30,
    profile: str = "standard_v3",
    max_steps: int = 600,
    workers: int = 6,
    seed: int = 81000,
) -> dict[str, Any]:
    """Run full Common-Random-Numbers Paired Heldout Field + Mirror gate."""
    t0 = time.time()
    heldout_map = load_decks_by_archetype(heldout_decks_json)
    fallback_map = load_decks_by_archetype(fallback_decks_json) if fallback_decks_json else {}

    all_archs = sorted(set(heldout_map) | set(fallback_map))
    canon_arch = resolve_archetype_key(archetype, all_archs)
    if canon_arch is None:
        raise ValueError(f"Archetype {archetype!r} not found in {heldout_decks_json}")

    my_decks = heldout_map.get(canon_arch) or fallback_map.get(canon_arch, [])[:4]
    used_heldout_for_self = bool(heldout_map.get(canon_arch))

    opp_decks_map = {a: (heldout_map.get(a) or fallback_map.get(a, [])[:2]) for a in all_archs}
    fallback_opp = fallback_opponent_onnx if (fallback_opponent_onnx and fallback_opponent_onnx.is_file()) else incumbent_onnx
    opp_models = resolve_league_champions(league_dir, all_archs, fallback_opponent=fallback_opp)

    schedule = build_paired_field_schedule(
        canon_arch,
        my_decks,
        opp_decks_map,
        opp_models,
        games_per_opponent=games_per_opponent,
        seed=seed,
    )

    n_workers = max(1, min(int(workers), len(schedule)))
    chunks = [schedule[i::n_workers] for i in range(n_workers) if schedule[i::n_workers]]
    field_rows: list[dict[str, Any]] = []
    with ProcessPoolExecutor(max_workers=len(chunks)) as ex:
        futs = [
            ex.submit(_paired_field_worker, (str(candidate_onnx), str(incumbent_onnx), ch, profile, max_steps))
            for ch in chunks
        ]
        for f in as_completed(futs):
            field_rows.extend(f.result())
    field_rows.sort(key=lambda r: r["idx"])

    fw_cand = sum(1 for r in field_rows if r["cand"] == "win")
    fl_cand = sum(1 for r in field_rows if r["cand"] == "loss")
    fd_cand = sum(1 for r in field_rows if r["cand"] == "draw")
    fw_inc = sum(1 for r in field_rows if r["inc"] == "win")
    fl_inc = sum(1 for r in field_rows if r["inc"] == "loss")
    fd_inc = sum(1 for r in field_rows if r["inc"] == "draw")

    both_win = sum(1 for r in field_rows if r["cand"] == "win" and r["inc"] == "win")
    both_loss = sum(1 for r in field_rows if r["cand"] == "loss" and r["inc"] == "loss")
    cand_only_win = sum(1 for r in field_rows if r["cand"] == "win" and r["inc"] != "win")
    inc_only_win = sum(1 for r in field_rows if r["inc"] == "win" and r["cand"] != "win")

    per_opp: dict[str, dict[str, int]] = {}
    for r in field_rows:
        rec = per_opp.setdefault(r["opp_arch"], {"games": 0, "cand_wins": 0, "inc_wins": 0, "net": 0})
        rec["games"] += 1
        if r["cand"] == "win":
            rec["cand_wins"] += 1
        if r["inc"] == "win":
            rec["inc_wins"] += 1
        rec["net"] = rec["cand_wins"] - rec["inc_wins"]

    mw_cand = mw_inc = m_draws = 0
    if mirror_pairs > 0:
        m_seeds = [seed + 50_000 + i * 19 for i in range(mirror_pairs)]
        m_workers = max(1, min(int(workers), len(m_seeds)))
        m_chunks = [m_seeds[i::m_workers] for i in range(m_workers) if m_seeds[i::m_workers]]
        with ProcessPoolExecutor(max_workers=len(m_chunks)) as ex:
            futs = [
                ex.submit(_mirror_worker, (str(candidate_onnx), str(incumbent_onnx), my_decks, ch, profile, max_steps))
                for ch in m_chunks
            ]
            for f in as_completed(futs):
                wc, wi, dr = f.result()
                mw_cand += wc
                mw_inc += wi
                m_draws += dr

    field_games = len(field_rows)
    mirror_games = mw_cand + mw_inc + m_draws
    promote, reason = decide_specialist_promotion(
        field_wins_cand=fw_cand,
        field_wins_inc=fw_inc,
        field_games=field_games,
        mirror_wins_cand=mw_cand,
        mirror_wins_inc=mw_inc,
        mirror_games=mirror_games,
        min_field_wr_delta=min_field_wr_delta,
        mirror_floor=mirror_floor,
    )
    elapsed = round(time.time() - t0, 2)
    return {
        "archetype": canon_arch,
        "candidate": str(candidate_onnx),
        "incumbent": str(incumbent_onnx),
        "used_heldout_decks_for_self": used_heldout_for_self,
        "opponent_archetypes": len(per_opp),
        "field": {
            "paired_games": field_games,
            "wins_cand": fw_cand,
            "losses_cand": fl_cand,
            "draws_cand": fd_cand,
            "wr_cand": round(fw_cand / max(1, field_games), 4),
            "wins_inc": fw_inc,
            "losses_inc": fl_inc,
            "draws_inc": fd_inc,
            "wr_inc": round(fw_inc / max(1, field_games), 4),
            "wr_delta": round((fw_cand - fw_inc) / max(1, field_games), 4),
            "both_win": both_win,
            "both_loss": both_loss,
            "cand_only_win": cand_only_win,
            "inc_only_win": inc_only_win,
            "net_flips": cand_only_win - inc_only_win,
            "mcnemar_p": round(mcnemar_exact_two_sided(cand_only_win, inc_only_win), 4),
        },
        "mirror": {
            "games": mirror_games,
            "wins_cand": mw_cand,
            "wins_inc": mw_inc,
            "draws": m_draws,
            "wr_cand": round(mw_cand / max(1, mirror_games), 4) if mirror_games else None,
        },
        "promote": promote,
        "decision_reason": reason,
        "per_opponent": per_opp,
        "elapsed_seconds": elapsed,
    }


def main() -> None:
    ap = argparse.ArgumentParser(description="Paired heldout field + mirror specialist promotion gate")
    ap.add_argument("--archetype", required=True)
    ap.add_argument("--candidate", type=Path, required=True)
    ap.add_argument("--incumbent", type=Path, required=True)
    ap.add_argument("--heldout-decks", type=Path, required=True)
    ap.add_argument("--fallback-decks", type=Path, default=None)
    ap.add_argument("--league-dir", type=Path, default=None)
    ap.add_argument("--fallback-opponent", type=Path, default=None)
    ap.add_argument("--games-per-opponent", type=int, default=2)
    ap.add_argument("--mirror-pairs", type=int, default=10)
    ap.add_argument("--min-field-wr-delta", type=float, default=0.0)
    ap.add_argument("--mirror-floor", type=float, default=0.30)
    ap.add_argument("--profile", default="standard_v3")
    ap.add_argument("--max-steps", type=int, default=600)
    ap.add_argument("--workers", type=int, default=6)
    ap.add_argument("--seed", type=int, default=81000)
    ap.add_argument("--out-json", type=Path, default=None)
    args = ap.parse_args()

    res = evaluate_paired_heldout_gate(
        archetype=args.archetype,
        candidate_onnx=args.candidate,
        incumbent_onnx=args.incumbent,
        heldout_decks_json=args.heldout_decks,
        league_dir=args.league_dir,
        fallback_decks_json=args.fallback_decks,
        fallback_opponent_onnx=args.fallback_opponent,
        games_per_opponent=args.games_per_opponent,
        mirror_pairs=args.mirror_pairs,
        min_field_wr_delta=args.min_field_wr_delta,
        mirror_floor=args.mirror_floor,
        profile=args.profile,
        max_steps=args.max_steps,
        workers=args.workers,
        seed=args.seed,
    )
    f = res["field"]
    m = res["mirror"]
    print(
        f"[gate] {res['archetype']} ({res['elapsed_seconds']:.1f}s) -> "
        f"{'PROMOTE' if res['promote'] else 'KEEP INCUMBENT'} ({res['decision_reason']})\n"
        f"  Field ({f['paired_games']} paired vs {res['opponent_archetypes']} locked champs): "
        f"cand {f['wins_cand']}-{f['losses_cand']}-{f['draws_cand']} ({100*f['wr_cand']:.1f}%) vs "
        f"inc {f['wins_inc']}-{f['losses_inc']}-{f['draws_inc']} ({100*f['wr_inc']:.1f}%) | "
        f"delta {100*f['wr_delta']:+.1f}% | flips +{f['cand_only_win']}/-{f['inc_only_win']} (McNemar p={f['mcnemar_p']:.4f})\n"
        f"  Mirror ({m['games']} games): {m['wins_cand']}-{m['wins_inc']}-{m['draws']}"
        + (f" ({100*m['wr_cand']:.1f}%)" if m["wr_cand"] is not None else ""),
        flush=True,
    )
    if args.out_json is not None:
        args.out_json.parent.mkdir(parents=True, exist_ok=True)
        args.out_json.write_text(json.dumps(res, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
