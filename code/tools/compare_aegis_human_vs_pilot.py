"""Compare human Aegis replays against v3 specialist & generalist pilots on the exact same deal.

For each human (non-bot) Aegis RecordingV1 replay where both seats map to completed
v3 specialist archetypes:
1. Extracts exact human game metrics (winner, turns, actions, promote rate, attacks, memory passed).
2. Reconstructs the exact post-mulligan initial state via
   `RustReplaySession.from_dcgo_jsonl` -> `to_scenario()` -> `RustHeadlessGame.apply_scenario()`
   (identical opening hands, security stacks, draw order, egg decks, and first player).
3. Plays the exact same deal out with:
   - `v3_spec` vs `v3_spec` (seat-specific specialists, greedy argmax policy-only)
   - `v3_gen6` vs `v3_gen6` (generalist, greedy argmax policy-only)
4. Runs lockstep human-state action agreement: feeds each human decision state into the
   corresponding `v3_spec` (maintaining continuous LSTM hidden state) and records top-1,
   top-3, mean assigned probability, phase-level agreement, and top concrete divergences.
"""

from __future__ import annotations

import argparse
import json
import sys
from collections import defaultdict
from pathlib import Path
from typing import Any

import numpy as np

import digimon_engine
from digimon_gym.inference.onnx_policy import OnnxLstmPolicy

# Map Aegis manifest archetype labels (primary or runner-up) -> Phase-3 specialist slug
ARCHETYPE_ALIAS_TO_SLUG: dict[str, str] = {
    "Adventure Omni": "adventure-omni",
    "Adventure": "adventure-omni",
    "Chronicle": "chronicle",
    "Alphamon (Tribal)": "chronicle",
    "Chronomon": "chronomon",
    "Dynasmon": "dynasmon",
    "Examon": "examon",
    "Galacticmon": "galacticmon",
    "Gallantmon": "gallantmon",
    "Dukemon": "gallantmon",
    "Glowing Dawn": "glowing-dawn",
    "BeatBreak": "glowing-dawn",
    "Imperialdramon (UG)": "imperialdramon-ug",
    "Blue Green Imperialdramon": "imperialdramon-ug",
    "BG Imperial": "imperialdramon-ug",
    "Jesmon": "jesmon",
    "BT23 Jesmon": "jesmon",
    "Gankoo Turtle": "jesmon",
    "Light Hybrid": "light-hybrid",
    "Medusamon": "medusamon",
    "Metal Empire": "metal-empire",
    "Rose Rave": "rose-rave",
    "DATS RoseRave": "rose-rave",
    "DATA SQUAD Ravemon": "rose-rave",
    "DATS Ravemon": "rose-rave",
    "Royal Knights": "royal-knights",
    "RoyalKnight": "royal-knights",
    "ShineGreymon Data Squad": "shinegreymon-data-squad",
    "SW": "sw",
    "Saiyu Warriors": "sw",
    "TS Gear Forest": "ts-gear-forest",
    "TS Jupitermon": "ts-jupitermon",
    "Jupitermon": "ts-jupitermon",
    "TS Mervamon": "ts-mervamon",
    "TS Merva": "ts-mervamon",
    "TS Plutomon": "ts-plutomon",
    "TS Vulcanusmon": "ts-vulcanusmon",
    "Three Musketeers": "three-musketeers",
    "3M": "three-musketeers",
    "Beelstar Titans": "three-musketeers",
    "Toho Braves": "toho-braves",
    "TB": "toho-braves",
    "UlforceVeedramon": "ulforceveedramon",
    "Virus Busters": "virus-busters",
}


def resolve_slug(arch_info: dict[str, Any] | None, available_slugs: set[str]) -> tuple[str | None, str]:
    if not arch_info:
        return None, "?"
    primary = str(arch_info.get("archetype") or "")
    runner = str(arch_info.get("runner_up") or "")
    for label in (primary, runner):
        slug = ARCHETYPE_ALIAS_TO_SLUG.get(label)
        if slug and slug in available_slugs:
            return slug, primary
    return None, primary


def masked_softmax(logits: np.ndarray, mask: np.ndarray) -> np.ndarray:
    valid = mask > 0.5
    out = np.zeros_like(logits, dtype=np.float64)
    if not np.any(valid):
        return out
    sub = logits[valid].astype(np.float64)
    sub -= np.max(sub)
    ex = np.exp(sub)
    out[valid] = ex / np.sum(ex)
    return out


def step_policy_probs(policy: OnnxLstmPolicy, obs: np.ndarray, mask: np.ndarray) -> tuple[int, np.ndarray, float | None]:
    obs_b = obs.reshape(1, -1).astype(np.float32)
    out_names = [o.name for o in policy.session.get_outputs()]
    fetch = ["logits", "h_out", "c_out"] + (["value"] if "value" in out_names else [])
    res = policy.session.run(fetch, {"obs": obs_b, "h_in": policy.h, "c_in": policy.c})
    logits, h_out, c_out = res[0][0], res[1], res[2]
    val = float(res[3].reshape(-1)[0]) if len(res) > 3 else None
    policy.h, policy.c = h_out, c_out
    probs = masked_softmax(logits, mask)
    valid_idx = np.flatnonzero(mask > 0.5)
    best_a = int(valid_idx[int(np.argmax(logits[valid_idx]))]) if len(valid_idx) else 62
    return best_a, probs, val


def action_bucket(action_id: int, phase: str) -> str:
    if phase == "Breeding":
        if action_id == 60:
            return "hatch"
        if action_id == 61:
            return "promote"
        return "stay"
    if action_id == 62:
        return "pass"
    if 0 <= action_id < 30:
        return "play"
    if 100 <= action_id < 400:
        return "attack"
    if 400 <= action_id < 1000:
        return "digivolve"
    return "other"


def extract_human_metrics(jsonl_lines: list[str]) -> dict[str, Any]:
    rows = [json.loads(ln) for ln in jsonl_lines if ln.strip()]
    header = rows[0]
    actions = [r for r in rows if r.get("type") == "action"]
    end = next((r for r in reversed(rows) if r.get("type") == "game_end"), {})

    promotes = 0
    stays = 0
    hatches = 0
    attacks = 0
    plays = 0
    digivolves = 0
    passes = 0
    turns = 1
    prev_actor = None
    mem_passed: list[int] = []
    for r in actions:
        ph = str(r.get("phase") or "")
        aid = int(r["action_id"])
        if ph == "Mulligan":
            continue
        if ph == "Breeding":
            if aid == 60:
                hatches += 1
            elif aid == 61:
                promotes += 1
            else:
                stays += 1
        elif ph == "Main":
            b = action_bucket(aid, ph)
            if b == "attack":
                attacks += 1
            elif b == "play":
                plays += 1
            elif b == "digivolve":
                digivolves += 1
            elif b == "pass":
                passes += 1
        # Track turn changes via Breeding phase starts
        if ph == "Breeding" and prev_actor is not None and r["actor"] != prev_actor:
            turns += 1
        if ph == "Breeding":
            prev_actor = r["actor"]
        mem_after = r.get("memory")
        if mem_after is not None and isinstance(mem_after, (int, float)) and mem_after < 0 and ph == "Main":
            mem_passed.append(int(abs(mem_after)))

    winner_raw = end.get("winner")
    winner = int(winner_raw) + 1 if winner_raw in (0, 1) else None
    return {
        "winner_p": winner,
        "actions": len(actions),
        "turns_est": turns,
        "hatches": hatches,
        "promotes": promotes,
        "stays": stays,
        "promote_rate": round(promotes / max(1, promotes + stays), 3),
        "attacks": attacks,
        "plays": plays,
        "digivolves": digivolves,
        "avg_mem_passed": round(float(np.mean(mem_passed)), 2) if mem_passed else 0.0,
    }


def play_pilot_from_scenario(
    d1: list[str],
    d2: list[str],
    scenario_dict: dict[str, Any],
    p1_pol: OnnxLstmPolicy,
    p2_pol: OnnxLstmPolicy,
    max_steps: int = 800,
) -> dict[str, Any]:
    g = digimon_engine.RustHeadlessGame(d1, d2, False, False, False, 42, "standard_v3")
    g.skip_mulligan()
    g.apply_scenario(json.dumps(scenario_dict))
    p1_pol.reset()
    p2_pol.reset()

    promotes = 0
    stays = 0
    hatches = 0
    attacks = 0
    plays = 0
    digivolves = 0
    steps = 0
    mem_passed: list[int] = []
    breeding_turns = 0

    while not g.is_game_over and steps < max_steps:
        rl = g.get_rl_state()
        pid = int(rl["current_player_id"])  # 1 or 2
        phase = str(rl["phase"])
        prev_turn = int(rl["turn_count"])
        mask = np.asarray(g.get_action_mask(), dtype=np.float32)
        obs = np.asarray(g.get_board_tensor(pid), dtype=np.float32)
        pol = p1_pol if pid == 1 else p2_pol

        best_a, _, _ = step_policy_probs(pol, obs, mask)

        if phase == "Breeding":
            if best_a == 60:
                hatches += 1
            elif best_a == 61:
                promotes += 1
                breeding_turns += 1
            else:
                stays += 1
                breeding_turns += 1
        elif phase == "Main":
            b = action_bucket(best_a, phase)
            if b == "attack":
                attacks += 1
            elif b == "play":
                plays += 1
            elif b == "digivolve":
                digivolves += 1

        g.step(best_a)
        steps += 1
        rl_after = g.get_rl_state()
        if int(rl_after["turn_count"]) > prev_turn:
            mem_passed.append(abs(int(rl_after["memory"])))

    rl_end = g.get_rl_state()
    p1_sec = int(rl_end["p1_security"])
    p2_sec = int(rl_end["p2_security"])
    w = g.winner_id
    return {
        "winner_p": int(w) if w in (1, 2) else None,
        "truncated": not g.is_game_over,
        "turns": int(rl_end["turn_count"]),
        "actions": steps,
        "final_sec": f"{p1_sec}-{p2_sec}",
        "hatches": hatches,
        "promotes": promotes,
        "stays": stays,
        "promote_rate": round(promotes / max(1, promotes + stays), 3),
        "attacks": attacks,
        "plays": plays,
        "digivolves": digivolves,
        "avg_mem_passed": round(float(np.mean(mem_passed)), 2) if mem_passed else 0.0,
    }


def lockstep_agreement(
    txt: str,
    d1: list[str],
    d2: list[str],
    p1_pol: OnnxLstmPolicy,
    p2_pol: OnnxLstmPolicy,
) -> dict[str, Any]:
    rows = [json.loads(ln) for ln in txt.splitlines() if ln.strip()]
    action_rows = [r for r in rows if r.get("type") == "action"]
    # Find first post-mulligan step
    start_idx = 0
    while start_idx < len(action_rows) and action_rows[start_idx].get("phase") == "Mulligan":
        start_idx += 1

    sess = digimon_engine.RustReplaySession.from_dcgo_jsonl(txt)
    sess.seek(start_idx)
    sc0 = sess.to_scenario()

    g = digimon_engine.RustHeadlessGame(d1, d2, False, False, False, sc0.get("seed") or 42, "standard_v3")
    g.skip_mulligan()
    g.apply_scenario(json.dumps(sc0))
    p1_pol.reset()
    p2_pol.reset()

    total_nf = 0
    top1_hits = 0
    top3_hits = 0
    human_probs: list[float] = []
    by_phase: dict[str, list[int]] = defaultdict(lambda: [0, 0])  # [hits, total]
    divergences: list[dict[str, Any]] = []
    desynced = False

    for r in action_rows[start_idx:]:
        if g.is_game_over:
            break
        ha = int(r["action_id"])
        mask = np.asarray(g.get_action_mask(), dtype=np.float32)
        # Auto-advance any engine-forced 1-action steps (e.g. 1-card SelectPermutation)
        auto_guard = 0
        while mask[ha] <= 0.5 and int((mask > 0.5).sum()) == 1 and auto_guard < 8 and not g.is_game_over:
            only_a = int(np.flatnonzero(mask > 0.5)[0])
            g.step(only_a)
            mask = np.asarray(g.get_action_mask(), dtype=np.float32)
            auto_guard += 1
        if g.is_game_over or mask[ha] <= 0.5:
            if not g.is_game_over:
                desynced = True
            break
        rl = g.get_rl_state()
        pid = int(rl["current_player_id"])
        phase = str(rl["phase"])
        turn = int(rl["turn_count"])
        obs = np.asarray(g.get_board_tensor(pid), dtype=np.float32)
        pol = p1_pol if pid == 1 else p2_pol
        best_a, probs, val = step_policy_probs(pol, obs, mask)

        n_legal = int((mask > 0.5).sum())
        if n_legal >= 2:
            total_nf += 1
            hit1 = int(best_a == ha)
            top3 = np.argsort(probs)[-3:]
            hit3 = int(ha in top3)
            h_prob = float(probs[ha])
            b_prob = float(probs[best_a])
            top1_hits += hit1
            top3_hits += hit3
            human_probs.append(h_prob)
            p_key = phase if phase in ("Breeding", "Main") else ("Block/Counter" if "Block" in phase or "Counter" in phase else "Selection")
            by_phase[p_key][0] += hit1
            by_phase[p_key][1] += 1

            if not hit1 and (b_prob - h_prob) >= 0.45 and len(divergences) < 12:
                decoded = {int(a["action_id"]): a.get("label") or a.get("description") or str(a["action_id"]) for a in g.legal_decoded_actions()}
                divergences.append({
                    "turn": turn,
                    "player": pid,
                    "phase": phase,
                    "human_action": decoded.get(ha, f"id={ha}"),
                    "human_prob": round(h_prob, 3),
                    "pilot_action": decoded.get(best_a, f"id={best_a}"),
                    "pilot_prob": round(b_prob, 3),
                    "pilot_val": round(val, 3) if val is not None else None,
                })

        g.step(ha)

    return {
        "non_forced_decisions": total_nf,
        "top1_acc": round(top1_hits / max(1, total_nf), 3),
        "top3_acc": round(top3_hits / max(1, total_nf), 3),
        "mean_human_prob": round(float(np.mean(human_probs)), 3) if human_probs else 0.0,
        "desynced": desynced,
        "by_phase": {k: {"hits": v[0], "total": v[1], "acc": round(v[0] / max(1, v[1]), 3)} for k, v in sorted(by_phase.items())},
        "top_divergences": divergences[:6],
    }


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--aegis-dir", type=Path, default=Path(r"C:\Users\james\Documents\digimon-deck-list-builder-1\runs\aegis_replays"))
    ap.add_argument("--phase3-dir", type=Path, default=Path(r"C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3-ex13-entity\phase3_specialists"))
    ap.add_argument("--gen6-onnx", type=Path, default=Path(r"C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3-ex13-entity\models\v3_gen6.onnx"))
    ap.add_argument("--out", type=Path, default=Path(r"C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3-ex13-entity\aegis_human_vs_pilot.json"))
    ap.add_argument("--include-bots", action="store_true")
    args = ap.parse_args()

    manifest = json.loads((args.aegis_dir / "manifest.json").read_text(encoding="utf-8"))
    by_id = {r["id"]: r for r in manifest["records"]}

    spec_dir = args.phase3_dir / "specialists"
    available_onnx: dict[str, Path] = {}
    for d in spec_dir.iterdir():
        ox = d / f"{d.name}_v3_spec.onnx"
        if ox.exists():
            available_onnx[d.name] = ox
    print(f"Loaded {len(available_onnx)} completed v3 specialist ONNX models.")

    policy_cache: dict[str, OnnxLstmPolicy] = {}

    def get_pol(path: Path) -> OnnxLstmPolicy:
        key = str(path)
        if key not in policy_cache:
            policy_cache[key] = OnnxLstmPolicy(key)
        return policy_cache[key]

    gen6_p1 = OnnxLstmPolicy(str(args.gen6_onnx))
    gen6_p2 = OnnxLstmPolicy(str(args.gen6_onnx))

    results: list[dict[str, Any]] = []
    for cf in sorted((args.aegis_dir / "converted").glob("*.jsonl")):
        rid = cf.name.split(".")[0]
        rec = by_id.get(rid, {})
        mode = str(rec.get("mode", "?"))
        if mode == "bot" and not args.include_bots:
            continue
        s0, l0 = resolve_slug(rec.get("seat0_archetype"), set(available_onnx.keys()))
        s1, l1 = resolve_slug(rec.get("seat1_archetype"), set(available_onnx.keys()))
        if not s0 or not s1:
            continue

        txt = cf.read_text(encoding="utf-8")
        lines = txt.splitlines()
        header = json.loads(lines[0])
        d1 = list(header["my_egg_deck"]) + list(header["my_deck_post_shuffle"])
        d2 = list(header["opp_egg_deck"]) + list(header["opp_deck_post_shuffle"])

        # Extract exact post-mulligan initial state
        action_rows = [json.loads(ln) for ln in lines[1:] if ln.strip() and json.loads(ln).get("type") == "action"]
        start_idx = 0
        while start_idx < len(action_rows) and action_rows[start_idx].get("phase") == "Mulligan":
            start_idx += 1

        sess = digimon_engine.RustReplaySession.from_dcgo_jsonl(txt)
        sess.seek(start_idx)
        sc0 = sess.to_scenario()

        human = extract_human_metrics(lines)
        # Need distinct policy instances when mirror match so LSTM hidden states don't collide!
        spec_p1 = OnnxLstmPolicy(str(available_onnx[s0]))
        spec_p2 = OnnxLstmPolicy(str(available_onnx[s1]))

        v3_spec_sim = play_pilot_from_scenario(d1, d2, sc0, spec_p1, spec_p2)
        v3_gen6_sim = play_pilot_from_scenario(d1, d2, sc0, gen6_p1, gen6_p2)
        agree = lockstep_agreement(txt, d1, d2, spec_p1, spec_p2)

        row = {
            "replay_id": rid,
            "mode": mode,
            "p1_slug": s0,
            "p2_slug": s1,
            "p1_label": l0,
            "p2_label": l1,
            "human": human,
            "v3_spec": v3_spec_sim,
            "v3_gen6": v3_gen6_sim,
            "agreement": agree,
        }
        results.append(row)
        print(
            f"[{rid[:8]} | {mode:6s}] {s0:16s} vs {s1:16s} | "
            f"Win H:P{human['winner_p']} S:P{v3_spec_sim['winner_p']} G:P{v3_gen6_sim['winner_p']} | "
            f"Prom H:{human['promote_rate']*100:4.0f}% S:{v3_spec_sim['promote_rate']*100:4.0f}% G:{v3_gen6_sim['promote_rate']*100:4.0f}% | "
            f"Agree top1={agree['top1_acc']*100:4.1f}% top3={agree['top3_acc']*100:4.1f}% (n={agree['non_forced_decisions']})"
        )

    # Aggregate summary
    if results:
        agg = {
            "games_matched": len(results),
            "winner_match_v3_spec": sum(1 for r in results if r["human"]["winner_p"] == r["v3_spec"]["winner_p"]),
            "winner_match_v3_gen6": sum(1 for r in results if r["human"]["winner_p"] == r["v3_gen6"]["winner_p"]),
            "mean_human_actions": round(float(np.mean([r["human"]["actions"] for r in results])), 1),
            "mean_spec_actions": round(float(np.mean([r["v3_spec"]["actions"] for r in results])), 1),
            "mean_gen6_actions": round(float(np.mean([r["v3_gen6"]["actions"] for r in results])), 1),
            "mean_human_promote_rate": round(float(np.mean([r["human"]["promote_rate"] for r in results])), 3),
            "mean_spec_promote_rate": round(float(np.mean([r["v3_spec"]["promote_rate"] for r in results])), 3),
            "mean_gen6_promote_rate": round(float(np.mean([r["v3_gen6"]["promote_rate"] for r in results])), 3),
            "mean_human_mem_passed": round(float(np.mean([r["human"]["avg_mem_passed"] for r in results])), 2),
            "mean_spec_mem_passed": round(float(np.mean([r["v3_spec"]["avg_mem_passed"] for r in results])), 2),
            "mean_gen6_mem_passed": round(float(np.mean([r["v3_gen6"]["avg_mem_passed"] for r in results])), 2),
            "mean_top1_acc": round(float(np.mean([r["agreement"]["top1_acc"] for r in results])), 3),
            "mean_top3_acc": round(float(np.mean([r["agreement"]["top3_acc"] for r in results])), 3),
            "mean_human_prob": round(float(np.mean([r["agreement"]["mean_human_prob"] for r in results])), 3),
        }
        # Phase totals
        phase_agg: dict[str, list[int]] = defaultdict(lambda: [0, 0])
        for r in results:
            for pk, pv in r["agreement"]["by_phase"].items():
                phase_agg[pk][0] += pv["hits"]
                phase_agg[pk][1] += pv["total"]
        agg["agreement_by_phase"] = {
            k: {"hits": v[0], "total": v[1], "acc": round(v[0] / max(1, v[1]), 3)}
            for k, v in sorted(phase_agg.items())
        }
    else:
        agg = {"games_matched": 0}

    payload = {"summary": agg, "games": results}
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(payload, indent=2), encoding="utf-8")
    print("\n=== AGGREGATE SUMMARY ===")
    print(json.dumps(agg, indent=2))
    print(f"Saved report -> {args.out}")


if __name__ == "__main__":
    main()
