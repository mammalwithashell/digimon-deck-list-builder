"""Mine human play patterns from Aegis & DCGO RecordingV1 JSONLs and export
`search-exam-v1` and standalone scenario test fixtures.

Pattern categories detected by `mine`:
  - LETHAL / SEC_BURST : >= 2 opponent security removed or game won on this turn
  - SWARM              : >= 2 net new bodies hit the active player's field on this turn
                         (key for Toho Braves, TS Mervamon, SW, Jesmon, Light Hybrid, etc.)
  - BOARD_CLEAR        : >= 2 opponent field bodies removed on this turn (control swings)
  - SETUP              : T1-T4 turn deploying a Tamer or Training/Boost/Option (especially
                         when paired with Stay-in-Raising)
"""

from __future__ import annotations

import argparse
import json
from collections import defaultdict
from pathlib import Path
from typing import Any

import digimon_engine


def load_card_meta(cards_json: Path) -> dict[str, dict[str, str]]:
    if not cards_json.exists():
        return {}
    raw = json.loads(cards_json.read_text(encoding="utf-8"))
    items = raw.values() if isinstance(raw, dict) else raw
    out: dict[str, dict[str, str]] = {}
    for c in items:
        cid = str(c.get("card_id") or c.get("id") or "")
        if not cid:
            continue
        out[cid] = {
            "name": str(c.get("card_name_eng") or c.get("name") or cid),
            "kind": str(c.get("card_kind") or c.get("type") or ""),
        }
    return out


def load_archetype_signatures(pools_json: Path | None) -> dict[str, set[str]]:
    if not pools_json or not pools_json.exists():
        return {}
    pools = json.loads(pools_json.read_text(encoding="utf-8"))
    sigs: dict[str, set[str]] = defaultdict(set)
    for d in pools:
        raw_name = str(d.get("archetype_name") or d.get("name") or "")
        arch = raw_name.split(":")[0].rsplit("_", 1)[0] if ":" in raw_name else raw_name.rsplit("_", 1)[0]
        sigs[arch].update(d.get("cards") or [])
    return sigs


def classify_deck(cards: list[str], sigs: dict[str, set[str]]) -> str:
    cset = set(cards)
    if not cset or not sigs:
        return "Unknown"
    best_arch, best_score = "Unknown", 0.0
    for arch, s in sigs.items():
        score = len(cset & s) / max(1, len(cset))
        if score > best_score:
            best_arch, best_score = arch, score
    return best_arch if best_score >= 0.42 else f"Other({best_arch})"


def _player_stats(st: dict[str, Any], p_key: str) -> tuple[int, int]:
    """Return (security_count, field_body_count) for player1/player2."""
    p = st.get(p_key) or {}
    sec_v = p.get("security")
    sec = len(sec_v) if isinstance(sec_v, list) else int(p.get("security_count", p.get("securityCount", 5)))
    fld_v = p.get("field") or p.get("battle_area") or p.get("battleArea") or []
    fld = len(fld_v) if isinstance(fld_v, list) else int(fld_v or 0)
    return sec, fld


def cmd_mine(args: argparse.Namespace) -> None:
    meta = load_card_meta(args.cards_json)
    sigs = load_archetype_signatures(args.pools_json)

    # Optional Aegis manifest lookup for exact mode filtering (skip bot games)
    aegis_manifest: dict[str, dict[str, Any]] = {}
    for d in args.dirs:
        mp = d.parent / "manifest.json"
        if mp.exists():
            m = json.loads(mp.read_text(encoding="utf-8"))
            for r in m.get("records") or []:
                aegis_manifest[str(r.get("id") or "")] = r

    def cname(cid: str) -> str:
        m = meta.get(cid)
        return f"{cid} {m['name']}" if (cid and m) else (cid or "?")

    def is_tamer(cid: str) -> bool:
        k = (meta.get(cid) or {}).get("kind", "").lower()
        return "tamer" in k or k == "1"

    def is_option(cid: str) -> bool:
        k = (meta.get(cid) or {}).get("kind", "").lower()
        return "option" in k or k == "2"

    by_arch: dict[str, list[dict[str, Any]]] = defaultdict(list)
    seen_files: set[str] = set()

    for d in args.dirs:
        if not d.exists():
            continue
        for cf in sorted(d.rglob("*.jsonl")):
            if cf.name in seen_files:
                continue
            seen_files.add(cf.name)
            rid = cf.name.split(".")[0]
            mrec = aegis_manifest.get(rid)
            if mrec and str(mrec.get("mode", "")).lower() == "bot":
                continue

            txt = cf.read_text(encoding="utf-8")
            rows = [json.loads(ln) for ln in txt.splitlines() if ln.strip()]
            if not rows or rows[0].get("is_ai"):
                continue
            header = rows[0]
            d1 = list(header.get("my_egg_deck") or []) + list(header.get("my_deck_post_shuffle") or [])
            d2 = list(header.get("opp_egg_deck") or []) + list(header.get("opp_deck_post_shuffle") or [])
            a1 = classify_deck(d1, sigs)
            a2 = classify_deck(d2, sigs)
            if mrec:
                s0_lbl = (mrec.get("seat0_archetype") or {}).get("archetype")
                s1_lbl = (mrec.get("seat1_archetype") or {}).get("archetype")
                if a1.startswith("Other(") and s0_lbl:
                    a1 = str(s0_lbl)
                if a2.startswith("Other(") and s1_lbl:
                    a2 = str(s1_lbl)

            acts = [r for r in rows if r.get("type") == "action"]
            end_row = next((r for r in reversed(rows) if r.get("type") == "game_end"), {})
            winner_p = int(end_row["winner"]) + 1 if end_row.get("winner") in (0, 1) else None
            try:
                sess = digimon_engine.RustReplaySession.from_dcgo_jsonl(txt)
            except Exception:
                continue

            start_idx = 0
            while start_idx < len(acts) and acts[start_idx].get("phase") == "Mulligan":
                sess.step()
                start_idx += 1

            st0 = sess.get_state()
            cur_turn = int(st0.get("turn_count", st0.get("turnCount", 1)))
            turn_actor = int(st0.get("turn_player", st0.get("turnPlayer", 1)))
            p1_s0, p1_f0 = _player_stats(st0, "player1")
            p2_s0, p2_f0 = _player_stats(st0, "player2")
            sec_start = (p1_s0, p2_s0)
            fld_start = (p1_f0, p2_f0)
            turn_start_step = start_idx
            turn_acts: list[str] = []
            tamers_played: list[str] = []
            options_played: list[str] = []
            stayed_in_raising = False

            def flush(st_now: dict[str, Any], ended: bool = False) -> None:
                p1_s1, p1_f1 = _player_stats(st_now, "player1")
                p2_s1, p2_f1 = _player_stats(st_now, "player2")
                sec_end = (p1_s1, p2_s1)
                fld_end = (p1_f1, p2_f1)
                my_i = 0 if turn_actor == 1 else 1
                opp_i = 1 - my_i

                sec_delta = sec_start[opp_i] - sec_end[opp_i]
                my_fld_delta = fld_end[my_i] - fld_start[my_i]
                opp_fld_removed = fld_start[opp_i] - fld_end[opp_i]
                won = ended and (sess.winner_id == turn_actor or winner_p == turn_actor)

                tags: list[str] = []
                if won:
                    tags.append("LETHAL")
                elif sec_delta >= args.min_sec_delta:
                    tags.append(f"SEC-{sec_delta}")
                if my_fld_delta >= 2:
                    tags.append(f"SWARM+{my_fld_delta}")
                if opp_fld_removed >= 2:
                    tags.append(f"CLEAR-{opp_fld_removed}")
                if cur_turn <= 4 and (tamers_played or (stayed_in_raising and options_played)):
                    lbl = "STAY+" if stayed_in_raising else ""
                    lbl += "TAMER" if tamers_played else "OPT"
                    tags.append(f"SETUP({lbl})")

                if tags and turn_acts:
                    arch = a1 if turn_actor == 1 else a2
                    opp = a2 if turn_actor == 1 else a1
                    by_arch[arch].append({
                        "file": str(cf),
                        "name": cf.name,
                        "source": "aegis" if mrec else "dcgo",
                        "step": turn_start_step,
                        "turn": cur_turn,
                        "actor_p": turn_actor,
                        "opp": opp,
                        "tags": tags,
                        "sec": f"{sec_start[opp_i]}->{sec_end[opp_i]}",
                        "my_fld": f"{fld_start[my_i]}->{fld_end[my_i]}",
                        "opp_fld": f"{fld_start[opp_i]}->{fld_end[opp_i]}",
                        "tamers": tamers_played[:],
                        "line": " -> ".join(turn_acts[:10]),
                    })

            for idx, r in enumerate(acts[start_idx:], start=start_idx):
                if sess.is_complete or sess.is_game_over:
                    break
                st_b = sess.get_state()
                t_now = int(st_b.get("turn_count", st_b.get("turnCount", cur_turn)))
                tp_now = int(st_b.get("turn_player", st_b.get("turnPlayer", turn_actor)))
                if t_now != cur_turn:
                    flush(st_b, ended=False)
                    cur_turn = t_now
                    turn_actor = tp_now
                    p1_s0, p1_f0 = _player_stats(st_b, "player1")
                    p2_s0, p2_f0 = _player_stats(st_b, "player2")
                    sec_start = (p1_s0, p2_s0)
                    fld_start = (p1_f0, p2_f0)
                    turn_start_step = idx
                    turn_acts = []
                    tamers_played = []
                    options_played = []
                    stayed_in_raising = False

                ph = str(r.get("phase") or "")
                cid = str(r.get("card_id") or "")
                aid = int(r["action_id"])
                if int(r["actor"]) + 1 == turn_actor and ph in ("Breeding", "Main"):
                    if ph == "Breeding":
                        if aid == 60:
                            lbl = "Hatch"
                        elif aid == 61:
                            lbl = "Promote"
                        else:
                            lbl = "Stay"
                            stayed_in_raising = True
                    elif aid == 62:
                        lbl = "Pass"
                    elif 0 <= aid < 30:
                        lbl = f"Play({cname(cid)})"
                        if is_tamer(cid):
                            tamers_played.append(cname(cid))
                        elif is_option(cid):
                            options_played.append(cname(cid))
                    elif 100 <= aid < 400:
                        lbl = f"Atk({cname(cid)})"
                    elif 400 <= aid < 1000:
                        lbl = f"Evo({cname(cid)})"
                    else:
                        lbl = f"Eff({cname(cid)})"
                    turn_acts.append(lbl)

                sess.step()
                if sess.is_game_over:
                    flush(sess.get_state(), ended=True)
                    break

    if args.out_json:
        args.out_json.parent.mkdir(parents=True, exist_ok=True)
        args.out_json.write_text(json.dumps(by_arch, indent=2), encoding="utf-8")

    total = sum(len(v) for v in by_arch.values())
    print(f"Mined {total} tagged human turns across {len(by_arch)} archetypes:")
    for arch in sorted(by_arch.keys()):
        items = by_arch[arch]
        if args.archetype and args.archetype.lower() not in arch.lower():
            continue
        print(f"\n=== {arch} ({len(items)} turns) ===")
        for h in items[: args.per_arch]:
            tstr = ",".join(h["tags"])
            print(
                f"  [{h['source']:5s} {h['name'][:18]:18s} stp={h['step']:3d} T{h['turn']:2d}] "
                f"{tstr:24s} | sec {h['sec']} fld {h['my_fld']} opp {h['opp_fld']}"
            )
            print(f"     {h['line']}")


def cmd_export(args: argparse.Namespace) -> None:
    txt = args.replay.read_text(encoding="utf-8")
    rows = [json.loads(ln) for ln in txt.splitlines() if ln.strip()]
    header = rows[0]
    acts = [r for r in rows if r.get("type") == "action"]

    d1 = list(header.get("my_egg_deck") or []) + list(header.get("my_deck_post_shuffle") or [])
    d2 = list(header.get("opp_egg_deck") or []) + list(header.get("opp_deck_post_shuffle") or [])

    sess = digimon_engine.RustReplaySession.from_dcgo_jsonl(txt)
    step = args.step
    sc = None
    g = None
    viewer = 0
    while step < min(len(acts), args.step + 15):
        sess.seek(step)
        cand_sc = sess.to_scenario()
        ph = str(cand_sc.get("state", {}).get("phase") or "")
        if ph not in ("Breeding", "Main"):
            step += 1
            continue
        expected_actor_p = int(acts[step]["actor"]) + 1 if step < len(acts) else 1
        cand_sc.setdefault("state", {})["first_player"] = expected_actor_p
        cand_g = digimon_engine.RustHeadlessGame(d1, d2, False, False, False, cand_sc.get("seed") or 42, "standard_v3")
        cand_g.skip_mulligan()
        cand_g.apply_scenario(json.dumps(cand_sc))
        if cand_g.get_action_mask()[int(acts[step]["action_id"])] > 0.5:
            sc = cand_sc
            g = cand_g
            viewer = expected_actor_p - 1
            break
        step += 1
    if sc is None or g is None:
        raise SystemExit(f"No stageable Breeding/Main action matched within +15 steps of step {args.step}.")

    rl0 = g.get_rl_state()
    root_turn = int(rl0["turn_count"])
    root_actor_p = int(rl0["current_player_id"])
    root_decoded = {int(a["action_id"]): a.get("label") or str(a["action_id"]) for a in g.legal_decoded_actions()}

    validated_line: list[int] = []
    human_labels: list[str] = []
    for r in acts[step:]:
        if g.is_game_over:
            break
        rl_now = g.get_rl_state()
        if int(rl_now["turn_count"]) != root_turn and not args.multi_turn:
            break
        ha = int(r["action_id"])
        mask = g.get_action_mask()
        guard = 0
        while mask[ha] <= 0.5 and int((mask > 0.5).sum()) == 1 and guard < 8 and not g.is_game_over:
            only_a = int(mask.argmax())
            validated_line.append(only_a)
            g.step(only_a)
            mask = g.get_action_mask()
            guard += 1
        if g.is_game_over or mask[ha] <= 0.5:
            break
        dec = {int(a["action_id"]): a.get("label") or str(a["action_id"]) for a in g.legal_decoded_actions()}
        human_labels.append(f"T{rl_now['turn_count']} P{rl_now['current_player_id']} [{rl_now['phase']}] {dec.get(ha, ha)}")
        validated_line.append(ha)
        g.step(ha)

    if not validated_line:
        raise SystemExit("Failed to validate any human action from the requested step.")

    root_action = validated_line[0]
    root_label = root_decoded.get(root_action, f"action {root_action}")
    rl_end = g.get_rl_state()
    opp_sec_before = rl0["p2_security"] if root_actor_p == 1 else rl0["p1_security"]
    opp_sec_after = rl_end["p2_security"] if root_actor_p == 1 else rl_end["p1_security"]

    exam = {
        "schema": "search-exam-v1",
        "id": args.id,
        "title": args.title,
        "verified": False,
        "why": (
            f"Extracted from human replay {args.replay.name} at step {step} (Turn {root_turn}, "
            f"Seat {root_actor_p}). Opponent security moves {opp_sec_before} -> {opp_sec_after}"
            + (f" (game over, winner P{rl_end['winner_id']})" if rl_end["game_over"] else "")
            + ". Human line: "
            + " -> ".join(human_labels[:8])
        ),
        "source": {
            "kind": "human-replay",
            "replay_file": args.replay.name,
            "step": step,
            "turn_count": root_turn,
        },
        "model": {
            "name": "generalist-benchmark",
            "sha256": "",
        },
        "setup": {
            "decks": [d1, d2],
            "scenario": sc,
        },
        "search": {
            "viewer": viewer,
            "regime": "open-list",
            "simulations": 320,
            "worlds": 4,
            "batch": 4,
            "search_seed": 2026,
        },
        "expectations": [
            {
                "kind": "chosen",
                "plan": [root_action],
                "label": f"Human root move: {root_label}",
            },
            {
                "kind": "visit_share_at_least",
                "plan": [root_action],
                "share": 0.4,
                "label": f"Human root move ({root_label}) receives >=40% of root search visits",
            },
        ],
        "lines": {
            "human_replay_line": validated_line,
        },
        "refutation_triggers": [
            {
                "source_card_id": None,
                "phase": "BlockTiming",
                "accept_optional": True,
                "prefer_label_contains": None,
            }
        ],
    }

    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(exam, indent=2), encoding="utf-8")
    print(f"Exported search-exam-v1 -> {args.out}")
    print(f"  Root: T{root_turn} P{root_actor_p} [{rl0['phase']}] | {root_label} (action {root_action})")
    print(f"  Validated {len(validated_line)} actions | Opp sec: {opp_sec_before} -> {opp_sec_after} | GameOver={rl_end['game_over']}")

    if args.scenario_out:
        sc_copy = dict(sc)
        sc_copy["id"] = args.id
        sc_copy["title"] = args.title
        sc_copy["notes"] = exam["why"]
        args.scenario_out.parent.mkdir(parents=True, exist_ok=True)
        args.scenario_out.write_text(json.dumps(sc_copy, indent=2), encoding="utf-8")
        print(f"Exported standalone scenario test -> {args.scenario_out}")


def main() -> None:
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)

    p_mine = sub.add_parser("mine", help="Mine human security/swarm/clear/setup turns from RecordingV1 JSONLs")
    p_mine.add_argument("--dirs", type=Path, nargs="+", required=True)
    p_mine.add_argument("--cards-json", type=Path, default=Path("data/cards.json"))
    p_mine.add_argument("--pools-json", type=Path, default=Path(r"C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3-ex13-entity\pools\decks.json"))
    p_mine.add_argument("--min-sec-delta", type=int, default=2)
    p_mine.add_argument("--per-arch", type=int, default=6)
    p_mine.add_argument("--archetype", type=str, default=None)
    p_mine.add_argument("--out-json", type=Path, default=None)

    p_exp = sub.add_parser("export", help="Export a replay step to search-exam-v1 + optional scenario JSON")
    p_exp.add_argument("--replay", type=Path, required=True)
    p_exp.add_argument("--step", type=int, required=True)
    p_exp.add_argument("--id", type=str, required=True)
    p_exp.add_argument("--title", type=str, required=True)
    p_exp.add_argument("--out", type=Path, required=True)
    p_exp.add_argument("--scenario-out", type=Path, default=None)
    p_exp.add_argument("--multi-turn", action="store_true")

    args = ap.parse_args()
    if args.cmd == "mine":
        cmd_mine(args)
    else:
        cmd_export(args)


if __name__ == "__main__":
    main()
