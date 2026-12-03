"""DigimonEnv: Gymnasium-compliant RL environment for the Digimon TCG.

Wraps the Rust `RustHeadlessGame` runner to provide a standard Gymnasium
interface with:
- Proper observation_space and action_space definitions
- Gymnasium v1.0 API (5-tuple step, 2-tuple reset)
- Dense reward shaping (security delta, board presence)
- Action masking via info dict (compatible with SB3 MaskablePPO)
"""

import os
import numpy as np
import logging
from typing import List, Tuple, Dict, Any, Optional
import gymnasium
from gymnasium import spaces
from digimon_gym.tensor_profiles import get_tensor_profile

try:
    from digimon_engine import RustHeadlessGame  # type: ignore
except ImportError:
    RustHeadlessGame = None

# Reward-profiles integration (Group 7 of add-reward-profiles change).
# Import the bus and the optional CardDatabase adapter. CardDatabase is
# only available when the Rust wheel is installed; when it isn't, the
# bus falls back to a no-op lookup (Digivolved.result_level stays None
# and the digivolve_into_named_card matcher with `min_result_level`
# fails-closed for those components).
from digimon_gym.agents.reward.event_bus import RewardEventBus as _RewardEventBusType

try:
    from digimon_engine import CardDatabase as _PyCardDatabase  # type: ignore
except ImportError:
    _PyCardDatabase = None


def _make_reward_event_bus() -> _RewardEventBusType:
    """Build a `RewardEventBus` with a CardDatabase-backed lookup when
    the Rust wheel is present, otherwise the bus's default no-op lookup.
    """
    if _PyCardDatabase is None:
        return _RewardEventBusType()
    db = _PyCardDatabase()

    def lookup(card_id: str):
        card = db.get_card(card_id)
        if card is None:
            return None
        return (card.level, list(card.traits))

    return _RewardEventBusType(card_data_lookup=lookup)


# ── No-op loop tripwire ─────────────────────────────────────────────────────
# When the action mask offers an action the engine's execution path refuses,
# applying it changes nothing — and a deterministic policy re-picks it every
# step, burning the whole episode to the step limit (observed: a CannotAttack'd
# Digimon "attacking" 890x; BlitzGreymon's unusable [Main]; an attack issued
# while a mandatory selection is pending). Rather than a paper-thin guard that
# silently absorbs such bugs, FAIL LOUDLY: detect the stuck action and raise so
# the offending action + card surface immediately.
NOOP_LOOP_THRESHOLD = 8

# Upper bound on engine actions in a single opponent auto-play turn. A stuck
# opponent (mask offers an action the engine refuses) never yields control back
# to the agent, so the agent-side observation tripwire above can't catch it;
# OpponentWrapper bounds the opponent's turn at this many actions and raises
# NoOpLoopError instead. Far above any legal turn (~tens of actions even for
# combo decks) so it only fires on a genuine loop.
MAX_OPPONENT_TURN_ACTIONS = 200


class NoOpLoopError(RuntimeError):
    """An action was applied `NOOP_LOOP_THRESHOLD`+ times with zero change to the
    observation — execution may refuse it, or a resolution cycle may return to
    the same state. Raised from `DigimonEnv.step` so it is caught by
    the panic rail (`TrainingRecordingWrapper`): the episode terminates, the game
    is recorded for triage, and `crash_count` increments — the run survives, but
    the bug is impossible to miss."""


def _noop_action_kind(
    action: int, pending_selection: Optional[Dict[str, Any]] = None,
) -> str:
    # Action IDs are overloaded during pending choices: e.g. 116 can select a
    # field target instead of declaring an attack. Prefer the active prompt.
    if pending_selection is not None:
        return f"SELECT-{pending_selection.get('kind') or 'unknown'}"
    if action == 93: return "CONCEDE"
    if action == 62: return "PASS"
    if 0 <= action < 30: return "PLAY"
    if 30 <= action < 60: return "SELECT"
    if 63 <= action < 93: return "DNA-DIGIVOLVE"
    if 100 <= action < 400: return "ATTACK"
    if 400 <= action < 1000: return "DIGIVOLVE"
    if 1000 <= action < 1150: return "FIELD-EFFECT"
    if 1150 <= action < 1195: return "TRASH-EFFECT"
    if action >= 2000: return "SOURCE-SELECT"
    return f"action {action}"


def _make_runner(
    deck1: List[str],
    deck2: List[str],
    seed: Optional[int] = None,
    tensor_profile: str = "standard_lite_v2",
    record_actions: bool = False,
    record_tensors: bool = False,
):
    """Build the Rust game runner (`RustHeadlessGame`).

    The training env runs exclusively on the Rust engine. The legacy Python
    `HeadlessGame` backend was removed (see change
    make-training-build-legacy-free); `DIGIMON_BACKEND` is honored only to
    reject an explicit non-`rust` value with a clear error. The Rust runner
    exposes `step`, `get_action_mask`, `get_board_tensor`, `is_game_over`,
    `greedy_action`, and `get_rl_state()`; it takes `seed` and
    `observation_profile` directly, so no Python-side RNG shim is needed.
    """
    backend = os.environ.get("DIGIMON_BACKEND")
    if backend is not None and backend.lower() != "rust":
        raise RuntimeError(
            f"DIGIMON_BACKEND={backend!r} is no longer supported: the training "
            "env runs exclusively on the Rust engine. Unset DIGIMON_BACKEND or "
            "set it to 'rust'."
        )
    if RustHeadlessGame is None:
        raise RuntimeError(
            "The Rust engine wheel (digimon_engine) is not installed. Build it "
            "with `cd code/digimon-engine-py && maturin develop --release` "
            "(or install the prebuilt wheel)."
        )
    return RustHeadlessGame(
        deck1,
        deck2,
        record_actions=record_actions,
        record_tensors=record_tensors,
        seed=seed,
        observation_profile=tensor_profile,
    )
import digimon_engine as _engine
from digimon_engine import ACTION_SPACE_SIZE, TENSOR_SIZE

# Action Space Constants (re-exported for backward compatibility)
ACTION_PLAY_CARD_START = 0
ACTION_PLAY_CARD_END = 29
ACTION_TRASH_CARD_START = 30
ACTION_TRASH_CARD_END = 59
ACTION_HATCH = 60
ACTION_MOVE = 61
ACTION_PASS_TURN = 62
ACTION_CONCEDE = 93
ACTION_ATTACK_START = 100
ACTION_ATTACK_END = 399
ACTION_DIGIVOLVE_START = 400
ACTION_DIGIVOLVE_END = 999
ACTION_EFFECT_START = 1000
ACTION_EFFECT_END = 1999
ACTION_SOURCE_START = 2000
# Battle-area source-selection range. `ACTION_SOURCE_END` is pinned to the
# LAST battle-area source-select ID, NOT `ACTION_SPACE_SIZE - 1`: Task S1.3
# appended a breeding-carrier source-select sub-range after it, so the old
# `ACTION_SPACE_SIZE - 1` expression would wrongly drift to 2191.
# `SOURCE_SELECT_END` / the breeding constants come from the engine when the
# (post-S1.3) PyO3 binding exports them; literals are the documented fallback.
SOURCE_SELECT_END = getattr(_engine, "SOURCE_SELECT_END", 2168)
ACTION_SOURCE_END = SOURCE_SELECT_END - 1  # 2167
ACTION_BREEDING_SOURCE_START = getattr(_engine, "BREEDING_SOURCE_SELECT_START", 2168)
ACTION_BREEDING_SOURCE_END = getattr(_engine, "BREEDING_SOURCE_SELECT_END", 2192) - 1  # 2191

logger = logging.getLogger(__name__)


class DigimonEnv(gymnasium.Env):
    """Gymnasium-compliant environment for Digimon TCG RL training.

    Observation: float32 tensor of shape (TENSOR_SIZE,) representing
                 the board state from Player 1's perspective.
    Action:      Discrete(ACTION_SPACE_SIZE) with action masking.
    Reward:      Dense shaping (security delta, board DP) + terminal ±1.0.

    Action masks are provided in the info dict under 'action_mask',
    compatible with SB3's MaskablePPO.
    """

    metadata = {"render_modes": ["ansi"]}

    def __init__(self, deck1: Optional[List[str]] = None,
                 deck2: Optional[List[str]] = None,
                 render_mode: Optional[str] = None,
                 max_turns: int = 100,
                 tensor_profile: Optional[str] = None,
                 record_actions: bool = False,
                 record_tensors: bool = False,
                 digivolve_shaping: bool = False,
                 digivolve_reward: float = 0.1,
                 dna_digivolve_bonus: float = 3.9,
                 emit_reward_occurrences: bool = False,
                 legacy_reward: bool = True):
        super().__init__()

        # Observation and action spaces
        # Card ID slots can hold registry indices up to 20000;
        # scalar fields stay within normal game ranges.
        self.tensor_profile = (
            tensor_profile
            or os.environ.get("DIGIMON_TENSOR_PROFILE")
            or "standard_lite_v2"
        )
        self.observation_layout = get_tensor_profile(self.tensor_profile)
        self.tensor_profile = self.observation_layout.id
        self.observation_space = spaces.Box(
            low=-10.0, high=20001.0,
            shape=(self.observation_layout.tensor_size,), dtype=np.float32
        )
        self.action_space = spaces.Discrete(ACTION_SPACE_SIZE)

        # Deck configuration
        self._deck1 = deck1 if deck1 else ["ST1-01"] * 5 + ["ST1-03"] * 45
        self._deck2 = deck2 if deck2 else ["ST1-01"] * 5 + ["ST1-03"] * 45

        self.render_mode = render_mode
        self.max_turns = max_turns
        self.record_actions = bool(record_actions)
        self.record_tensors = bool(record_tensors)
        self.runner: Optional[Any] = None
        self._step_count = 0
        # Event-based reward shaping: track security counts at end of last
        # env.step so we can compute deltas (security removed / lost). `None`
        # until the first step records counts, then maintained per-step.
        self._prev_p1_security: Optional[int] = None
        self._prev_p2_security: Optional[int] = None
        # Digivolve reward-shaping config. Asymmetric (agent only) — we
        # mirror p1 prev-state only. See
        # docs/superpowers/specs/2026-05-23-digivolve-reward-shaping-design.md.
        self.digivolve_shaping = bool(digivolve_shaping)
        self.digivolve_reward = float(digivolve_reward)
        self.dna_digivolve_bonus = float(dna_digivolve_bonus)
        self._prev_p1_digivolutions: Optional[int] = None
        self._prev_p1_dna_digivolutions: Optional[int] = None

        # `add-reward-profiles` integration (Group 7).
        #
        # `emit_reward_occurrences` toggles the RewardEventBus path:
        # when True, `step()` writes `info["reward_occurrences"]` so a
        # wrapping `RewardProfileWrapper` can derive shaping from it.
        # `RewardProfileWrapper.__init__` flips this to True on its
        # wrapped env (and also sets `legacy_reward = False` to
        # suppress double-counting from the legacy `_compute_reward`).
        #
        # `legacy_reward` gates the legacy hardcoded recipe: True
        # preserves it (default — direct `DigimonEnv()` users see
        # byte-identical behavior); False short-circuits to 0.0 so the
        # wrapping `RewardProfileWrapper` is the sole reward source.
        self.emit_reward_occurrences = bool(emit_reward_occurrences)
        self.legacy_reward = bool(legacy_reward)
        self._reward_event_bus: Optional["_RewardEventBusType"] = None
        if self.emit_reward_occurrences:
            self._reward_event_bus = _make_reward_event_bus()

    @property
    def game(self):
        """Back-compat accessor for the legacy Python Game instance.

        Rust runners intentionally do not expose a Python Game object. Use
        current_player_id, is_game_over, winner_id, and _rl_state() for
        backend-neutral RL code.
        """
        return getattr(self.runner, "game", None) if self.runner else None

    def _rl_state(self) -> Dict[str, Any]:
        if self.runner is None:
            return {}
        get_state = getattr(self.runner, "get_rl_state", None)
        if get_state is not None:
            return dict(get_state())
        game = getattr(self.runner, "game", None)
        if game is None:
            return {}
        winner = getattr(game, "winner", None)
        winner_id = getattr(winner, "player_id", winner)
        return {
            "game_over": bool(getattr(game, "game_over", False)),
            "winner_id": winner_id,
            "current_player_id": int(getattr(game, "current_player_id", 1)),
            "phase": getattr(getattr(game, "current_phase", None), "name", None),
            "memory": getattr(game, "memory", 0),
            "p1_security": len(game.player1.security_cards),
            "p2_security": len(game.player2.security_cards),
            "p1_total_dp": sum((p.dp or 0) for p in game.player1.battle_area),
            "p2_total_dp": sum((p.dp or 0) for p in game.player2.battle_area),
            "terminal_reason": None,
            "terminal_result": None,
        }

    @property
    def current_player_id(self) -> int:
        return int(self._rl_state().get("current_player_id", 1))

    @property
    def is_game_over(self) -> bool:
        if self.runner is None:
            return False
        return bool(self._rl_state().get("game_over", self.runner.is_game_over))

    @property
    def winner_id(self) -> Optional[int]:
        winner = self._rl_state().get("winner_id")
        return int(winner) if winner is not None else None

    def terminal_outcome(self) -> Dict[str, Any]:
        if self.runner is None:
            return {
                "game_over": False,
                "winner_id": None,
                "result": None,
                "reason": None,
            }
        get_outcome = getattr(self.runner, "get_terminal_outcome", None)
        if get_outcome is not None:
            return dict(get_outcome())
        state = self._rl_state()
        winner = state.get("winner_id")
        game_over = bool(state.get("game_over", False))
        return {
            "game_over": game_over,
            "winner_id": winner,
            "result": "win" if game_over and winner is not None else None,
            "reason": "unknown_win" if game_over and winner is not None else None,
        }

    def get_recording(self) -> Optional[Dict[str, Any]]:
        if self.runner is None:
            return None
        get_recording = getattr(self.runner, "get_recording", None)
        if get_recording is None:
            return None
        recording = get_recording()
        return dict(recording) if recording is not None else None

    def greedy_action(self) -> int:
        if self.runner is None:
            return ACTION_PASS_TURN
        choose = getattr(self.runner, "greedy_action", None)
        if choose is not None:
            return int(choose())
        return greedy_policy(self)

    def reset(self, seed: Optional[int] = None,
              options: Optional[Dict[str, Any]] = None
              ) -> Tuple[np.ndarray, Dict[str, Any]]:
        """Reset the environment and return initial observation.

        Args:
            seed: Optional random seed (passed to super for reproducibility).
            options: Optional dict. Supports 'deck1' and 'deck2' keys to
                     override decks for this episode.

        Returns:
            (observation, info) tuple per Gymnasium v1.0 API.
        """
        super().reset(seed=seed)
        if seed is not None:
            self.action_space.seed(seed)
        runner_seed = seed
        if runner_seed is None:
            runner_seed = int(self.np_random.integers(0, np.iinfo(np.int32).max))

        # Allow per-episode deck overrides
        deck1 = self._deck1
        deck2 = self._deck2
        if options:
            deck1 = options.get("deck1", deck1)
            deck2 = options.get("deck2", deck2)

        self.runner = _make_runner(
            deck1,
            deck2,
            seed=runner_seed,
            tensor_profile=self.tensor_profile,
            record_actions=self.record_actions,
            record_tensors=self.record_tensors,
        )
        self._step_count = 0
        card_eval = getattr(self, "card_eval_collector", None)
        if card_eval is not None:
            card_eval.start_game(self.runner.to_ui_json(), (deck1, deck2), runner_seed)
        # Reset the no-op tripwire across episode/game boundaries: a fresh game
        # legitimately reproduces an identical early observation (e.g. turn 1,
        # empty board), which must not be mistaken for a stuck-action loop
        # carried over from the prior episode.
        self._noop_sig = None
        self._noop_repeat = 0
        # Reset event-based reward tracking: deltas computed from the first
        # post-reset step onward, no carryover from prior episode.
        self._prev_p1_security = None
        self._prev_p2_security = None
        self._prev_p1_digivolutions = None
        self._prev_p1_dna_digivolutions = None
        # Reward-profiles bus: clear per-step delta tracking so a fresh
        # episode doesn't see false deltas against the previous one.
        if self._reward_event_bus is not None:
            self._reward_event_bus.reset()

        both_fn = getattr(self.runner, "get_board_tensor_and_mask", None)
        if callable(both_fn):
            obs, raw_mask = both_fn(1)
            mask = (np.asarray(raw_mask, dtype=np.float32) > 0.5).astype(np.int8)
        else:
            obs = self.runner.get_board_tensor(1)
            mask = self.action_mask()
        info = {"action_mask": mask, **self._tensor_info()}
        return obs, info

    def step(self, action: int
             ) -> Tuple[np.ndarray, float, bool, bool, Dict[str, Any]]:
        """Execute one action and return the result.

        Args:
            action: Integer action from the action space.

        Returns:
            (observation, reward, terminated, truncated, info) — Gymnasium v1.0 API.
        """
        if self.runner is None:
            raise RuntimeError("Environment must be reset before stepping.")

        card_eval = getattr(self, "card_eval_collector", None)
        if card_eval is not None:
            # Observer-only context: never enters the policy tensor or mask.
            context_reader = getattr(self.runner, "get_eval_decision_context", None)
            extra = {"effect_context": context_reader()} if callable(context_reader) else {}
            card_eval.before_step(self._rl_state(), self.runner.to_ui_json(), self.action_mask(), action, **extra)
        self.runner.step(action)
        self._step_count += 1

        terminated = self.is_game_over
        truncated = self._step_count >= self.max_turns * 10  # safety limit

        if truncated and not terminated:
            force_winner = getattr(self.runner, "force_step_limit_winner", None)
            if force_winner is not None:
                force_winner()
            terminated = True

        # Observation build is the hot per-step cost (~8850 floats). During the
        # opponent's auto-played turn (OpponentWrapper sets `_skip_obs_build`)
        # every intermediate observation is discarded — only the final one,
        # built once when control returns to the agent, is used — so skip it.
        # Build it on agent steps and on any terminal step (SB3 needs the real
        # terminal observation for value bootstrapping).
        skip_obs = bool(getattr(self, "_skip_obs_build", False)) and not terminated
        if skip_obs:
            obs = self._skip_obs_value()
            mask = self.action_mask()
        else:
            both_fn = getattr(self.runner, "get_board_tensor_and_mask", None)
            if callable(both_fn):
                obs, raw_mask = both_fn(1)
                mask = (np.asarray(raw_mask, dtype=np.float32) > 0.5).astype(np.int8)
            else:
                obs = self.runner.get_board_tensor(1)
                mask = self.action_mask()

        # ── No-op loop tripwire ──────────────────────────────────────────────
        # If the SAME action is applied repeatedly with zero change to the
        # observation (and the game isn't over), it's a mask/execution mismatch:
        # the mask OFFERED an action the engine refuses to execute (e.g. a
        # CannotAttack'd Digimon "attacking"). Fail loudly instead of looping to
        # the limit. Gated on the action being mask-legal — an *illegal* action
        # the engine correctly refuses is expected behavior, not a bug (test/
        # eval harnesses sometimes send a fixed "skip" action that is illegal in
        # the current phase). Runs only at agent decision points (where the
        # observation is built); opponent-turn loops can't reach here (a stuck
        # opponent never yields control back) and are bounded by
        # OpponentWrapper's per-turn action cap instead.
        action_offered = 0 <= int(action) < len(mask) and bool(mask[int(action)])
        if skip_obs or terminated:
            self._noop_sig, self._noop_repeat = None, 0
        elif action_offered:
            sig = (int(action), hash(obs.tobytes()))
            if getattr(self, "_noop_sig", None) == sig:
                self._noop_repeat = getattr(self, "_noop_repeat", 0) + 1
            else:
                self._noop_repeat, self._noop_sig = 0, sig
            if self._noop_repeat >= NOOP_LOOP_THRESHOLD:
                raise NoOpLoopError(self._describe_noop(int(action)))
        else:
            # Illegal action correctly refused — not a no-op-loop bug.
            self._noop_sig, self._noop_repeat = None, 0

        # Legacy reward path (preserved when `legacy_reward=True` — the
        # default). When False (set by `RewardProfileWrapper`), the
        # wrapper replaces the scalar so we skip the wasted work.
        if self.legacy_reward:
            reward = self._compute_reward(terminated)
        else:
            reward = 0.0

        info = {"action_mask": mask, **self._tensor_info()}

        # Reward-profiles occurrence emission. Activated by
        # `emit_reward_occurrences=True` (set by `RewardProfileWrapper`
        # on its wrapped env). Drains events from the Rust runner via
        # `get_events_since_last_step` when present.
        if self._reward_event_bus is not None or card_eval is not None:
            drain_events = getattr(self.runner, "get_events_since_last_step", None)
            if drain_events is not None:
                events = drain_events()
            else:
                events = []
            rl_state = self._rl_state()
            if self._reward_event_bus is not None:
                info["reward_occurrences"] = self._reward_event_bus.derive(
                    rl_state, events, self._step_count,
                )
            if card_eval is not None:
                card_eval.after_step(rl_state, self.runner.to_ui_json(), events, terminated, truncated)

        return obs, reward, terminated, truncated, info

    def _describe_noop(self, action: int) -> str:
        """Loud, triagable context for a no-op loop: the action, the board (where
        the offending card + its modifiers live), and selection state."""
        try:
            ui = self.runner.to_ui_json()
        except Exception:
            ui = {}
        board = []
        for pid in (1, 2):
            area = (ui.get(f"player{pid}", {}) or {}).get("battleArea", []) or []
            for i, s in enumerate(area):
                mods = [m.get("type") for m in (s.get("modifiers") or [])]
                board.append(
                    f"P{pid}s{i}={s.get('topCardName')}"
                    + (f"+{','.join(mods)}" if mods else "")
                )
        pend = ui.get("pendingSelection")
        selection = "pendingSelection=no"
        if pend is not None:
            selection = (
                f"pendingSelection=yes selectionKind={pend.get('kind')!r} "
                f"selectionPhase={pend.get('phase')} "
                f"selectingPlayer={pend.get('selectingPlayer')} "
                f"prompt={pend.get('prompt')!r}"
            )
        return (
            f"NO-OP LOOP: action {action} ({_noop_action_kind(action, pend)}) applied "
            f"{NOOP_LOOP_THRESHOLD}x with no state change "
            f"(turn={ui.get('turnCount')} phase={ui.get('currentPhase')} "
            f"currentPlayer={ui.get('currentPlayer')} {selection}). "
            f"board=[{'; '.join(board)}]. "
            f"Execution refused the action or resolution returned to the same "
            f"observable state; the recorded game has the repro."
        )

    def _skip_obs_value(self) -> np.ndarray:
        """Cheap placeholder returned in place of the real observation on
        opponent auto-play steps (whose obs is always discarded). Cached so it
        costs nothing per step; never read by the agent."""
        ph = getattr(self, "_skip_obs_placeholder", None)
        if ph is None:
            ph = np.zeros(self.observation_layout.tensor_size, dtype=np.float32)
            self._skip_obs_placeholder = ph
        return ph

    def _tensor_info(self) -> Dict[str, Any]:
        return {
            "tensor_profile": self.tensor_profile,
            "tensor_feature_schema_version": self.observation_layout.feature_schema_version,
            "tensor_layout_hash": self.observation_layout.layout_hash,
        }

    def action_mask(self) -> np.ndarray:
        """Return boolean action mask for the current state.

        Returns:
            int8 array of shape (ACTION_SPACE_SIZE,) where 1 = valid action.
        """
        if self.runner:
            mask_float = self.runner.get_action_mask()
            return (mask_float > 0.5).astype(np.int8)
        return np.ones(ACTION_SPACE_SIZE, dtype=np.int8)

    def get_action_mask(self) -> np.ndarray:
        """Alias for action_mask() — backward compatibility with GameState."""
        if self.runner:
            mask_float = self.runner.get_action_mask()
            return mask_float > 0.5
        return np.ones(ACTION_SPACE_SIZE, dtype=bool)

    def _compute_reward(self, terminated: bool) -> float:
        """Compute reward — terminal-dominant, event-based dense.

        Goal: agent should optimize for *winning*, not for maintaining a
        dominant board state. Prior shape rewarded `dp_delta × 0.0001` and
        `sec_delta × 0.01` every step, which made stalling with a fat
        board (~30k DP advantage × 200 steps = +600 reward) score much
        higher than actually winning (+1.0 terminal). The agent learned
        to camp on a dominant board instead of closing games.

        New shape:
          Terminal:
            +10.0 base for win, plus up to +5.0 fast-win bonus
              (linear in (200 - step_count) / 200, clamped ≥ 0).
              A typical ~150-step win ≈ +11.25; a ~50-step crush ≈ +13.75.
            −10.0 for loss.
            −1.0 for draw (mild stalling penalty; the engine's new
              "force step-limit wins" should make pure draws rare).
          Dense (only fires on the step where security count changed):
            +1.5 per opponent security card removed (real progress toward win).
            −0.5 per own security card lost (asymmetric — losing security is
              partly the opponent's action, so it's penalized less than
              offense is rewarded). Calibrated for BO3 match training; see
              add-bo3-match-training/design.md §D9. Clearing all 5 opponent
              security caps cumulative dense at +7.5, strictly below the
              per-game terminal (±12) so recovery decks can't bait the agent.
          Step penalty:
            −0.001 per step. Caps at ~−0.3 over the 300-step soft limit,
            negligible vs terminal but provides a tiebreaker toward
            shorter wins on top of the fast-win bonus.
        """
        state = self._rl_state()

        if terminated and bool(state.get("game_over", False)):
            winner_id = state.get("winner_id")
            if winner_id == 1:
                # Fast-win bonus: 200-step par; faster gets more, max +5
                time_bonus = max(0.0, (200.0 - float(self._step_count)) / 200.0) * 5.0
                return 10.0 + time_bonus
            if winner_id == 2:
                return -10.0
            # Draw (rare with force-step-limit-wins, but bias against)
            return -1.0

        # Event-based dense signal: security-count change since last step.
        p1_sec = int(state.get("p1_security", 0))
        p2_sec = int(state.get("p2_security", 0))

        dense_reward = 0.0
        if self._prev_p1_security is not None and self._prev_p2_security is not None:
            # Asymmetric security signal calibrated for BO3 match training.
            # Opponent security removed → progress toward winning the game.
            # Per-event +1.5 (cumulative max +7.5 for clearing all 5) keeps
            # the dense signal strictly below the per-game terminal (±12)
            # so recovery decks can't bait the agent into "clear all opp
            # security and still lose ≈ winning" trajectories.
            opp_removed = self._prev_p2_security - p2_sec
            if opp_removed > 0:
                dense_reward += float(opp_removed) * 1.5
            # Own security lost → smaller per-event penalty (−0.5). Losing
            # security is partly the opponent's action; the asymmetry keeps
            # the agent from over-weighting defense at the expense of
            # offense. See add-bo3-match-training/design.md §D9 for
            # the calibration rationale.
            own_lost = self._prev_p1_security - p1_sec
            if own_lost > 0:
                dense_reward -= float(own_lost) * 0.5
            # Security gained (effects that move cards to security) is not
            # rewarded — it's a defensive maneuver, not progress toward win.

        self._prev_p1_security = p1_sec
        self._prev_p2_security = p2_sec

        # Digivolve reward shaping — asymmetric (agent only) and opt-in.
        # See docs/superpowers/specs/2026-05-23-digivolve-reward-shaping-design.md.
        if self.digivolve_shaping:
            p1_digi = int(state.get("p1_digivolutions", 0))
            p1_dna = int(state.get("p1_dna_digivolutions", 0))

            if (
                self._prev_p1_digivolutions is not None
                and self._prev_p1_dna_digivolutions is not None
            ):
                # DNA stacks on regular in the engine, so the regular reward
                # always fires and the DNA bonus is additive.
                d_digi = p1_digi - self._prev_p1_digivolutions
                d_dna = p1_dna - self._prev_p1_dna_digivolutions
                if d_digi > 0:
                    dense_reward += float(d_digi) * self.digivolve_reward
                if d_dna > 0:
                    dense_reward += float(d_dna) * self.dna_digivolve_bonus

            self._prev_p1_digivolutions = p1_digi
            self._prev_p1_dna_digivolutions = p1_dna

        # Per-step stalling penalty (small but non-zero): negligible vs the
        # terminal magnitude but provides a tiebreaker toward shorter wins.
        # Pinned to -0.001 by the reward-shaping design spec and the
        # calibration suite; the reward-profiles v2 `gameplay` profile uses
        # the same value (the transient -0.06 "boosted step penalty"
        # experiment was reverted — see
        # docs/superpowers/specs/2026-05-23-digivolve-reward-shaping-design.md).
        return dense_reward - 0.001

    def render(self) -> Optional[str]:
        """Render the current game state.

        Returns:
            String representation when render_mode='ansi', None otherwise.
        """
        if self.render_mode == "ansi" and self.runner:
            to_ui_json = getattr(self.runner, "to_ui_json", None)
            if to_ui_json is not None:
                state = to_ui_json()
            else:
                game = getattr(self.runner, "game", None)
                if game is None:
                    return None
                state = game.to_json()

            player1 = state.get("player1", state.get("Player1", {}))
            player2 = state.get("player2", state.get("Player2", {}))
            turn_count = state.get("turnCount", state.get("TurnCount", 0))
            phase = state.get("currentPhase", state.get("CurrentPhase", "Unknown"))
            memory = state.get("memoryGauge", state.get("MemoryGauge", 0))
            is_game_over = state.get("isGameOver", state.get("IsGameOver", False))
            winner = state.get("winner", state.get("Winner"))
            lines = [
                f"Turn {turn_count} | Phase: {phase} | Memory: {memory}",
                f"P1: Hand={player1.get('handCount', player1.get('HandCount', 0))}, "
                f"Security={player1.get('securityCount', player1.get('SecurityCount', 0))}, "
                f"Board={player1.get('battleAreaCount', player1.get('BattleAreaCount', 0))}",
                f"P2: Hand={player2.get('handCount', player2.get('HandCount', 0))}, "
                f"Security={player2.get('securityCount', player2.get('SecurityCount', 0))}, "
                f"Board={player2.get('battleAreaCount', player2.get('BattleAreaCount', 0))}",
            ]
            if is_game_over:
                lines.append(f"Game Over! Winner: Player {winner}")
            return "\n".join(lines)
        return None


# ─── Backward Compatibility ──────────────────────────────────────────

class GameState:
    """DEPRECATED: Use DigimonEnv instead.

    Thin wrapper providing the old 4-tuple step API for backward compatibility.
    New code should use DigimonEnv directly.
    """

    def __init__(self):
        self._env = DigimonEnv()
        self.done = False
        self.info: Dict[str, Any] = {}

    @property
    def runner(self):
        return self._env.runner

    @property
    def game(self):
        return self._env.game

    @property
    def max_turns(self):
        return self._env.max_turns

    @max_turns.setter
    def max_turns(self, value):
        self._env.max_turns = value

    def reset(self, deck1: Optional[List[str]] = None,
              deck2: Optional[List[str]] = None) -> Dict[str, np.ndarray]:
        options = {}
        if deck1:
            options["deck1"] = deck1
        if deck2:
            options["deck2"] = deck2
        obs, info = self._env.reset(options=options if options else None)
        self.done = False
        return {"tensor": obs}

    def get_observation(self) -> Dict[str, np.ndarray]:
        if self._env.runner:
            return {"tensor": self._env.runner.get_board_tensor(1)}
        return {
            "tensor": np.zeros(
                self._env.observation_layout.tensor_size,
                dtype=np.float32,
            )
        }

    def get_action_mask(self) -> np.ndarray:
        return self._env.get_action_mask()

    def step(self, action: int) -> Tuple[Dict[str, np.ndarray], float, bool, Dict[str, Any]]:
        if self.done:
            return self.get_observation(), 0.0, True, self.info

        obs, reward, terminated, truncated, info = self._env.step(action)
        self.done = terminated or truncated
        self.info = info
        return {"tensor": obs}, reward, self.done, self.info


# ─── Policies ─────────────────────────────────────────────────────────

def greedy_policy(env) -> int:
    """Heuristic opponent policy for training/simulation.

    Main phase priority:
      1) Digivolve while keeping turn.
      2) Attack.
      3) Play.
      4) Pass.

    Breeding priority:
      1) Hatch.
      2) Move.
      3) Pass.
    """
    mask = np.asarray(env.get_action_mask())
    valid_actions = np.where(mask > 0)[0].astype(int)

    runner = getattr(env, "runner", None)
    rust_greedy = getattr(runner, "greedy_action", None) if runner is not None else None
    if rust_greedy is not None:
        action = int(rust_greedy())
        # Greedy opponent must not concede — when the Rust heuristic picks
        # concede (action 93), fall back to a non-concede legal action so eval
        # recordings reflect real game-ending outcomes rather than a give-up.
        if action == ACTION_CONCEDE:
            for alt in valid_actions:
                if int(alt) != ACTION_CONCEDE:
                    return int(alt)
        return action

    # Fallback when the Rust greedy heuristic is unavailable: prefer a legal
    # non-pass, non-concede action, else pass, else the first legal action.
    # (The legacy Python-engine heuristic was relocated to
    # digimon_gym.agents.architect_simulator when the env became Rust-only;
    # see change make-training-build-legacy-free.)
    if len(valid_actions) == 0:
        return ACTION_PASS_TURN
    for action in valid_actions:
        if int(action) not in (ACTION_PASS_TURN, ACTION_CONCEDE):
            return int(action)
    if ACTION_PASS_TURN in valid_actions:
        return ACTION_PASS_TURN
    return int(valid_actions[0])
