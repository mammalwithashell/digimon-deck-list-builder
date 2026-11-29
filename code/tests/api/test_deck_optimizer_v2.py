"""FastAPI tests for Architect v2 /deck-optimizer/* endpoints (Phase 4a)."""

from __future__ import annotations

import json
import time
from types import SimpleNamespace
from unittest.mock import MagicMock, patch

import pytest
from fastapi import FastAPI
from fastapi.testclient import TestClient

from digimon_gym.agents.architect_simulator import CardTelemetry, DeckEvalReport, MatchupDiagnostics
from server.routers import deck_optimizer


@pytest.fixture
def client():
    app = FastAPI()
    app.include_router(deck_optimizer.router)
    # Reset store cache between tests
    deck_optimizer._store_cache_rows = []
    deck_optimizer._store_cache_ts = 0.0
    return TestClient(app)


def test_stores_endpoint_success_and_ttl_cache(client):
    fake_stores = [
        SimpleNamespace(
            store_id=1,
            name="The Card Haven",
            city="Dallas",
            state="TX",
            scene_id=10,
            tournament_count=12,
        ),
        SimpleNamespace(
            store_id=2,
            name="Other Shop",
            city="Austin",
            state="TX",
            scene_id=11,
            tournament_count=1,
        ),
    ]
    mock_list = MagicMock(return_value=fake_stores)
    with patch("server.digilab_client.list_stores", mock_list):
        r1 = client.get("/deck-optimizer/stores", params={"q": "haven", "min_tournaments": 2})
        assert r1.status_code == 200
        body1 = r1.json()
        assert body1["digilab_available"] is True
        assert len(body1["stores"]) == 1
        assert body1["stores"][0]["name"] == "The Card Haven"

        # Second call should hit TTL cache (not invoke list_stores again)
        r2 = client.get("/deck-optimizer/stores", params={"min_tournaments": 0})
        assert r2.status_code == 200
        assert len(r2.json()["stores"]) == 2
        assert mock_list.call_count == 1


def test_stores_endpoint_offline_returns_503(client):
    with patch("server.digilab_client.list_stores", side_effect=RuntimeError("DB down")):
        resp = client.get("/deck-optimizer/stores")
    assert resp.status_code == 503
    body = resp.json()
    assert body["digilab_available"] is False
    assert body["stores"] == []


def test_curve_endpoint_returns_metrics_vector_and_swap_previews(client):
    from digimon_gym.agents.architect_curve import load_cards_db

    db = load_cards_db()
    red_lv3 = [cid for cid, c in db.items() if c.get("card_kind") == 0 and c.get("level") == 3 and 0 in (c.get("card_colors") or [])][0]
    red_lv4 = [cid for cid, c in db.items() if c.get("card_kind") == 0 and c.get("level") == 4 and 0 in (c.get("card_colors") or [])][0]
    red_lv6 = [cid for cid, c in db.items() if c.get("card_kind") == 0 and c.get("level") == 6 and 0 in (c.get("card_colors") or [])][0]
    red_egg = [cid for cid, c in db.items() if c.get("card_kind") == 3 and 0 in (c.get("card_colors") or [])][0]

    resp = client.post(
        "/deck-optimizer/curve",
        json={
            "main_deck": [red_lv3] * 12 + [red_lv4] * 12 + [red_lv6] * 26,
            "egg_deck": [red_egg] * 4,
            "preview_swaps": [[red_lv3, red_lv6]],
        },
    )
    assert resp.status_code == 200
    body = resp.json()
    assert len(body["vector"]) == 32
    assert body["curve"]["deck_size"] == 50
    assert body["curve"]["egg_count"] == 4
    assert len(body["swap_previews"]) == 1
    assert body["swap_previews"][0]["delta_summary"]["p_lv3_mull"] < 0


def test_meta_build_custom_and_library(client):
    with patch(
        "digimon_gym.agents.architect_field._get_allowed_card_ids",
        return_value={"C1", "C2"},
    ):
        resp = client.post(
            "/deck-optimizer/meta/build",
            json={
                "source": "custom",
                "custom_opponents": [
                    {"archetype": "Rocks", "weight": 0.6, "deck": ["C1"] * 50},
                    {"archetype": "Medusamon", "weight": 0.4, "deck": ["C2"] * 50},
                ],
            },
        )
    assert resp.status_code == 200
    snap = resp.json()
    assert snap["schema_version"] == "architect-meta-field-v1"
    assert len(snap["opponents"]) == 2

    # Missing custom_opponents -> 422
    bad = client.post("/deck-optimizer/meta/build", json={"source": "custom"})
    assert bad.status_code == 422


def test_pilots_endpoint_lists_builtins_and_onnx_sidecar(client, tmp_path, monkeypatch):
    onnx_path = tmp_path / "v3_specialist.onnx"
    onnx_path.write_bytes(b"fake-onnx")
    (tmp_path / "v3_specialist.onnx.meta.json").write_text(
        json.dumps(
            {
                "observation_profile": "standard_v3",
                "value_head": "calibrated",
                "critic_calibrated": True,
            }
        ),
        encoding="utf-8",
    )
    monkeypatch.setattr(deck_optimizer, "PILOT_MODELS_DIR", str(tmp_path))

    resp = client.get("/deck-optimizer/pilots")
    assert resp.status_code == 200
    pilots = resp.json()["pilots"]
    ids = [p["id"] for p in pilots]
    assert "greedy" in ids
    assert "random" in ids
    onnx_entry = next(p for p in pilots if p["kind"] == "onnx")
    assert onnx_entry["observation_profile"] == "standard_v3"
    assert onnx_entry["critic_calibrated"] is True


def test_async_evaluate_job_poll_sse_and_cancel(client):
    fake_report = DeckEvalReport(
        weighted_wr=0.62,
        weighted_wr_se=0.05,
        games_played=10,
        pilot_id="greedy",
        critic_calibrated=None,
        value_diagnostics_trusted=False,
        seed=42,
        matchups={
            "Rocks": MatchupDiagnostics(
                archetype="Rocks",
                weight=1.0,
                wins=6,
                losses=4,
                draws=0,
                wr=0.6,
                loss_mass=0.4,
                wr_first=0.7,
                wr_second=0.5,
                avg_turns_win=7.0,
                avg_turns_loss=8.0,
                avg_sec_margin=1.2,
                avg_opp_sec_on_loss=2.0,
                brick_rate=0.1,
                avg_v0=None,
                avg_min_dv=None,
                avg_min_dv_turn=None,
                opponent_pilot_id="greedy",
            )
        },
        cards={
            "C1": CardTelemetry(
                card_id="C1",
                copies=4,
                games=10,
                games_seen_in_hand=8,
                seen_in_hand_rate=0.8,
                opportunities=10,
                choices=6,
                play_conversion=0.6,
                dead_in_hand_rate=0.25,
                gih_wr_delta=0.05,
                entered_wr_delta=0.08,
                avg_first_entry_turn=3.0,
                avg_memory_paid=3.0,
                mean_dv_on_draw=None,
                mean_dv_on_play=None,
            )
        },
    )

    class _FakeSim:
        def __init__(self, **kwargs):
            self.kwargs = kwargs

        def evaluate_deck_detailed(
            self, deck, snapshot, *, progress_callback=None, cancel_event=None, **kwargs
        ):
            if progress_callback:
                progress_callback(10, 10, "Rocks")
            return fake_report

    field_snap = {
        "schema_version": "architect-meta-field-v1",
        "source": "custom",
        "store_name": "Test",
        "store_id": None,
        "since_date": None,
        "generated_at": "2026-11-28T00:00:00Z",
        "params": {},
        "opponents": [
            {
                "archetype": "Rocks",
                "weight": 1.0,
                "raw_attendance_share": 1.0,
                "threat_adjusted_share": 1.0,
                "walkin_share": 0.0,
                "meta_velocity": 0.0,
                "list_variance": 0.0,
                "deck_pool": [
                    {
                        "deck_id": "d1",
                        "cards": ["C2"] * 50,
                        "weight": 1.0,
                        "source": "custom",
                        "fallback_tier": "custom",
                    }
                ],
                "contributors": [],
            }
        ],
        "coverage": {
            "total_raw_weight": 1.0,
            "covered_weight": 1.0,
            "dropped_meta_share": 0.0,
            "exact_local_share": 1.0,
            "fallback_substitutions": [],
            "dropped_archetypes": [],
        },
    }

    with patch("digimon_gym.agents.architect_simulator.DeckSimulator", _FakeSim):
        start_resp = client.post(
            "/deck-optimizer/jobs/evaluate",
            json={
                "main_deck": ["C1"] * 50,
                "egg_deck": [],
                "field_snapshot": field_snap,
                "pilot_id": "greedy",
                "opponent_policy": "greedy",
                "games": 10,
            },
        )
        assert start_resp.status_code == 200
        job_id = start_resp.json()["job_id"]

        # Poll until completed
        final = None
        for _ in range(30):
            poll = client.get(f"/deck-optimizer/jobs/{job_id}")
            assert poll.status_code == 200
            final = poll.json()
            if final["status"] == "completed":
                break
            time.sleep(0.05)

        assert final is not None
        assert final["status"] == "completed"
        assert final["result"]["weighted_wr"] == pytest.approx(0.62)

        # SSE endpoint should emit completed event immediately for finished job
        sse = client.get(f"/deck-optimizer/jobs/{job_id}/events")
        assert sse.status_code == 200
        assert "event: completed" in sse.text

        # Delete/cancel returns 200 for known job and 404 for unknown
        del_resp = client.delete(f"/deck-optimizer/jobs/{job_id}")
        assert del_resp.status_code == 200
        assert client.get("/deck-optimizer/jobs/does-not-exist").status_code == 404


def test_pilots_lists_surrogates_policies_and_tier2_flag(client, tmp_path, monkeypatch):
    (tmp_path / "arch_surrogate_v1.pt").write_bytes(b"fake-surr")
    (tmp_path / "arch_attention_v2_ep50.pt").write_bytes(b"fake-pol")
    monkeypatch.setattr(deck_optimizer, "ARCHITECT_MODELS_DIR", str(tmp_path))
    monkeypatch.setattr(deck_optimizer, "PILOT_MODELS_DIR", str(tmp_path))
    monkeypatch.setattr(deck_optimizer, "ARCHITECT_ENABLE_TIER2", True)

    resp = client.get("/deck-optimizer/pilots")
    assert resp.status_code == 200
    body = resp.json()
    assert body["tier2_enabled"] is True
    assert any("arch_surrogate_v1.pt" in s for s in body["surrogates"])
    assert any("arch_attention_v2_ep50.pt" in p for p in body["policies"])


def test_propose_endpoint_returns_plans_respecting_locks_and_guardrails(client):
    from digimon_gym.agents.architect_curve import load_cards_db

    db = load_cards_db()
    lv3s = [cid for cid, c in sorted(db.items()) if c.get("card_kind") == 0 and c.get("level") == 3][:6]
    lv4s = [cid for cid, c in sorted(db.items()) if c.get("card_kind") == 0 and c.get("level") == 4][:6]
    lv5s = [cid for cid, c in sorted(db.items()) if c.get("card_kind") == 0 and c.get("level") == 5][:4]
    lv6s = [cid for cid, c in sorted(db.items()) if c.get("card_kind") == 0 and c.get("level") == 6][:6]
    eggs = [cid for cid, c in sorted(db.items()) if c.get("card_kind") == 3][:2]

    main_deck = (
        [lv3s[0]] * 4 + [lv3s[1]] * 4 + [lv3s[2]] * 4
        + [lv4s[0]] * 4 + [lv4s[1]] * 4 + [lv4s[2]] * 4
        + [lv5s[0]] * 4 + [lv5s[1]] * 4
        + [lv6s[0]] * 4 + [lv6s[1]] * 4 + [lv6s[2]] * 4 + [lv6s[3]] * 4 + [lv6s[4]] * 2
    )
    opp_deck = [lv3s[3]] * 12 + [lv4s[3]] * 12 + [lv5s[2]] * 12 + [lv6s[5]] * 14
    field_snap = {
        "schema_version": "architect-meta-field-v1",
        "source": "custom",
        "store_name": "Test",
        "store_id": None,
        "since_date": None,
        "generated_at": "2026-11-28T00:00:00Z",
        "params": {},
        "opponents": [
            {
                "archetype": "OppA",
                "weight": 1.0,
                "raw_attendance_share": 1.0,
                "threat_adjusted_share": 1.0,
                "walkin_share": 0.0,
                "meta_velocity": 0.0,
                "list_variance": 0.0,
                "deck_pool": [
                    {
                        "deck_id": "d1",
                        "cards": opp_deck,
                        "weight": 1.0,
                        "source": "custom",
                        "fallback_tier": "custom",
                    }
                ],
                "contributors": [],
            }
        ],
        "coverage": {
            "total_raw_weight": 1.0,
            "covered_weight": 1.0,
            "dropped_meta_share": 0.0,
            "exact_local_share": 1.0,
            "fallback_substitutions": [],
            "dropped_archetypes": [],
        },
    }

    resp = client.post(
        "/deck-optimizer/propose",
        json={
            "archetype": "NonExistentArchForApiTest",
            "main_deck": main_deck,
            "egg_deck": [eggs[0]] * 4,
            "field_snapshot": field_snap,
            "mode": "surrogate",
            "max_swaps": 2,
            "top_k": 4,
            "extra_candidates": [lv3s[4], lv4s[4]],
            "card_constraints": {
                lv3s[0]: {"min_count": 4, "max_count": 4, "locked": True, "locked_count": 4}
            },
            "curve_guardrails": {"min_lv3_count": 12},
            "use_restricted_list": False,
        },
    )
    assert resp.status_code == 200
    body = resp.json()
    assert len(body["plans"]) >= 1
    assert body["elapsed_ms"] >= 0.0
    for plan in body["plans"]:
        assert len(plan["resulting_main_deck"]) == 50
        assert plan["resulting_main_deck"].count(lv3s[0]) == 4


def test_verify_job_tier1_and_tier2_403_guard(client, monkeypatch):
    field_snap = {
        "schema_version": "architect-meta-field-v1",
        "source": "custom",
        "store_name": "Test",
        "store_id": None,
        "since_date": None,
        "generated_at": "2026-11-28T00:00:00Z",
        "params": {},
        "opponents": [
            {
                "archetype": "Rocks",
                "weight": 1.0,
                "raw_attendance_share": 1.0,
                "threat_adjusted_share": 1.0,
                "walkin_share": 0.0,
                "meta_velocity": 0.0,
                "list_variance": 0.0,
                "deck_pool": [
                    {
                        "deck_id": "d1",
                        "cards": ["C2"] * 50,
                        "weight": 1.0,
                        "source": "custom",
                        "fallback_tier": "custom",
                    }
                ],
                "contributors": [],
            }
        ],
        "coverage": {
            "total_raw_weight": 1.0,
            "covered_weight": 1.0,
            "dropped_meta_share": 0.0,
            "exact_local_share": 1.0,
            "fallback_substitutions": [],
            "dropped_archetypes": [],
        },
    }

    # Tier-2 disabled -> 403
    monkeypatch.setattr(deck_optimizer, "ARCHITECT_ENABLE_TIER2", False)
    r_403 = client.post(
        "/deck-optimizer/jobs/verify",
        json={
            "variants": {"base": ["C1"] * 50, "plan_1": ["C1"] * 50},
            "egg_deck": [],
            "field_snapshot": field_snap,
            "pilot_id": "greedy",
            "opponent_policy": "greedy",
            "tier1_games": 6,
            "run_tier2": True,
        },
    )
    assert r_403.status_code == 403

    # Tier-1 verify job completes and returns ranking
    class _FakeSim:
        def __init__(self, **kwargs):
            pass

        def evaluate_deck_detailed(self, deck, snap, *, progress_callback=None, **kwargs):
            wr = 0.7 if deck[0] == "C3" else 0.5
            if progress_callback:
                progress_callback(6, 6, "Rocks")
            return DeckEvalReport(
                weighted_wr=wr,
                weighted_wr_se=0.05,
                games_played=6,
                pilot_id="greedy",
                critic_calibrated=None,
                value_diagnostics_trusted=False,
                seed=42,
                matchups={
                    "Rocks": MatchupDiagnostics(
                        archetype="Rocks", weight=1.0, wins=int(wr * 6), losses=int((1 - wr) * 6),
                        draws=0, wr=wr, loss_mass=1 - wr, wr_first=wr, wr_second=wr,
                        avg_turns_win=7.0, avg_turns_loss=7.0, avg_sec_margin=0.0,
                        avg_opp_sec_on_loss=2.0, brick_rate=0.1,
                        avg_v0=None, avg_min_dv=None, avg_min_dv_turn=None,
                        opponent_pilot_id="greedy",
                    )
                },
                cards={},
            )

    with patch("digimon_gym.agents.architect_simulator.DeckSimulator", _FakeSim):
        r_start = client.post(
            "/deck-optimizer/jobs/verify",
            json={
                "variants": {"base": ["C1"] * 50, "plan_1": ["C3"] * 50},
                "egg_deck": [],
                "field_snapshot": field_snap,
                "pilot_id": "greedy",
                "opponent_policy": "greedy",
                "tier1_games": 6,
                "run_tier2": False,
            },
        )
        assert r_start.status_code == 200
        jid = r_start.json()["job_id"]
        final = None
        for _ in range(30):
            st = client.get(f"/deck-optimizer/jobs/{jid}").json()
            if st["status"] == "completed":
                final = st
                break
            time.sleep(0.05)
        assert final is not None
        assert final["result"]["best_variant"] == "plan_1"
        assert final["result"]["tier1_ranking"][0] == "plan_1"

