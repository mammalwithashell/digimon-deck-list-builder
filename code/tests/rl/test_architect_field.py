"""Tests for the local-meta player-mixture Field Builder (architect_field.py)."""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import List

import pytest

from digimon_gym.agents.architect_field import (
    FIELD_SCHEMA_VERSION,
    FieldBuilderConfig,
    MetaFieldSnapshot,
    RosterConfirmEntry,
    RosterOverride,
    build_field_from_custom,
    build_field_from_data,
    build_field_from_library,
)


@dataclass
class _FakeResult:
    event_date: str
    archetype_name: str
    wins: int = 2
    losses: int = 2
    placement: int = 4


@dataclass
class _FakePlayer:
    player_name: str
    results: List[_FakeResult] = field(default_factory=list)


@dataclass
class _FakeDecklist:
    decklist_json: dict
    player_name: str = ""
    event_date: str = "2026-11-20"
    placement: int = 1


def _make_deck(card_id: str, n: int = 50) -> List[str]:
    return [card_id] * n


def _make_deck_json(cards: List[str]) -> dict:
    return {"digimon": cards}


def test_recency_decay_and_swiss_threat_weighting():
    """Recent high-WR regular should carry more weight than stale low-WR regular."""
    players = [
        _FakePlayer(
            player_name="Shark",
            results=[
                _FakeResult("2026-11-25", "Rocks", wins=4, losses=0, placement=1),
                _FakeResult("2026-11-18", "Rocks", wins=4, losses=0, placement=1),
                _FakeResult("2026-11-11", "Rocks", wins=3, losses=1, placement=2),
            ],
        ),
        _FakePlayer(
            player_name="CasualOld",
            results=[
                _FakeResult("2026-08-01", "Beelzemon", wins=1, losses=3, placement=12),
            ],
        ),
    ]
    scoped = {
        "Rocks": {"meta_share": 0.5, "times_played": 3},
        "Beelzemon": {"meta_share": 0.5, "times_played": 1},
    }
    local_dls = {
        "Rocks": [_FakeDecklist(_make_deck_json(_make_deck("CARD-A")), "Shark", "2026-11-25", 1)],
        "Beelzemon": [_FakeDecklist(_make_deck_json(_make_deck("CARD-B")), "CasualOld", "2026-08-01", 12)],
    }

    cfg = FieldBuilderConfig(
        half_life_days=21.0,
        threat_weight=0.50,
        walkin_prior=0.10,
        reference_date="2026-11-28",
    )
    snap = build_field_from_data(
        store_name="The Card Haven",
        store_id=42,
        scoped_archetypes=scoped,
        players=players,
        local_decklists=local_dls,
        config=cfg,
        deck_library={"archetypes": {}},
        implemented_cards={"CARD-A", "CARD-B"},
    )

    assert snap.schema_version == FIELD_SCHEMA_VERSION
    assert snap.store_name == "The Card Haven"
    by_arch = {o.archetype: o for o in snap.opponents}
    assert set(by_arch) == {"Rocks", "Beelzemon"}
    # Rocks dominates both via recency and Swiss threat
    assert by_arch["Rocks"].weight > by_arch["Beelzemon"].weight * 2.0
    assert by_arch["Rocks"].threat_adjusted_share > by_arch["Rocks"].raw_attendance_share
    assert abs(sum(o.weight for o in snap.opponents) - 1.0) < 1e-6


def test_roster_override_exclude_and_confirm():
    players = [
        _FakePlayer(
            player_name="Alice",
            results=[
                _FakeResult("2026-11-25", "Rocks", wins=3, losses=1),
                _FakeResult("2026-11-18", "Rocks", wins=3, losses=1),
            ],
        ),
        _FakePlayer(
            player_name="Bob",
            results=[
                _FakeResult("2026-11-25", "Medusamon", wins=3, losses=1),
                _FakeResult("2026-11-18", "Medusamon", wins=3, losses=1),
            ],
        ),
    ]
    scoped = {
        "Rocks": {"meta_share": 0.5, "times_played": 2},
        "Medusamon": {"meta_share": 0.5, "times_played": 2},
    }
    local_dls = {
        "Rocks": [_FakeDecklist(_make_deck_json(_make_deck("CARD-A")), "Alice")],
        "Medusamon": [_FakeDecklist(_make_deck_json(_make_deck("CARD-B")), "Bob")],
        "Imperialdramon": [_FakeDecklist(_make_deck_json(_make_deck("CARD-C")), "Carol")],
    }
    override = RosterOverride(
        exclude_players=["Alice"],
        confirm_players=[
            RosterConfirmEntry(
                player_name="Carol",
                archetype="Imperialdramon",
                attendance_prob=1.0,
                deck_override=_make_deck("CARD-C"),
            )
        ],
        walkin_prior=0.0,
    )
    snap = build_field_from_data(
        store_name="Card Haven",
        scoped_archetypes=scoped,
        players=players,
        local_decklists=local_dls,
        roster_override=override,
        config=FieldBuilderConfig(reference_date="2026-11-28", walkin_prior=0.2),
        deck_library={"archetypes": {}},
        implemented_cards={"CARD-A", "CARD-B", "CARD-C"},
    )

    by_arch = {o.archetype: o for o in snap.opponents}
    # Alice excluded and walkin_prior=0 -> Rocks has 0 weight and should be absent or 0
    assert "Rocks" not in by_arch or by_arch["Rocks"].weight == 0.0
    assert "Imperialdramon" in by_arch
    assert any(c.player_name == "Carol" and c.is_override for c in by_arch["Imperialdramon"].contributors)
    assert any(e.fallback_tier == "manual_override" for e in by_arch["Imperialdramon"].deck_pool)


def test_four_tier_coverage_fallback_tiers_a_b_c_d():
    """Exercise Tier A exact local, Tier B closest Jaccard local/scene, Tier C library, Tier D drop."""
    scoped = {
        "TierA": {"meta_share": 0.25, "times_played": 4},
        "TierB": {"meta_share": 0.25, "times_played": 4},
        "TierC": {"meta_share": 0.25, "times_played": 4},
        "TierD": {"meta_share": 0.25, "times_played": 4},
    }
    local_dls = {
        "TierA": [_FakeDecklist(_make_deck_json(["OK-1"] * 50), "P1", "2026-11-25")],
        # TierB's local list has 1 unimplemented card, plus a playable scene list with high Jaccard overlap
        "TierB": [_FakeDecklist(_make_deck_json(["OK-1"] * 48 + ["MISSING-X"] * 2), "P2", "2026-11-25")],
        # TierC's local list is unplayable and no playable local/scene list exists -> library fallback
        "TierC": [_FakeDecklist(_make_deck_json(["MISSING-Y"] * 50), "P3", "2026-11-25")],
        # TierD has unplayable local list and no library fallback -> dropped
        "TierD": [_FakeDecklist(_make_deck_json(["MISSING-Z"] * 50), "P4", "2026-11-25")],
    }
    scene_dls = {
        "TierB": [
            _FakeDecklist(_make_deck_json(["OK-2"] * 50), "FarScene", "2026-11-20"),
            _FakeDecklist(_make_deck_json(["OK-1"] * 46 + ["OK-2"] * 4), "CloseScene", "2026-11-22"),
        ]
    }
    deck_library = {
        "archetypes": {
            "TierC": {
                "decklists": [
                    {"source": "digilab", "decklist": '["OK-3", "OK-3"]'},
                ]
            }
        }
    }

    snap = build_field_from_data(
        store_name="Coverage Test Store",
        scoped_archetypes=scoped,
        players=(),  # empty players -> falls back cleanly to walk-in/scoped shares
        local_decklists=local_dls,
        scene_decklists=scene_dls,
        config=FieldBuilderConfig(reference_date="2026-11-28"),
        deck_library=deck_library,
        implemented_cards={"OK-1", "OK-2", "OK-3"},
    )

    by_arch = {o.archetype: o for o in snap.opponents}
    assert set(by_arch) == {"TierA", "TierB", "TierC"}
    assert by_arch["TierA"].deck_pool[0].fallback_tier == "tier_a_local"
    assert by_arch["TierB"].deck_pool[0].fallback_tier == "tier_b_closest_local"
    # Should have chosen CloseScene (higher Jaccard overlap with OK-1) over FarScene
    assert by_arch["TierB"].deck_pool[0].player_name == "CloseScene"
    assert by_arch["TierC"].deck_pool[0].fallback_tier == "tier_c_library"

    cov = snap.coverage
    assert cov.dropped_meta_share == pytest.approx(0.25, abs=0.01)
    assert any(d["archetype"] == "TierD" for d in cov.dropped_archetypes)
    assert len(cov.fallback_substitutions) == 2
    assert abs(sum(o.weight for o in snap.opponents) - 1.0) < 1e-6


def test_snapshot_json_roundtrip_and_custom_and_library_builders():
    custom = build_field_from_custom(
        [
            {"archetype": "Alpha", "weight": 0.6, "deck": ["C1"] * 50},
            {"archetype": "Beta", "weight": 0.4, "deck": ["C2"] * 50},
        ],
        implemented_cards={"C1", "C2"},
    )
    raw = custom.to_json()
    restored = MetaFieldSnapshot.from_json(raw)
    assert restored.schema_version == FIELD_SCHEMA_VERSION
    assert len(restored.opponents) == 2
    assert restored.opponents[0].archetype == "Alpha"
    assert restored.opponents[0].weight == pytest.approx(0.6)

    lib = {
        "archetypes": {
            "Deck1": {
                "stats": {"meta_share": 0.3, "times_played": 10},
                "decklists": [{"source": "digilab", "decklist": '["C1", "C1"]'}],
            },
            "Deck2": {
                "stats": {"meta_share": 0.2, "times_played": 5},
                "decklists": [{"source": "egman", "decklist": '["C2", "C2"]'}],
            },
        }
    }
    from_lib = build_field_from_library(deck_library=lib, implemented_cards={"C1", "C2"})
    assert len(from_lib.opponents) == 2
    assert from_lib.source == "deck_library"
    assert abs(sum(o.weight for o in from_lib.opponents) - 1.0) < 1e-6
