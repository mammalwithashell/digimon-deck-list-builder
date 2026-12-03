"""Tests for Architect v2 simulator upgrades, CRN seeds, cross-profile sparring,
Critic Calibration Guard, OpponentPilotResolver, and MetaOptimizer state_dim fix.
"""

from __future__ import annotations

import json
import threading
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import MagicMock, patch

import numpy as np
import pytest

from digimon_gym.agents.architect_field import build_field_from_custom
from digimon_gym.agents.architect_simulator import (
    DeckEvalReport,
    DeckSimulator,
    OpponentPilotResolver,
    _get_seat_tensor,
    _paired_game_seed,
    _resolve_policy_profiles,
)
from digimon_gym.inference.onnx_policy import OnnxLstmPolicy, OnnxMlpPolicy, _inspect_value_metadata


# ---------------------------------------------------------------------------
# 1. CRN deterministic paired seeds
# ---------------------------------------------------------------------------


def test_paired_game_seed_deterministic_and_even_parity():
    s1 = _paired_game_seed(42, "Rocks", 0)
    s2 = _paired_game_seed(42, "Rocks", 0)
    s3 = _paired_game_seed(42, "Rocks", 1)
    s4 = _paired_game_seed(42, "Medusamon", 0)
    assert s1 == s2
    assert s1 % 2 == 0
    assert s3 % 2 == 0
    assert s1 != s3
    assert s1 != s4


# ---------------------------------------------------------------------------
# 2. Cross-profile observation routing
# ---------------------------------------------------------------------------


def test_cross_profile_routing_uses_get_board_tensor_for_profile():
    pilot = SimpleNamespace(_contract={"observation_profile": "standard_v3"})
    opp = SimpleNamespace(_contract={"observation_profile": "standard_lite_v2"})
    p_prof, o_prof = _resolve_policy_profiles(pilot, opp)
    assert p_prof == "standard_v3"
    assert o_prof == "standard_lite_v2"

    runner = MagicMock()
    runner.get_board_tensor.return_value = np.zeros(10, dtype=np.float32)
    runner.get_board_tensor_for_profile.return_value = np.ones(20, dtype=np.float32)

    t_pilot = _get_seat_tensor(runner, 1, p_prof, default_profile=p_prof)
    t_opp = _get_seat_tensor(runner, 2, o_prof, default_profile=p_prof)

    assert t_pilot.shape == (10,)
    assert t_opp.shape == (20,)
    runner.get_board_tensor.assert_called_once_with(1)
    runner.get_board_tensor_for_profile.assert_called_once_with(2, "standard_lite_v2")


# ---------------------------------------------------------------------------
# 3. Critic Calibration Guard & predict_with_value clamping
# ---------------------------------------------------------------------------


def test_critic_calibration_guard_metadata_and_suppression(tmp_path):
    # Case A: sidecar says critic_calibrated=False (e.g. policy-only distilled v3)
    onnx_file = tmp_path / "v3_distilled.onnx"
    onnx_file.write_bytes(b"placeholder")
    sidecar = Path(f"{onnx_file}.meta.json")
    sidecar.write_text(
        json.dumps({"critic_calibrated": False, "training_stage": "policy_distill"}),
        encoding="utf-8",
    )

    fake_session = MagicMock()
    fake_session.get_outputs.return_value = [
        SimpleNamespace(name="logits"),
        SimpleNamespace(name="value"),
        SimpleNamespace(name="h_out"),
        SimpleNamespace(name="c_out"),
    ]
    fake_session.get_modelmeta.return_value = SimpleNamespace(custom_metadata_map={})

    has_val, calibrated, trusted = _inspect_value_metadata(fake_session, str(onnx_file))
    assert has_val is True
    assert calibrated is False
    assert trusted is False

    # Case B: calibrated sidecar -> trusted=True
    sidecar.write_text(json.dumps({"critic_calibrated": True}), encoding="utf-8")
    has_val2, calibrated2, trusted2 = _inspect_value_metadata(fake_session, str(onnx_file))
    assert has_val2 is True
    assert calibrated2 is True
    assert trusted2 is True


def test_onnx_lstm_predict_with_value_clamps_and_respects_guard():
    # Build an OnnxLstmPolicy instance bypassing __init__ session load
    pol = OnnxLstmPolicy.__new__(OnnxLstmPolicy)
    pol.contract = {"tensor_size": 4, "action_space_size": 3}
    pol.has_inline_value = True
    pol.critic_calibrated = True
    pol.value_diagnostics_trusted = True
    pol.h = np.zeros((1, 1, 2), dtype=np.float32)
    pol.c = np.zeros((1, 1, 2), dtype=np.float32)
    pol.session = MagicMock()
    # Extreme raw value 2.75 should be clamped to 1.0
    pol.session.run.return_value = [
        np.array([[0.1, 2.5, 0.2]], dtype=np.float32),
        np.array([[2.75]], dtype=np.float32),
        np.zeros((1, 1, 2), dtype=np.float32),
        np.zeros((1, 1, 2), dtype=np.float32),
    ]

    obs = np.zeros(4, dtype=np.float32)
    mask = np.array([1.0, 1.0, 1.0], dtype=np.float32)
    action, val = pol.predict_with_value(obs, mask)
    assert action == 1
    assert val == pytest.approx(1.0)

    # Now mark critic uncalibrated -> value MUST be suppressed (None)
    pol.critic_calibrated = False
    pol.value_diagnostics_trusted = False
    action2, val2 = pol.predict_with_value(obs, mask)
    assert action2 == 1
    assert val2 is None


def test_onnx_mlp_predict_with_value_clamps_negative():
    pol = OnnxMlpPolicy.__new__(OnnxMlpPolicy)
    pol.contract = {"tensor_size": 4, "action_space_size": 3}
    pol.has_inline_value = True
    pol.critic_calibrated = True
    pol.value_diagnostics_trusted = True
    pol.session = MagicMock()
    pol.session.run.return_value = [
        np.array([[1.0, 0.2, 5.0]], dtype=np.float32),
        np.array([[-3.5]], dtype=np.float32),
    ]

    action, val = pol.predict_with_value(
        np.zeros(4, dtype=np.float32), np.array([1.0, 1.0, 0.0], dtype=np.float32)
    )
    assert action == 0  # action 2 masked out
    assert val == pytest.approx(-1.0)


# ---------------------------------------------------------------------------
# 4. OpponentPilotResolver priority
# ---------------------------------------------------------------------------


def test_opponent_pilot_resolver_priority(tmp_path):
    v3_spec = tmp_path / "rocks_v3.onnx"
    v3_gen = tmp_path / "v3_gen.onnx"
    v2_spec = tmp_path / "medusa_v2.onnx"
    override_p = tmp_path / "custom_override.onnx"
    for p in (v3_spec, v3_gen, v2_spec, override_p):
        p.write_bytes(b"onnx")

    spec_reg_path = tmp_path / "specialists.json"
    spec_reg_path.write_text(
        json.dumps(
            {
                "version": 1,
                "current": {
                    "rocks": {
                        "deck": "Rocks",
                        "weights_path": str(v3_spec),
                        "algorithm": "lstm",
                        "observation_profile": "standard_v3",
                        "tensor_layout_hash": "hash-v3",
                    },
                    "medusamon": {
                        "deck": "Medusamon",
                        "weights_path": str(v2_spec),
                        "algorithm": "lstm",
                        "observation_profile": "standard_lite_v2",
                        "tensor_layout_hash": "hash-v2",
                    },
                },
                "history": [],
            }
        ),
        encoding="utf-8",
    )

    resolver = OpponentPilotResolver(
        specialist_registry_path=spec_reg_path,
        v3_generalist_path=v3_gen,
        archetype_overrides={"Imperialdramon": str(override_p)},
        fallback="greedy",
    )

    # 1. Explicit override wins
    assert resolver.resolve("Imperialdramon") == str(override_p)
    # 2. v3 specialist beats v3 generalist
    assert resolver.resolve("Rocks") == str(v3_spec)
    # 3. v3 generalist beats frozen v2 specialist when available
    assert resolver.resolve("Medusamon") == str(v3_gen)

    # Without v3 generalist, falls back to v2 specialist then greedy
    resolver_no_gen = OpponentPilotResolver(
        specialist_registry_path=spec_reg_path,
        fallback="greedy",
    )
    assert resolver_no_gen.resolve("Medusamon") == str(v2_spec)
    assert resolver_no_gen.resolve("UnknownDeck") == "greedy"


# ---------------------------------------------------------------------------
# 5. Structured DeckEvalReport + CardTelemetry with deterministic mock runner
# ---------------------------------------------------------------------------


class _FakeRunner:
    """Deterministic 2-step headless game runner for telemetry unit tests."""

    def __init__(self, deck1, deck2, seed=0, observation_profile="standard_lite_v2"):
        self.deck1 = deck1
        self.deck2 = deck2
        self.seed = seed
        self.step_idx = 0
        self.is_game_over = False
        self.winner_id = 0
        self.current_player_id = 1
        self._events = []

    def get_board_tensor(self, pid):
        return np.zeros(8, dtype=np.float32)

    def get_board_tensor_for_profile(self, pid, profile):
        return np.zeros(8, dtype=np.float32)

    def get_action_mask(self):
        m = np.zeros(100, dtype=np.float32)
        m[0] = 1.0  # play hand index 0
        m[62] = 1.0  # pass
        return m

    def greedy_action(self):
        return 0 if self.step_idx == 0 else 62

    def get_rl_state(self):
        return {
            "current_player_id": self.current_player_id,
            "turn_count": self.step_idx + 1,
            "phase": "Main",
            "p1_security": 4,
            "p2_security": 2,
            "p1_memory": 3,
            "p2_memory": -3,
        }

    def to_ui_json(self):
        p1_hand = list(dict.fromkeys(self.deck1))[:2]
        p2_hand = list(dict.fromkeys(self.deck2))[:2]
        return {
            "player1": {
                "handIds": p1_hand,
                "battleArea": [{"cardId": p1_hand[0], "dp": 5000, "level": 4}] if self.step_idx > 0 else [],
                "breedingArea": None,
                "trashIds": [],
            },
            "player2": {
                "handIds": p2_hand,
                "battleArea": [{"cardId": p2_hand[0], "dp": 4000, "level": 3}],
                "breedingArea": None,
                "trashIds": ["OPP-TRASH"],
            },
        }

    def get_events_since_last_step(self):
        ev = list(self._events)
        self._events.clear()
        return ev

    def step(self, action):
        active_deck = self.deck1 if self.current_player_id == 1 else self.deck2
        first_card = list(dict.fromkeys(active_deck))[0]
        if action == 0:
            self._events.append(
                {
                    "type": "play",
                    "player": self.current_player_id,
                    "source_card_id": first_card,
                    "meta": {"cost_paid": 3, "is_effect": False},
                }
            )
        self.step_idx += 1
        self.current_player_id = 2 if self.current_player_id == 1 else 1
        if self.step_idx >= 4:
            self.is_game_over = True
            self.winner_id = 1 if (self.seed % 4 == 0) else 2


class _ValuedMockPilot:
    def __init__(self, vals):
        self._vals = list(vals)
        self._idx = 0
        self.critic_calibrated = True
        self.value_diagnostics_trusted = True

    def reset(self):
        self._idx = 0

    def predict(self, obs, mask):
        return 0 if self._idx == 0 else 62

    def predict_with_value(self, obs, mask):
        v = self._vals[min(self._idx, len(self._vals) - 1)]
        action = 0 if self._idx == 0 else 62
        self._idx += 1
        return action, v


def test_evaluate_deck_detailed_telemetry_and_cancel():
    field = build_field_from_custom(
        [
            {"archetype": "Rocks", "weight": 0.7, "deck": ["OPP-1"] * 50},
            {"archetype": "Medusamon", "weight": 0.3, "deck": ["OPP-2"] * 50},
        ],
        implemented_cards={"OPP-1", "OPP-2"},
    )
    deck = ["CARD-PLAY"] * 25 + ["CARD-DEAD"] * 25

    sim = DeckSimulator(
        pilot_policy_path="greedy",
        opponent_policy="greedy",
        games_per_eval=12,
        n_workers=1,
        seed=42,
    )
    sim._pilot = _ValuedMockPilot([0.2, 0.5])
    sim._opponent = _ValuedMockPilot([0.0, 0.0])

    progress_calls = []

    with patch("digimon_gym.agents.architect_simulator.RustHeadlessGame", _FakeRunner):
        report = sim.evaluate_deck_detailed(
            deck,
            field,
            collect_card_telemetry=True,
            progress_callback=lambda done, total, arch: progress_calls.append((done, total, arch)),
        )

    assert isinstance(report, DeckEvalReport)
    assert report.games_played >= 4
    assert report.value_diagnostics_trusted is True
    assert set(report.matchups) == {"Rocks", "Medusamon"}
    assert len(progress_calls) == report.games_played

    rocks = report.matchups["Rocks"]
    assert len(rocks.opp_gameplay_signature) == 12
    assert rocks.loss_mass == pytest.approx(rocks.weight * (1.0 - rocks.wr), abs=1e-4)
    assert rocks.avg_v0 == pytest.approx(0.2, abs=1e-4)

    assert "CARD-PLAY" in report.cards
    assert "CARD-DEAD" in report.cards
    assert report.cards["CARD-PLAY"].choices > 0
    assert report.cards["CARD-PLAY"].dead_in_hand_rate == pytest.approx(0.0)
    assert report.cards["CARD-DEAD"].dead_in_hand_rate == pytest.approx(1.0)

    # JSON round-trip
    restored = DeckEvalReport.from_dict(report.to_dict())
    assert restored.weighted_wr == pytest.approx(report.weighted_wr)
    assert set(restored.cards) == set(report.cards)

    # Cancellation stops immediately
    cancel = threading.Event()
    cancel.set()
    with patch("digimon_gym.agents.architect_simulator.RustHeadlessGame", _FakeRunner):
        cancelled_report = sim.evaluate_deck_detailed(deck, field, cancel_event=cancel)
    assert cancelled_report.games_played == 0


# ---------------------------------------------------------------------------
# 6. MetaOptimizer state_dim fix regression test
# ---------------------------------------------------------------------------


def test_meta_optimizer_state_dim_matches_env_observation_space(tmp_path):
    from digimon_gym.agents.architect_optimizer import MetaOptimizer

    opt = MetaOptimizer(
        archetype_name="TestArch",
        base_deck=["A"] * 50,
        meta_config={
            "archetypes": {
                "Opp1": {"global_meta_share": 0.5},
                "Opp2": {"global_meta_share": 0.5},
            }
        },
        pilot_policy_path="greedy",
        opponent_policy_path="random",
        output_dir=str(tmp_path),
    )
    assert opt.opponent_policy_path == "random"

    captured: dict = {}

    class _DummyPool:
        n_candidates = 10
        action_size = 101

        def __init__(self, *args, **kwargs):
            pass

        def to_json(self):
            return {"candidates": ["A"] * 10}

    class _DummySim:
        cache_stats = {"hits": 0, "misses": 0, "size": 0}

        def __init__(self, **kwargs):
            captured["sim_kwargs"] = kwargs

        def evaluate_deck(self, deck, opponents):
            return 0.5

    class _DummyEnv:
        observation_space = SimpleNamespace(shape=(13,))  # 10 + 2 meta weights + 1 step
        action_space = SimpleNamespace(n=101)
        _base_win_rate = 0.5
        last_win_rate = 0.55
        swap_history: list = []
        current_deck_list = ["A"] * 50

        def __init__(self, *args, **kwargs):
            pass

        def reset(self, seed=None):
            return np.zeros(13, dtype=np.float32), {
                "action_mask": np.ones(101, dtype=np.int8),
                "win_rate": 0.5,
            }

        def step(self, action):
            return (
                np.zeros(13, dtype=np.float32),
                0.0,
                True,
                False,
                {
                    "action_mask": np.ones(101, dtype=np.int8),
                    "win_rate": 0.55,
                    "deck": ["A"] * 50,
                    "swaps": [],
                },
            )

    class _DummyDQN:
        epsilon = 0.1

        def __init__(self, state_dim, action_dim, **kwargs):
            captured["state_dim"] = state_dim
            captured["action_dim"] = action_dim

        def select_action(self, state, mask):
            return 0

        def store_transition(self, *args):
            pass

        def update(self):
            return None

        def decay_epsilon(self):
            pass

        def get_config(self):
            return {"state_dim": captured["state_dim"], "action_dim": captured["action_dim"]}

        def save(self, path):
            Path(path).write_bytes(b"pt")

    with (
        patch.object(opt, "build_opponents", return_value=[(["B"] * 50, 0.5), (["C"] * 50, 0.5)]),
        patch("digimon_gym.agents.architect_optimizer.CandidatePool", _DummyPool),
        patch("digimon_gym.agents.architect_optimizer.DeckSimulator", _DummySim),
        patch("digimon_gym.agents.architect_env.DeckBuildingEnv", _DummyEnv),
        patch("digimon_gym.agents.architect_optimizer.ArchitectDQN", _DummyDQN),
    ):
        opt.train(episodes=1, games_per_eval=2, checkpoint_freq=10, seed=99)

    # Must match full observation_space.shape[0] (13), NOT pool.n_candidates (10)
    assert captured["state_dim"] == 13
    assert captured["action_dim"] == 101
    assert captured["sim_kwargs"]["opponent_policy"] == "random"
    assert captured["sim_kwargs"]["seed"] == 99


# ---------------------------------------------------------------------------
# 7. Live Rust engine smoke test (runs when digimon_engine wheel is installed)
# ---------------------------------------------------------------------------


def test_live_rust_deck_simulator_detailed_smoke():
    """Run real RustHeadlessGame games with evaluate_deck_detailed on two library decks."""
    import digimon_engine

    if not hasattr(digimon_engine, "RustHeadlessGame"):
        pytest.skip("digimon_engine wheel not installed")

    from data_paths import DECK_LIBRARY

    lib = json.loads(Path(DECK_LIBRARY).read_text(encoding="utf-8"))
    implemented = set(digimon_engine.load_implemented_card_ids())

    playable_decks = []
    for arch, data in lib.get("archetypes", {}).items():
        for dl in data.get("decklists", []):
            raw = dl.get("decklist")
            cards = json.loads(raw) if isinstance(raw, str) else raw
            if isinstance(cards, list) and len(cards) >= 50 and all(c in implemented for c in cards):
                playable_decks.append((arch, cards))
                break
        if len(playable_decks) >= 2:
            break

    if len(playable_decks) < 2:
        pytest.skip("Fewer than 2 fully implemented decks found in deck_library.json")

    (arch1, deck1), (arch2, deck2) = playable_decks[:2]
    field = build_field_from_custom(
        [{"archetype": arch2, "weight": 1.0, "deck": deck2}],
        implemented_cards=implemented,
    )
    sim = DeckSimulator(
        pilot_policy_path="greedy",
        opponent_policy="greedy",
        games_per_eval=2,
        max_turns=120,
        n_workers=1,
        seed=42,
    )
    report = sim.evaluate_deck_detailed(deck1, field, collect_card_telemetry=True)
    assert report.games_played == 2
    assert 0.0 <= report.weighted_wr <= 1.0
    assert arch2 in report.matchups
    assert len(report.matchups[arch2].opp_gameplay_signature) == 12
    assert len(report.cards) > 0


def test_option_played_from_hand_not_flagged_dead_in_hand():
    """Options cast from hand resolve without a Battle Area Play event and must not show 100% dead_in_hand."""

    class _OptionRunner(_FakeRunner):
        def step(self, action):
            active_deck = self.deck1 if self.current_player_id == 1 else self.deck2
            first_card = list(dict.fromkeys(active_deck))[0]
            if action == 0:
                # Rust Options emit Trash / EffectActivated, NOT GameEvent::Play
                self._events.append(
                    {
                        "type": "Trash",
                        "player": self.current_player_id,
                        "source_card_id": first_card,
                        "meta": {},
                    }
                )
            self.step_idx += 1
            self.current_player_id = 2 if self.current_player_id == 1 else 1
            if self.step_idx >= 4:
                self.is_game_over = True
                self.winner_id = 1

    field = build_field_from_custom(
        [{"archetype": "Opp", "weight": 1.0, "deck": ["OPP-1"] * 50}],
        implemented_cards={"OPP-1"},
    )
    deck = ["OPT-PLAY"] * 25 + ["OPT-DEAD"] * 25
    sim = DeckSimulator(
        pilot_policy_path="greedy",
        opponent_policy="greedy",
        games_per_eval=4,
        n_workers=1,
        seed=7,
    )
    sim._pilot = _ValuedMockPilot([0.1, 0.4])
    sim._opponent = _ValuedMockPilot([0.0, 0.0])

    with patch("digimon_gym.agents.architect_simulator.RustHeadlessGame", _OptionRunner):
        report = sim.evaluate_deck_detailed(deck, field, collect_card_telemetry=True)

    assert report.cards["OPT-PLAY"].choices > 0
    assert report.cards["OPT-PLAY"].dead_in_hand_rate == pytest.approx(0.0)
    assert report.cards["OPT-PLAY"].avg_first_entry_turn is not None
    assert report.cards["OPT-DEAD"].dead_in_hand_rate == pytest.approx(1.0)
