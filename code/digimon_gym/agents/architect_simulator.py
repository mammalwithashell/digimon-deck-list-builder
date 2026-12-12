"""DeckSimulator: batch win-rate & diagnostic evaluator for Architect v2.

Runs simulated games between candidate decks and opponent deck pools using the
Rust engine (``digimon_engine.RustHeadlessGame``). Supports:
  - Legacy scalar ``evaluate_deck(deck, opponents) -> float``
  - Structured ``evaluate_deck_detailed(deck, field) -> DeckEvalReport`` with
    per-opponent ``MatchupDiagnostics`` (WR, loss mass, play/draw split,
    sec_margin, turns, brick rate, 12-dim opponent gameplay signature),
    per-card ``CardTelemetry`` (play conversion, dead-in-hand, GIH WR delta),
    and free single-pass inline value trajectories (``v0``, ``min_dv``,
    per-card ``dv_on_draw`` / ``dv_on_play``) gated by the Critic Calibration Guard.
  - Cross-profile sparring via ``get_board_tensor_for_profile`` so ``standard_v3``
    pilots can spar against frozen ``standard_lite_v2`` champions.
  - Per-archetype ``OpponentPilotResolver`` (v3 specialist -> v3 generalist ->
    frozen v2 champion -> fallback).
  - Common Random Numbers (CRN) deterministic paired seeds and optional
    Neyman-weighted game allocation.

No DB imports. No auth. Pure engine + inference.
"""

from __future__ import annotations

import hashlib
import logging
import math
import statistics
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any, Callable, Dict, List, Mapping, Optional, Protocol, Sequence, Tuple, Union

import numpy as np

from digimon_engine import RustHeadlessGame
from digimon_gym.agents.card_eval import decision_routes

logger = logging.getLogger(__name__)


# ---------------------------------------------------------------------------
# Policy protocol and implementations
# ---------------------------------------------------------------------------


class PilotPolicy(Protocol):
    """Uniform interface for any policy used with the simulator."""

    def predict(self, obs: np.ndarray, mask: np.ndarray) -> int: ...

    def predict_with_value(self, obs: np.ndarray, mask: np.ndarray) -> Tuple[int, Optional[float]]: ...

    def reset(self) -> None: ...


class _HeadlessGreedyPolicy:
    """Greedy policy backed by the Rust engine's native ``greedy_action``."""

    def __init__(self):
        self._runner = None
        self.critic_calibrated: Optional[bool] = None
        self.value_diagnostics_trusted: bool = False

    def bind_runner(self, runner) -> None:
        self._runner = runner

    def predict(self, obs: np.ndarray, mask: np.ndarray) -> int:
        if self._runner is None:
            valid = np.where(mask > 0.5)[0]
            return int(valid[-1]) if len(valid) > 0 else 62
        return int(self._runner.greedy_action())

    def predict_with_value(self, obs: np.ndarray, mask: np.ndarray) -> Tuple[int, Optional[float]]:
        return self.predict(obs, mask), None

    def reset(self) -> None:
        self._runner = None


class _RandomPolicy:
    """Uniformly random valid action."""

    def __init__(self, seed: Optional[int] = None):
        self._rng = np.random.default_rng(seed)
        self.critic_calibrated: Optional[bool] = None
        self.value_diagnostics_trusted: bool = False

    def predict(self, obs: np.ndarray, mask: np.ndarray) -> int:
        valid = np.where(mask > 0.5)[0]
        if len(valid) == 0:
            return 62  # ACTION_PASS_TURN
        return int(self._rng.choice(valid))

    def predict_with_value(self, obs: np.ndarray, mask: np.ndarray) -> Tuple[int, Optional[float]]:
        return self.predict(obs, mask), None

    def reset(self) -> None:
        pass


class _OnnxPolicy:
    """Wrapper around OnnxMlpPolicy / OnnxLstmPolicy with inline value support."""

    def __init__(self, path: str):
        from digimon_gym.inference.onnx_policy import load_onnx_policy

        self._policy = load_onnx_policy(path, model_type="auto")
        self._is_lstm = hasattr(self._policy, "h")
        self._contract = getattr(self._policy, "contract", None)

    @property
    def critic_calibrated(self) -> Optional[bool]:
        return getattr(self._policy, "critic_calibrated", None)

    @property
    def value_diagnostics_trusted(self) -> bool:
        return bool(getattr(self._policy, "value_diagnostics_trusted", False))

    def predict(self, obs: np.ndarray, mask: np.ndarray) -> int:
        return self._policy.predict(obs, mask)

    def predict_with_value(self, obs: np.ndarray, mask: np.ndarray) -> Tuple[int, Optional[float]]:
        fn = getattr(self._policy, "predict_with_value", None)
        if callable(fn):
            return fn(obs, mask)
        return self._policy.predict(obs, mask), None

    def reset(self) -> None:
        if self._is_lstm:
            self._policy.reset()


class _SB3Policy:
    """Wrapper around SB3 MaskablePPO / MaskableRecurrentPPO."""

    def __init__(self, path: str):
        self._path = path
        self._model = None
        self._is_lstm = False
        self._state = None
        self._episode_start = True
        self.critic_calibrated: Optional[bool] = None
        self.value_diagnostics_trusted: bool = False
        self._load()

    def _load(self):
        try:
            from sb3_contrib import MaskablePPO

            self._model = MaskablePPO.load(self._path)
            self._is_lstm = False
        except Exception:
            from digimon_gym.agents.maskable_recurrent import MaskableRecurrentPPO

            self._model = MaskableRecurrentPPO.load(self._path)
            self._is_lstm = True
            self._state = None
            self._episode_start = True

        from model_contract import validate_checkpoint

        self._contract = validate_checkpoint(self._model)

    def predict(self, obs: np.ndarray, mask: np.ndarray) -> int:
        if obs.size != self._contract["tensor_size"] or mask.size != self._contract["action_space_size"]:
            raise ValueError("Pilot inputs differ from its training contract")
        if self._is_lstm:
            action, self._state = self._model.predict(
                obs,
                state=self._state,
                action_masks=mask,
                deterministic=True,
                episode_start=self._episode_start,
            )
            self._episode_start = False
        else:
            action, _ = self._model.predict(obs, action_masks=mask, deterministic=True)
        return int(action)

    def predict_with_value(self, obs: np.ndarray, mask: np.ndarray) -> Tuple[int, Optional[float]]:
        return self.predict(obs, mask), None

    def reset(self) -> None:
        if self._is_lstm:
            self._state = None
            self._episode_start = True


def load_pilot_policy(path_or_name: str) -> PilotPolicy:
    """Factory that returns a uniform PilotPolicy for any pilot type."""
    name = path_or_name.strip().lower()

    if name == "greedy":
        return _HeadlessGreedyPolicy()
    if name == "random":
        return _RandomPolicy()

    p = Path(path_or_name)
    if not p.exists():
        raise FileNotFoundError(f"Policy file not found: {path_or_name}")

    if p.suffix == ".onnx":
        return _OnnxPolicy(str(p))
    if p.suffix == ".zip":
        return _SB3Policy(str(p))

    raise ValueError(
        f"Unsupported policy path: {path_or_name}. "
        "Expected 'greedy', 'random', or a path to .onnx / .zip file."
    )


# ---------------------------------------------------------------------------
# Opponent Pilot Resolver
# ---------------------------------------------------------------------------


class OpponentPilotResolver:
    """Resolve the strongest available opponent pilot per archetype.

    Priority order:
      1. Explicit per-archetype override
      2. Registered ``standard_v3`` specialist in ``SpecialistRegistry``
      3. Configured ``v3`` generalist checkpoint
      4. Frozen ``standard_lite_v2`` specialist or ``ChampionRegistry`` entry
      5. Explicit fallback (default ``"greedy"``)
    """

    def __init__(
        self,
        *,
        specialist_registry_path: Optional[Union[str, Path]] = None,
        champion_registry_path: Optional[Union[str, Path]] = None,
        v3_generalist_path: Optional[Union[str, Path]] = None,
        archetype_overrides: Optional[Mapping[str, str]] = None,
        fallback: str = "greedy",
    ):
        self.v3_generalist_path = str(v3_generalist_path) if v3_generalist_path else None
        self.fallback = fallback
        self._overrides: Dict[str, str] = {
            k.strip().lower(): str(v) for k, v in (archetype_overrides or {}).items()
        }
        self._specialists: Dict[str, Any] = {}
        self._champions: List[Any] = []

        if specialist_registry_path and Path(specialist_registry_path).is_file():
            from digimon_gym.agents.specialist_registry import SpecialistRegistry, slugify_deck

            reg = SpecialistRegistry.load(specialist_registry_path)
            for deck_key, spec in reg.current.items():
                self._specialists[deck_key.strip().lower()] = spec
                self._specialists[slugify_deck(deck_key)] = spec

        if champion_registry_path and Path(champion_registry_path).is_file():
            from digimon_gym.agents.champion_registry import ChampionRegistry

            creg = ChampionRegistry.load(champion_registry_path)
            self._champions = list(creg.champions)

    @staticmethod
    def _exists(path: Optional[str]) -> bool:
        if not path:
            return False
        if path.strip().lower() in ("greedy", "random"):
            return True
        return Path(path).is_file()

    def resolve(self, archetype: str) -> str:
        from digimon_gym.agents.specialist_registry import slugify_deck

        key = archetype.strip().lower()
        slug = slugify_deck(archetype)

        # 1. Explicit override
        if key in self._overrides and self._exists(self._overrides[key]):
            return self._overrides[key]
        if slug in self._overrides and self._exists(self._overrides[slug]):
            return self._overrides[slug]

        # 2. v3 specialist
        spec = self._specialists.get(key) or self._specialists.get(slug)
        if (
            spec is not None
            and getattr(spec, "observation_profile", "") == "standard_v3"
            and self._exists(getattr(spec, "weights_path", None))
        ):
            return str(spec.weights_path)

        # 3. v3 generalist
        if self._exists(self.v3_generalist_path):
            return str(self.v3_generalist_path)

        # 4. Frozen v2 specialist or champion
        if spec is not None and self._exists(getattr(spec, "weights_path", None)):
            return str(spec.weights_path)
        for champ in reversed(self._champions):
            cname = str(getattr(champ, "name", "")).strip().lower()
            if (key in cname or slug in cname) and self._exists(getattr(champ, "weights_path", None)):
                return str(champ.weights_path)
        for champ in reversed(self._champions):
            if self._exists(getattr(champ, "weights_path", None)):
                return str(champ.weights_path)

        # 5. Fallback
        return self.fallback


# ---------------------------------------------------------------------------
# Diagnostic result dataclasses
# ---------------------------------------------------------------------------


@dataclass
class MatchupDiagnostics:
    """Structured pilot performance & opponent behavioral signature for one archetype."""

    archetype: str
    weight: float
    wins: int
    losses: int
    draws: int
    wr: float
    loss_mass: float
    wr_first: Optional[float]
    wr_second: Optional[float]
    avg_turns_win: Optional[float]
    avg_turns_loss: Optional[float]
    avg_sec_margin: float
    avg_opp_sec_on_loss: Optional[float]
    brick_rate: float
    avg_v0: Optional[float]
    avg_min_dv: Optional[float]
    avg_min_dv_turn: Optional[float]
    opponent_pilot_id: str
    opp_gameplay_signature: List[float] = field(default_factory=lambda: [0.0] * 12)

    def to_dict(self) -> dict:
        return asdict(self)

    @classmethod
    def from_dict(cls, d: Mapping[str, Any]) -> "MatchupDiagnostics":
        return cls(**dict(d))


@dataclass
class CardTelemetry:
    """Lightweight per-card pilot usage, conversion, and inline value telemetry."""

    card_id: str
    copies: int
    games: int
    games_seen_in_hand: int
    seen_in_hand_rate: float
    opportunities: int
    choices: int
    play_conversion: float
    dead_in_hand_rate: float
    gih_wr_delta: float
    entered_wr_delta: float
    avg_first_entry_turn: Optional[float]
    avg_memory_paid: float
    mean_dv_on_draw: Optional[float]
    mean_dv_on_play: Optional[float]

    def to_dict(self) -> dict:
        return asdict(self)

    @classmethod
    def from_dict(cls, d: Mapping[str, Any]) -> "CardTelemetry":
        return cls(**dict(d))


@dataclass
class DeckEvalReport:
    """Full structured evaluation report returned by ``evaluate_deck_detailed``."""

    weighted_wr: float
    weighted_wr_se: float
    games_played: int
    pilot_id: str
    critic_calibrated: Optional[bool]
    value_diagnostics_trusted: bool
    seed: int
    matchups: Dict[str, MatchupDiagnostics]
    cards: Dict[str, CardTelemetry]

    def to_dict(self) -> dict:
        return {
            "weighted_wr": self.weighted_wr,
            "weighted_wr_se": self.weighted_wr_se,
            "games_played": self.games_played,
            "pilot_id": self.pilot_id,
            "critic_calibrated": self.critic_calibrated,
            "value_diagnostics_trusted": self.value_diagnostics_trusted,
            "seed": self.seed,
            "matchups": {k: v.to_dict() for k, v in self.matchups.items()},
            "cards": {k: v.to_dict() for k, v in self.cards.items()},
        }

    @classmethod
    def from_dict(cls, d: Mapping[str, Any]) -> "DeckEvalReport":
        return cls(
            weighted_wr=float(d["weighted_wr"]),
            weighted_wr_se=float(d.get("weighted_wr_se", 0.0)),
            games_played=int(d.get("games_played", 0)),
            pilot_id=str(d.get("pilot_id", "")),
            critic_calibrated=d.get("critic_calibrated"),
            value_diagnostics_trusted=bool(d.get("value_diagnostics_trusted", False)),
            seed=int(d.get("seed", 42)),
            matchups={
                k: MatchupDiagnostics.from_dict(v) for k, v in (d.get("matchups") or {}).items()
            },
            cards={
                k: CardTelemetry.from_dict(v) for k, v in (d.get("cards") or {}).items()
            },
        )


# ---------------------------------------------------------------------------
# Cross-profile observation & CRN seed helpers
# ---------------------------------------------------------------------------


def _policy_observation_profile(policy) -> Optional[str]:
    contract = getattr(policy, "_contract", None)
    if contract is None and isinstance(policy, _OnnxPolicy):
        contract = getattr(policy._policy, "contract", None)
    if contract is None:
        contract = getattr(policy, "contract", None)
    if isinstance(contract, Mapping):
        prof = contract.get("observation_profile")
        if isinstance(prof, str) and prof.strip():
            return prof.strip()
    return None


def _resolve_policy_profiles(pilot, opponent) -> Tuple[str, str]:
    """Return ``(pilot_profile, opponent_profile)``, supporting cross-profile sparring."""
    from digimon_gym.tensor_profiles import get_tensor_profile

    p_prof = _policy_observation_profile(pilot)
    o_prof = _policy_observation_profile(opponent)
    if p_prof and o_prof:
        return p_prof, o_prof
    if p_prof:
        return p_prof, p_prof
    if o_prof:
        return o_prof, o_prof
    default_id = get_tensor_profile().id
    return default_id, default_id


# Alias preserved for callers from PR #818 (e.g. test_v3_entity_and_campaign.py)
_resolve_seat_profiles = _resolve_policy_profiles


def _matchup_observation_profile(pilot, opponent) -> str:
    """Backward-compatible single-profile helper returning pilot's profile."""
    pilot_prof, _opp_prof = _resolve_policy_profiles(pilot, opponent)
    return pilot_prof


def _get_seat_tensor(
    runner, player_id: int, seat_profile: str, default_profile: str
) -> np.ndarray:
    """Fetch observation tensor for *player_id*, using cross-profile binding if needed."""
    if seat_profile == default_profile:
        return runner.get_board_tensor(player_id)
    fn = getattr(runner, "get_board_tensor_for_profile", None)
    if not callable(fn):
        raise RuntimeError(
            f"Cross-profile sparring ({default_profile!r} vs {seat_profile!r}) requires "
            "RustHeadlessGame.get_board_tensor_for_profile(). Rebuild the digimon_engine "
            "PyO3 wheel from PR #818+."
        )
    return fn(player_id, seat_profile)


_read_seat_tensor = _get_seat_tensor


def _paired_game_seed(base_seed: int, opp_key: str, pair_idx: int) -> int:
    """Deterministic even-parity CRN seed shared across base & candidate evaluations."""
    digest = hashlib.sha256(f"{base_seed}:{opp_key}:{pair_idx}".encode("utf-8")).digest()
    val = int.from_bytes(digest[:4], "little") & 0x3FFFFFFF
    return int(val * 2)


# ---------------------------------------------------------------------------
# Single-game execution with optional telemetry & inline value capture
# ---------------------------------------------------------------------------


def _run_single_game_detailed(
    deck1: List[str],
    deck2: List[str],
    *,
    pilot: PilotPolicy,
    opponent: PilotPolicy,
    pilot_player: int,
    opp_player: int,
    game_seed: int,
    max_turns: int,
    pilot_profile: str,
    opp_profile: str,
    collect_telemetry: bool,
    runner_factory: Optional[Callable[..., Any]] = None,
) -> dict:
    """Execute one game and return outcome + optional diagnostics & card telemetry."""
    factory = runner_factory or RustHeadlessGame
    pilot.reset()
    opponent.reset()

    pilot_cards: Dict[str, dict] = {}
    pilot_deck = deck1 if pilot_player == 1 else deck2
    for cid, copies in Counter(pilot_deck).items():
        pilot_cards[cid] = {
            "copies": copies,
            "seen_in_hand": False,
            "opportunities": 0,
            "choices": 0,
            "played_from_hand": False,
            "entered": False,
            "first_entry_turn": None,
            "memory_paid": 0,
            "dv_on_draw": [],
            "dv_on_play": [],
        }

    # Opponent gameplay signature accumulators
    opp_board_widths: List[int] = []
    opp_top_dps: List[int] = []
    opp_effect_plays = 0
    opp_direct_plays = 0
    opp_breeding_promos = 0
    opp_dna_count = 0
    opp_tamers_peak = 0
    opp_sec_recovered = 0
    opp_trash_final = 0
    prev_opp_sec: Optional[int] = None

    # Pilot value & early-game diagnostics
    v0: Optional[float] = None
    turn_values: Dict[int, List[float]] = defaultdict(list)
    prev_pilot_hand: Counter[str] = Counter()
    prev_pilot_value: Optional[float] = None
    pending_play_card: Optional[Tuple[str, float]] = None
    pilot_developed_early = False
    final_turn = 0
    my_sec_final = 0
    opp_sec_final = 0

    try:
        runner = factory(
            deck1, deck2, seed=game_seed, observation_profile=pilot_profile
        )

        if isinstance(pilot, _HeadlessGreedyPolicy):
            pilot.bind_runner(runner)
        if isinstance(opponent, _HeadlessGreedyPolicy):
            opponent.bind_runner(runner)

        steps = 0
        while not runner.is_game_over and steps < max_turns:
            current_pid = runner.current_player_id
            active_profile = pilot_profile if current_pid == pilot_player else opp_profile
            obs = _get_seat_tensor(runner, current_pid, active_profile, pilot_profile)
            mask = runner.get_action_mask()

            rl_before = None
            ui_before = None
            routes_before: Dict[int, Tuple[str, str]] = {}
            if collect_telemetry:
                get_rl = getattr(runner, "get_rl_state", None)
                to_ui = getattr(runner, "to_ui_json", None)
                if callable(get_rl) and callable(to_ui):
                    rl_before = get_rl()
                    ui_before = to_ui()
                    final_turn = int(rl_before.get("turn_count", final_turn) or final_turn)
                    p_ui = ui_before.get(f"player{pilot_player}", {}) or {}
                    o_ui = ui_before.get(f"player{opp_player}", {}) or {}

                    # Observe pilot hand & track newly drawn cards
                    cur_hand = Counter(p_ui.get("handIds", []) or ())
                    for cid in cur_hand:
                        if cid in pilot_cards:
                            pilot_cards[cid]["seen_in_hand"] = True

                    # Early development check (turn <= 4 global ~ player turn 2)
                    if final_turn <= 4 and not pilot_developed_early:
                        p_field = p_ui.get("battleArea", []) or []
                        p_breed = p_ui.get("breedingArea") or {}
                        if p_field or (p_breed.get("level") or 0) >= 3:
                            pilot_developed_early = True

                    # Opponent board metrics
                    o_field = o_ui.get("battleArea", []) or []
                    opp_board_widths.append(len(o_field))
                    o_tamers = 0
                    for slot in o_field:
                        dp = slot.get("dp")
                        if dp is not None:
                            opp_top_dps.append(int(dp))
                        if slot.get("isTamer") or slot.get("cardKind") == "Tamer":
                            o_tamers += 1
                    opp_tamers_peak = max(opp_tamers_peak, o_tamers)
                    o_sec = int(rl_before.get(f"p{opp_player}_security", 0) or 0)
                    if prev_opp_sec is not None and o_sec > prev_opp_sec:
                        opp_sec_recovered += o_sec - prev_opp_sec
                    prev_opp_sec = o_sec

                    if current_pid == pilot_player:
                        routes_before = decision_routes(rl_before, ui_before, mask)

            val_now: Optional[float] = None
            if current_pid == pilot_player:
                action, val_now = pilot.predict_with_value(obs, mask)
                if val_now is not None:
                    phase_name = str(rl_before.get("phase", "")) if rl_before else ""
                    if v0 is None and phase_name != "Mulligan":
                        v0 = val_now
                    turn_values[final_turn].append(val_now)

                    # Credit newly drawn cards with value shift since last pilot decision
                    if collect_telemetry and ui_before is not None and prev_pilot_value is not None:
                        cur_hand = Counter((ui_before.get(f"player{pilot_player}", {}) or {}).get("handIds", []) or ())
                        newly_drawn = cur_hand - prev_pilot_hand
                        dv_draw = val_now - prev_pilot_value
                        for cid in newly_drawn:
                            if cid in pilot_cards:
                                pilot_cards[cid]["dv_on_draw"].append(dv_draw)
                        prev_pilot_hand = cur_hand
                    elif collect_telemetry and ui_before is not None:
                        prev_pilot_hand = Counter(
                            (ui_before.get(f"player{pilot_player}", {}) or {}).get("handIds", []) or ()
                        )

                    # Credit pending played card from previous pilot step
                    if pending_play_card is not None:
                        p_cid, v_before_play = pending_play_card
                        if p_cid in pilot_cards:
                            pilot_cards[p_cid]["dv_on_play"].append(val_now - v_before_play)
                        pending_play_card = None

                    prev_pilot_value = val_now
            else:
                action = opponent.predict(obs, mask)

            # Record pilot decision opportunities/choices before stepping
            if collect_telemetry and current_pid == pilot_player and routes_before:
                seen_card_routes = set(routes_before.values())
                chosen_pair = routes_before.get(int(action))
                for cid, _route in seen_card_routes:
                    if cid in pilot_cards:
                        pilot_cards[cid]["opportunities"] += 1
                if chosen_pair is not None:
                    chosen_cid, chosen_route = chosen_pair
                    if chosen_cid in pilot_cards:
                        pilot_cards[chosen_cid]["choices"] += 1
                        # Options (and any card cast/digivolved from hand) do not always emit
                        # a Digimon/Tamer Battle Area `Play` event; record explicit hand usage
                        # so cast Options are not misclassified as dead in hand.
                        if chosen_route in (
                            "play",
                            "digivolve_battle",
                            "digivolve_raising",
                            "dna_digivolve",
                        ):
                            pilot_cards[chosen_cid]["played_from_hand"] = True
                            if pilot_cards[chosen_cid]["first_entry_turn"] is None:
                                pilot_cards[chosen_cid]["first_entry_turn"] = final_turn
                        if val_now is not None:
                            pending_play_card = (chosen_cid, val_now)

            runner.step(action)
            steps += 1

            # Drain events for exact entry, memory cost, and opponent playstyle counts
            if collect_telemetry:
                drain = getattr(runner, "get_events_since_last_step", None)
                events = drain() if callable(drain) else []
                get_rl = getattr(runner, "get_rl_state", None)
                rl_after = get_rl() if callable(get_rl) else None
                turn_after = int(rl_after.get("turn_count", final_turn) or final_turn) if rl_after else final_turn
                final_turn = turn_after

                for ev in events:
                    kind = ev.get("type")
                    pid = ev.get("player")
                    cid = ev.get("source_card_id")
                    meta = ev.get("meta") or {}
                    if pid == pilot_player and cid in pilot_cards:
                        row = pilot_cards[cid]
                        entered = False
                        if kind == "Play":
                            row["memory_paid"] += int(meta.get("cost_paid", 0) or 0)
                            entered = True
                            if turn_after <= 4:
                                pilot_developed_early = True
                        elif kind in ("Digivolve", "EvalDigivolve"):
                            row["memory_paid"] += int(meta.get("memory_paid", 0) or 0)
                            entered = True
                            if turn_after <= 4:
                                pilot_developed_early = True
                        elif kind in ("Hatch", "BreedingMove"):
                            entered = True
                        if entered:
                            row["entered"] = True
                            if row["first_entry_turn"] is None:
                                row["first_entry_turn"] = turn_after
                    elif pid == opp_player:
                        if kind == "Play":
                            if meta.get("effect_initiated"):
                                opp_effect_plays += 1
                            else:
                                opp_direct_plays += 1
                        elif kind in ("Digivolve", "EvalDigivolve"):
                            if meta.get("was_dna"):
                                opp_dna_count += 1
                        elif kind == "BreedingMove":
                            opp_breeding_promos += 1

        if collect_telemetry:
            get_rl = getattr(runner, "get_rl_state", None)
            to_ui = getattr(runner, "to_ui_json", None)
            if callable(get_rl):
                rl_end = get_rl()
                final_turn = int(rl_end.get("turn_count", final_turn) or final_turn)
                my_sec_final = int(rl_end.get(f"p{pilot_player}_security", 0) or 0)
                opp_sec_final = int(rl_end.get(f"p{opp_player}_security", 0) or 0)
            if callable(to_ui):
                ui_end = to_ui()
                o_end = ui_end.get(f"player{opp_player}", {}) or {}
                opp_trash_final = len(o_end.get("trashIds", []) or ())

        if not runner.is_game_over:
            outcome = "draw"
        elif runner.winner_id == pilot_player:
            outcome = "win"
        elif runner.winner_id == opp_player:
            outcome = "loss"
        else:
            outcome = "draw"
    except Exception:
        logger.debug("Game crashed, counting as draw", exc_info=True)
        outcome = "draw"

    # Compute sharpest turn-to-turn negative value swing
    min_dv: Optional[float] = None
    min_dv_turn: Optional[int] = None
    if len(turn_values) >= 2:
        sorted_turns = sorted(turn_values.keys())
        turn_means = [(t, sum(turn_values[t]) / len(turn_values[t])) for t in sorted_turns]
        for idx in range(1, len(turn_means)):
            t_cur, v_cur = turn_means[idx]
            _, v_prev = turn_means[idx - 1]
            dv = v_cur - v_prev
            if min_dv is None or dv < min_dv:
                min_dv = dv
                min_dv_turn = t_cur

    sec_margin = max(-1.0, min(1.0, (my_sec_final - opp_sec_final) / 5.0))
    return {
        "outcome": outcome,
        "went_first": pilot_player == 1,
        "final_turn": final_turn,
        "my_sec_final": my_sec_final,
        "opp_sec_final": opp_sec_final,
        "sec_margin": sec_margin,
        "bricked": not pilot_developed_early if collect_telemetry else False,
        "v0": v0,
        "min_dv": min_dv,
        "min_dv_turn": min_dv_turn,
        "pilot_cards": pilot_cards,
        "opp_stats": {
            "kill_turn": final_turn if outcome == "loss" else None,
            "avg_board_width": (sum(opp_board_widths) / len(opp_board_widths)) if opp_board_widths else 0.0,
            "peak_board_width": max(opp_board_widths) if opp_board_widths else 0,
            "avg_top_dp": (sum(opp_top_dps) / len(opp_top_dps)) if opp_top_dps else 0.0,
            "peak_top_dp": max(opp_top_dps) if opp_top_dps else 0,
            "effect_plays": opp_effect_plays,
            "direct_plays": opp_direct_plays,
            "breeding_promos": opp_breeding_promos,
            "dna_count": opp_dna_count,
            "tamers_peak": opp_tamers_peak,
            "sec_recovered": opp_sec_recovered,
            "trash_per_turn": opp_trash_final / max(final_turn, 1),
        },
    }


# ---------------------------------------------------------------------------
# Standalone matchup function (module-level for multiprocessing)
# ---------------------------------------------------------------------------


def _run_matchup(
    deck1: List[str],
    deck2: List[str],
    n_games: int,
    max_turns: int,
    pilot_path: str,
    opponent_path: str,
    base_seed: int = 42,
    opp_key: str = "",
) -> Tuple[int, int, int]:
    """Run *n_games* between deck1 and deck2 returning ``(wins, losses, draws)``."""
    pilot = load_pilot_policy(pilot_path)
    opponent = load_pilot_policy(opponent_path)
    pilot_profile, opp_profile = _resolve_policy_profiles(pilot, opponent)

    wins = losses = draws = 0
    key = opp_key or DeckSimulator._deck_hash(deck2)

    for i in range(n_games):
        if i % 2 == 0:
            d1, d2 = deck1, deck2
            pilot_player, opp_player = 1, 2
        else:
            d1, d2 = deck2, deck1
            pilot_player, opp_player = 2, 1

        game_seed = _paired_game_seed(base_seed, key, i // 2)
        res = _run_single_game_detailed(
            d1,
            d2,
            pilot=pilot,
            opponent=opponent,
            pilot_player=pilot_player,
            opp_player=opp_player,
            game_seed=game_seed,
            max_turns=max_turns,
            pilot_profile=pilot_profile,
            opp_profile=opp_profile,
            collect_telemetry=False,
        )
        if res["outcome"] == "win":
            wins += 1
        elif res["outcome"] == "loss":
            losses += 1
        else:
            draws += 1

    return wins, losses, draws


# ---------------------------------------------------------------------------
# DeckSimulator
# ---------------------------------------------------------------------------


class DeckSimulator:
    """Batch win-rate & diagnostic evaluator for deck optimization.

    Args:
        pilot_policy_path: Path to pilot model or ``"greedy"`` / ``"random"``.
        opponent_policy: Default policy for opponent seats (``"greedy"``,
            ``"random"``, or `.onnx`/`.zip` path).
        games_per_eval: Total game budget distributed across opponent slots.
        max_turns: Maximum action steps per game before forced draw.
        n_workers: Parallel worker processes (1 = single-process).
        cache_enabled: Whether to cache scalar matchup results by deck hash.
        seed: Base RNG seed for Common Random Numbers (CRN) paired evaluation.
        opponent_pilot_resolver: Optional per-archetype ``OpponentPilotResolver``.
    """

    def __init__(
        self,
        pilot_policy_path: str = "greedy",
        opponent_policy: str = "greedy",
        games_per_eval: int = 50,
        max_turns: int = 200,
        n_workers: int = 1,
        cache_enabled: bool = True,
        seed: int = 42,
        opponent_pilot_resolver: Optional[OpponentPilotResolver] = None,
    ):
        self.pilot_policy_path = pilot_policy_path
        self.opponent_policy_path = opponent_policy
        self.games_per_eval = games_per_eval
        self.max_turns = max_turns
        self.n_workers = max(1, n_workers)
        self.cache_enabled = cache_enabled
        self.seed = int(seed)
        self.opponent_pilot_resolver = opponent_pilot_resolver

        # Cache: (deck_hash, opponent_hash, opp_policy_path) -> (wins, losses, draws)
        self._cache: Dict[Tuple[str, str, str], Tuple[int, int, int]] = {}
        self._policy_cache: Dict[str, PilotPolicy] = {}

        # For single-process mode, load default policies once and reuse
        self._pilot: Optional[PilotPolicy] = None
        self._opponent: Optional[PilotPolicy] = None
        if self.n_workers == 1:
            self._pilot = load_pilot_policy(pilot_policy_path)
            self._opponent = load_pilot_policy(opponent_policy)
            self._policy_cache[opponent_policy] = self._opponent

    def _get_opponent_policy(self, opp_path: str) -> PilotPolicy:
        if opp_path not in self._policy_cache:
            self._policy_cache[opp_path] = load_pilot_policy(opp_path)
        return self._policy_cache[opp_path]

    def _resolve_opp_policy_path(self, archetype: Optional[str]) -> str:
        if self.opponent_pilot_resolver is not None and archetype:
            return self.opponent_pilot_resolver.resolve(archetype)
        return self.opponent_policy_path

    # ------------------------------------------------------------------
    # Public API — legacy scalar win rate
    # ------------------------------------------------------------------

    def evaluate_deck(
        self,
        deck: List[str],
        opponents: List[Tuple[List[str], float]],
    ) -> float:
        """Compute weighted win rate of *deck* against opponent decks."""
        if not opponents:
            raise ValueError("opponents list must not be empty")

        total_weight = sum(w for _, w in opponents)
        if total_weight <= 0:
            raise ValueError("Total opponent weight must be positive")

        raw_alloc = [
            max(2, round(self.games_per_eval * (w / total_weight)))
            for _, w in opponents
        ]

        if self.n_workers > 1:
            matchup_results = self._evaluate_parallel(deck, opponents, raw_alloc)
        else:
            matchup_results = self._evaluate_sequential(deck, opponents, raw_alloc)

        weighted_wr = 0.0
        norm = sum(w for _, w in opponents)
        for (wins, losses, draws), (_, weight) in matchup_results:
            total = wins + losses + draws
            if total == 0:
                continue
            wr = (wins + 0.5 * draws) / total
            weighted_wr += wr * (weight / norm)

        return weighted_wr

    # ------------------------------------------------------------------
    # Public API — structured Architect v2 diagnostics
    # ------------------------------------------------------------------

    def evaluate_deck_detailed(
        self,
        deck: List[str],
        field_or_opponents: Any,
        *,
        collect_card_telemetry: bool = True,
        adaptive_allocation: bool = False,
        progress_callback: Optional[Callable[[int, int, str], None]] = None,
        cancel_event: Any = None,
        runner_factory: Optional[Callable[..., Any]] = None,
    ) -> DeckEvalReport:
        """Run paired-seed CRN evaluation returning full ``DeckEvalReport``.

        *field_or_opponents* may be:
          - a ``MetaFieldSnapshot`` (preferred — supports multi-list local deck pools)
          - a list of ``OpponentSlot`` objects
          - a legacy list of ``(deck_ids, weight)`` or ``(deck_ids, weight, archetype_name)``
        """
        slots = self._normalize_field_slots(field_or_opponents)
        if not slots:
            raise ValueError("No valid opponent slots supplied for evaluation")

        total_w = sum(s["weight"] for s in slots)
        if total_w <= 0:
            raise ValueError("Total opponent weight must be positive")
        for s in slots:
            s["weight"] = s["weight"] / total_w

        # Allocate games across opponent slots (min 4 if budget allows, always even)
        min_per_slot = 4 if self.games_per_eval >= 4 * len(slots) else 2
        if adaptive_allocation:
            # Neyman-like weighting with prior p=0.50 (conservative sqrt variance)
            scores = [s["weight"] * math.sqrt(0.25 + 0.04) for s in slots]
        else:
            scores = [s["weight"] for s in slots]
        score_sum = sum(scores) or 1.0
        allocs: List[int] = []
        for sc in scores:
            n = max(min_per_slot, int(round(self.games_per_eval * (sc / score_sum))))
            if n % 2 == 1:
                n += 1  # Keep side balance exact (half P1, half P2)
            allocs.append(n)

        total_games_planned = sum(allocs)
        games_done = 0

        pilot = self._pilot if self._pilot is not None else load_pilot_policy(self.pilot_policy_path)
        critic_calibrated = getattr(pilot, "critic_calibrated", None)
        value_trusted = bool(getattr(pilot, "value_diagnostics_trusted", False))

        # Aggregate per-card telemetry across all games in this evaluation
        card_agg: Dict[str, dict] = {}
        deck_counts = Counter(deck)
        for cid, ct in deck_counts.items():
            card_agg[cid] = {
                "copies": ct,
                "games": 0,
                "seen": 0,
                "seen_wins": 0.0,
                "entered": 0,
                "entered_wins": 0.0,
                "dead": 0,
                "opps": 0,
                "choices": 0,
                "entry_turns": [],
                "memory_paid": 0,
                "dv_draw": [],
                "dv_play": [],
            }

        matchups_out: Dict[str, MatchupDiagnostics] = {}
        weighted_wr = 0.0
        weighted_var = 0.0
        overall_wins_eq = 0.0
        overall_games = 0

        for slot, n_games in zip(slots, allocs):
            arch = slot["archetype"]
            weight = slot["weight"]
            deck_pool: List[List[str]] = slot["deck_pool"]
            opp_path = slot.get("opponent_pilot_hint") or self._resolve_opp_policy_path(arch)
            opponent = self._get_opponent_policy(opp_path)
            pilot_profile, opp_profile = _resolve_policy_profiles(pilot, opponent)

            wins = losses = draws = 0
            first_w = first_n = 0
            second_w = second_n = 0
            turns_win: List[int] = []
            turns_loss: List[int] = []
            sec_margins: List[float] = []
            opp_sec_on_loss: List[int] = []
            bricks = 0
            v0s: List[float] = []
            min_dvs: List[float] = []
            min_dv_turns: List[int] = []

            # Opponent gameplay signature accumulators
            kill_turns: List[int] = []
            avg_widths: List[float] = []
            peak_widths: List[int] = []
            avg_dps: List[float] = []
            peak_dps: List[int] = []
            eff_plays: List[int] = []
            dir_plays: List[int] = []
            promos: List[int] = []
            dnas: List[int] = []
            tamers_peaks: List[int] = []
            sec_recs: List[int] = []
            trash_rates: List[float] = []

            for i in range(n_games):
                if cancel_event is not None and cancel_event.is_set():
                    break

                opp_deck = deck_pool[(i // 2) % len(deck_pool)]
                if i % 2 == 0:
                    d1, d2 = deck, opp_deck
                    pilot_player, opp_player = 1, 2
                else:
                    d1, d2 = opp_deck, deck
                    pilot_player, opp_player = 2, 1

                game_seed = _paired_game_seed(self.seed, arch, i // 2)
                g = _run_single_game_detailed(
                    d1,
                    d2,
                    pilot=pilot,
                    opponent=opponent,
                    pilot_player=pilot_player,
                    opp_player=opp_player,
                    game_seed=game_seed,
                    max_turns=self.max_turns,
                    pilot_profile=pilot_profile,
                    opp_profile=opp_profile,
                    collect_telemetry=collect_card_telemetry,
                    runner_factory=runner_factory,
                )

                outcome = g["outcome"]
                score = 1.0 if outcome == "win" else (0.5 if outcome == "draw" else 0.0)
                if outcome == "win":
                    wins += 1
                    turns_win.append(g["final_turn"])
                elif outcome == "loss":
                    losses += 1
                    turns_loss.append(g["final_turn"])
                    opp_sec_on_loss.append(g["opp_sec_final"])
                else:
                    draws += 1

                if g["went_first"]:
                    first_n += 1
                    first_w += score
                else:
                    second_n += 1
                    second_w += score

                sec_margins.append(g["sec_margin"])
                if g["bricked"]:
                    bricks += 1
                if g["v0"] is not None:
                    v0s.append(g["v0"])
                if g["min_dv"] is not None:
                    min_dvs.append(g["min_dv"])
                if g["min_dv_turn"] is not None:
                    min_dv_turns.append(g["min_dv_turn"])

                os_ = g["opp_stats"]
                if os_["kill_turn"] is not None:
                    kill_turns.append(os_["kill_turn"])
                avg_widths.append(os_["avg_board_width"])
                peak_widths.append(os_["peak_board_width"])
                avg_dps.append(os_["avg_top_dp"])
                peak_dps.append(os_["peak_top_dp"])
                eff_plays.append(os_["effect_plays"])
                dir_plays.append(os_["direct_plays"])
                promos.append(os_["breeding_promos"])
                dnas.append(os_["dna_count"])
                tamers_peaks.append(os_["tamers_peak"])
                sec_recs.append(os_["sec_recovered"])
                trash_rates.append(os_["trash_per_turn"])

                overall_wins_eq += score
                overall_games += 1

                for cid, pc in g["pilot_cards"].items():
                    if cid not in card_agg:
                        continue
                    ca = card_agg[cid]
                    ca["games"] += 1
                    was_used = bool(pc["entered"] or pc.get("played_from_hand"))
                    if pc["seen_in_hand"]:
                        ca["seen"] += 1
                        ca["seen_wins"] += score
                        if not was_used:
                            ca["dead"] += 1
                    if was_used:
                        ca["entered"] += 1
                        ca["entered_wins"] += score
                        if pc["first_entry_turn"] is not None:
                            ca["entry_turns"].append(pc["first_entry_turn"])
                    ca["opps"] += pc["opportunities"]
                    ca["choices"] += pc["choices"]
                    ca["memory_paid"] += pc["memory_paid"]
                    ca["dv_draw"].extend(pc["dv_on_draw"])
                    ca["dv_play"].extend(pc["dv_on_play"])

                games_done += 1
                if progress_callback is not None:
                    progress_callback(games_done, total_games_planned, arch)

            n_played = wins + losses + draws
            wr = (wins + 0.5 * draws) / n_played if n_played > 0 else 0.5
            weighted_wr += weight * wr
            if n_played > 0:
                weighted_var += (weight ** 2) * (wr * (1.0 - wr)) / n_played

            med_kill = float(statistics.median(kill_turns)) if kill_turns else 10.0
            opp_sig = [
                min(med_kill / 15.0, 2.0),
                min((sum(avg_widths) / max(len(avg_widths), 1)) / 6.0, 2.0),
                min((sum(peak_widths) / max(len(peak_widths), 1)) / 8.0, 2.0),
                min((sum(avg_dps) / max(len(avg_dps), 1)) / 15000.0, 2.0),
                min((sum(peak_dps) / max(len(peak_dps), 1)) / 17000.0, 2.0),
                min((sum(eff_plays) / max(len(eff_plays), 1)) / 10.0, 2.0),
                min((sum(dir_plays) / max(len(dir_plays), 1)) / 10.0, 2.0),
                min((sum(promos) / max(len(promos), 1)) / 5.0, 2.0),
                min((sum(dnas) / max(len(dnas), 1)) / 4.0, 2.0),
                min((sum(tamers_peaks) / max(len(tamers_peaks), 1)) / 4.0, 2.0),
                min((sum(sec_recs) / max(len(sec_recs), 1)) / 5.0, 2.0),
                min((sum(trash_rates) / max(len(trash_rates), 1)) / 4.0, 2.0),
            ]

            matchups_out[arch] = MatchupDiagnostics(
                archetype=arch,
                weight=weight,
                wins=wins,
                losses=losses,
                draws=draws,
                wr=wr,
                loss_mass=weight * (1.0 - wr),
                wr_first=(first_w / first_n) if first_n > 0 else None,
                wr_second=(second_w / second_n) if second_n > 0 else None,
                avg_turns_win=(sum(turns_win) / len(turns_win)) if turns_win else None,
                avg_turns_loss=(sum(turns_loss) / len(turns_loss)) if turns_loss else None,
                avg_sec_margin=(sum(sec_margins) / len(sec_margins)) if sec_margins else 0.0,
                avg_opp_sec_on_loss=(sum(opp_sec_on_loss) / len(opp_sec_on_loss)) if opp_sec_on_loss else None,
                brick_rate=(bricks / n_played) if n_played > 0 else 0.0,
                avg_v0=(sum(v0s) / len(v0s)) if v0s else None,
                avg_min_dv=(sum(min_dvs) / len(min_dvs)) if min_dvs else None,
                avg_min_dv_turn=(sum(min_dv_turns) / len(min_dv_turns)) if min_dv_turns else None,
                opponent_pilot_id=opp_path,
                opp_gameplay_signature=[round(x, 4) for x in opp_sig],
            )

        base_unweighted_wr = overall_wins_eq / overall_games if overall_games > 0 else 0.5
        cards_out: Dict[str, CardTelemetry] = {}
        for cid, ca in sorted(card_agg.items()):
            g_tot = ca["games"]
            seen = ca["seen"]
            entered = ca["entered"]
            # Shrink WR deltas toward 0 with 4 pseudo-games to damp tiny-sample spikes
            gih_delta = (
                ((ca["seen_wins"] + 4.0 * base_unweighted_wr) / (seen + 4.0)) - base_unweighted_wr
                if seen > 0
                else 0.0
            )
            ent_delta = (
                ((ca["entered_wins"] + 4.0 * base_unweighted_wr) / (entered + 4.0)) - base_unweighted_wr
                if entered > 0
                else 0.0
            )
            cards_out[cid] = CardTelemetry(
                card_id=cid,
                copies=ca["copies"],
                games=g_tot,
                games_seen_in_hand=seen,
                seen_in_hand_rate=(seen / g_tot) if g_tot > 0 else 0.0,
                opportunities=ca["opps"],
                choices=ca["choices"],
                play_conversion=(ca["choices"] / ca["opps"]) if ca["opps"] > 0 else 0.0,
                dead_in_hand_rate=(ca["dead"] / seen) if seen > 0 else 0.0,
                gih_wr_delta=gih_delta,
                entered_wr_delta=ent_delta,
                avg_first_entry_turn=(
                    sum(ca["entry_turns"]) / len(ca["entry_turns"])
                    if ca["entry_turns"]
                    else None
                ),
                avg_memory_paid=(ca["memory_paid"] / entered) if entered > 0 else 0.0,
                mean_dv_on_draw=(sum(ca["dv_draw"]) / len(ca["dv_draw"])) if ca["dv_draw"] else None,
                mean_dv_on_play=(sum(ca["dv_play"]) / len(ca["dv_play"])) if ca["dv_play"] else None,
            )

        return DeckEvalReport(
            weighted_wr=weighted_wr,
            weighted_wr_se=math.sqrt(weighted_var),
            games_played=overall_games,
            pilot_id=self.pilot_policy_path,
            critic_calibrated=critic_calibrated,
            value_diagnostics_trusted=value_trusted,
            seed=self.seed,
            matchups=matchups_out,
            cards=cards_out,
        )

    @staticmethod
    def _normalize_field_slots(field_or_opponents: Any) -> List[dict]:
        """Accept MetaFieldSnapshot, list[OpponentSlot], or legacy opponent tuples."""
        # MetaFieldSnapshot (duck-typed to avoid circular import)
        if hasattr(field_or_opponents, "opponents") and not isinstance(field_or_opponents, (list, tuple)):
            raw_slots = field_or_opponents.opponents
        elif isinstance(field_or_opponents, Mapping) and "opponents" in field_or_opponents:
            raw_slots = field_or_opponents["opponents"]
        else:
            raw_slots = field_or_opponents

        out: List[dict] = []
        for idx, item in enumerate(raw_slots):
            if hasattr(item, "deck_pool"):
                decks = [list(e.cards) for e in item.deck_pool if e.cards]
                if not decks:
                    continue
                out.append(
                    {
                        "archetype": str(item.archetype),
                        "weight": float(item.weight),
                        "deck_pool": decks,
                        "opponent_pilot_hint": getattr(item, "opponent_pilot_hint", None),
                    }
                )
            elif isinstance(item, Mapping):
                decks = [list(e["cards"]) for e in item.get("deck_pool", ()) if e.get("cards")]
                if not decks and item.get("deck"):
                    decks = [list(item["deck"])]
                if not decks:
                    continue
                out.append(
                    {
                        "archetype": str(item.get("archetype", f"Opponent_{idx}")),
                        "weight": float(item.get("weight", 1.0)),
                        "deck_pool": decks,
                        "opponent_pilot_hint": item.get("opponent_pilot_hint"),
                    }
                )
            elif isinstance(item, (tuple, list)) and len(item) >= 2:
                deck_ids = list(item[0])
                weight = float(item[1])
                name = str(item[2]) if len(item) >= 3 else f"Opponent_{idx}"
                if not deck_ids or weight <= 0:
                    continue
                out.append(
                    {
                        "archetype": name,
                        "weight": weight,
                        "deck_pool": [deck_ids],
                        "opponent_pilot_hint": None,
                    }
                )
        return out

    def clear_cache(self) -> None:
        """Clear the matchup result cache."""
        self._cache.clear()

    # ------------------------------------------------------------------
    # Internal — sequential (single process)
    # ------------------------------------------------------------------

    def _evaluate_sequential(
        self,
        deck: List[str],
        opponents: List[Tuple[List[str], float]],
        alloc: List[int],
    ) -> List[Tuple[Tuple[int, int, int], Tuple[List[str], float]]]:
        results = []
        for (opp_deck, weight), n_games in zip(opponents, alloc):
            result = self._simulate_matchup(deck, opp_deck, n_games)
            results.append((result, (opp_deck, weight)))
        return results

    def _simulate_matchup(
        self,
        deck1: List[str],
        deck2: List[str],
        n_games: int,
    ) -> Tuple[int, int, int]:
        """Run n_games between deck1 (pilot) and deck2 (opponent) with CRN seeds."""
        opp_hash = self._deck_hash(deck2)
        key = (self._deck_hash(deck1), opp_hash, self.opponent_policy_path)

        if self.cache_enabled and key in self._cache:
            return self._cache[key]

        pilot = self._pilot
        opponent = self._opponent
        pilot_profile, opp_profile = _resolve_policy_profiles(pilot, opponent)

        wins = losses = draws = 0

        for i in range(n_games):
            if i % 2 == 0:
                d1, d2 = deck1, deck2
                pilot_player, opp_player = 1, 2
            else:
                d1, d2 = deck2, deck1
                pilot_player, opp_player = 2, 1

            game_seed = _paired_game_seed(self.seed, opp_hash, i // 2)
            res = _run_single_game_detailed(
                d1,
                d2,
                pilot=pilot,
                opponent=opponent,
                pilot_player=pilot_player,
                opp_player=opp_player,
                game_seed=game_seed,
                max_turns=self.max_turns,
                pilot_profile=pilot_profile,
                opp_profile=opp_profile,
                collect_telemetry=False,
            )
            if res["outcome"] == "win":
                wins += 1
            elif res["outcome"] == "loss":
                losses += 1
            else:
                draws += 1

        result = (wins, losses, draws)

        if self.cache_enabled:
            self._cache[key] = result

        return result

    # ------------------------------------------------------------------
    # Internal — parallel (multiprocessing)
    # ------------------------------------------------------------------

    def _evaluate_parallel(
        self,
        deck: List[str],
        opponents: List[Tuple[List[str], float]],
        alloc: List[int],
    ) -> List[Tuple[Tuple[int, int, int], Tuple[List[str], float]]]:
        """Distribute matchups across worker processes."""
        futures = []
        results: List[Optional[Tuple[Tuple[int, int, int], Tuple[List[str], float]]]] = [
            None
        ] * len(opponents)

        with ProcessPoolExecutor(max_workers=self.n_workers) as pool:
            for idx, ((opp_deck, weight), n_games) in enumerate(zip(opponents, alloc)):
                opp_hash = self._deck_hash(opp_deck)
                if self.cache_enabled:
                    key = (self._deck_hash(deck), opp_hash, self.opponent_policy_path)
                    if key in self._cache:
                        results[idx] = (self._cache[key], (opp_deck, weight))
                        continue

                fut = pool.submit(
                    _run_matchup,
                    deck,
                    opp_deck,
                    n_games,
                    self.max_turns,
                    self.pilot_policy_path,
                    self.opponent_policy_path,
                    self.seed,
                    opp_hash,
                )
                futures.append((idx, opp_deck, weight, opp_hash, fut))

            for idx, opp_deck, weight, opp_hash, fut in futures:
                result = fut.result()
                results[idx] = (result, (opp_deck, weight))

                if self.cache_enabled:
                    key = (self._deck_hash(deck), opp_hash, self.opponent_policy_path)
                    self._cache[key] = result

        return results

    # ------------------------------------------------------------------
    # Utilities
    # ------------------------------------------------------------------

    @staticmethod
    def _deck_hash(deck: List[str]) -> str:
        """Deterministic hash of a deck (order-independent)."""
        canonical = "\n".join(sorted(deck))
        return hashlib.sha256(canonical.encode("utf-8")).hexdigest()[:16]
