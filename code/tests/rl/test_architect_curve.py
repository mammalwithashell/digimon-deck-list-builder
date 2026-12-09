"""Tests for the analytical hypergeometric curve engine (architect_curve.py)."""

from __future__ import annotations

import math
from collections import Counter

import numpy as np
import pytest

from digimon_gym.agents.architect_curve import (
    CURVE_DIM,
    CurveGuardrails,
    check_curve_guardrails,
    compute_curve_metrics,
    compute_curve_metrics_for_deck,
    compute_swap_delta_curve,
    hypergeom_at_least,
    hypergeom_zero,
    load_cards_db,
    mulligan_hit,
    prob_all3_disjoint_with_mulligan,
    prob_both_disjoint_with_mulligan,
)


def _synthetic_db() -> dict:
    """Small deterministic synthetic card DB for exact combinatorics tests."""
    return {
        "EGG-R": {
            "card_id": "EGG-R",
            "card_name_eng": "Koromon",
            "card_kind": 3,
            "card_colors": [0],
            "level": 2,
            "play_cost": 0,
            "evo_costs": [],
            "type_eng": ["Lesser"],
            "effect_description_eng": "",
            "security_effect_eng": "",
        },
        "EGG-B": {
            "card_id": "EGG-B",
            "card_name_eng": "Tsunomon",
            "card_kind": 3,
            "card_colors": [1],
            "level": 2,
            "play_cost": 0,
            "evo_costs": [],
            "type_eng": ["Lesser"],
            "effect_description_eng": "",
            "security_effect_eng": "",
        },
        "LV3-R": {
            "card_id": "LV3-R",
            "card_name_eng": "Agumon",
            "card_kind": 0,
            "card_colors": [0],
            "level": 3,
            "play_cost": 3,
            "evo_costs": [{"card_color": 0, "memory_cost": 0, "level": 2}],
            "type_eng": ["Reptile"],
            "effect_description_eng": "",
            "security_effect_eng": "",
        },
        "LV3-B": {
            "card_id": "LV3-B",
            "card_name_eng": "Gabumon",
            "card_kind": 0,
            "card_colors": [1],
            "level": 3,
            "play_cost": 3,
            "evo_costs": [{"card_color": 1, "memory_cost": 0, "level": 2}],
            "type_eng": ["Reptile"],
            "effect_description_eng": "",
            "security_effect_eng": "",
        },
        "LV4-R": {
            "card_id": "LV4-R",
            "card_name_eng": "Greymon",
            "card_kind": 0,
            "card_colors": [0],
            "level": 4,
            "play_cost": 5,
            "evo_costs": [{"card_color": 0, "memory_cost": 2, "level": 3}],
            "type_eng": ["Dinosaur"],
            "effect_description_eng": "",
            "security_effect_eng": "",
        },
        "LV5-R": {
            "card_id": "LV5-R",
            "card_name_eng": "MetalGreymon",
            "card_kind": 0,
            "card_colors": [0],
            "level": 5,
            "play_cost": 7,
            "evo_costs": [{"card_color": 0, "memory_cost": 3, "level": 4}],
            "type_eng": ["Cyborg"],
            "effect_description_eng": "",
            "security_effect_eng": "",
        },
        "LV6-R": {
            "card_id": "LV6-R",
            "card_name_eng": "WarGreymon",
            "card_kind": 0,
            "card_colors": [0],
            "level": 6,
            "play_cost": 12,
            "evo_costs": [{"card_color": 0, "memory_cost": 4, "level": 5}],
            "type_eng": ["Dragonkin"],
            "effect_description_eng": "Delete 1 of your opponent's Digimon.",
            "security_effect_eng": "",
        },
        "OPT-R": {
            "card_id": "OPT-R",
            "card_name_eng": "Red Memory Boost!",
            "card_kind": 2,
            "card_colors": [0],
            "level": None,
            "play_cost": 3,
            "evo_costs": [],
            "type_eng": [],
            "effect_description_eng": "[Main] Reveal the top 4 cards of your deck. Add 1 red Digimon card among them to your hand. Place the remaining cards at the bottom of your deck in any order.",
            "security_effect_eng": "[Security] Place this card in the battle area.",
        },
        "OPT-B": {
            "card_id": "OPT-B",
            "card_name_eng": "Blue Option",
            "card_kind": 2,
            "card_colors": [1],
            "level": None,
            "play_cost": 4,
            "evo_costs": [],
            "type_eng": [],
            "effect_description_eng": "[Main] Return 1 opponent Digimon to hand.",
            "security_effect_eng": "[Security] Activate this card's Main effect.",
        },
        "TMR-R": {
            "card_id": "TMR-R",
            "card_name_eng": "Tai Kamiya",
            "card_kind": 1,
            "card_colors": [0],
            "level": None,
            "play_cost": 4,
            "evo_costs": [],
            "type_eng": [],
            "effect_description_eng": "[Start of Your Turn] If you have 2 or less memory, set it to 3.",
            "security_effect_eng": "[Security] Play this card without paying the cost.",
        },
        "SEARCH-2": {
            "card_id": "SEARCH-2",
            "card_name_eng": "Dual Searcher",
            "card_kind": 0,
            "card_colors": [0],
            "level": 3,
            "play_cost": 3,
            "evo_costs": [{"card_color": 0, "memory_cost": 0, "level": 2}],
            "type_eng": ["Reptile"],
            "effect_description_eng": (
                "[On Play] Reveal the top 3 cards of your deck. "
                "Add 1 card with [Greymon] in its name and 1 Tamer card among them to your hand. "
                "Place the rest at the bottom of your deck in any order."
            ),
            "security_effect_eng": "",
        },
    }


def test_exact_hypergeom_and_mulligan_against_monte_carlo():
    rng = np.random.default_rng(12345)
    n_pop = 50
    k_a, k_b, k_c = 12, 10, 8
    n_trials = 80_000

    # Deck labels: 0=A, 1=B, 2=C, 3=other
    base_deck = np.array([0] * k_a + [1] * k_b + [2] * k_c + [3] * (n_pop - k_a - k_b - k_c))

    hits_a_open = 0
    hits_a_mull = 0
    hits_ab_t2 = 0
    hits_abc_t3 = 0

    for _ in range(n_trials):
        perm = rng.permutation(base_deck)
        hand5 = perm[:5]
        has_a5 = np.any(hand5 == 0)
        if has_a5:
            hits_a_open += 1
            hits_a_mull += 1
            draw_t2 = perm[:6]
            draw_t3 = perm[:8]
        else:
            perm2 = rng.permutation(base_deck)
            if np.any(perm2[:5] == 0):
                hits_a_mull += 1
            draw_t2 = perm2[:6]
            draw_t3 = perm2[:8]

        if np.any(draw_t2 == 0) and np.any(draw_t2 == 1):
            hits_ab_t2 += 1
        if np.any(draw_t3 == 0) and np.any(draw_t3 == 1) and np.any(draw_t3 == 2):
            hits_abc_t3 += 1

    assert abs(hypergeom_at_least(n_pop, k_a, 5, 1) - hits_a_open / n_trials) < 0.005
    assert abs(mulligan_hit(n_pop, k_a, 5) - hits_a_mull / n_trials) < 0.005
    assert (
        abs(prob_both_disjoint_with_mulligan(n_pop, k_a, k_b, 5, 1) - hits_ab_t2 / n_trials)
        < 0.006
    )
    assert (
        abs(prob_all3_disjoint_with_mulligan(n_pop, k_a, k_b, k_c, 5, 3) - hits_abc_t3 / n_trials)
        < 0.006
    )


def test_egg_color_matching_and_option_color_source():
    db = _synthetic_db()
    # 8 Red Lv3 (match Red egg) + 4 Blue Lv3 (cannot digivolve over Red egg)
    main = {
        "LV3-R": 8,
        "LV3-B": 4,
        "LV4-R": 10,
        "LV5-R": 8,
        "LV6-R": 6,
        "TMR-R": 6,
        "OPT-R": 4,
        "OPT-B": 4,
    }
    eggs = {"EGG-R": 4}
    m = compute_curve_metrics(main, eggs, cards_db=db)

    assert m.deck_size == 50
    assert m.egg_count == 4
    assert m.counts["lv3"] == 12
    assert math.isclose(m.p_lv3_mull, mulligan_hit(50, 12, 5), rel_tol=1e-9)
    assert math.isclose(m.p_egg_matched_lv3_mull, mulligan_hit(50, 8, 5), rel_tol=1e-9)
    assert m.p_egg_matched_lv3_mull < m.p_lv3_mull

    # OPT-R is 1.0 (Red egg matches), OPT-B needs one of the 4 Blue Lv3s
    expected_opt_live = (4 * 1.0 + 4 * mulligan_hit(50, 4, 5)) / 8.0
    assert math.isclose(m.p_option_color_live, expected_opt_live, rel_tol=1e-9)

    # LV3-B has 0 legal Lv4 targets (all Lv4s are Red) -> dead ends > 0
    assert m.evo_dead_end_rate > 0.0


def test_searcher_single_and_double_hit_whiff_math():
    db = _synthetic_db()
    main = {
        "SEARCH-2": 4,  # 3 other copies remain when 1 is played
        "LV3-R": 8,
        "LV4-R": 10,  # [Greymon] in name
        "LV5-R": 8,   # [Greymon] in name
        "LV6-R": 6,   # [Greymon] in name
        "TMR-R": 6,   # Tamer
        "OPT-R": 4,   # reveals top 4 for red Digimon
        "OPT-B": 4,
    }
    m = compute_curve_metrics(main, {"EGG-R": 4}, cards_db=db)
    assert m.searcher_count == 8  # 4 SEARCH-2 + 4 OPT-R
    by_id = {s.card_id: s for s in m.searcher_details}
    assert "OPT-R" in by_id
    assert "SEARCH-2" in by_id

    # OPT-R hits all red Digimon: 4 SEARCH-2 + 8 LV3-R + 10 LV4-R + 8 LV5-R + 6 LV6-R = 36
    opt_s = by_id["OPT-R"]
    assert opt_s.reveal_k == 4
    assert opt_s.hits_in_deck == 36
    assert math.isclose(opt_s.whiff_rate, hypergeom_zero(49, 36, 4), rel_tol=1e-9)

    # SEARCH-2 hits [Greymon] in name (10+8+6=24) OR Tamer (6) => 30 hits, double_hit > 0
    dual_s = by_id["SEARCH-2"]
    assert dual_s.reveal_k == 3
    assert dual_s.hits_in_deck == 30
    assert dual_s.double_hit_rate is not None and 0.0 < dual_s.double_hit_rate < 1.0


def test_real_cards_json_searchers_and_vector_contract():
    db = load_cards_db()
    # Real cards in data/cards.json: P-035 Red Memory Boost!, BT1-010 Agumon (if present)
    assert "P-035" in db
    # Build a 50-card red deck with P-035 and real red Digimon from cards.json
    red_lv3 = [cid for cid, c in db.items() if c.get("card_kind") == 0 and c.get("level") == 3 and 0 in (c.get("card_colors") or [])][:3]
    red_lv4 = [cid for cid, c in db.items() if c.get("card_kind") == 0 and c.get("level") == 4 and 0 in (c.get("card_colors") or [])][:3]
    red_lv5 = [cid for cid, c in db.items() if c.get("card_kind") == 0 and c.get("level") == 5 and 0 in (c.get("card_colors") or [])][:2]
    red_lv6 = [cid for cid, c in db.items() if c.get("card_kind") == 0 and c.get("level") == 6 and 0 in (c.get("card_colors") or [])][:2]
    red_egg = [cid for cid, c in db.items() if c.get("card_kind") == 3 and 0 in (c.get("card_colors") or [])][0]

    deck = (
        [red_egg] * 4
        + [red_lv3[0]] * 4 + [red_lv3[1]] * 4 + [red_lv3[2]] * 4
        + [red_lv4[0]] * 4 + [red_lv4[1]] * 4 + [red_lv4[2]] * 4
        + [red_lv5[0]] * 4 + [red_lv5[1]] * 4
        + [red_lv6[0]] * 4 + [red_lv6[1]] * 4
        + ["P-035"] * 4
        + [red_lv6[0]] * 6
    )
    m = compute_curve_metrics_for_deck(deck, cards_db=db)
    vec = m.to_vector()
    assert vec.shape == (CURVE_DIM,)
    assert vec.dtype == np.float32
    assert np.all(np.isfinite(vec))
    assert any(s.card_id == "P-035" for s in m.searcher_details)
    p035 = next(s for s in m.searcher_details if s.card_id == "P-035")
    assert p035.reveal_k == 4
    assert p035.hits_in_deck == 46  # all 46 red Digimon


def test_swap_delta_curve_and_guardrails():
    db = _synthetic_db()
    main = {"LV3-R": 12, "LV4-R": 12, "LV5-R": 10, "LV6-R": 8, "TMR-R": 4, "OPT-R": 4}
    eggs = {"EGG-R": 4}
    base = compute_curve_metrics(main, eggs, cards_db=db)

    after, delta = compute_swap_delta_curve(
        main, eggs, remove_id="LV3-R", add_id="LV6-R", baseline_metrics=base, cards_db=db
    )
    assert delta.shape == (CURVE_DIM,)
    assert after.counts["lv3"] == 11
    assert after.counts["lv6"] == 9
    assert after.p_lv3_mull < base.p_lv3_mull
    assert after.p_brick_mull > base.p_brick_mull
    # Index 15 is p_lv3_mull, index 18 is p_brick_mull
    assert delta[15] < 0.0
    assert delta[18] > 0.0

    # Guardrail check
    guard = CurveGuardrails(min_lv3_count=12, max_brick_mull=0.05)
    ok_base, viol_base = check_curve_guardrails(base, guard)
    ok_after, viol_after = check_curve_guardrails(after, guard)
    assert ok_base is True and viol_base == []
    assert ok_after is False and any("min_lv3_count" in v for v in viol_after)
