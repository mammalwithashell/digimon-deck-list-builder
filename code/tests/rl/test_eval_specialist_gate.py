"""Tests for the paired heldout field + mirror specialist promotion gate."""
from __future__ import annotations

import json
from pathlib import Path

import pytest

from tools.eval_specialist_gate import (
    build_paired_field_schedule,
    decide_specialist_promotion,
    load_decks_by_archetype,
    mcnemar_exact_two_sided,
    resolve_league_champions,
)


def test_load_decks_by_archetype_list_and_dict(tmp_path: Path) -> None:
    list_path = tmp_path / "heldout.json"
    list_path.write_text(
        json.dumps([
            {"archetype_name": "Examon", "name": "Examon:sha256:aaa", "cards": ["EX13-045"]},
            {"name": "Imperialdramon (UG):sha256:bbb", "cards": ["BT16-025"]},
            {"archetype": "Examon", "cards": ["BT21-046"]},
        ]),
        encoding="utf-8",
    )
    grouped = load_decks_by_archetype(list_path)
    assert set(grouped.keys()) == {"Examon", "Imperialdramon (UG)"}
    assert len(grouped["Examon"]) == 2
    assert grouped["Imperialdramon (UG)"] == [["BT16-025"]]

    dict_path = tmp_path / "dict_decks.json"
    dict_path.write_text(
        json.dumps({"decks": {"Dynasmon:1": {"cards": ["BT18-042"]}}}),
        encoding="utf-8",
    )
    assert load_decks_by_archetype(dict_path) == {"Dynasmon": [["BT18-042"]]}


def test_resolve_league_champions_prefers_sidecar_and_falls_back(tmp_path: Path) -> None:
    league = tmp_path / "live_league"
    league.mkdir()
    examon_onnx = league / "examon_spec.onnx"
    examon_onnx.write_bytes(b"onnx")
    (league / "examon_spec.onnx.meta.json").write_text(
        json.dumps({"specialist_archetype": "Examon"}),
        encoding="utf-8",
    )
    gen_onnx = league / "v31_2l_gen4.onnx"
    gen_onnx.write_bytes(b"gen")
    (league / "v31_2l_gen4.onnx.meta.json").write_text(json.dumps({}), encoding="utf-8")

    resolved = resolve_league_champions(
        league,
        ["Examon", "Chronicle"],
        fallback_opponent=gen_onnx,
    )
    assert resolved["Examon"] == examon_onnx
    assert resolved["Chronicle"] == gen_onnx


def test_build_paired_field_schedule_excludes_self_and_balances_seats(tmp_path: Path) -> None:
    opp_models = {
        "Examon": tmp_path / "ex.onnx",
        "Chronicle": tmp_path / "ch.onnx",
        "Dynasmon": tmp_path / "dy.onnx",
    }
    opp_decks = {
        "Examon": [["E1"]],
        "Chronicle": [["C1"], ["C2"]],
        "Dynasmon": [["D1"]],
    }
    sched = build_paired_field_schedule(
        "Examon",
        [["E1"], ["E2"]],
        opp_decks,
        opp_models,
        games_per_opponent=2,
        seed=100,
    )
    assert len(sched) == 4
    assert all(s["opp_arch"] != "Examon" for s in sched)
    by_opp = {}
    for s in sched:
        by_opp.setdefault(s["opp_arch"], []).append(s["seat"])
    assert by_opp == {"Chronicle": [1, 2], "Dynasmon": [1, 2]}
    # Deterministic on identical inputs
    assert sched == build_paired_field_schedule(
        "Examon", [["E1"], ["E2"]], opp_decks, opp_models, games_per_opponent=2, seed=100
    )


def test_mcnemar_exact_two_sided() -> None:
    assert mcnemar_exact_two_sided(0, 0) == 1.0
    assert mcnemar_exact_two_sided(5, 5) == 1.0
    assert mcnemar_exact_two_sided(10, 1) == pytest.approx(mcnemar_exact_two_sided(1, 10))
    assert mcnemar_exact_two_sided(10, 1) < 0.02


def test_decide_specialist_promotion_rules() -> None:
    # Strict field win promotes even with modest mirror
    ok, reason = decide_specialist_promotion(
        field_wins_cand=30, field_wins_inc=24, field_games=50,
        mirror_wins_cand=8, mirror_wins_inc=12, mirror_games=20,
    )
    assert ok is True
    assert "field_win" in reason

    # Catastrophic mirror collapse (< 0.30) blocks promotion despite field win
    ok, reason = decide_specialist_promotion(
        field_wins_cand=30, field_wins_inc=28, field_games=50,
        mirror_wins_cand=4, mirror_wins_inc=16, mirror_games=20,
        mirror_floor=0.30,
    )
    assert ok is False
    assert "mirror_floor_breach" in reason

    # Field loss rejects even if mirror won
    ok, reason = decide_specialist_promotion(
        field_wins_cand=22, field_wins_inc=25, field_games=50,
        mirror_wins_cand=15, mirror_wins_inc=5, mirror_games=20,
    )
    assert ok is False
    assert "field_not_won" in reason

    # Exact field tie breaks on paired mirror
    ok, reason = decide_specialist_promotion(
        field_wins_cand=25, field_wins_inc=25, field_games=50,
        mirror_wins_cand=12, mirror_wins_inc=8, mirror_games=20,
    )
    assert ok is True
    assert "field_tie_mirror_tiebreak" in reason

    ok, _ = decide_specialist_promotion(
        field_wins_cand=25, field_wins_inc=25, field_games=50,
        mirror_wins_cand=10, mirror_wins_inc=10, mirror_games=20,
    )
    assert ok is False
