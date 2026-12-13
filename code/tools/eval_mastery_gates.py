"""Objective Mastery Gate Evaluator for v3.4 Specialists & Generalists.

Evaluates the behavioral mastery gates defined in docs/runbooks/v34-deep-search-3l-mastery.md:
  - Live Breeding patience (genuine promote-vs-stay stay rate)
  - Mulligan calibration (detects decks pinned at 0% or 100%)
  - Early memory dumps (T1-T3 plays giving opponent >= 5 memory)
  - Missed obvious direct lethal (0 opponent security + empty opponent board)
  - Value-head calibration (T1-3 / T4-6 / T7+ sign accuracy, MSE, and OTK blindspots)

Usage:
    PYTHONPATH=code python code/tools/eval_mastery_gates.py \
      --registry models/v3_specialists/registry.json \
      --decks runs/v3-ex13-entity/pools/heldout_decks.json \
      --games 50 --out runs/v3.4-3l-deep/mastery_audit.json
"""
from __future__ import annotations

import argparse
import json
import sys
import time
from collections import Counter, defaultdict
from pathlib import Path
from typing import Any

import digimon_engine
import numpy as np
import onnxruntime as ort

_REPO_CODE = Path(__file__).resolve().parents[1]
if str(_REPO_CODE) not in sys.path:
    sys.path.insert(0, str(_REPO_CODE))

from tools.eval_specialist_gate import load_decks_by_archetype  # noqa: E402


# v3.4 Mastery Gate thresholds (docs/runbooks/v34-deep-search-3l-mastery.md Section 5)
MASTERY_THRESHOLDS = {
    "min_breeding_stay_rate": 0.15,
    "max_pinned_mulligan_decks": 0,
    "max_early_mem_dumps_per_game": 0.05,
    "max_missed_direct_lethal_rate": 0.002,
    "min_t1_3_value_sign_acc": 0.68,
    "max_t1_3_value_mse": 0.75,
    "min_t4_6_value_sign_acc": 0.78,
    "max_otk_blindspot_rate": 0.02,
}


class InlinePolicyValueModel:
    """Thin ONNX policy+value runner resolving each model's exported observation profile."""

    _DIM_TO_PROFILE = {
        6450: "standard_v4",
        5890: "standard_v3",
        9434: "standard_lite_v2",
        9874: "standard_lite_deck_v2",
    }

    def __init__(self, onnx_path: Path) -> None:
        opts = ort.SessionOptions()
        opts.intra_op_num_threads = 1
        opts.inter_op_num_threads = 1
        self.sess = ort.InferenceSession(str(onnx_path), sess_options=opts, providers=["CPUExecutionProvider"])
        self.in_names = [i.name for i in self.sess.get_inputs()]
        self.out_names = [o.name for o in self.sess.get_outputs()]
        obs_shape = self.sess.get_inputs()[0].shape
        self.obs_dim = int(obs_shape[-1]) if isinstance(obs_shape[-1], int) else 5890
        self.tensor_profile = self._resolve_profile(onnx_path, self.obs_dim)
        h_shape = self.sess.get_inputs()[1].shape
        self.n_layers = int(h_shape[0]) if isinstance(h_shape[0], int) else 1
        self.hidden = int(h_shape[2]) if isinstance(h_shape[2], int) else 256
        self.has_value = "value" in self.out_names
        self.reset()

    @classmethod
    def _resolve_profile(cls, onnx_path: Path, obs_dim: int) -> str:
        meta_path = Path(f"{onnx_path}.meta.json")
        if meta_path.is_file():
            meta = json.loads(meta_path.read_text(encoding="utf-8"))
            prof = meta.get("tensor_profile") or meta.get("observation_profile")
            if isinstance(prof, str) and prof:
                expected_dim = cls._DIM_TO_PROFILE.get(obs_dim)
                if expected_dim is not None and expected_dim != prof:
                    raise ValueError(
                        f"Model {onnx_path} declares profile {prof!r} but ONNX input dim {obs_dim} matches {expected_dim!r}"
                    )
                return prof
        inferred = cls._DIM_TO_PROFILE.get(obs_dim)
        if inferred is None:
            raise ValueError(f"Unsupported observation input dimension {obs_dim} for {onnx_path}")
        return inferred

    def reset(self) -> None:
        self.h = np.zeros((self.n_layers, 1, self.hidden), dtype=np.float32)
        self.c = np.zeros((self.n_layers, 1, self.hidden), dtype=np.float32)

    def predict(self, obs: np.ndarray, mask: np.ndarray) -> tuple[int, float | None]:
        feeds = {
            self.in_names[0]: obs.reshape(1, -1).astype(np.float32),
            self.in_names[1]: self.h,
            self.in_names[2]: self.c,
        }
        outs = self.sess.run(None, feeds)
        out_map = dict(zip(self.out_names, outs))
        logits = out_map["logits"][0].astype(np.float64)
        self.h = out_map["h_out"]
        self.c = out_map["c_out"]
        legal = mask > 0.5
        masked = np.where(legal, logits, -1e18)
        act = int(np.argmax(masked))
        val = float(np.asarray(out_map["value"]).reshape(-1)[0]) if self.has_value else None
        return act, val


def evaluate_mastery_gates(
    models_by_arch: dict[str, Path],
    decks_by_arch: dict[str, list[list[str]]],
    *,
    games: int = 50,
    seed: int = 34000,
    min_mulligan_obs_for_pin: int = 3,
) -> dict[str, Any]:
    archetypes = sorted(a for a in models_by_arch if a in decks_by_arch and decks_by_arch[a])
    if len(archetypes) < 2:
        raise ValueError("Need at least 2 archetypes present in both models and decks.")

    loaded = {a: InlinePolicyValueModel(models_by_arch[a]) for a in archetypes}
    rng = np.random.default_rng(seed)

    breed_promotes = 0
    breed_stays = 0
    promotes_by_arch: Counter[str] = Counter()
    stays_by_arch: Counter[str] = Counter()
    mull_total: Counter[str] = Counter()
    mull_redraw: Counter[str] = Counter()
    early_dumps = 0
    direct_lethal_opps = 0
    missed_direct_lethal = 0
    otk_blindspots = 0
    draws = 0
    turns_list: list[int] = []

    val_records: dict[str, list[tuple[float, float]]] = {"early_T1_3": [], "mid_T4_6": [], "late_T7p": []}

    for gi in range(games):
        a1 = archetypes[gi % len(archetypes)]
        a2 = archetypes[(gi * 7 + 3) % len(archetypes)]
        if a2 == a1:
            a2 = archetypes[(archetypes.index(a1) + 1) % len(archetypes)]

        d1 = decks_by_arch[a1][int(rng.integers(len(decks_by_arch[a1])))]
        d2 = decks_by_arch[a2][int(rng.integers(len(decks_by_arch[a2])))]
        m1, m2 = loaded[a1], loaded[a2]
        base_profile = m1.tensor_profile
        g = digimon_engine.RustHeadlessGame(d1, d2, False, False, False, seed + gi * 131, base_profile)
        m1.reset()
        m2.reset()

        game_vals: list[tuple[int, int, float]] = []  # (pid, turn, v)
        last_main_val: dict[int, tuple[int, float]] = {}
        steps = 0

        while not g.is_game_over and steps < 600:
            pid = int(g.current_player_id)
            arch = a1 if pid == 1 else a2
            model = m1 if pid == 1 else m2
            ui_b = g.to_ui_json()
            turn = int(ui_b.get("turnCount") or 0)
            phase_i = int(ui_b.get("currentPhase") or 0)
            mem_b = int(ui_b.get("memoryGauge") or 0)
            rel_mem_b = mem_b if pid == 1 else -mem_b

            if model.tensor_profile == base_profile:
                obs, mask = g.get_board_tensor_and_mask(pid)
            else:
                obs = g.get_board_tensor_for_profile(pid, model.tensor_profile)
                mask = g.get_action_mask()
            obs_arr = np.asarray(obs, dtype=np.float32)
            mask_arr = np.asarray(mask, dtype=np.float32)
            act, val = model.predict(obs_arr, mask_arr)

            # Mulligan tracking (binary keep=0 vs redraw=1, ignoring always-legal Concede=93)
            non_concede = mask_arr.copy()
            if len(non_concede) > 93:
                non_concede[93] = 0.0
            legal_n = int((non_concede > 0.5).sum())
            ps = g.get_pending_selection()
            if ps is None and legal_n == 2 and non_concede[0] > 0.5 and non_concede[1] > 0.5 and non_concede[62] < 0.5:
                mull_total[arch] += 1
                if act == 1:
                    mull_redraw[arch] += 1

            # Breeding promote-vs-stay tracking
            if ps is None and phase_i == 2 and mask_arr[61] > 0.5 and mask_arr[62] > 0.5:
                if act == 61:
                    breed_promotes += 1
                    promotes_by_arch[arch] += 1
                elif act == 62:
                    breed_stays += 1
                    stays_by_arch[arch] += 1

            # Main-phase value & lethal checks
            if ps is None and phase_i == 3:
                if val is not None:
                    game_vals.append((pid, turn, val))
                    last_main_val[pid] = (turn, val)
                opp_key = "player2" if pid == 1 else "player1"
                opp_ui = ui_b.get(opp_key, {}) or {}
                opp_sec = int(opp_ui.get("securityCount") or len(opp_ui.get("securityIds") or ()))
                opp_ba = opp_ui.get("battleArea") or []
                if opp_sec == 0 and len(opp_ba) == 0:
                    # Direct attack actions onto security/player are in 100..310 where target slot == 14
                    direct_attacks = [100 + s * 15 + 14 for s in range(14) if mask_arr[100 + s * 15 + 14] > 0.5]
                    if direct_attacks:
                        direct_lethal_opps += 1
                        if act not in direct_attacks:
                            missed_direct_lethal += 1

            g.step(act)

            # Early T1-T3 memory dump (>= 5 memory handed to opponent from Main phase)
            if ps is None and phase_i == 3 and 1 <= turn <= 3:
                ui_a = g.to_ui_json()
                mem_a = int(ui_a.get("memoryGauge") or 0)
                rel_mem_a = mem_a if pid == 1 else -mem_a
                if rel_mem_a <= -5 and rel_mem_b >= 0:
                    early_dumps += 1

            steps += 1

        ui_end = g.to_ui_json()
        end_turn = int(ui_end.get("turnCount") or 0)
        turns_list.append(end_turn)
        winner = int(g.winner_id) if g.is_game_over else 0
        if winner == 0:
            draws += 1
        else:
            loser = 2 if winner == 1 else 1
            if loser in last_main_val:
                lt, lv = last_main_val[loser]
                if end_turn - lt <= 2 and lv >= 0.35:
                    otk_blindspots += 1
            for pid, t, v in game_vals:
                z = 1.0 if pid == winner else -1.0
                bucket = "early_T1_3" if t <= 3 else ("mid_T4_6" if t <= 6 else "late_T7p")
                val_records[bucket].append((v, z))

    def _summarize_vals(pairs: list[tuple[float, float]]) -> dict[str, Any]:
        if not pairs:
            return {"n": 0, "mse": None, "sign_acc": None}
        vs = np.array([p[0] for p in pairs], dtype=np.float64)
        zs = np.array([p[1] for p in pairs], dtype=np.float64)
        return {
            "n": len(pairs),
            "mse": round(float(np.mean((vs - zs) ** 2)), 4),
            "sign_acc": round(float(np.mean((vs >= 0) == (zs > 0))), 4),
        }

    breed_total = breed_promotes + breed_stays
    stay_rate = (breed_stays / breed_total) if breed_total else 0.0
    min_breeding_obs = max(3, min_mulligan_obs_for_pin)
    stay_rate_by_arch: dict[str, float] = {}
    failing_breeding_archs: list[str] = []
    for a in archetypes:
        tot_a = promotes_by_arch[a] + stays_by_arch[a]
        if tot_a > 0:
            rate_a = stays_by_arch[a] / tot_a
            stay_rate_by_arch[a] = round(rate_a, 4)
            if tot_a >= min_breeding_obs and rate_a < MASTERY_THRESHOLDS["min_breeding_stay_rate"]:
                failing_breeding_archs.append(a)
    pinned_mull = [
        a
        for a, n in mull_total.items()
        if n >= min_mulligan_obs_for_pin and (mull_redraw[a] == 0 or mull_redraw[a] == n)
    ]
    dumps_per_game = early_dumps / max(1, games)
    missed_lethal_rate = (missed_direct_lethal / direct_lethal_opps) if direct_lethal_opps else 0.0
    otk_rate = otk_blindspots / max(1, games)
    v_early = _summarize_vals(val_records["early_T1_3"])
    v_mid = _summarize_vals(val_records["mid_T4_6"])
    v_late = _summarize_vals(val_records["late_T7p"])

    checks = {
        "breeding_patience": (stay_rate >= MASTERY_THRESHOLDS["min_breeding_stay_rate"]) and (len(failing_breeding_archs) == 0),
        "mulligan_unpinned": len(pinned_mull) <= MASTERY_THRESHOLDS["max_pinned_mulligan_decks"],
        "early_memory_dumps": dumps_per_game <= MASTERY_THRESHOLDS["max_early_mem_dumps_per_game"],
        "direct_lethal": missed_lethal_rate <= MASTERY_THRESHOLDS["max_missed_direct_lethal_rate"],
        "critic_early_sign": (v_early["sign_acc"] is not None) and (v_early["sign_acc"] >= MASTERY_THRESHOLDS["min_t1_3_value_sign_acc"]),
        "critic_early_mse": (v_early["mse"] is not None) and (v_early["mse"] <= MASTERY_THRESHOLDS["max_t1_3_value_mse"]),
        "critic_mid_sign": (v_mid["sign_acc"] is not None) and (v_mid["sign_acc"] >= MASTERY_THRESHOLDS["min_t4_6_value_sign_acc"]),
        "otk_blindspots": otk_rate <= MASTERY_THRESHOLDS["max_otk_blindspot_rate"],
    }

    return {
        "games": games,
        "draws": draws,
        "avg_turns": round(float(np.mean(turns_list)), 2) if turns_list else 0.0,
        "breeding_patience": {
            "promotes": breed_promotes,
            "stays": breed_stays,
            "stay_rate": round(stay_rate, 4),
            "stays_by_archetype": dict(stays_by_arch),
            "stay_rate_by_archetype": stay_rate_by_arch,
            "failing_archetypes": sorted(failing_breeding_archs),
        },
        "mulligan": {
            "pinned_decks": sorted(pinned_mull),
            "per_archetype_rate": {a: round(mull_redraw[a] / n, 3) for a, n in sorted(mull_total.items()) if n > 0},
        },
        "early_memory_dumps": {"total": early_dumps, "per_game": round(dumps_per_game, 4)},
        "direct_lethal": {
            "opportunities": direct_lethal_opps,
            "missed": missed_direct_lethal,
            "missed_rate": round(missed_lethal_rate, 4),
        },
        "value_calibration": {"early_T1_3": v_early, "mid_T4_6": v_mid, "late_T7p": v_late},
        "otk_blindspots": {"count": otk_blindspots, "rate": round(otk_rate, 4)},
        "checks": checks,
        "all_passed": all(checks.values()),
    }


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Evaluate v3.4 behavioral mastery gates.")
    ap.add_argument("--registry", type=Path, default=None, help="Specialist registry.json (maps archetype -> weights_path).")
    ap.add_argument("--model", type=Path, default=None, help="Single generalist .onnx applied to all decks.")
    ap.add_argument("--decks", type=Path, required=True, help="Held-out decks.json.")
    ap.add_argument("--games", type=int, default=50)
    ap.add_argument("--seed", type=int, default=34000)
    ap.add_argument("--out", type=Path, default=None)
    args = ap.parse_args(argv)

    decks_by_arch = load_decks_by_archetype(args.decks)
    if args.registry:
        reg = json.loads(args.registry.read_text(encoding="utf-8"))
        models_by_arch = {k: Path(v["weights_path"]) for k, v in (reg.get("current") or {}).items()}
    elif args.model:
        models_by_arch = {a: args.model for a in decks_by_arch}
    else:
        raise SystemExit("Provide either --registry or --model.")

    t0 = time.time()
    report = evaluate_mastery_gates(models_by_arch, decks_by_arch, games=args.games, seed=args.seed)
    report["elapsed_seconds"] = round(time.time() - t0, 1)

    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")

    print(f"=== v3.4 Mastery Gate Scorecard ({args.games}g, {report['elapsed_seconds']}s) ===")
    for k, ok in report["checks"].items():
        print(f"  [{'PASS' if ok else 'FAIL'}] {k}")
    print(
        f"Summary: stay_rate={report['breeding_patience']['stay_rate']*100:.1f}% | "
        f"pinned_mull={len(report['mulligan']['pinned_decks'])} | "
        f"dumps/g={report['early_memory_dumps']['per_game']:.2f} | "
        f"T1-3_sign={report['value_calibration']['early_T1_3']['sign_acc']} "
        f"mse={report['value_calibration']['early_T1_3']['mse']} | "
        f"OTK_blind={report['otk_blindspots']['rate']*100:.1f}%"
    )
    return 0 if report["all_passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
