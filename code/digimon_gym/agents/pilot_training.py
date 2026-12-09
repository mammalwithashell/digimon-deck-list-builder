"""Pilot Agent training with MaskablePPO / MaskableRecurrentPPO.

Trains a PPO-based pilot agent to play Digimon TCG matches.
The agent controls Player 1 while an opponent policy (greedy by default)
controls Player 2. Action masking prevents illegal moves.

Supports two modes:
- MLP (default): MaskablePPO with standard feedforward policy
- LSTM (--lstm): MaskableRecurrentPPO with LSTM memory for partial observability

Usage:
    python -m digimon_gym.agents.pilot_training
    python -m digimon_gym.agents.pilot_training --lstm --timesteps 500000
    python -m digimon_gym.agents.pilot_training --opponent pool --opponent-pool-manifest pool.json

Requires: pip install stable-baselines3 sb3-contrib tensorboard
"""

import os
from model_contract import current_contract, validate_checkpoint, validate_contract
import argparse
import json
import logging
import random
import time
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Callable, Dict, Optional, List, Set, Union

import numpy as np
import gymnasium
import yaml

_REPO_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_MODELS_DIR = str(_REPO_ROOT / "models")

logger = logging.getLogger(__name__)

from sb3_contrib import MaskablePPO
from sb3_contrib.common.wrappers import ActionMasker
from stable_baselines3.common.callbacks import BaseCallback
from stable_baselines3.common.vec_env import DummyVecEnv, SubprocVecEnv

from digimon_gym.digimon_gym import (
    ACTION_BREEDING_SOURCE_END,
    ACTION_BREEDING_SOURCE_START,
    ACTION_PASS_TURN,
    DigimonEnv,
    MAX_OPPONENT_TURN_ACTIONS,
    NoOpLoopError,
    SOURCE_SELECT_END,
    greedy_policy,
)
from digimon_gym.tensor_profiles import get_tensor_profile
from digimon_engine import (
    ACTION_SPACE_SIZE,
    REGISTRY_CAPACITY,
    EMBEDDING_DIM,
    load_implemented_card_ids,
)
from digimon_gym.agents.gauntlet import (
    GeneralistDeckPool,
    GeneralistDeckPoolWrapper,
    MetaGauntlet,
    GauntletWrapper,
    UnimplementedDeckError,
    canonicalize_archetype,
    load_generalist_deck_pool,
    validate_implemented_deck,
)
from digimon_gym.agents.features_extractor import CardEmbeddingExtractor
from digimon_gym.agents.maskable_recurrent import (
    MaskableRecurrentPPO,
    MaskableMlpLstmPolicy,
)
from digimon_gym.agents.env_utils import (
    find_match_env as _find_match_env,
    find_reward_profile_wrapper as _find_reward_profile_wrapper,
    unwrap_to_digimon_env as _unwrap_to_digimon_env,
)
from digimon_gym.agents.opponent_pool import OpponentPool
from digimon_gym.agents.training_config import (
    SELF_PLAY_RETIRED_MSG,
    TrainingConfig,
)
from digimon_gym.agents.training_recording import (
    TrainingGameRecorder,
    TrainingRecordingWrapper,
)
from digimon_gym.agents.mulligan_log import MulliganLogWrapper, MulliganLogWriter
from digimon_gym.agents.game_log import GameLogWriter
from digimon_gym.agents.specialist_registry import meta_algorithm

import torch as _torch

# Disable torch.distributions argument validation process-wide. The policy's
# (masked) Categorical is constructed every action with logits that are valid by
# construction — illegal actions are -inf masked, legal ones finite — and
# `sb3_contrib`'s MaskableCategorical re-inits without passing `validate_args`,
# so torch re-runs the constraint checks on every action. Full-loop profiling
# (pilot_training cProfile) showed this distribution __init__ + constraint
# checking was ~13% of the training loop. Validation is a debugging aid we do
# not need in training; turning it off is a standard RL throughput win.
_torch.distributions.Distribution.set_default_validate_args(False)


# ─── Helpers ─────────────────────────────────────────────────────────


@dataclass
class _MulliganLogConfig:
    """Per-run config for the mulligan-log subsystem. Constructed once in
    train(); per-env-index MulliganLogWriter instances are built inside the
    env factory from this config (writers can't be shared across SubprocVecEnv
    subprocesses)."""

    output_dir: Path
    enabled: bool
    run_metadata: Dict[str, Any]


def _find_eval_recording_path(eval_env) -> Optional[Path]:
    """Walk the env wrapper chain to find a TrainingRecordingWrapper and
    return its `last_recording_path`. Returns None if no recording
    wrapper is in the stack."""
    cur = eval_env
    while cur is not None:
        if isinstance(cur, TrainingRecordingWrapper):
            return cur.last_recording_path
        cur = getattr(cur, "env", None)
    return None


def _build_game_log_row(
    *,
    step: int,
    eval_window_idx: int,
    game_idx: int,
    agent_archetype: Optional[str],
    opponent_archetype: Optional[str],
    p1_digi: int,
    p1_dna: int,
    p2_digi: int,
    p2_dna: int,
    winner_id: Optional[int],
    terminal_score: float,
    steps: int,
    recording_path: Optional[Path],
    match_format: str = "single",
    match_idx: Optional[int] = None,
    game_in_match_idx: Optional[int] = None,
) -> Dict[str, Any]:
    """Construct one row for the eval game log. See
    `openspec/changes/add-per-game-eval-log/specs/per-game-eval-log/spec.md`
    for the schema.

    In `match_format="bo3"` runs, `match_idx` / `game_in_match_idx` group
    rows into the BO3 match they came from; in `match_format="single"`
    runs both fields are null and one row = one game = one episode."""
    if winner_id == 1:
        result = "win"
    elif winner_id == 2:
        result = "loss"
    else:
        result = "draw"
    rec_str: Optional[str] = None
    if recording_path is not None:
        rec_str = str(Path(recording_path).resolve())
    return {
        "step": int(step),
        "eval_window_idx": int(eval_window_idx),
        "game_idx": int(game_idx),
        "source": "eval",
        "match_format": match_format,
        "match_idx": int(match_idx) if match_idx is not None else None,
        "game_in_match_idx": int(game_in_match_idx) if game_in_match_idx is not None else None,
        "agent_archetype": agent_archetype,
        "opponent_archetype": opponent_archetype,
        "digivolves_agent": int(p1_digi),
        "dna_digivolves_agent": int(p1_dna),
        "digivolves_opponent": int(p2_digi),
        "dna_digivolves_opponent": int(p2_dna),
        "result": result,
        "episode_length": int(steps),
        "terminal_score": float(terminal_score),
        "recording_path": rec_str,
    }


def _build_reward_profile_factory(cfg: TrainingConfig):
    """Build a wrapper-applier closure for the reward profiles capability.

    Spec: `openspec/changes/add-reward-profiles/specs/reward-profiles/spec.md`
    (Group 8 wiring).

    Returns a callable `apply(env) -> Env` that EITHER wraps `env` in a
    `RewardProfileWrapper` (when both reward YAML paths resolve to
    readable files and load successfully) OR returns `env` unchanged
    (ONLY when the operator explicitly opted out by setting
    `reward_profiles_path`/`reward_gameplay_path` to null/empty).

    `harden-training-pipeline` D4 (BREAKING): a configured non-null
    path whose file does not exist raises `FileNotFoundError` at run
    start. The old behavior silently fell back to legacy rewards on a
    missing file — which meant a typo'd path or a cloud image missing
    a config file trained with a different reward function than the
    operator believed. Loader-load failures abort the run as before.

    Per `add-gameplay-reward-config` (D9): `digivolve_shaping=True` is
    now inert. The `_digivolve_shaped` profile is removed and the
    universal gameplay default already includes digivolve weights. The
    flag is accepted (no warning, no error) for backward-compat — v2
    removes it. NO mapping to a special profile is applied.

    The returned closure also captures the loader handle so callers
    that want the metadata (`profiles_path`, `gameplay_path`,
    `gameplay_hash`, `profiles_hash`, `assignments_snapshot`) can read
    them via `.loader` / `.effective_override` attributes on the
    closure.
    """
    from digimon_gym.agents.reward.profile_loader import (
        ProfileConfigError,
        ProfileLoader,
    )
    from digimon_gym.agents.reward.wrapper import RewardProfileWrapper

    profiles_path = (
        Path(cfg.reward_profiles_path) if cfg.reward_profiles_path else None
    )
    gameplay_path = (
        Path(cfg.reward_gameplay_path) if cfg.reward_gameplay_path else None
    )

    # Effective override: explicit cfg.reward_profile_override wins.
    # `digivolve_shaping=True` no longer maps to anything — see docstring.
    effective_override: Optional[str] = cfg.reward_profile_override

    if profiles_path is None or gameplay_path is None:
        # Explicit legacy opt-out (`reward_profiles_path: null` /
        # `reward_gameplay_path: null` or empty string). Return an
        # identity factory + None loader so downstream code can detect
        # the "not active" state.
        def apply_identity(env):
            return env

        apply_identity.loader = None  # type: ignore[attr-defined]
        apply_identity.effective_override = None  # type: ignore[attr-defined]
        apply_identity.active = False  # type: ignore[attr-defined]
        return apply_identity

    # `harden-training-pipeline` D4: configured-but-missing reward YAML
    # is a hard error, not a silent fallback to legacy rewards.
    for label, path in (
        ("reward_gameplay_path", gameplay_path),
        ("reward_profiles_path", profiles_path),
    ):
        if not path.exists():
            raise FileNotFoundError(
                f"{label} is set to {path} but the file does not exist. "
                "Fix the path (or restore the file on this image), or "
                f"explicitly opt into legacy rewards with `{label}: null`."
            )

    try:
        loader = ProfileLoader(
            gameplay_path=gameplay_path,
            profiles_path=profiles_path,
        )
    except ProfileConfigError as e:
        raise RuntimeError(
            f"Failed to load reward profiles from gameplay={gameplay_path} "
            f"+ profiles={profiles_path}: {e}. Fix the YAML or set both "
            "`reward_gameplay_path: ''` and `reward_profiles_path: ''` to disable."
        ) from e

    def apply_wrap(env):
        return RewardProfileWrapper(
            env,
            loader=loader,
            override=effective_override,
            hot_reload=cfg.reward_profiles_hot_reload,
        )

    apply_wrap.loader = loader  # type: ignore[attr-defined]
    apply_wrap.effective_override = effective_override  # type: ignore[attr-defined]
    apply_wrap.active = True  # type: ignore[attr-defined]
    return apply_wrap


def _seed_everything(seed: int) -> None:
    """Seed Python, NumPy, PyTorch, and CUDA RNGs for reproducible runs."""
    import torch as th

    os.environ["PYTHONHASHSEED"] = str(seed)
    random.seed(seed)
    np.random.seed(seed)
    th.manual_seed(seed)
    if th.cuda.is_available():
        th.cuda.manual_seed_all(seed)
    th.backends.cudnn.deterministic = True
    th.backends.cudnn.benchmark = False


def _model_meta_path(model_path: str | Path) -> Path:
    """Return the adjacent metadata sidecar path for a saved model."""
    return Path(model_path).with_suffix(".meta.json")


def current_action_space_structure() -> list[int]:
    """Sub-range boundary tuple for the checkpoint contract.

    `harden-training-pipeline` D5: the total `ACTION_SPACE_SIZE` alone
    cannot detect an engine change that reorders or resizes internal
    sub-ranges while keeping the total constant; this tuple pins the
    boundaries that have historically moved (Task S1.3 appended the
    breeding-carrier source-select range).
    """
    return [
        int(SOURCE_SELECT_END),
        int(ACTION_BREEDING_SOURCE_START),
        int(ACTION_BREEDING_SOURCE_END),
    ]


def _validate_checkpoint_contract(
    model_path: str | Path,
    observation_layout,
) -> None:
    """Reject fine-tune checkpoints with incompatible tensor/action contracts."""
    meta_path = _model_meta_path(model_path)
    if not meta_path.exists():
        raise ValueError(f"Checkpoint metadata sidecar not found: {meta_path}")
    metadata = json.loads(meta_path.read_text(encoding="utf-8"))
    validate_contract(metadata, observation_layout.id)
    checks = {
        "observation_profile": observation_layout.id,
        "tensor_layout_hash": observation_layout.layout_hash,
        "action_space_size": ACTION_SPACE_SIZE,
    }
    for key, expected in checks.items():
        actual = metadata.get(key)
        if actual != expected:
            raise ValueError(
                f"Checkpoint incompatible: {key}={actual!r}, expected {expected!r}"
            )
    # Action-space STRUCTURE check (`harden-training-pipeline` D5):
    # compare sub-range boundaries when the checkpoint recorded them;
    # warn-only for checkpoints written before the field existed.
    recorded = metadata.get("action_space_structure")
    if recorded:
        expected_structure = current_action_space_structure()
        if list(recorded) != expected_structure:
            raise ValueError(
                "Checkpoint incompatible: action_space_structure="
                f"{list(recorded)!r}, expected {expected_structure!r} "
                "(sub-range boundaries moved even though the total "
                "action-space size may match)"
            )
    else:
        logger.warning(
            "Checkpoint %s has no action_space_structure field "
            "(pre-harden-training-pipeline); structure validation skipped.",
            model_path,
        )


def _validate_explicit_deck(
    card_ids: Optional[List[str]],
    *,
    label: str,
    implemented_card_ids: Set[str],
) -> None:
    if card_ids is not None:
        validate_implemented_deck(
            card_ids,
            implemented_card_ids,
            label=label,
        )


# ─── Opponent Policies ──────────────────────────────────────────────

def random_policy(env: DigimonEnv) -> int:
    """Select a random valid action."""
    mask = env.action_mask()
    valid = np.where(mask > 0)[0]
    if len(valid) == 0:
        return ACTION_PASS_TURN
    rng = getattr(env, "np_random", None)
    if rng is not None:
        return int(rng.choice(valid))
    return int(np.random.choice(valid))


# ── ONNX opponent inference (throughput lever) ──────────────────────────────
# A frozen league/pool opponent runs a policy forward pass on EVERY env step,
# which dominates the league's per-step cost (the loop is ~3x slower than the
# no-neural-opponent floor). ONNX Runtime evaluates these small MLP policies
# markedly faster than torch eager on CPU. Because the opponent plays
# DETERMINISTICALLY (argmax over masked logits), the swap is behaviour-preserving
# — identical logits -> identical argmax — so it changes speed, not play.
# Gated by DIGIMON_ONNX_OPPONENT (default off -> torch); MLP-only (LSTM opponents
# keep the torch path). Any failure falls back to torch so a run never aborts.
_ONNX_OPPONENT_ENV = "DIGIMON_ONNX_OPPONENT"


def _onnx_opponent_enabled() -> bool:
    return os.environ.get(_ONNX_OPPONENT_ENV, "0").strip().lower() not in ("0", "", "false", "no")


def _get_opponent_obs(contract, env, player_id: int = 2) -> np.ndarray:
    """Fetch Seat-2 observation matching the opponent model's contracted profile.

    Enables cross-profile frozen league opponents (e.g. a frozen
    ``standard_lite_v2`` champion sparring against a ``standard_v3`` learner)
    whenever the runner exposes ``get_board_tensor_for_profile``.
    """
    opp_profile = contract["observation_profile"]
    env_profile = getattr(env, "tensor_profile", None)
    if env_profile is None or env_profile == opp_profile:
        return np.asarray(env.runner.get_board_tensor(player_id), dtype=np.float32)
    getter = getattr(env.runner, "get_board_tensor_for_profile", None)
    if getter is None:
        raise ValueError("Opponent observation profile differs from the game environment")
    return np.asarray(getter(player_id, opp_profile), dtype=np.float32)


def _validate_opponent_inputs(contract, env, obs, mask, *, cross_profile: bool = False):
    if not cross_profile and getattr(env, "tensor_profile", None) != contract["observation_profile"]:
        raise ValueError("Opponent observation profile differs from the game environment")
    if np.asarray(obs).size != contract["tensor_size"] or np.asarray(mask).size != contract["action_space_size"]:
        raise ValueError("Opponent inputs differ from its training contract")


def _export_mlp_policy_onnx(model, onnx_path: str) -> None:
    """Trace a loaded MaskablePPO policy's actor path (obs -> action logits) to
    ONNX. Mirrors tools/export_onnx.py's MlpActorWrapper so the graph matches the
    proven catalog export (input 'obs', output 'logits')."""
    from model_contract import validate_checkpoint, embed_onnx_contract
    contract = validate_checkpoint(model)
    import torch
    import torch.nn as nn

    class _MlpActorWrapper(nn.Module):
        def __init__(self, policy):
            super().__init__()
            self.features_extractor = policy.features_extractor
            self.pi_features_extractor = getattr(policy, "pi_features_extractor", None)
            self.mlp_extractor_policy = policy.mlp_extractor.policy_net
            self.action_net = policy.action_net

        def forward(self, obs):
            extractor = self.pi_features_extractor or self.features_extractor
            return self.action_net(self.mlp_extractor_policy(extractor(obs)))

    policy = model.policy.cpu()
    policy.train(False)                 # inference mode (== Module.eval(), no flagged builtin)
    wrapper = _MlpActorWrapper(policy)
    wrapper.train(False)
    tensor_size = int(model.observation_space.shape[-1])
    dummy = torch.zeros((1, tensor_size), dtype=torch.float32)
    # pid-unique temp so the 8 subprocs that race to export the SAME opponent at
    # startup each write their own file; os.replace then atomically publishes a
    # complete export (last writer wins; content is identical). A shared temp path
    # would let concurrent writers interleave bytes -> corrupt .onnx.
    tmp = f"{onnx_path}.{os.getpid()}.tmp"
    with torch.no_grad():
        torch.onnx.export(
            wrapper, dummy, tmp,
            input_names=["obs"], output_names=["logits"],
            dynamic_axes={"obs": {0: "batch"}, "logits": {0: "batch"}},
            opset_version=17,
            dynamo=False,  # legacy TorchScript exporter (needs `onnx`, not `onnxscript`);
                           # torch>=2.x defaults dynamo=True which requires onnxscript.
        )
    embed_onnx_contract(tmp, contract)
    os.replace(tmp, onnx_path)  # atomic publish; readers never see a partial file


def _make_onnx_mlp_opponent(weights_path: str) -> Callable[[DigimonEnv], int]:
    """ONNX-backed MLP opponent: obs -> logits via ORT (1 thread/subproc), masked
    argmax. Accepts either a pre-exported `.onnx` path directly or a `.zip`
    checkpoint (which is exported once to a sibling `.opponent.onnx`)."""
    import re
    import onnxruntime as ort

    if str(weights_path).endswith(".onnx") and os.path.isfile(weights_path):
        onnx_path = str(weights_path)
    else:
        onnx_path = re.sub(r"\.zip$", "", str(weights_path)) + ".opponent.onnx"
        if not os.path.isfile(onnx_path):
            model = MaskablePPO.load(weights_path, device="cpu")
            validate_checkpoint(model)
            _export_mlp_policy_onnx(model, onnx_path)
            del model
    so = ort.SessionOptions()
    so.intra_op_num_threads = 1   # one ORT thread per subproc -> no Nx oversubscription
    so.inter_op_num_threads = 1
    sess = ort.InferenceSession(onnx_path, sess_options=so, providers=["CPUExecutionProvider"])
    from model_contract import validate_session
    contract = validate_session(sess)

    def _onnx_mlp_policy(env: DigimonEnv) -> int:
        mask = np.asarray(env.action_mask())
        obs = _get_opponent_obs(contract, env, 2).reshape(1, -1)
        _validate_opponent_inputs(contract, env, obs, mask, cross_profile=True)
        logits = sess.run(["logits"], {"obs": obs})[0][0]
        masked = np.where(mask > 0, logits, -np.inf)
        return int(np.argmax(masked))

    return _onnx_mlp_policy


def _make_onnx_lstm_opponent(weights_path: str) -> Callable[[DigimonEnv], int]:
    """ONNX-backed recurrent LSTM opponent (1 ORT thread/subproc, skips forced steps)."""
    import onnxruntime as ort
    from model_contract import validate_session

    so = ort.SessionOptions()
    so.intra_op_num_threads = 1
    so.inter_op_num_threads = 1
    sess = ort.InferenceSession(str(weights_path), sess_options=so, providers=["CPUExecutionProvider"])
    contract = validate_session(sess)
    hidden_size = 256
    for inp in sess.get_inputs():
        if inp.name == "h_in":
            hidden_size = int(inp.shape[-1])
            break
    meta_path = f"{weights_path}.meta.json"
    skip_forced = True
    if os.path.isfile(meta_path):
        try:
            meta = json.loads(Path(meta_path).read_text(encoding="utf-8"))
            if "skip_forced_steps" in meta:
                skip_forced = bool(meta["skip_forced_steps"])
        except Exception:
            pass
    hc: list = [None, None]

    def _onnx_lstm_policy(env: DigimonEnv) -> int:
        mask = np.asarray(env.action_mask())
        if skip_forced:
            valid = np.flatnonzero(mask > 0)
            if len(valid) == 1:
                return int(valid[0])
        obs = _get_opponent_obs(contract, env, 2).reshape(1, -1)
        _validate_opponent_inputs(contract, env, obs, mask, cross_profile=True)
        if hc[0] is None or hc[1] is None:
            hc[0] = np.zeros((1, 1, hidden_size), dtype=np.float32)
            hc[1] = np.zeros((1, 1, hidden_size), dtype=np.float32)
        logits, hc[0], hc[1] = sess.run(
            ["logits", "h_out", "c_out"],
            {"obs": obs, "h_in": hc[0], "c_in": hc[1]},
        )
        masked = np.where(mask > 0, logits[0], -np.inf)
        return int(np.argmax(masked))

    def _reset():
        hc[0] = None
        hc[1] = None

    _onnx_lstm_policy.reset_state = _reset  # type: ignore[attr-defined]
    return _onnx_lstm_policy


def make_agent_opponent_fn(
    weights_path: str,
    algorithm: str = "mlp",
    lstm_hidden_size: int = 256,
) -> Callable[[DigimonEnv], int]:
    """Load a saved model and return an opponent policy function.

    Creates a closure that loads MLP or LSTM weights once and returns
    a function compatible with OpponentWrapper's ``opponent_fn`` signature.

    Args:
        weights_path: Path to the saved SB3 model (without ``.zip`` extension).
        algorithm: ``"mlp"`` for MaskablePPO, ``"lstm"`` for MaskableRecurrentPPO.
        lstm_hidden_size: LSTM hidden units (only used when algorithm is ``"lstm"``).

    Returns:
        A callable ``(DigimonEnv) -> int`` that predicts Player 2 actions.
    """
    if algorithm == "lstm":
        if str(weights_path).endswith(".onnx") and os.path.isfile(weights_path):
            return _make_onnx_lstm_opponent(weights_path)
        # device="cpu" is REQUIRED, not incidental: this loader runs inside every
        # SubprocVecEnv worker (one per n_env), so without it SB3's device="auto"
        # puts each worker's LSTM opponent on the GPU. N concurrent CUDA
        # model-loads (high n_envs, or parallel specialists sharing a GPU) collide
        # at init -> the worker dies and the parent sees BrokenPipeError at
        # SubprocVecEnv setup. Opponents only do inference (forward pass for action
        # selection), which is fine on CPU — and matches the MLP/ONNX paths below.
        model = MaskableRecurrentPPO.load(weights_path, device="cpu")
        contract = validate_checkpoint(model)
        skip_forced = bool(getattr(model, "digimon_skip_forced_steps", False))
        # LSTM state must persist across steps within a single episode.
        lstm_states: list = [None]  # mutable container for closure

        def _lstm_policy(env: DigimonEnv) -> int:
            mask = env.action_mask()
            if skip_forced:
                valid = np.flatnonzero(mask > 0)
                if len(valid) == 1:
                    return int(valid[0])
            obs = _get_opponent_obs(contract, env, 2)
            _validate_opponent_inputs(contract, env, obs, mask, cross_profile=True)
            action, lstm_states[0] = model.predict(
                obs,
                state=lstm_states[0],
                action_masks=mask,
                deterministic=True,
            )
            return int(action)

        # Attach a reset hook so callers can clear LSTM state between episodes.
        _lstm_policy.reset_state = lambda: lstm_states.__setitem__(0, None)  # type: ignore[attr-defined]
        return _lstm_policy
    else:
        if (str(weights_path).endswith(".onnx") and os.path.isfile(weights_path)) or _onnx_opponent_enabled():
            try:
                return _make_onnx_mlp_opponent(weights_path)
            except Exception as exc:  # robustness: never abort a run over this optimisation
                if str(weights_path).endswith(".onnx"):
                    raise
                logger.warning(
                    "ONNX opponent for %s failed (%s); falling back to torch.",
                    weights_path, exc,
                )
        # device="cpu" for the same reason as the LSTM branch above: this runs in
        # every SubprocVecEnv worker, so device="auto" would load each worker's
        # opponent on the GPU -> concurrent CUDA loads collide -> BrokenPipe at
        # high n_envs / parallel specialists. (Normally unreached when
        # DIGIMON_ONNX_OPPONENT is on, but the torch fallback must be safe too.)
        model = MaskablePPO.load(weights_path, device="cpu")
        contract = validate_checkpoint(model)

        def _mlp_policy(env: DigimonEnv) -> int:
            mask = env.action_mask()
            obs = _get_opponent_obs(contract, env, 2)
            _validate_opponent_inputs(contract, env, obs, mask, cross_profile=True)
            action, _ = model.predict(obs, action_masks=mask, deterministic=True)
            return int(action)

        return _mlp_policy


def make_pool_opponent_fn(
    pool: OpponentPool,
    mode: str = "uniform",
) -> Callable[[DigimonEnv], int]:
    """Build an opponent policy that samples saved agents from a pool."""
    cache: Dict[str, Callable[[DigimonEnv], int]] = {}
    current: list[Optional[tuple[str, Callable[[DigimonEnv], int]]]] = [None]

    def _opponent(env: DigimonEnv) -> int:
        if current[0] is None:
            entry = pool.sample(mode=mode)
            if entry.weights_path not in cache:
                cache[entry.weights_path] = make_agent_opponent_fn(
                    entry.weights_path,
                    algorithm=entry.algorithm,
                )
            current[0] = (entry.name, cache[entry.weights_path])
        return current[0][1](env)

    def _reset_state() -> None:
        if current[0] is not None:
            _name, policy = current[0]
            reset = getattr(policy, "reset_state", None)
            if reset is not None:
                reset()
        current[0] = None

    _opponent.reset_state = _reset_state  # type: ignore[attr-defined]
    return _opponent


def _league_policy_loader(weights_path: str, algorithm: str) -> Callable[[DigimonEnv], int]:
    """Module-level (so it is spawn-safe for SubprocVecEnv) policy loader for the
    deck-specialist league. Adapts ``make_agent_opponent_fn`` to the
    ``LeaguePoolWrapper`` ``policy_loader(weights_path, algorithm)`` signature."""
    return make_agent_opponent_fn(weights_path, algorithm=algorithm)


def _resolve_learning_rate(cfg: TrainingConfig):
    """Return the learning rate to hand SB3: a float for ``lr_schedule="constant"``,
    or a ``progress_remaining -> lr`` callable for ``"linear"`` (decays the base LR
    to 0 over the run, avoiding the constant-LR drift seen on the floor/bo3 runs)."""
    base = cfg.learning_rate
    if getattr(cfg, "lr_schedule", "constant") == "linear":
        return lambda progress_remaining: base * progress_remaining
    return base


def _resolve_league_entry_decks(entries: List) -> None:
    """Resolve league opponent decks from archetype NAMES to card-ID lists, in
    place. The round-pool manifest stores each opponent's deck as its archetype
    name (human-readable, registry-keyed), but the env needs card IDs for deck2.
    Entries already holding a card-ID list (tests / direct construction) are left
    as-is. Mirrors the deck1 archetype resolution in ``main``."""
    names = sorted({e.deck for e in entries if isinstance(e.deck, str)})
    if not names:
        return
    pool = load_generalist_deck_pool(allowed_archetypes=set(names))
    by_canon: Dict[str, List[str]] = {}
    for arch in pool.archetype_names:
        decks = sorted(pool.archetypes[arch], key=lambda d: d.deck_id)
        by_canon[canonicalize_archetype(arch)] = list(decks[0].card_ids)
    for e in entries:
        if isinstance(e.deck, str):
            cards = by_canon.get(canonicalize_archetype(e.deck))
            if not cards:
                raise ValueError(
                    f"league opponent deck {e.deck!r} resolved to no implemented decks"
                )
            e.deck = cards


# ─── Opponent Wrapper ────────────────────────────────────────────────

class OpponentWrapper(gymnasium.Wrapper):
    """Wraps DigimonEnv so the RL agent only controls Player 1.

    After the agent takes an action, this wrapper auto-plays Player 2's
    turns using a configurable opponent policy until it's Player 1's turn
    again (or the game ends).

    This converts the two-player environment into a single-agent MDP
    suitable for standard RL algorithms.
    """

    def __init__(self, env: DigimonEnv,
                 opponent_fn: Callable[[DigimonEnv], int] = greedy_policy):
        super().__init__(env)
        self.opponent_fn = opponent_fn
        try:
            self._unwrapped_env: DigimonEnv = _unwrap_to_digimon_env(env)
        except Exception:
            self._unwrapped_env = env  # type: ignore[assignment]

    def _choose_opponent_action(self, env: DigimonEnv) -> int:
        active_puzzle = getattr(env, "_active_studio_puzzle", None)
        triggers = (
            getattr(active_puzzle, "refutation_triggers", None)
            if active_puzzle is not None
            else None
        )
        if triggers:
            from digimon_gym.agents.studio_puzzles import select_refutation_action

            runner = getattr(env, "runner", None) or getattr(env, "game", None)
            trig_act = select_refutation_action(runner, env.action_mask(), triggers)
            if trig_act is not None:
                return int(trig_act)
        return int(self.opponent_fn(env))

    def reset(self, **kwargs):
        reset = getattr(self.opponent_fn, "reset_state", None)
        if reset is not None:
            reset()
        obs, info = self.env.reset(**kwargs)
        # If Player 2 goes first, auto-play until Player 1's turn
        obs, info = self._advance_opponent(obs, info)
        return obs, info

    def step(self, action):
        obs, reward, terminated, truncated, info = self.env.step(int(action))

        if terminated or truncated:
            return obs, reward, terminated, truncated, info

        # Auto-play opponent turns. With the event-based reward shape
        # (post-2026-05-23 rework), dense signal fires ONLY on security
        # count changes — including opponent attacks that remove our
        # security. Accumulating opp-step rewards passes those losses to
        # the agent so it learns to defend; under the prior dp_delta-
        # based shape, opp-step rewards were noise (board changes the
        # agent can't directly control) and were therefore discarded.
        obs, info, opp_reward, terminated, truncated = (
            self._play_opponent(obs, info)
        )
        reward = float(reward) + float(opp_reward)

        return obs, reward, terminated, truncated, info

    def _advance_opponent(self, obs, info):
        """Play opponent turns after reset until Player 1 acts.

        Same obs-skip optimization as `_play_opponent`: skip the per-step
        observation build during the opponent's turn and build the real one
        once at the end.
        """
        env = self._unwrapped_env
        if env.is_game_over or env.current_player_id == 1:
            return obs, info

        stepped = False
        env._skip_obs_build = True
        try:
            while env.current_player_id != 1 and not env.is_game_over:
                opp_action = self._choose_opponent_action(env)
                _, _, terminated, truncated, _ = self.env.step(int(opp_action))
                stepped = True
                if terminated or truncated:
                    break
        finally:
            env._skip_obs_build = False

        if stepped:
            env._noop_sig = None
            env._noop_repeat = 0
            obs = env.runner.get_board_tensor(1)
            info = {"action_mask": env.action_mask(), **env._tensor_info()}
        return obs, info

    def reset_inner_only(self, **kwargs):
        """Reset the inner env without resetting the opponent policy's
        state. Used by `MatchEnv` between games of a BO3 match so the
        recurrent policy's hidden state carries across games (per the
        bo3-match-training spec). Also runs the opponent-advance loop
        so the wrapper returns at the agent's first decision point in
        the new game.
        """
        obs, info = self.env.reset(**kwargs)
        return self._advance_opponent(obs, info)

    def advance_opponent_until_agent_acts(self):
        """Drive opponent actions until either the agent has a decision
        point or the game ends. Returns `(obs, info, accumulated_reward,
        terminated, truncated)`. Equivalent to `_play_opponent` but does
        not require a starting obs/info — reads fresh state from the
        inner env. Used by `MatchEnv` to advance the engine across the
        BO3 `SelectPlayOrder` pick when the opponent is the chooser.
        """
        obs = self._unwrapped_env.runner.get_board_tensor(1)
        info = {"action_mask": self._unwrapped_env.action_mask()}
        return self._play_opponent(obs, info)

    def _play_opponent(self, obs, info):
        """Auto-play Player 2 turns until Player 1 acts or game ends.

        Accumulates EVERY step's reward (not just terminal) so the agent
        sees dense feedback from opponent actions — primarily own-security
        losses when opp attacks succeed. Required by the event-based
        reward shape (digimon_gym.py `_compute_reward`).

        Perf: every intermediate opponent observation is discarded (only the
        final one, after control returns to the agent, is used), so we set
        `_skip_obs_build` to skip the ~8850-float tensor build on each opponent
        step and build the real observation exactly once at the end. Rewards,
        the reward-occurrence bus, and the no-op tripwire (mask-based) all still
        run per opponent step.
        """
        accumulated_reward = 0.0
        env = self._unwrapped_env
        terminated = False
        truncated = False
        stepped = False

        env._skip_obs_build = True
        try:
            opp_actions = 0
            while not env.is_game_over and env.current_player_id != 1:
                opp_action = self._choose_opponent_action(env)
                # Opponent-turn no-op guard: a stuck opponent (mask offers an
                # action the engine refuses) loops here forever without ever
                # yielding control back to the agent, so the agent-side obs
                # tripwire can't see it. Fail loudly instead (caught by the
                # panic rail, like the agent tripwire) with the same board dump.
                if opp_actions >= MAX_OPPONENT_TURN_ACTIONS:
                    raise NoOpLoopError(env._describe_noop(int(opp_action)))
                opp_actions += 1
                _, reward, terminated, truncated, _ = self.env.step(int(opp_action))
                accumulated_reward += float(reward)
                stepped = True
                if terminated or truncated:
                    break
        finally:
            env._skip_obs_build = False

        if stepped:
            # The opponent took a turn, so the agent's next decision is not a
            # tight no-op loop (its own action wasn't re-applied with control
            # immediately back). Reset the agent-side tripwire so an alternating
            # agent/opponent stalemate (e.g. both pass) isn't mistaken for a
            # mask/execution mismatch — that streak is broken by the opponent's
            # turn. (A real agent no-op keeps control without an opponent turn.)
            env._noop_sig = None
            env._noop_repeat = 0
            # Build the real observation once, now that the opponent's turn is
            # over (intermediate ones were skipped above).
            obs = env.runner.get_board_tensor(1)
            info = {"action_mask": env.action_mask(), **env._tensor_info()}
            done = terminated or env.is_game_over
            return obs, info, accumulated_reward, done, bool(truncated)

        # No opponent step happened (already the agent's turn) — the passed-in
        # obs/info from the agent's own step are still current.
        return obs, info, accumulated_reward, env.is_game_over, False


class AutoAdvanceForcedWrapper(gymnasium.Wrapper):
    """Opt-in wrapper that auto-steps 1-legal-action Player 1 states.

    Self-play shards (`selfplay-shards-v1`) omit choiceless 1-action states,
    and native Seat-B `OnnxLstmPolicy` only steps recurrent `(h, c)` on
    decisions with `>= 2` legal actions. Placing this wrapper immediately
    outside `OpponentWrapper` aligns `MaskableRecurrentPPO` rollouts and
    anchored evaluations 1-to-1 with shard trajectories while accumulating
    all step rewards across forced transitions.
    """

    MAX_FORCED_CHAIN = 512

    def __init__(self, env: gymnasium.Env):
        super().__init__(env)
        self._unwrapped_env: DigimonEnv = _unwrap_to_digimon_env(env)

    def reset(self, **kwargs):
        obs, info = self.env.reset(**kwargs)
        inner = self._unwrapped_env
        forced_steps = 0
        while not inner.is_game_over and forced_steps < self.MAX_FORCED_CHAIN:
            mask = inner.action_mask()
            valid = np.flatnonzero(mask > 0)
            if len(valid) != 1:
                break
            obs, _r, terminated, truncated, info = self.env.step(int(valid[0]))
            forced_steps += 1
            if terminated or truncated:
                break
        return obs, info

    def step(self, action):
        obs, reward, terminated, truncated, info = self.env.step(int(action))
        total_reward = float(reward)
        inner = self._unwrapped_env
        forced_steps = 0
        while (
            not (terminated or truncated)
            and not inner.is_game_over
            and forced_steps < self.MAX_FORCED_CHAIN
        ):
            mask = inner.action_mask()
            valid = np.flatnonzero(mask > 0)
            if len(valid) != 1:
                break
            obs, r, terminated, truncated, info = self.env.step(int(valid[0]))
            total_reward += float(r)
            forced_steps += 1
        return obs, total_reward, terminated, truncated, info


# ─── Callbacks ───────────────────────────────────────────────────────

class WinRateCallback(BaseCallback):
    """Tracks win rate and episode statistics via TensorBoard.

    Runs evaluation episodes periodically and logs:
    - pilot/win_rate: fraction of evaluation games won by Player 1
    - pilot/mean_reward: average episode reward
    - pilot/mean_episode_length: average steps per episode
    - pilot/games_played: total training episodes so far

    Also tracks per-archetype win rates when a GauntletWrapper is present,
    accessible via ``get_archetype_results()``.
    """

    def __init__(self, eval_env_fn: Callable,
                 eval_freq: int = 10000,
                 n_eval_episodes: int = 20,
                 eval_suite=None,
                 eval_suite_path: str | None = None,
                 eval_sidecar_path: Optional[Path] = None,
                 game_log_writer: Optional[GameLogWriter] = None,
                 verbose: int = 1,
                 card_eval_dir: Optional[Path] = None):
        super().__init__(verbose)
        self._eval_env_fn = eval_env_fn
        self._card_eval_dir = card_eval_dir
        self._eval_env: Optional[gymnasium.Env] = None
        self.eval_freq = eval_freq
        self.n_eval_episodes = n_eval_episodes
        self.eval_suite = eval_suite
        self.eval_suite_path = eval_suite_path
        self.games_played = 0
        self._last_eval_step = 0
        # Per-game eval-log writer. None means emission is disabled.
        # `_eval_window_idx` is incremented at entry to each
        # `_run_evaluation` call so all rows in one window share an idx.
        self._game_log_writer = game_log_writer
        self._eval_window_idx = 0
        self.last_win_rate: float = 0.0
        self.last_mean_reward: float = 0.0
        self.last_draw_rate: float = 0.0
        self.last_mean_eval_terminal_score: float = 0.0
        self.last_mean_eval_dense_reward: float = 0.0
        self.last_mean_eval_episode_length: float = 0.0
        self._last_eval_suite_results: dict = {}
        self._eval_sidecar_path: Optional[Path] = (
            Path(eval_sidecar_path) if eval_sidecar_path is not None else None
        )
        # Per-archetype tracking. Three axes:
        #   _archetype_*           — keyed by opponent archetype (original)
        #   _agent_archetype_*     — keyed by AGENT's archetype (generalist sampling)
        #   _matchup_*             — keyed by (agent_arch, opp_arch) tuple — full N×N grid
        # All three are populated when info contains both deck1_archetype and
        # opponent_archetype (generalist mode); the opp-axis dicts also populate
        # in gauntlet mode where only opponent_archetype is set.
        self._archetype_wins: Dict[str, int] = {}
        self._archetype_draws: Dict[str, int] = {}
        self._archetype_games: Dict[str, int] = {}
        self._agent_archetype_wins: Dict[str, int] = {}
        self._agent_archetype_draws: Dict[str, int] = {}
        self._agent_archetype_games: Dict[str, int] = {}
        self._matchup_wins: Dict[tuple, int] = {}
        self._matchup_draws: Dict[tuple, int] = {}
        self._matchup_games: Dict[tuple, int] = {}
        # Per-archetype digivolve activity counters. Cumulative across all evals
        # since callback construction, same lifecycle as the wins dicts above.
        # See openspec/changes/digivolve-eval-telemetry/ for the surface spec.
        #
        # Opponent-keyed (bucketed by opp archetype, mirrors _archetype_wins):
        #   *_agent_digivolves    — AGENT's digivolves in games vs this opp (p1)
        #   *_opponent_digivolves — OPPONENT's digivolves in those games (p2)
        self._archetype_agent_digivolves: Dict[str, int] = {}
        self._archetype_agent_dna_digivolves: Dict[str, int] = {}
        self._archetype_opponent_digivolves: Dict[str, int] = {}
        self._archetype_opponent_dna_digivolves: Dict[str, int] = {}
        # Agent-keyed (bucketed by agent archetype, generalist mode only):
        self._agent_archetype_digivolves: Dict[str, int] = {}
        self._agent_archetype_dna_digivolves: Dict[str, int] = {}
        # BO3 match-tier tracking (per-episode = per-match in bo3 mode).
        # Populated only when the eval env exposes a `MatchEnv` somewhere in
        # the wrapper chain. All counters are cumulative across eval passes.
        self._match_played: int = 0
        self._match_wins: int = 0           # P1 won 2 games
        self._match_sweeps: int = 0         # 2-0 wins
        self._match_swept: int = 0          # 0-2 losses
        self._match_draws: int = 0          # rare; 1-1-1 step-limit
        self._match_total_steps: int = 0
        self._match_total_games: int = 0    # 2 or 3 per match
        # Concede tracking:
        self._concede_total: int = 0
        self._concede_when_lead: int = 0    # agent ahead 1-0 at concede
        self._concede_when_tied: int = 0    # 0-0 at concede
        self._concede_when_down: int = 0    # 0-1 at concede
        self._concede_correct: int = 0      # match won after a concede
        # Play-order pick tracking:
        self._play_order_picks: int = 0     # total picks by the agent
        self._play_first_count: int = 0     # agent chose to play first
        self._play_first_match_wins: int = 0  # match wins where agent picked first
        # Per-matchup match-tier (parallel to the game-tier _matchup_* dicts):
        self._matchup_match_wins: Dict[tuple, int] = {}
        self._matchup_match_sweeps: Dict[tuple, int] = {}
        self._matchup_match_games: Dict[tuple, int] = {}
        # `add-reward-profiles` Group 10 telemetry accumulators.
        # All cumulative across eval cycles since callback construction
        # (same lifecycle as the wins/digivolve dicts above — no
        # cross-resume persistence). Sourced from
        # `info["reward_breakdown"]` written by `RewardProfileWrapper`.
        self._component_totals: Dict[str, float] = {}
        self._component_games: Dict[str, int] = {}
        # Per-profile (the active profile for the game).
        self._profile_reward_totals: Dict[str, float] = {}
        self._profile_component_totals: Dict[tuple, float] = {}    # (profile, component) -> sum
        self._profile_games: Dict[str, int] = {}
        self._profile_clamp_steps: Dict[str, int] = {}             # steps with clamp this profile
        self._profile_total_steps: Dict[str, int] = {}             # all eval steps with this profile
        # Per-archetype × component (axis: opponent archetype).
        self._archetype_component_totals: Dict[tuple, float] = {}  # (opp_arch, component) -> sum
        # Per-archetype × component (axis: agent archetype).
        self._agent_archetype_component_totals: Dict[tuple, float] = {}
        # Boss-arrival counters (spec D14 + capability
        # "Boss-cards set and arrival-aware sidecar columns").
        # Per opponent archetype:
        self._archetype_digivolves_into_boss: Dict[str, int] = {}
        self._archetype_digivolves_into_boss_dna: Dict[str, int] = {}
        self._archetype_hardcasts_of_boss: Dict[str, int] = {}
        self._archetype_hardcasts_of_boss_full_cost: Dict[str, int] = {}
        # Per agent archetype:
        self._agent_archetype_digivolves_into_boss: Dict[str, int] = {}
        self._agent_archetype_digivolves_into_boss_dna: Dict[str, int] = {}
        self._agent_archetype_hardcasts_of_boss: Dict[str, int] = {}
        self._agent_archetype_hardcasts_of_boss_full_cost: Dict[str, int] = {}
        # Per-eval-window aggregates (reset each window):
        self._window_total_digivolves_into_boss: int = 0
        self._window_total_hardcasts_of_boss: int = 0
        self._window_total_discipline_num: int = 0  # digivolves
        self._window_total_discipline_denom: int = 0  # digivolves + hardcasts
        # add-gameplay-reward-config telemetry. Tracked per eval window.
        # `mean_eval_winning_turn` is emitted only when there were
        # agent-side wins (winner_id == 1) in the window; the bus reads
        # `turn_count` from rl_state at terminal.
        self._window_total_winning_turn: float = 0.0
        self._window_total_winning_games: int = 0
        # `mean_eval_digivolve_driven_attacks` per game (always emitted).
        self._window_total_digivolve_driven_attacks: int = 0

    def get_archetype_results(self):
        """Return per-archetype results as ArchetypeResult list."""
        from digimon_gym.agents.training_metrics import ArchetypeResult
        results = []
        for name, games in self._archetype_games.items():
            wins = self._archetype_wins.get(name, 0)
            draws = self._archetype_draws.get(name, 0)
            losses = games - wins - draws
            results.append(ArchetypeResult(
                archetype_name=name,
                games_played=games,
                wins=wins,
                losses=losses,
                draws=draws,
                win_rate=wins / max(1, games),
            ))
        return results

    def get_eval_suite_results(self) -> dict:
        """Return the last held-out eval-suite summary for metadata."""
        if self._last_eval_suite_results:
            return self._last_eval_suite_results
        if self.eval_suite_path:
            return {
                "overall_win_rate": None,
                "suite_path": self.eval_suite_path,
                "cells": {},
            }
        return {}

    def _on_step(self) -> bool:
        # Track episode completions from training
        infos = self.locals.get("infos", [])
        for info in infos:
            if "episode" in info:
                self.games_played += 1

        # Periodic evaluation (only once per eval_freq interval)
        if self.eval_freq > 0 and self.num_timesteps - self._last_eval_step >= self.eval_freq:
            self._last_eval_step = self.num_timesteps
            self._run_evaluation()

        return True

    def close(self):
        """Clean up the reused evaluation environment."""
        if self._eval_env is not None:
            self._eval_env.close()
            self._eval_env = None

    def _run_evaluation(self):
        """Scope card telemetry to this checkpoint and detach on every exit."""
        if self._card_eval_dir is None:
            return self._run_evaluation_inner()
        from digimon_gym.agents.card_eval import CardEvalCollector, save_report, publish_report
        import digimon_engine
        if getattr(digimon_engine, "CARD_EVAL_EVENT_VERSION", 0) < 1:
            raise RuntimeError("Card evaluation requires the updated Rust wheel: rebuild code/digimon-engine-py with maturin.")

        if self._eval_env is None:
            self._eval_env = self._eval_env_fn()
        if self._eval_env is None:
            return
        inner = _unwrap_to_digimon_env(self._eval_env)
        db = digimon_engine.CardDatabase()
        collector = CardEvalCollector(int(self.num_timesteps), self._eval_window_idx, db.get_card)
        collector.provenance = dict(inner._tensor_info(), action_space_size=ACTION_SPACE_SIZE,
                                    evaluation="periodic", deterministic=True)
        inner.card_eval_collector = collector
        try:
            return self._run_evaluation_inner()
        finally:
            inner.card_eval_collector = None
            collector.finish_game(None, "evaluation_end")
            report = collector.report()
            try:
                path = save_report(report, self._card_eval_dir)
            except OSError:
                logger.warning("Could not save card evaluation report", exc_info=True)
            else:
                publish_report(report, path)

    def _run_evaluation_inner(self):
        """Run evaluation games and log win rate."""
        if self._eval_env is None:
            self._eval_env = self._eval_env_fn()
        eval_env = self._eval_env
        if eval_env is None:
            if self.verbose:
                print("  [Eval] Failed to create evaluation environment.")
            return
        wins = 0
        draws = 0
        total_reward = 0.0
        total_terminal_score = 0.0
        total_dense_reward = 0.0
        total_steps = 0
        # Digivolve activity counters — observational, logged regardless of
        # whether the shaping reward is enabled (so unshaped runs produce
        # a baseline curve for comparison). See
        # docs/superpowers/specs/2026-05-23-digivolve-reward-shaping-design.md.
        total_digivolves = 0
        total_dna_digivolves = 0
        total_opponent_digivolves = 0
        total_opponent_dna_digivolves = 0
        # Per-game eval-log identity captured once per window so all rows
        # share the same (step, eval_window_idx). `_games_in_window`
        # increments per ROW (per game), not per episode — necessary in
        # BO3 mode where one episode emits 2-3 rows.
        window_step = int(self.num_timesteps)
        window_idx = self._eval_window_idx
        self._eval_window_idx += 1
        self._games_in_window = 0
        # Reset per-window boss-arrival aggregates so window means are
        # window-scoped (not cumulative across windows).
        self._window_total_digivolves_into_boss = 0
        self._window_total_hardcasts_of_boss = 0
        self._window_total_discipline_num = 0
        self._window_total_discipline_denom = 0
        # add-gameplay-reward-config — reset alongside boss-arrival.
        self._window_total_winning_turn = 0.0
        self._window_total_winning_games = 0
        self._window_total_digivolve_driven_attacks = 0

        for game_idx in range(self.n_eval_episodes):
            collector = getattr(_unwrap_to_digimon_env(eval_env), "card_eval_collector", None)
            if collector is not None:
                collector.context = {}
            obs, info = eval_env.reset()
            episode_reward = 0.0
            steps = 0
            done = False
            opponent_archetype = info.get("opponent_archetype")
            # In generalist mode the wrapper also sets deck1_archetype; in
            # gauntlet mode it's absent (agent always plays the same fixed deck).
            agent_archetype = info.get("deck1_archetype")
            collector = getattr(_unwrap_to_digimon_env(eval_env), "card_eval_collector", None)
            if collector is not None:
                collector.context = dict(agent_archetype=agent_archetype or "",
                                         opponent_archetype=opponent_archetype or "",
                                         match_idx=game_idx)
                # Outer deck wrappers add labels after the inner reset. Opponent
                # opening steps may already have completed a game during reset.
                for collected in collector.games:
                    if not collected["context"]:
                        collected["context"] = dict(collector.context)
                if collector.current is not None:
                    collector.current["context"] = dict(collector.context)

            # `add-reward-profiles` Group 10: per-game reward-breakdown
            # accumulator. Captures the sum of each component's
            # contribution across the game. Profile name + hash are
            # captured from the first step's info (locked at reset by
            # the wrapper — stable across the game). Boss-cards set is
            # read from the wrapper to drive per-game boss-arrival counts.
            game_breakdown: Dict[str, float] = {}
            game_profile_name: Optional[str] = info.get("reward_profile")
            game_profile_hash: Optional[str] = info.get("reward_profile_hash")
            game_clamp_steps: int = 0
            game_total_steps: int = 0
            # Boss-cards set + per-game arrival counts. Resolved from
            # the wrapper instance at game start.
            _wrapper_profile = _find_reward_profile_wrapper(eval_env)
            game_boss_cards: frozenset = (
                _wrapper_profile._active_profile.boss_cards
                if _wrapper_profile is not None
                and _wrapper_profile._active_profile is not None
                else frozenset()
            )
            game_digivolves_into_boss = 0
            game_digivolves_into_boss_dna = 0
            game_hardcasts_of_boss = 0
            game_hardcasts_of_boss_full_cost = 0
            # add-gameplay-reward-config per-game accumulators.
            game_digivolve_driven_attacks = 0

            # LSTM state management (None for MLP, threaded for LSTM)
            state = None
            episode_start = np.array([True])

            while not done:
                if eval_env is None:
                    break
                # Get action masks for both MLP and LSTM models
                action_masks = _unwrap_to_digimon_env(eval_env).action_mask()
                action, state = self.model.predict(
                    obs, state=state, episode_start=episode_start,
                    deterministic=True, action_masks=action_masks,
                )
                obs, reward, terminated, truncated, info = eval_env.step(
                    int(action)
                )
                episode_reward += float(reward)
                steps += 1
                done = terminated or truncated
                episode_start = np.array([False])

                # Accumulate reward breakdown for telemetry. Wrapper
                # writes `info["reward_breakdown"]` per step when
                # active; legacy-reward runs (no wrapper) skip this
                # branch silently.
                step_breakdown = info.get("reward_breakdown")
                if step_breakdown:
                    game_total_steps += 1
                    for comp_name, contrib in step_breakdown.items():
                        game_breakdown[comp_name] = (
                            game_breakdown.get(comp_name, 0.0) + float(contrib)
                        )
                    if info.get("reward_breakdown_clamped"):
                        game_clamp_steps += 1
                # Boss-arrival counters — derived from the occurrence
                # stream so they fire regardless of which profile is
                # active (works on `_default` games where boss_cards
                # is empty → all four counts stay at 0).
                if game_boss_cards:
                    occ_list = info.get("reward_occurrences", []) or []
                    from digimon_gym.agents.reward.occurrences import (
                        Digivolved as _Digivolved,
                        PlayedCard as _PlayedCard,
                    )
                    for ev in occ_list:
                        if isinstance(ev, _Digivolved) and ev.player == 1 \
                                and ev.top_card_id in game_boss_cards:
                            game_digivolves_into_boss += 1
                            if ev.was_dna:
                                game_digivolves_into_boss_dna += 1
                        elif isinstance(ev, _PlayedCard) and ev.player == 1 \
                                and ev.card_id in game_boss_cards:
                            game_hardcasts_of_boss += 1
                            if ev.cost_paid >= ev.cost_printed:
                                game_hardcasts_of_boss_full_cost += 1

                # add-gameplay-reward-config: count agent-side
                # DigivolveDrivenAttack occurrences regardless of profile
                # (the engine counter exposes them on every run).
                occ_list_all = info.get("reward_occurrences", []) or []
                if occ_list_all:
                    from digimon_gym.agents.reward.occurrences import (
                        DigivolveDrivenAttack as _DigivolveDrivenAttack,
                    )
                    for ev in occ_list_all:
                        if isinstance(ev, _DigivolveDrivenAttack) and ev.player == 1:
                            game_digivolve_driven_attacks += 1

            total_reward += episode_reward
            if collector is not None and collector.current is not None:
                final = _unwrap_to_digimon_env(eval_env)._rl_state()
                collector.finish_game(final.get("winner_id"), final.get("terminal_reason") or "evaluation_end")
            total_steps += steps

            # Read final digivolve counters from agent (p1) and opponent (p2).
            # Robust to backends that don't surface the keys (defaults to 0).
            # Per-game values are also bucketed by archetype below.
            p1_digi_game = 0
            p1_dna_game = 0
            p2_digi_game = 0
            p2_dna_game = 0
            if eval_env is not None:
                try:
                    final_state = _unwrap_to_digimon_env(eval_env)._rl_state()
                    p1_digi_game = int(final_state.get("p1_digivolutions", 0))
                    p1_dna_game = int(final_state.get("p1_dna_digivolutions", 0))
                    p2_digi_game = int(final_state.get("p2_digivolutions", 0))
                    p2_dna_game = int(final_state.get("p2_dna_digivolutions", 0))
                    total_digivolves += p1_digi_game
                    total_dna_digivolves += p1_dna_game
                    total_opponent_digivolves += p2_digi_game
                    total_opponent_dna_digivolves += p2_dna_game
                except Exception:
                    pass

            # Use the actual outcome to determine win/loss. In BO3 mode the
            # episode is a MATCH; in single mode it's a game. Detect MatchEnv
            # in the wrapper chain to pick the right outcome path.
            won = False
            is_draw = False
            terminal_score = 0.0
            match_env_instance = (
                _find_match_env(eval_env) if eval_env is not None else None
            )
            if match_env_instance is not None:
                # BO3 episode = match. Winner is whoever has >=2 game wins.
                agent_game_wins = match_env_instance.match_score[0]
                opp_game_wins = match_env_instance.match_score[1]
                agent_match_won = agent_game_wins >= 2
                opp_match_won = opp_game_wins >= 2
                # Match-tier tallies
                self._match_played += 1
                self._match_total_steps += match_env_instance.match_step_count
                games_this_match = agent_game_wins + opp_game_wins
                self._match_total_games += games_this_match
                if agent_match_won:
                    wins += 1
                    won = True
                    terminal_score = 1.0
                    self._match_wins += 1
                    if opp_game_wins == 0:
                        self._match_sweeps += 1
                elif opp_match_won:
                    terminal_score = -1.0
                    if agent_game_wins == 0:
                        self._match_swept += 1
                else:
                    draws += 1
                    is_draw = True
                    self._match_draws += 1
                # Concede analytics (one slot per game in concede_history).
                concedes = match_env_instance.concede_history
                # `concede_history[i]` is True iff agent conceded game i.
                # Score-state at concede time: before this game, the score
                # was the sum of WINS up to but not including this game.
                # We don't track agent vs opp per-game outcome explicitly,
                # but we can infer: if agent didn't concede, no contribution;
                # if agent conceded game i and no concede earlier, the
                # "score state" before game i is the sum of opp wins from
                # the prior games minus agent wins (but for game i, the
                # opp got it as a free win since agent conceded). Simplify:
                # walk the history.
                agent_w_so_far = 0
                opp_w_so_far = 0
                for i, conceded in enumerate(concedes):
                    if conceded:
                        self._concede_total += 1
                        if agent_w_so_far > opp_w_so_far:
                            self._concede_when_lead += 1
                        elif agent_w_so_far == opp_w_so_far:
                            self._concede_when_tied += 1
                        else:
                            self._concede_when_down += 1
                        if agent_match_won:
                            self._concede_correct += 1
                        # Conceding game i hands it to the opponent.
                        opp_w_so_far += 1
                    else:
                        # Game i was played out. We don't know its winner
                        # from concede_history alone, but match_score tells
                        # us totals; we can't perfectly back-fill. For the
                        # score-state tallies above to be accurate, we'd
                        # need per-game outcomes. Approximate: walk forward
                        # using whatever's known. For now, increment based
                        # on remaining wins to allocate.
                        # (When concedes happen the agent's score-state
                        # tally is still correct because we already counted
                        # the concede. For non-concede games we just keep
                        # the score moving via match_score totals at end.)
                        pass
                # Play-order picks: read from match_env's history.
                for entry in match_env_instance._play_order_history:
                    if entry is None:
                        continue
                    # Only count picks made by the AGENT (chooser == 1).
                    if entry.get("chooser") != 1:
                        continue
                    self._play_order_picks += 1
                    if entry.get("picked") == "first":
                        self._play_first_count += 1
                        if agent_match_won:
                            self._play_first_match_wins += 1
            else:
                # Single-game episode: use the inner DigimonEnv winner.
                winner_id = _unwrap_to_digimon_env(eval_env).winner_id
                if winner_id == 1:
                    wins += 1
                    won = True
                    terminal_score = 1.0
                elif winner_id == 2:
                    terminal_score = -1.0
                else:
                    draws += 1
                    is_draw = True
                    terminal_score = 0.0
            total_terminal_score += terminal_score
            total_dense_reward += episode_reward - terminal_score

            # Per-game eval log emission. Observational; no-op when no
            # writer is configured (CLI flag `--eval-game-log off`).
            # In BO3 mode, iterate `match_env_instance.match_game_history`
            # to emit ONE ROW PER GAME (not per match) — the callback's
            # outer loop only sees match-level terminations, so per-game
            # stats are captured by MatchEnv at each inner-game terminal.
            if self._game_log_writer is not None:
                recording_path = _find_eval_recording_path(eval_env)
                if match_env_instance is not None:
                    for g_in_match, snap in enumerate(match_env_instance.match_game_history):
                        g_winner = snap.get("winner_id")
                        if g_winner == 1:
                            g_terminal = 1.0
                        elif g_winner == 2:
                            g_terminal = -1.0
                        else:
                            g_terminal = 0.0
                        row = _build_game_log_row(
                            step=window_step,
                            eval_window_idx=window_idx,
                            game_idx=self._games_in_window,
                            agent_archetype=agent_archetype,
                            opponent_archetype=opponent_archetype,
                            p1_digi=snap.get("digivolves_agent", 0),
                            p1_dna=snap.get("dna_digivolves_agent", 0),
                            p2_digi=snap.get("digivolves_opponent", 0),
                            p2_dna=snap.get("dna_digivolves_opponent", 0),
                            winner_id=g_winner,
                            terminal_score=g_terminal,
                            steps=snap.get("steps", 0),
                            recording_path=recording_path,
                            match_format="bo3",
                            match_idx=game_idx,
                            game_in_match_idx=g_in_match,
                        )
                        self._game_log_writer.append(row)
                        self._games_in_window += 1
                else:
                    row = _build_game_log_row(
                        step=window_step,
                        eval_window_idx=window_idx,
                        game_idx=self._games_in_window,
                        agent_archetype=agent_archetype,
                        opponent_archetype=opponent_archetype,
                        p1_digi=p1_digi_game,
                        p1_dna=p1_dna_game,
                        p2_digi=p2_digi_game,
                        p2_dna=p2_dna_game,
                        winner_id=winner_id,
                        terminal_score=terminal_score,
                        steps=steps,
                        recording_path=recording_path,
                        match_format="single",
                    )
                    self._game_log_writer.append(row)
                    self._games_in_window += 1

            # Track per-archetype win rates (when gauntlet OR generalist is active).
            if opponent_archetype:
                self._archetype_games[opponent_archetype] = (
                    self._archetype_games.get(opponent_archetype, 0) + 1
                )
                if won:
                    self._archetype_wins[opponent_archetype] = (
                        self._archetype_wins.get(opponent_archetype, 0) + 1
                    )
                elif is_draw:
                    self._archetype_draws[opponent_archetype] = (
                        self._archetype_draws.get(opponent_archetype, 0) + 1
                    )
                # Per-opponent digivolve tally. Agent (p1) AND opponent (p2)
                # counts are bucketed by opponent archetype so the sidecar
                # `by_archetype[opp]` can carry both "agent's digivolves vs
                # this opp" and "this opp's digivolves" without a separate
                # axis. See openspec/changes/digivolve-eval-telemetry/.
                self._archetype_agent_digivolves[opponent_archetype] = (
                    self._archetype_agent_digivolves.get(opponent_archetype, 0)
                    + p1_digi_game
                )
                self._archetype_agent_dna_digivolves[opponent_archetype] = (
                    self._archetype_agent_dna_digivolves.get(opponent_archetype, 0)
                    + p1_dna_game
                )
                self._archetype_opponent_digivolves[opponent_archetype] = (
                    self._archetype_opponent_digivolves.get(opponent_archetype, 0)
                    + p2_digi_game
                )
                self._archetype_opponent_dna_digivolves[opponent_archetype] = (
                    self._archetype_opponent_dna_digivolves.get(opponent_archetype, 0)
                    + p2_dna_game
                )
            # Agent-archetype + full N×N matchup grid (generalist mode only;
            # gauntlet mode has a fixed agent deck so agent_archetype is None).
            if agent_archetype:
                self._agent_archetype_games[agent_archetype] = (
                    self._agent_archetype_games.get(agent_archetype, 0) + 1
                )
                if won:
                    self._agent_archetype_wins[agent_archetype] = (
                        self._agent_archetype_wins.get(agent_archetype, 0) + 1
                    )
                elif is_draw:
                    self._agent_archetype_draws[agent_archetype] = (
                        self._agent_archetype_draws.get(agent_archetype, 0) + 1
                    )
                # Per-agent-archetype digivolve tally — only the agent side,
                # since the opponent's archetype is the natural index for
                # opponent digivolves (handled in the opp guard above).
                self._agent_archetype_digivolves[agent_archetype] = (
                    self._agent_archetype_digivolves.get(agent_archetype, 0)
                    + p1_digi_game
                )
                self._agent_archetype_dna_digivolves[agent_archetype] = (
                    self._agent_archetype_dna_digivolves.get(agent_archetype, 0)
                    + p1_dna_game
                )
                if opponent_archetype:
                    matchup = (agent_archetype, opponent_archetype)
                    self._matchup_games[matchup] = (
                        self._matchup_games.get(matchup, 0) + 1
                    )
                    if won:
                        self._matchup_wins[matchup] = (
                            self._matchup_wins.get(matchup, 0) + 1
                        )
                    elif is_draw:
                        self._matchup_draws[matchup] = (
                            self._matchup_draws.get(matchup, 0) + 1
                        )
                    # Match-tier per-matchup (BO3 mode only). In single
                    # mode `match_env_instance` is None and these tallies
                    # do not update; in bo3 mode the per-episode `won` /
                    # match-score reflects match outcome (set above).
                    if match_env_instance is not None:
                        self._matchup_match_games[matchup] = (
                            self._matchup_match_games.get(matchup, 0) + 1
                        )
                        if won:
                            self._matchup_match_wins[matchup] = (
                                self._matchup_match_wins.get(matchup, 0) + 1
                            )
                            # Sweep iff opp_game_wins == 0 for this match.
                            if match_env_instance.match_score[1] == 0:
                                self._matchup_match_sweeps[matchup] = (
                                    self._matchup_match_sweeps.get(matchup, 0) + 1
                                )

            # `add-reward-profiles` Group 10: fold this game's
            # reward-breakdown + boss-arrival stats into the per-component,
            # per-profile, per-archetype × component accumulators. All
            # cumulative across eval cycles; reset only on callback
            # reconstruction (matches the _archetype_wins lifecycle).
            if game_breakdown:
                for comp_name, total in game_breakdown.items():
                    self._component_totals[comp_name] = (
                        self._component_totals.get(comp_name, 0.0) + total
                    )
                    self._component_games[comp_name] = (
                        self._component_games.get(comp_name, 0) + 1
                    )
                    if opponent_archetype:
                        key = (opponent_archetype, comp_name)
                        self._archetype_component_totals[key] = (
                            self._archetype_component_totals.get(key, 0.0) + total
                        )
                    if agent_archetype:
                        key = (agent_archetype, comp_name)
                        self._agent_archetype_component_totals[key] = (
                            self._agent_archetype_component_totals.get(key, 0.0) + total
                        )
                if game_profile_name:
                    self._profile_games[game_profile_name] = (
                        self._profile_games.get(game_profile_name, 0) + 1
                    )
                    game_total = sum(game_breakdown.values())
                    self._profile_reward_totals[game_profile_name] = (
                        self._profile_reward_totals.get(game_profile_name, 0.0)
                        + game_total
                    )
                    for comp_name, total in game_breakdown.items():
                        key = (game_profile_name, comp_name)
                        self._profile_component_totals[key] = (
                            self._profile_component_totals.get(key, 0.0) + total
                        )
                    self._profile_clamp_steps[game_profile_name] = (
                        self._profile_clamp_steps.get(game_profile_name, 0)
                        + game_clamp_steps
                    )
                    self._profile_total_steps[game_profile_name] = (
                        self._profile_total_steps.get(game_profile_name, 0)
                        + game_total_steps
                    )

            # add-gameplay-reward-config per-game hooks:
            # 1. winning_turn — accumulate turn_count at terminal for
            #    agent-won games (winner_id == 1).
            # 2. digivolve_driven_attacks — always accumulate per-game
            #    count regardless of outcome.
            self._window_total_digivolve_driven_attacks += game_digivolve_driven_attacks
            if won and not is_draw:
                try:
                    # Read turn_count from the final rl_state. In BO3 mode
                    # the last game's terminal turn_count is the one we
                    # captured; in single mode it's the only game.
                    if eval_env is not None:
                        turn_at_terminal = int(
                            _unwrap_to_digimon_env(eval_env)
                            ._rl_state()
                            .get("turn_count", 0)
                        )
                        if turn_at_terminal > 0:
                            self._window_total_winning_turn += float(turn_at_terminal)
                            self._window_total_winning_games += 1
                except Exception:
                    pass

            # Boss-arrival per-game counts (Group 10 task 10.6). Fold
            # into both axis dicts + the window-aggregate counters.
            if game_boss_cards:
                self._window_total_digivolves_into_boss += game_digivolves_into_boss
                self._window_total_hardcasts_of_boss += game_hardcasts_of_boss
                discipline_denom_game = (
                    game_digivolves_into_boss + game_hardcasts_of_boss
                )
                self._window_total_discipline_num += game_digivolves_into_boss
                self._window_total_discipline_denom += discipline_denom_game
                if opponent_archetype:
                    self._archetype_digivolves_into_boss[opponent_archetype] = (
                        self._archetype_digivolves_into_boss.get(opponent_archetype, 0)
                        + game_digivolves_into_boss
                    )
                    self._archetype_digivolves_into_boss_dna[opponent_archetype] = (
                        self._archetype_digivolves_into_boss_dna.get(opponent_archetype, 0)
                        + game_digivolves_into_boss_dna
                    )
                    self._archetype_hardcasts_of_boss[opponent_archetype] = (
                        self._archetype_hardcasts_of_boss.get(opponent_archetype, 0)
                        + game_hardcasts_of_boss
                    )
                    self._archetype_hardcasts_of_boss_full_cost[opponent_archetype] = (
                        self._archetype_hardcasts_of_boss_full_cost.get(opponent_archetype, 0)
                        + game_hardcasts_of_boss_full_cost
                    )
                if agent_archetype:
                    self._agent_archetype_digivolves_into_boss[agent_archetype] = (
                        self._agent_archetype_digivolves_into_boss.get(agent_archetype, 0)
                        + game_digivolves_into_boss
                    )
                    self._agent_archetype_digivolves_into_boss_dna[agent_archetype] = (
                        self._agent_archetype_digivolves_into_boss_dna.get(agent_archetype, 0)
                        + game_digivolves_into_boss_dna
                    )
                    self._agent_archetype_hardcasts_of_boss[agent_archetype] = (
                        self._agent_archetype_hardcasts_of_boss.get(agent_archetype, 0)
                        + game_hardcasts_of_boss
                    )
                    self._agent_archetype_hardcasts_of_boss_full_cost[agent_archetype] = (
                        self._agent_archetype_hardcasts_of_boss_full_cost.get(agent_archetype, 0)
                        + game_hardcasts_of_boss_full_cost
                    )

        win_rate = wins / self.n_eval_episodes
        mean_reward = total_reward / self.n_eval_episodes
        mean_length = total_steps / self.n_eval_episodes

        draw_rate = draws / self.n_eval_episodes
        mean_terminal_score = total_terminal_score / self.n_eval_episodes
        mean_dense_reward = total_dense_reward / self.n_eval_episodes
        mean_digivolves = total_digivolves / self.n_eval_episodes
        mean_dna_digivolves = total_dna_digivolves / self.n_eval_episodes
        mean_opp_digivolves = total_opponent_digivolves / self.n_eval_episodes
        mean_opp_dna_digivolves = total_opponent_dna_digivolves / self.n_eval_episodes

        self.last_win_rate = win_rate
        self.last_mean_reward = mean_reward
        self.last_draw_rate = draw_rate
        self.last_mean_eval_terminal_score = mean_terminal_score
        self.last_mean_eval_dense_reward = mean_dense_reward
        self.last_mean_eval_episode_length = mean_length
        self.last_mean_eval_digivolves_per_game = mean_digivolves
        self.last_mean_eval_dna_digivolves_per_game = mean_dna_digivolves
        self.last_mean_eval_opponent_digivolves_per_game = mean_opp_digivolves
        self.last_mean_eval_opponent_dna_digivolves_per_game = mean_opp_dna_digivolves

        self.logger.record("pilot/win_rate", win_rate)
        self.logger.record("pilot/draw_rate", draw_rate)
        self.logger.record("pilot/mean_eval_reward", mean_reward)
        self.logger.record("pilot/mean_eval_terminal_score", mean_terminal_score)
        self.logger.record("pilot/mean_eval_dense_reward", mean_dense_reward)
        self.logger.record("pilot/mean_eval_episode_length", mean_length)
        self.logger.record("pilot/mean_eval_digivolves_per_game", mean_digivolves)
        self.logger.record("pilot/mean_eval_dna_digivolves_per_game", mean_dna_digivolves)
        self.logger.record(
            "pilot/mean_eval_opponent_digivolves_per_game", mean_opp_digivolves
        )
        self.logger.record(
            "pilot/mean_eval_opponent_dna_digivolves_per_game",
            mean_opp_dna_digivolves,
        )
        self.logger.record("pilot/games_played", self.games_played)

        # ─── add-reward-profiles Group 10 telemetry ──────────────────────
        # Tier 1: per-component global. One scalar per component that
        # appeared in any eval game since callback construction.
        for comp_name, total in self._component_totals.items():
            games = self._component_games.get(comp_name, 0)
            if games > 0:
                self.logger.record(
                    f"pilot/reward/{comp_name}/mean_per_game",
                    total / games,
                )
        # Tier 2: per-profile aggregate (mean reward + per-component share).
        for prof_name, prof_total in self._profile_reward_totals.items():
            games = self._profile_games.get(prof_name, 0)
            if games == 0:
                continue
            mean_prof_reward = prof_total / games
            self.logger.record(
                f"pilot/profile/{prof_name}/mean_reward", mean_prof_reward,
            )
            # Component share — fractional contribution to this profile's
            # mean reward. Emit only when the profile's denominator is
            # non-zero to avoid divide-by-zero on draws.
            if prof_total != 0:
                for (p, comp), comp_total in self._profile_component_totals.items():
                    if p != prof_name:
                        continue
                    self.logger.record(
                        f"pilot/profile/{prof_name}/share_{comp}",
                        comp_total / prof_total,
                    )
            # clamp_share — fraction of steps under this profile where
            # the per-profile budget clamped at least one component.
            prof_steps = self._profile_total_steps.get(prof_name, 0)
            if prof_steps > 0:
                self.logger.record(
                    f"pilot/profile/{prof_name}/clamp_share",
                    self._profile_clamp_steps.get(prof_name, 0) / prof_steps,
                )
        # Per-window boss-arrival aggregates.
        n_episodes = max(1, self.n_eval_episodes)
        self.logger.record(
            "pilot/mean_eval_digivolves_into_boss_per_game",
            self._window_total_digivolves_into_boss / n_episodes,
        )
        self.logger.record(
            "pilot/mean_eval_hardcasts_of_boss_per_game",
            self._window_total_hardcasts_of_boss / n_episodes,
        )
        if self._window_total_discipline_denom > 0:
            self.logger.record(
                "pilot/mean_eval_digivolve_discipline",
                self._window_total_discipline_num / self._window_total_discipline_denom,
            )

        # ─── add-gameplay-reward-config telemetry ────────────────────────
        # `mean_eval_winning_turn` is emitted only when wins occurred —
        # absent (NOT zero) when no agent-won games happened in the
        # window. Operators see this as a missing point on the curve
        # rather than a misleading 0.
        if self._window_total_winning_games > 0:
            self.logger.record(
                "pilot/mean_eval_winning_turn",
                self._window_total_winning_turn / self._window_total_winning_games,
            )
        # `mean_eval_digivolve_driven_attacks` is always emitted — zero
        # is meaningful here ("the agent never landed a Lv5+ attack").
        self.logger.record(
            "pilot/mean_eval_digivolve_driven_attacks",
            self._window_total_digivolve_driven_attacks / n_episodes,
        )

        # ─── BO3 match-tier metrics ──────────────────────────────────────
        # Only emitted when at least one eval episode came from a MatchEnv-
        # wrapped chain (i.e., `--match-format bo3`). In `single` mode these
        # counters stay at zero so the spec's "single-mode skips match
        # metrics" requirement is satisfied implicitly.
        if self._match_played > 0:
            match_played = self._match_played
            self.logger.record(
                "pilot/match_win_rate",
                self._match_wins / match_played,
            )
            self.logger.record(
                "pilot/match_sweep_rate",
                self._match_sweeps / max(1, self._match_wins),
            )
            self.logger.record(
                "pilot/match_swept_rate",
                self._match_swept / max(1, match_played - self._match_wins),
            )
            self.logger.record(
                "pilot/match_total_steps_mean",
                self._match_total_steps / match_played,
            )
            self.logger.record(
                "pilot/games_per_match_mean",
                self._match_total_games / max(1, match_played),
            )
            # Concede metrics — total fires per match (since one match
            # can produce up to 2 conceded games in the agent's slots).
            self.logger.record(
                "pilot/concede_rate",
                self._concede_total / max(1, self._match_total_games),
            )
            self.logger.record(
                "pilot/concede_lead_rate",
                self._concede_when_lead / max(1, self._concede_total),
            )
            self.logger.record(
                "pilot/concede_tied_rate",
                self._concede_when_tied / max(1, self._concede_total),
            )
            self.logger.record(
                "pilot/concede_down_rate",
                self._concede_when_down / max(1, self._concede_total),
            )
            self.logger.record(
                "pilot/concede_correct_rate",
                self._concede_correct / max(1, self._concede_total),
            )
            # Play-order picks
            if self._play_order_picks > 0:
                self.logger.record(
                    "pilot/play_first_rate",
                    self._play_first_count / self._play_order_picks,
                )
                if self._play_first_count > 0:
                    self.logger.record(
                        "pilot/play_order_first_winrate",
                        self._play_first_match_wins / self._play_first_count,
                    )

        # Per-archetype matchup tracking. Populated by GeneralistDeckPoolWrapper
        # (deck1_archetype + opponent_archetype) and PoolOpponentWrapper
        # (opponent_archetype only). Logged as TB scalars so trajectory tooling
        # can surface frontrunner / outlier matchups. Cumulative across all
        # evals so far — divide wins by games to get the running win rate.
        #
        # Three axes:
        #   pilot/archetype/<opp>/...                  — agent's win% vs this opp archetype
        #   pilot/agent_archetype/<agent>/...          — agent's win% piloting this archetype
        #   pilot/matchup/<agent>_vs_<opp>/...         — full N×N matchup grid
        def _sanitize(s: str) -> str:
            # TB tag-name escape: '/' delimits tag components in TB UI,
            # ' ' / parens look noisy in scalar plots.
            return s.replace("/", "_").replace(" ", "_").replace("(", "").replace(")", "")

        for arch_name in sorted(self._archetype_games.keys()):
            games = self._archetype_games[arch_name]
            if games <= 0:
                continue
            wins = self._archetype_wins.get(arch_name, 0)
            draws = self._archetype_draws.get(arch_name, 0)
            safe = _sanitize(arch_name)
            self.logger.record(f"pilot/archetype/{safe}/win_rate", wins / games)
            self.logger.record(f"pilot/archetype/{safe}/draw_rate", draws / games)
            self.logger.record(f"pilot/archetype/{safe}/games", float(games))
            # Opponent-side digivolve rates — how often THIS opponent archetype
            # digivolves on average in games against the agent. Surfaced under
            # the existing pilot/archetype/<opp>/... namespace so dashboards
            # group with the existing win/draw scalars.
            opp_digi = self._archetype_opponent_digivolves.get(arch_name, 0)
            opp_dna = self._archetype_opponent_dna_digivolves.get(arch_name, 0)
            self.logger.record(
                f"pilot/archetype/{safe}/opponent_digivolves_per_game",
                opp_digi / games,
            )
            self.logger.record(
                f"pilot/archetype/{safe}/opponent_dna_digivolves_per_game",
                opp_dna / games,
            )

        for arch_name in sorted(self._agent_archetype_games.keys()):
            games = self._agent_archetype_games[arch_name]
            if games <= 0:
                continue
            wins = self._agent_archetype_wins.get(arch_name, 0)
            draws = self._agent_archetype_draws.get(arch_name, 0)
            safe = _sanitize(arch_name)
            self.logger.record(f"pilot/agent_archetype/{safe}/win_rate", wins / games)
            self.logger.record(f"pilot/agent_archetype/{safe}/draw_rate", draws / games)
            self.logger.record(f"pilot/agent_archetype/{safe}/games", float(games))
            # Agent-side digivolve rates — how often the AGENT digivolves when
            # piloting this archetype. Sibling to win_rate above.
            agent_digi = self._agent_archetype_digivolves.get(arch_name, 0)
            agent_dna = self._agent_archetype_dna_digivolves.get(arch_name, 0)
            self.logger.record(
                f"pilot/agent_archetype/{safe}/digivolves_per_game",
                agent_digi / games,
            )
            self.logger.record(
                f"pilot/agent_archetype/{safe}/dna_digivolves_per_game",
                agent_dna / games,
            )

        for matchup in sorted(self._matchup_games.keys()):
            games = self._matchup_games[matchup]
            if games <= 0:
                continue
            wins = self._matchup_wins.get(matchup, 0)
            draws = self._matchup_draws.get(matchup, 0)
            agent_arch, opp_arch = matchup
            tag = f"{_sanitize(agent_arch)}_vs_{_sanitize(opp_arch)}"
            self.logger.record(f"pilot/matchup/{tag}/win_rate", wins / games)
            self.logger.record(f"pilot/matchup/{tag}/draw_rate", draws / games)
            self.logger.record(f"pilot/matchup/{tag}/games", float(games))

        # Per-matchup BO3 scalars (only populated when MatchEnv was active).
        for matchup in sorted(self._matchup_match_games.keys()):
            games = self._matchup_match_games[matchup]
            if games <= 0:
                continue
            match_wins = self._matchup_match_wins.get(matchup, 0)
            sweeps = self._matchup_match_sweeps.get(matchup, 0)
            agent_arch, opp_arch = matchup
            tag = f"{_sanitize(agent_arch)}_vs_{_sanitize(opp_arch)}"
            self.logger.record(f"pilot/matchup/{tag}/match_win_rate", match_wins / games)
            self.logger.record(
                f"pilot/matchup/{tag}/sweep_rate",
                sweeps / max(1, match_wins),
            )

        # Matchup-grid sidecar JSON for the training MCP / downstream
        # tooling. Written only in BO3 mode with at least one matchup
        # observed; the bo3-match-training spec defines this schema.
        if self._match_played > 0 and self._matchup_match_games:
            try:
                tb_log_dir = getattr(self.logger, "dir", None) or getattr(self.model, "tensorboard_log", None)
                if tb_log_dir is not None:
                    out_dir = Path(tb_log_dir).parent if Path(tb_log_dir).is_file() else Path(tb_log_dir)
                    out_dir.mkdir(parents=True, exist_ok=True)
                    grid_path = out_dir / f"matchup_grid_{int(self.num_timesteps)}.json"
                    grid: Dict[str, Dict[str, Dict[str, int]]] = {}
                    for (agent_arch, opp_arch), games in self._matchup_match_games.items():
                        bucket = grid.setdefault(agent_arch, {})
                        match_wins = self._matchup_match_wins.get((agent_arch, opp_arch), 0)
                        sweeps = self._matchup_match_sweeps.get((agent_arch, opp_arch), 0)
                        total_games_in_matchup = (
                            self._matchup_games.get((agent_arch, opp_arch), 0)
                        )
                        bucket[opp_arch] = {
                            "matches": int(games),
                            "match_wins": int(match_wins),
                            "sweeps": int(sweeps),
                            "total_games": int(total_games_in_matchup),
                        }
                    grid_path.write_text(json.dumps(grid, indent=2, sort_keys=True))
            except Exception:
                # Sidecar write is best-effort; don't break the eval pass.
                pass

        if self.eval_suite is not None:
            suite_states = {}

            def _agent_fn(env: DigimonEnv) -> int:
                mask = env.action_mask()
                obs = env.runner.get_board_tensor(1)
                key = id(env)
                episode_start = key not in suite_states or env._step_count == 0
                action, state = self.model.predict(
                    obs,
                    state=suite_states.get(key),
                    episode_start=np.array([episode_start]),
                    action_masks=mask,
                    deterministic=True,
                )
                suite_states[key] = state
                return int(action)

            suite_result = self.eval_suite.run(agent_fn=_agent_fn)
            self._last_eval_suite_results = {
                "overall_win_rate": suite_result.overall_win_rate,
                "suite_path": self.eval_suite_path,
                "cells": {
                    name: {
                        "games_played": cell.games_played,
                        "wins": cell.wins,
                        "losses": cell.losses,
                        "draws": cell.draws,
                        "win_rate": cell.win_rate,
                    }
                    for name, cell in suite_result.cell_results.items()
                },
            }
            self.logger.record(
                "eval_suite/overall_win_rate",
                suite_result.overall_win_rate,
            )
            for name, cell in suite_result.cell_results.items():
                self.logger.record(f"eval_suite/{name}/win_rate", cell.win_rate)

        if self.verbose:
            print(
                f"  [Eval @ {self.num_timesteps} steps] "
                f"Win rate: {win_rate:.1%} | "
                f"Mean reward: {mean_reward:.3f} | "
                f"Games played: {self.games_played}"
            )

        if self._eval_sidecar_path is not None:
            row: Dict[str, object] = {
                "step": int(self.num_timesteps),
                "wall_time": time.time(),
                "win_rate": win_rate,
                "mean_reward": mean_reward,
                "draw_rate": draw_rate,
                "mean_terminal_score": mean_terminal_score,
                "mean_dense_reward": mean_dense_reward,
                "mean_eval_episode_length": mean_length,
                "games_played": self.games_played,
                # Digivolve activity per eval window. Fired unconditionally
                # (observational, not gated on digivolve_shaping) so the
                # sidecar schema is stable across shaped/unshaped runs.
                "mean_eval_digivolves_per_game": float(
                    getattr(self, "last_mean_eval_digivolves_per_game", 0.0)
                ),
                "mean_eval_dna_digivolves_per_game": float(
                    getattr(self, "last_mean_eval_dna_digivolves_per_game", 0.0)
                ),
                "mean_eval_opponent_digivolves_per_game": float(
                    getattr(
                        self, "last_mean_eval_opponent_digivolves_per_game", 0.0
                    )
                ),
                "mean_eval_opponent_dna_digivolves_per_game": float(
                    getattr(
                        self,
                        "last_mean_eval_opponent_dna_digivolves_per_game",
                        0.0,
                    )
                ),
            }
            if self._archetype_games:
                # Per-opponent-archetype cumulative tallies. `digivolves` /
                # `dna_digivolves` are the AGENT's counts when facing this
                # opponent (sourced from p1_*). `opponent_*` are this opp's
                # counts in those games (sourced from p2_*). Asymmetry is
                # intentional — see openspec/changes/digivolve-eval-telemetry/
                # design.md Decision 5.
                row["by_archetype"] = {
                    name: {
                        "wins": self._archetype_wins.get(name, 0),
                        "draws": self._archetype_draws.get(name, 0),
                        "games": games,
                        "win_rate": self._archetype_wins.get(name, 0) / max(1, games),
                        "digivolves": self._archetype_agent_digivolves.get(name, 0),
                        "dna_digivolves": self._archetype_agent_dna_digivolves.get(
                            name, 0
                        ),
                        "opponent_digivolves": self._archetype_opponent_digivolves.get(
                            name, 0
                        ),
                        "opponent_dna_digivolves": self._archetype_opponent_dna_digivolves.get(
                            name, 0
                        ),
                        # `add-reward-profiles` Group 10 task 10.5:
                        # per-(opp_arch × component) mean contribution
                        # per game. Only includes components that
                        # actually contributed to games vs this opp.
                        "component_means": {
                            comp: total / max(1, games)
                            for (a, comp), total in self._archetype_component_totals.items()
                            if a == name
                        },
                        # Group 10 task 10.6: per-(opp_arch) boss-arrival
                        # counts. Always present (even when 0) so the
                        # schema is stable across legacy + profile runs.
                        "digivolves_into_boss": int(
                            self._archetype_digivolves_into_boss.get(name, 0)
                        ),
                        "digivolves_into_boss_dna": int(
                            self._archetype_digivolves_into_boss_dna.get(name, 0)
                        ),
                        "hardcasts_of_boss": int(
                            self._archetype_hardcasts_of_boss.get(name, 0)
                        ),
                        "hardcasts_of_boss_full_cost": int(
                            self._archetype_hardcasts_of_boss_full_cost.get(name, 0)
                        ),
                    }
                    for name, games in self._archetype_games.items()
                }
            # Group 10 task 10.5: top-level by_agent_archetype map.
            # Mirrors by_archetype's shape but keyed on AGENT archetype
            # (generalist mode only — absent when no agent_archetype
            # was seen).
            if self._agent_archetype_games:
                row["by_agent_archetype"] = {
                    name: {
                        "games": games,
                        "wins": self._agent_archetype_wins.get(name, 0),
                        "draws": self._agent_archetype_draws.get(name, 0),
                        "win_rate": self._agent_archetype_wins.get(name, 0) / max(1, games),
                        "digivolves": self._agent_archetype_digivolves.get(name, 0),
                        "dna_digivolves": self._agent_archetype_dna_digivolves.get(name, 0),
                        "component_means": {
                            comp: total / max(1, games)
                            for (a, comp), total in self._agent_archetype_component_totals.items()
                            if a == name
                        },
                        "digivolves_into_boss": int(
                            self._agent_archetype_digivolves_into_boss.get(name, 0)
                        ),
                        "digivolves_into_boss_dna": int(
                            self._agent_archetype_digivolves_into_boss_dna.get(name, 0)
                        ),
                        "hardcasts_of_boss": int(
                            self._agent_archetype_hardcasts_of_boss.get(name, 0)
                        ),
                        "hardcasts_of_boss_full_cost": int(
                            self._agent_archetype_hardcasts_of_boss_full_cost.get(name, 0)
                        ),
                    }
                    for name, games in self._agent_archetype_games.items()
                }
            # Group 10 task 10.6 + 10.8: top-level window-mean boss-arrival
            # columns. Always emitted (zero on legacy/_default games).
            n_eval = max(1, self.n_eval_episodes)
            row["mean_eval_digivolves_into_boss_per_game"] = (
                self._window_total_digivolves_into_boss / n_eval
            )
            row["mean_eval_hardcasts_of_boss_per_game"] = (
                self._window_total_hardcasts_of_boss / n_eval
            )
            row["mean_eval_digivolve_discipline"] = (
                self._window_total_discipline_num / self._window_total_discipline_denom
                if self._window_total_discipline_denom > 0
                else None
            )
            self._eval_sidecar_path.parent.mkdir(parents=True, exist_ok=True)
            with open(self._eval_sidecar_path, "a", encoding="utf-8") as fh:
                fh.write(json.dumps(row, separators=(",", ":")) + "\n")


class PeriodicCheckpointCallback(BaseCallback):
    """Save model checkpoints at fixed env-step intervals with rotation."""

    def __init__(
        self,
        save_freq: int,
        save_dir: Path,
        run_name: str,
        keep_last: int = 3,
        verbose: int = 0,
    ):
        super().__init__(verbose)
        self.save_freq = save_freq
        self.save_dir = Path(save_dir)
        self.run_name = run_name
        self.keep_last = keep_last
        self._last_save = 0
        self.saved_at: list[dict[str, str | int]] = []

    def _on_step(self) -> bool:
        if self.save_freq <= 0:
            return True
        if self.num_timesteps - self._last_save < self.save_freq:
            return True
        self._last_save = self.num_timesteps
        ckpt_dir = self.save_dir / self.run_name / "checkpoints"
        ckpt_dir.mkdir(parents=True, exist_ok=True)
        path = ckpt_dir / f"step_{self.num_timesteps:09d}.zip"
        self.model.save(str(path))
        self.saved_at.append(
            {"step": self.num_timesteps, "path": str(path), "saved_at": datetime.now().isoformat()}
        )
        checkpoints = sorted(ckpt_dir.glob("step_*.zip"))
        for old in checkpoints[: -self.keep_last]:
            old.unlink(missing_ok=True)
        return True


class ActionValidityCallback(BaseCallback):
    """Track how often sampled training actions are legal under the mask."""

    def __init__(self, verbose: int = 0):
        super().__init__(verbose)
        self.valid_count = 0
        self.total_count = 0

    def _on_step(self) -> bool:
        infos = self.locals.get("infos", [])
        actions = self.locals.get("actions", [])
        masks = self.locals.get("action_masks")
        if masks is not None:
            mask_iter = masks
        else:
            mask_iter = [info.get("action_mask") for info in infos]
        for mask, action in zip(mask_iter, actions):
            if mask is None:
                continue
            action_id = int(np.asarray(action).item())
            self.total_count += 1
            if mask[action_id] > 0:
                self.valid_count += 1
        if self.total_count and self.total_count % 1000 < max(1, len(actions)):
            self.logger.record(
                "action_validity/rate",
                self.valid_count / self.total_count,
            )
        return True


# ─── Training ────────────────────────────────────────────────────────

def make_env(opponent: str = "greedy",
             deck1: Optional[List[str]] = None,
             deck2: Optional[List[str]] = None,
             gauntlet: Optional[MetaGauntlet] = None,
             bounty_threshold: float = 0.15,
             bounty_bonus: float = 0.5,
             deck_pool_variants: Optional[List[List[str]]] = None,
             deck_pool_egg: Optional[List[str]] = None,
             deck_pool_mode: str = "eager",
             deck_pool_generate_fn: Optional[Callable] = None,
             deck_pool_generate_kwargs: Optional[Dict] = None,
             deck_pool_seed: Optional[int] = None,
             deck_pool_hybrid_max: int = 10,
             generalist_deck_pool: Optional[GeneralistDeckPool] = None,
             generalist_opponent_pool: Optional[GeneralistDeckPool] = None,
             curriculum_seed: Optional[int] = None,
             tensor_profile: str = "standard_lite_v2",
             recording_writer: Optional[TrainingGameRecorder] = None,
             recording_source: str = "train",
             recording_env_index: int = 0,
             mulligan_log_cfg: Optional[_MulliganLogConfig] = None,
             digivolve_shaping: bool = False,
             digivolve_reward: float = 0.1,
             dna_digivolve_bonus: float = 3.9,
             match_format: str = "single",
             match_env_seed: Optional[int] = None,
             reward_profile_factory: Optional[Callable] = None,
             league_entries: Optional[List] = None,
             league_sampling_mode: str = "pfsp",
             auto_advance_forced: bool = False,
             studio_puzzles: Optional[List] = None,
             puzzle_prob: float = 0.15,
             puzzle_permute: bool = True) -> gymnasium.Env:
    """Create a wrapped DigimonEnv for single-agent RL training.

    Args:
        opponent: Opponent policy name ("greedy" or "random"). "self-play"
                  is retired and raises (see SELF_PLAY_RETIRED_MSG); use
                  opponent="pool" with a champion-derived manifest instead.
        deck1: Player 1 deck (card IDs). Defaults to ST1 starter.
        deck2: Player 2 deck (card IDs). Defaults to ST1 starter.
        gauntlet: MetaGauntlet instance for opponent sampling. When provided,
                  opponent decks are sampled per-episode from the deck library.
        bounty_threshold: Threat index above which bounty bonus applies.
        bounty_bonus: Bonus reward for beating high-TI opponents.
        deck_pool_variants: Pre-generated deck variants for DeckPoolWrapper.
                            When provided (non-empty), wraps env in DeckPoolWrapper.
        deck_pool_egg: Egg deck for DeckPoolWrapper (reserved for future use).
        deck_pool_mode: Generation mode for DeckPoolWrapper ("eager" or "hybrid").
        deck_pool_generate_fn: On-the-fly variant generation function (hybrid mode).
        deck_pool_generate_kwargs: Keyword arguments for generate_fn.
        deck_pool_seed: RNG seed for DeckPoolWrapper reproducibility.
        deck_pool_hybrid_max: Max dynamic variants in hybrid mode (default: 10).
        generalist_deck_pool: Eligible deck pool for generalist pretraining.
        curriculum_seed: RNG seed for generalist deck-pair sampling.
        tensor_profile: Observation tensor profile passed to DigimonEnv.

    Returns:
        ActionMasker-wrapped environment ready for MaskablePPO.

    Wrapper chain:
        DigimonEnv -> OpponentWrapper -> DeckPoolWrapper -> GauntletWrapper -> ActionMasker
    """
    if generalist_deck_pool is not None and gauntlet is not None:
        raise ValueError("--generalist cannot be combined with --gauntlet")
    if generalist_deck_pool is not None and deck_pool_variants:
        raise ValueError("generalist deck sampling cannot be combined with deck_pool_variants")

    record_this_source = (
        recording_writer is not None
        and recording_writer.enabled
        and not (recording_source == "train" and recording_writer.mode == "eval")
    )
    base_env = DigimonEnv(
        deck1=deck1,
        deck2=deck2,
        tensor_profile=tensor_profile,
        record_actions=record_this_source,
        record_tensors=record_this_source and recording_writer.record_tensors,
        digivolve_shaping=digivolve_shaping,
        digivolve_reward=digivolve_reward,
        dna_digivolve_bonus=dna_digivolve_bonus,
    )
    # `add-reward-profiles` Group 8: insert RewardProfileWrapper between
    # DigimonEnv and OpponentWrapper when a profile factory is supplied.
    # Identity factory no-ops; real factory flips DigimonEnv's
    # `emit_reward_occurrences=True` and `legacy_reward=False` flags.
    if reward_profile_factory is not None:
        base_env = reward_profile_factory(base_env)

    if opponent == "self-play":
        raise ValueError(SELF_PLAY_RETIRED_MSG)
    # Deck-specialist league: the opponent is a settable controller whose policy
    # the LeaguePoolWrapper (applied below, outside MatchEnv) repoints per match
    # from the same entry that sets deck2 — coupled (policy, deck) sampling.
    league_controller = None
    if opponent == "league":
        if not league_entries:
            raise ValueError("opponent='league' requires league_entries")
        from digimon_gym.agents.league_opponent import LeagueOpponentController
        league_controller = LeagueOpponentController()
        opponent_fn = league_controller
    else:
        opponent_policies = {
            "greedy": greedy_policy,
            "random": random_policy,
        }
        try:
            opponent_fn = opponent_policies[opponent]
        except KeyError:
            valid_opponents = list(opponent_policies.keys()) + ["pool", "league"]
            raise ValueError(
                f"Unknown opponent {opponent!r}. "
                f"Expected one of {valid_opponents}."
            )
    env = OpponentWrapper(base_env, opponent_fn=opponent_fn)
    if auto_advance_forced:
        env = AutoAdvanceForcedWrapper(env)

    # BO3 match wrapper sits between OpponentWrapper and any deck-pool
    # wrappers so each deck-pool reset corresponds to a MATCH (not a
    # single game). See `add-bo3-match-training/design.md` §D5.
    if match_format == "bo3":
        from digimon_gym.agents.match_env import MatchEnv
        env = MatchEnv(env, seed=match_env_seed)

    # Deck pool wrapper for agent deck variation
    if deck_pool_variants and len(deck_pool_variants) > 0:
        from digimon_gym.agents.deck_pool import DeckPoolWrapper
        env = DeckPoolWrapper(
            env,
            variants=deck_pool_variants,
            egg_deck=deck_pool_egg,
            generation_mode=deck_pool_mode,
            generate_fn=deck_pool_generate_fn,
            generate_kwargs=deck_pool_generate_kwargs or {},
            hybrid_max_dynamic=deck_pool_hybrid_max,
            seed=deck_pool_seed,
        )

    if generalist_deck_pool is not None:
        env = GeneralistDeckPoolWrapper(
            env,
            deck_pool=generalist_deck_pool,
            seed=curriculum_seed,
            opponent_pool=generalist_opponent_pool,
        )

    # League pool wrapper: samples a coupled (policy, deck) opponent per match.
    # Outside MatchEnv (above) so one sample spans a BO3 match.
    if league_controller is not None:
        from digimon_gym.agents.league_opponent import LeaguePoolWrapper
        player_deck = deck1 if deck1 else base_env._deck1
        env = LeaguePoolWrapper(
            env,
            entries=league_entries,
            player_deck=player_deck,
            controller=league_controller,
            policy_loader=_league_policy_loader,
            sampling_mode=league_sampling_mode,
            seed=curriculum_seed,
        )

    # Gauntlet wrapper for meta-weighted opponent sampling
    if gauntlet is not None and gauntlet.deck_count > 0:
        player_deck = deck1 if deck1 else base_env._deck1
        env = GauntletWrapper(
            env, gauntlet,
            player_deck=player_deck,
            bounty_threshold=bounty_threshold,
            bounty_bonus=bounty_bonus,
        )

    if studio_puzzles:
        from digimon_gym.agents.studio_puzzles import PuzzleResetWrapper
        env = PuzzleResetWrapper(
            env,
            studio_puzzles,
            puzzle_prob=puzzle_prob,
            permute=puzzle_permute,
            adaptive=True,
            seed=curriculum_seed if curriculum_seed is not None else match_env_seed,
        )

    # Always insert TrainingRecordingWrapper — it is the panic safety
    # rail that converts PyO3 engine panics into synthetic terminal
    # steps so training survives unexpected engine crashes. Recording is
    # a separate concern handled inside the wrapper via
    # `recording_writer.should_record(...)`; when the recorder is
    # disabled (mode="off") the wrapper is a pure panic-catch with no
    # artifact writes.
    env = TrainingRecordingWrapper(
        env,
        recording_writer,
        source=recording_source,
        env_index=recording_env_index,
    )

    if mulligan_log_cfg is not None and mulligan_log_cfg.enabled:
        writer = MulliganLogWriter(
            output_dir=mulligan_log_cfg.output_dir,
            env_index=recording_env_index,
            enabled=mulligan_log_cfg.enabled,
            run_metadata=mulligan_log_cfg.run_metadata,
        )
        env = MulliganLogWrapper(
            env,
            writer=writer,
            source=recording_source,
            env_index=recording_env_index,
        )

    def mask_fn(env):
        return _unwrap_to_digimon_env(env).action_mask()

    return ActionMasker(env, mask_fn)


def make_vec_env(
    cfg: TrainingConfig,
    opponent_fn: Optional[Callable[[DigimonEnv], int]] = None,
    deck1: Optional[List[str]] = None,
    deck2: Optional[List[str]] = None,
    generalist_deck_pool: Optional[GeneralistDeckPool] = None,
    generalist_opponent_pool: Optional[GeneralistDeckPool] = None,
    curriculum_seed: Optional[int] = None,
    recording_writer: Optional[TrainingGameRecorder] = None,
    mulligan_log_cfg: Optional[_MulliganLogConfig] = None,
    reward_profile_factory: Optional[Callable] = None,
    league_entries: Optional[List] = None,
    league_sampling_mode: str = "pfsp",
    studio_puzzles: Optional[List] = None,
    puzzle_prob: float = 0.15,
    puzzle_permute: bool = True,
):
    """Build ActionMasker-wrapped vector environments from TrainingConfig.

    For ``league_entries`` (deck-specialist league), each env builds its own
    ``LeagueOpponentController`` + ``LeaguePoolWrapper`` inside ``_init`` (so the
    coupling is per-worker and spawn-safe); ``opponent_fn`` is then ignored.
    """

    def _factory(rank: int):
        def _init():
            record_this_source = (
                recording_writer is not None
                and recording_writer.enabled
                and recording_writer.mode != "eval"
            )
            base_env = DigimonEnv(
                deck1=deck1,
                deck2=deck2,
                tensor_profile=cfg.tensor_profile,
                record_actions=record_this_source,
                record_tensors=record_this_source and recording_writer.record_tensors,
                digivolve_shaping=cfg.digivolve_shaping,
                digivolve_reward=cfg.digivolve_reward,
                dna_digivolve_bonus=cfg.dna_digivolve_bonus,
            )
            # `add-reward-profiles` Group 8: wrap before OpponentWrapper.
            if reward_profile_factory is not None:
                base_env = reward_profile_factory(base_env)
            # Deck-specialist league: per-worker controller, repointed per match
            # by the LeaguePoolWrapper applied below (outside MatchEnv).
            league_controller = None
            if league_entries:
                from digimon_gym.agents.league_opponent import LeagueOpponentController
                league_controller = LeagueOpponentController()
                opp_fn = league_controller
            else:
                opp_fn = opponent_fn
            wrapped = OpponentWrapper(base_env, opponent_fn=opp_fn)
            if getattr(cfg, "auto_advance_forced", False):
                wrapped = AutoAdvanceForcedWrapper(wrapped)
            # BO3 match wrapper between OpponentWrapper and deck-pool wrappers.
            if cfg.match_format == "bo3":
                from digimon_gym.agents.match_env import MatchEnv
                match_seed = None if cfg.seed is None else cfg.seed + rank
                wrapped = MatchEnv(wrapped, seed=match_seed)
            if league_controller is not None:
                from digimon_gym.agents.league_opponent import LeaguePoolWrapper
                player_deck = deck1 if deck1 else base_env._deck1
                league_seed = None if curriculum_seed is None else curriculum_seed + rank
                wrapped = LeaguePoolWrapper(
                    wrapped,
                    entries=league_entries,
                    player_deck=player_deck,
                    controller=league_controller,
                    policy_loader=_league_policy_loader,
                    sampling_mode=league_sampling_mode,
                    seed=league_seed,
                )
            if generalist_deck_pool is not None:
                seed = None if curriculum_seed is None else curriculum_seed + rank
                wrapped = GeneralistDeckPoolWrapper(
                    wrapped,
                    deck_pool=generalist_deck_pool,
                    seed=seed,
                    opponent_pool=generalist_opponent_pool,
                )
            if studio_puzzles:
                from digimon_gym.agents.studio_puzzles import PuzzleResetWrapper
                p_seed = None if cfg.seed is None else cfg.seed + rank
                wrapped = PuzzleResetWrapper(
                    wrapped,
                    studio_puzzles,
                    puzzle_prob=puzzle_prob,
                    permute=puzzle_permute,
                    adaptive=True,
                    seed=p_seed,
                )
            # Panic safety rail — see comment in `make_env` above.
            wrapped = TrainingRecordingWrapper(
                wrapped,
                recording_writer,
                source="train",
                env_index=rank,
            )

            if mulligan_log_cfg is not None and mulligan_log_cfg.enabled:
                writer = MulliganLogWriter(
                    output_dir=mulligan_log_cfg.output_dir,
                    env_index=rank,
                    enabled=mulligan_log_cfg.enabled,
                    run_metadata=mulligan_log_cfg.run_metadata,
                )
                wrapped = MulliganLogWrapper(
                    wrapped,
                    writer=writer,
                    source="train",
                    env_index=rank,
                )

            def mask_fn(env):
                return _unwrap_to_digimon_env(env).action_mask()

            env = ActionMasker(wrapped, mask_fn)
            env.reset(seed=cfg.seed + rank)
            return env

        return _init

    factories = [_factory(rank) for rank in range(cfg.n_envs)]
    if cfg.vec_env_backend == "subproc" and cfg.n_envs > 1:
        # Right-size per-worker library threads, ONLY TRANSIENTLY around the spawn.
        #
        # Each spawned worker is a fresh interpreter that otherwise sizes its
        # OMP/MKL/BLAS/rayon pools to os.cpu_count() — N workers x 96 cores = a
        # ~1800-thread storm (load >> cores -> thrash). But pinning workers to 1
        # thread is the OPPOSITE mistake: each worker runs an LSTM opponent forward
        # (torch on CPU) every step, which is thread-hungry, so OMP=1 throttles
        # COLLECTION ~5x (measured: solo 188 -> 35 fps). The right budget is
        # cores // (total concurrent workers) = cpu_count // (n_envs * concurrency):
        # enough threads for fast opponent inference, summing to ~cpu_count overall.
        #
        # A "spawn" worker captures a COPY of os.environ at creation, so set ->
        # spawn -> restore: workers keep the budget (frozen env copy); the learner
        # (this process) is restored so its update isn't throttled (torch reads OMP
        # lazily at op time — a persistent pin would cap the update matmul). The
        # learner's update threads are set by torch.set_num_threads in train()'s
        # _SubprocThreadPhaseCallback.
        # Only cap workers when MULTIPLE specialists share the box (in-pod parallel,
        # DIGIMON_LEAGUE_CONCURRENCY > 1). A SINGLE specialist's workers must stay
        # UNCAPPED — capping them (even to cores/n_envs) throttles the per-step
        # opponent forward and craters fps (measured: solo 188 -> 35). So sequential
        # runs (the default) keep full per-worker threads; only the parallel case
        # pays the cap to avoid the cross-specialist thread storm.
        _concurrency = max(1, int(os.environ.get("DIGIMON_LEAGUE_CONCURRENCY", "1")))
        _thr_vars = ("OMP_NUM_THREADS", "MKL_NUM_THREADS", "OPENBLAS_NUM_THREADS",
                     "NUMEXPR_NUM_THREADS", "RAYON_NUM_THREADS")
        _thr_saved = {k: os.environ.get(k) for k in _thr_vars}
        if _concurrency > 1:
            _worker_threads = max(1, (os.cpu_count() or cfg.n_envs) // (cfg.n_envs * _concurrency))
            for k in _thr_vars:
                os.environ.setdefault(k, str(_worker_threads))   # operator pin still wins
        try:
            vec = SubprocVecEnv(factories, start_method="spawn")
        finally:
            for k, v in _thr_saved.items():
                if v is None:
                    os.environ.pop(k, None)
                else:
                    os.environ[k] = v
        # Adaptive ready-gate: the instant the worker pool is spawned, signal the
        # league driver (via the path it set in DIGIMON_SPAWN_READY_FILE) that this
        # specialist is past its spawn. The driver waits for this before launching
        # the next specialist, so two spawn bursts never overlap — a precise
        # replacement for the fragile fixed --parallel-stagger sleep.
        _ready = os.environ.get("DIGIMON_SPAWN_READY_FILE")
        if _ready:
            try:
                Path(_ready).write_text("ready")
            except Exception:
                pass
        return vec
    return DummyVecEnv(factories)


def save_model(model: Union[MaskablePPO, MaskableRecurrentPPO],
               models_dir: str = DEFAULT_MODELS_DIR,
               job_id: Optional[str] = None) -> str:
    """Save trained model with a unique filename.

    When ``job_id`` is provided (worker-dispatched jobs), the UUID is used
    as the filename suffix for guaranteed uniqueness across parallel runs.
    Otherwise falls back to a timestamp (CLI usage).

    Returns:
        Path to the saved model file.
    """
    os.makedirs(models_dir, exist_ok=True)
    if job_id is not None:
        suffix = job_id
    else:
        suffix = datetime.now().strftime("%Y%m%d_%H%M%S")
    path = os.path.join(models_dir, f"pilot_ppo_{suffix}")
    validate_checkpoint(model)
    model.save(path)
    return path


# ─── Weights & Biases (optional experiment tracking) ─────────────────────

def _maybe_init_wandb(cfg: TrainingConfig, run_name: Optional[str] = None):
    """Start a W&B run when ``cfg.wandb`` is set; return the run handle (or None).

    Uses ``sync_tensorboard=True`` so every existing TensorBoard scalar (eval win
    rate, the anchored panels, reward curves) mirrors to W&B with no extra
    instrumentation. The API key is read from ``WANDB_API_KEY`` (never committed);
    if it's missing in online mode we downgrade to offline (buffer for a later
    ``wandb sync``) rather than aborting the run. ``wandb`` is imported lazily so a
    run without ``--wandb`` never needs the package installed, and any telemetry
    failure is swallowed — tracking must never kill a training run."""
    if not getattr(cfg, "wandb", False):
        return None
    mode = getattr(cfg, "wandb_mode", "online") or "online"
    if mode == "disabled":
        return None
    try:
        import wandb  # noqa: PLC0415  (lazy: only when --wandb is set)
    except ImportError:
        print("[wandb] --wandb set but the 'wandb' package is not installed; "
              "skipping W&B logging (it's in requirements-training.txt).",
              flush=True)
        return None
    if mode == "online" and not os.environ.get("WANDB_API_KEY"):
        print("[wandb] WANDB_API_KEY not set — using offline mode "
              "(run `wandb sync` later to upload).", flush=True)
        mode = "offline"
    try:
        run = wandb.init(
            project=getattr(cfg, "wandb_project", None) or "digimon-rl",
            entity=getattr(cfg, "wandb_entity", None) or None,
            group=getattr(cfg, "wandb_group", None) or None,
            name=getattr(cfg, "wandb_run_name", None) or run_name or None,
            tags=getattr(cfg, "wandb_tags", None) or None,
            config=cfg.to_dict(),
            sync_tensorboard=True,
            mode=mode,
            reinit=True,
        )
    except Exception as exc:  # telemetry must never abort a training run
        print(f"[wandb] init failed (non-fatal): {exc}", flush=True)
        return None
    print(f"[wandb] logging to project={run.project} name={run.name} "
          f"(mode={mode}, sync_tensorboard=True)", flush=True)
    return run


def _finish_wandb(run) -> None:
    """Finish a W&B run if one was started (no-op for None). Never raises."""
    if run is None:
        return
    try:
        import wandb
        wandb.finish()
    except Exception as exc:
        print(f"[wandb] finish failed (non-fatal): {exc}", flush=True)


def train(total_timesteps: int = 100_000,
          opponent: str = "greedy",
          eval_freq: int = 10_000,
          n_eval_episodes: int = 20,
          learning_rate: float = 3e-4,
          n_steps: int = 2048,
          batch_size: int = 64,
          n_epochs: int = 10,
          gamma: float = 0.99,
          tensorboard_log: str = "runs/pilot_ppo",
          verbose: int = 1,
          save_dir: str = "models",
          gauntlet: Optional[MetaGauntlet] = None,
          deck1: Optional[List[str]] = None,
          deck2: Optional[List[str]] = None,
          bounty_threshold: float = 0.15,
          bounty_bonus: float = 0.5,
          use_lstm: bool = False,
          lstm_hidden_size: int = 256,
          device: str = "auto",
          job_id: Optional[str] = None,
          deck_pool_variants: Optional[List[List[str]]] = None,
          deck_pool_mode: str = "eager",
          deck_pool_seed: Optional[int] = None,
          deck_pool_hybrid_max: int = 10,
          generalist_deck_pool: Optional[GeneralistDeckPool] = None,
          generalist_opponent_pool: Optional[GeneralistDeckPool] = None,
          curriculum_seed: Optional[int] = None,
          eval_seed: Optional[int] = None,
          deck_pool_snapshot_path: Optional[str] = None,
          init_from: Optional[str] = None,
          opponent_pool_manifest: Optional[str] = None,
          opponent_pool_mode: Optional[str] = None,
          league_pool_manifest: Optional[str] = None,
          cfg: Optional[TrainingConfig] = None,
          reward_profiles_override_mismatch: bool = False,
          studio_puzzles_dir: Optional[str] = None,
          puzzle_prob: float = 0.15,
          puzzle_permute: bool = True,
          ) -> Union[MaskablePPO, MaskableRecurrentPPO]:
    """Train a Pilot Agent using MaskablePPO or MaskableRecurrentPPO.

    Args:
        total_timesteps: Total environment steps to train for.
        opponent: Opponent policy ("greedy", "random", or "pool" via cfg).
                  "self-play" is retired and raises at startup
                  (see SELF_PLAY_RETIRED_MSG).
        eval_freq: Steps between evaluation rounds.
        n_eval_episodes: Games per evaluation round.
        learning_rate: PPO learning rate.
        n_steps: Rollout buffer size (steps per update).
        batch_size: Minibatch size for PPO updates.
        n_epochs: PPO epochs per update.
        gamma: Discount factor.
        tensorboard_log: TensorBoard log directory.
        verbose: Verbosity level (0=silent, 1=info).
        save_dir: Directory for saving model checkpoints.
        gauntlet: MetaGauntlet for meta-weighted opponent sampling.
        deck1: Player 1 deck (card IDs). Defaults to ST1 starter.
        deck2: Player 2 deck (card IDs). Defaults to ST1 starter.
        bounty_threshold: TI threshold for bounty bonus.
        bounty_bonus: Bonus reward for beating high-TI opponents.
        use_lstm: Use LSTM policy (MaskableRecurrentPPO) instead of MLP.
        lstm_hidden_size: LSTM hidden units per layer (default: 256).
        device: PyTorch device for training (default: "auto" lets SB3 choose).
        job_id: Optional job UUID for unique checkpoint filenames.
        deck_pool_variants: Pre-generated deck variants for DeckPoolWrapper.
        deck_pool_mode: Generation mode ("eager" or "hybrid").
        deck_pool_seed: RNG seed for DeckPoolWrapper reproducibility.
        deck_pool_hybrid_max: Max dynamic variants in hybrid mode (default: 10).
        generalist_deck_pool: Eligible deck pool for generalist pretraining.
        curriculum_seed: RNG seed for generalist deck-pair sampling.
        eval_seed: RNG seed for evaluation deck-pair sampling.
        deck_pool_snapshot_path: Optional path to write the frozen deck-pool snapshot.

    Returns:
        Trained model (MaskablePPO or MaskableRecurrentPPO).
    """
    config_driven = cfg is not None
    if cfg is None:
        # `harden-training-pipeline` D5: kwargs-path callers (the
        # cloud job runner) can pass init_from / opponent-pool wiring
        # directly instead of needing a TrainingConfig.
        _cfg_overrides: Dict[str, Any] = {}
        if init_from is not None:
            _cfg_overrides["init_from"] = init_from
        if opponent_pool_manifest is not None:
            _cfg_overrides["opponent_pool_manifest"] = opponent_pool_manifest
        if opponent_pool_mode is not None:
            _cfg_overrides["opponent_pool_mode"] = opponent_pool_mode
        if league_pool_manifest is not None:
            _cfg_overrides["league_pool_manifest"] = league_pool_manifest
        cfg = TrainingConfig(
            algorithm="lstm" if use_lstm else "mlp",
            timesteps=total_timesteps,
            seed=0,
            learning_rate=learning_rate,
            n_steps=n_steps,
            batch_size=batch_size,
            n_epochs=n_epochs,
            gamma=gamma,
            opponent=opponent,
            eval_freq=eval_freq,
            eval_episodes=n_eval_episodes,
            checkpoint_every=0,
            models_dir=save_dir,
            tensorboard_log=tensorboard_log,
            curriculum_seed=curriculum_seed,
            eval_seed=eval_seed,
            **_cfg_overrides,
        )
    else:
        total_timesteps = cfg.timesteps
        opponent = cfg.opponent
        eval_freq = cfg.eval_freq
        n_eval_episodes = cfg.eval_episodes
        learning_rate = _resolve_learning_rate(cfg)
        n_steps = cfg.n_steps
        batch_size = cfg.batch_size
        n_epochs = cfg.n_epochs
        gamma = cfg.gamma
        tensorboard_log = cfg.tensorboard_log
        save_dir = cfg.models_dir
        use_lstm = cfg.algorithm == "lstm"
        lstm_hidden_size = cfg.lstm_hidden_size
        curriculum_seed = cfg.curriculum_seed if curriculum_seed is None else curriculum_seed
        eval_seed = cfg.eval_seed if eval_seed is None else eval_seed

    # `harden-training-pipeline` D1: fail at startup (before any env or
    # model construction) so job-runner configs surface the actionable
    # message instead of dying partway through setup.
    if opponent == "self-play":
        raise ValueError(SELF_PLAY_RETIRED_MSG)

    if not 0.0 <= float(puzzle_prob) <= 1.0:
        raise ValueError(f"puzzle_prob must lie in [0, 1], got {puzzle_prob}")

    studio_puzzles: Optional[List] = None
    if studio_puzzles_dir:
        from digimon_gym.agents.studio_puzzles import load_studio_puzzles_dir
        studio_puzzles = load_studio_puzzles_dir(studio_puzzles_dir)
        if not studio_puzzles:
            raise ValueError(
                f"No studio-puzzle-v1 files found in studio_puzzles_dir={studio_puzzles_dir!r}"
            )

    _seed_everything(cfg.seed)
    observation_layout = get_tensor_profile(cfg.tensor_profile)
    run_name = cfg.run_name or datetime.now().strftime("pilot_ppo_%Y%m%d_%H%M%S")
    run_dir = Path(save_dir) / run_name

    # `add-reward-profiles` Group 8: build the reward-profile factory
    # once at run-start. `harden-training-pipeline` D4: a configured
    # non-null reward YAML path that doesn't exist is a hard error;
    # the identity no-op (legacy rewards) requires an explicit
    # `reward_profiles_path: null` opt-out. Loader failures abort the
    # run — silent fallback would mask config bugs.
    reward_profile_factory = _build_reward_profile_factory(cfg)
    if verbose and reward_profile_factory.active:
        loader = reward_profile_factory.loader
        eff = reward_profile_factory.effective_override
        print(
            f"  Reward profiles: loaded from gameplay={loader.gameplay_path} "
            f"+ profiles={loader.profiles_path} "
            f"(gameplay_hash={loader.profiles.gameplay_hash[:14]}..., "
            f"profiles_hash={loader.profiles.profiles_hash[:14]}..., "
            f"override={eff!r}, hot_reload={cfg.reward_profiles_hot_reload})"
        )

    # Resume-time reward-profile hash check + run-start sidecar write.
    # Per spec: when resuming AND the current profiles file's canonical
    # hash differs from the checkpoint's recorded hash, abort with a
    # clear error naming both hashes. The CLI flag
    # `--reward-profiles-override-mismatch` bypasses (caller takes
    # responsibility for intentional reward-shape changes mid-run).
    if reward_profile_factory.active:
        from digimon_gym.agents.reward.run_metadata import (
            check_resume_hash as _rp_check_resume,
            write_sidecar as _rp_write_sidecar,
        )
        profiles_snap = reward_profile_factory.loader.profiles
        current_profiles_hash = profiles_snap.profiles_hash
        current_gameplay_hash = profiles_snap.gameplay_hash
        if cfg.resume_from:
            # Resolve the resume-target's run_dir from the checkpoint
            # zip path. The sidecar lives in the parent dir. The single
            # `--reward-profiles-override-mismatch` flag covers BOTH
            # files; if both drifted, the gameplay-side error fires
            # first (operators usually want to know about the universal
            # shape change first).
            checkpoint_dir = Path(cfg.resume_from).parent
            _rp_check_resume(
                checkpoint_dir,
                current_profiles_hash,
                override_mismatch=reward_profiles_override_mismatch,
                current_gameplay_hash=current_gameplay_hash,
            )
        # Always write a fresh sidecar at run-start (new run OR resume
        # after override). The sidecar reflects the CURRENT hashes so
        # later resumes have an up-to-date reference point.
        _rp_write_sidecar(
            run_dir,
            reward_profiles_path=cfg.reward_profiles_path,
            reward_profiles_hash=current_profiles_hash,
            reward_gameplay_path=cfg.reward_gameplay_path,
            reward_gameplay_hash=current_gameplay_hash,
            reward_profile_override=reward_profile_factory.effective_override,
            reward_assignments_snapshot=dict(profiles_snap.assignments),
        )
    recordings_dir = Path(cfg.record_games_dir) if cfg.record_games_dir else run_dir / "recordings"
    recording_writer = TrainingGameRecorder(
        recordings_dir,
        mode=cfg.record_games,
        max_recordings=cfg.record_games_max,
        sample_rate=cfg.record_games_sample_rate,
        record_tensors=cfg.record_game_tensors,
        run_metadata={
            "run_name": run_name,
            "backend": os.environ.get("DIGIMON_BACKEND") or "auto",
            "tensor_profile": observation_layout.id,
            "tensor_layout_hash": observation_layout.layout_hash,
        },
        seed=cfg.seed,
    )

    mulligan_log_cfg = _MulliganLogConfig(
        output_dir=run_dir,
        enabled=(cfg.mulligan_log != "off"),
        run_metadata={
            "run_name": run_name,
            "started_at": datetime.now(timezone.utc).isoformat(),
            "backend": os.environ.get("DIGIMON_BACKEND") or "auto",
            "tensor_profile": observation_layout.id,
            "tensor_layout_hash": observation_layout.layout_hash,
        },
    )

    eval_game_log_writer: Optional[GameLogWriter] = None
    if cfg.eval_game_log != "off":
        run_dir.mkdir(parents=True, exist_ok=True)
        eval_game_log_writer = GameLogWriter(run_dir / "eval_game_log.jsonl")

    if cfg.resume_from and cfg.init_from:
        raise ValueError("resume_from and init_from are mutually exclusive")
    if cfg.init_from:
        _validate_checkpoint_contract(cfg.init_from, observation_layout)
    if cfg.resume_from:
        # Periodic checkpoints (checkpoints/step_*.zip) carry no sidecar;
        # validate when one exists, warn-and-skip otherwise
        # (`harden-training-pipeline` D5).
        if _model_meta_path(cfg.resume_from).exists():
            _validate_checkpoint_contract(cfg.resume_from, observation_layout)
        else:
            logger.warning(
                "Resume checkpoint %s has no metadata sidecar; "
                "tensor/action contract validation skipped.",
                cfg.resume_from,
            )
    if generalist_deck_pool is not None:
        if deck_pool_snapshot_path is None:
            deck_pool_snapshot_path = cfg.curriculum_pool_out
        if not deck_pool_snapshot_path and not cfg.curriculum_pool:
            deck_pool_snapshot_path = str(run_dir / "deck_pool_snapshot.json")
        if deck_pool_snapshot_path:
            generalist_deck_pool.write_snapshot(deck_pool_snapshot_path)
    algorithm_name = "MaskableRecurrentPPO" if use_lstm else "MaskablePPO"
    if verbose:
        print("=" * 60)
        print("Digimon TCG Pilot Agent Training")
        print("=" * 60)
        print(f"  Algorithm:      {algorithm_name}")
        if use_lstm:
            print(f"  LSTM hidden:    {lstm_hidden_size}")
        print(f"  Opponent:       {opponent}")
        print(f"  Total steps:    {total_timesteps:,}")
        print(f"  Learning rate:  {cfg.learning_rate} ({getattr(cfg, 'lr_schedule', 'constant')})")
        print(f"  Batch size:     {batch_size}")
        print(f"  Rollout steps:  {n_steps}")
        print(f"  Eval freq:      every {eval_freq:,} steps")
        print(f"  TensorBoard:    {tensorboard_log}")
        print(f"  Tensor profile: {observation_layout.id}")
        print(
            f"  Tensor layout:  size={observation_layout.tensor_size}, "
            f"tensor_v={observation_layout.tensor_version}, "
            f"schema={observation_layout.feature_schema_version}"
        )
        if observation_layout.layout_hash:
            print(f"  Layout hash:    {observation_layout.layout_hash}")
        if recording_writer.enabled:
            print(f"  Record games:   {cfg.record_games} -> {recordings_dir}")
        if mulligan_log_cfg.enabled:
            print(f"  Mulligan log:   on -> {mulligan_log_cfg.output_dir}/mulligan_log_env_*.jsonl")
        else:
            print(f"  Mulligan log:   off")
        if eval_game_log_writer is not None:
            print(f"  Eval game log:  on -> {eval_game_log_writer.path}")
        else:
            print(f"  Eval game log:  off")
        if gauntlet and gauntlet.deck_count > 0:
            print(f"  Gauntlet:       {gauntlet.archetype_count} archetypes, "
                  f"{gauntlet.deck_count} decks")
            print(f"  Bounty:         +{bounty_bonus} if TI > {bounty_threshold}")
        if generalist_deck_pool is not None:
            print(
                f"  Generalist:     {generalist_deck_pool.archetype_count} archetypes, "
                f"{generalist_deck_pool.deck_count} decks"
            )
            print(f"  Curriculum seed:{curriculum_seed}")
        if studio_puzzles:
            print(
                f"  Studio puzzles: {len(studio_puzzles)} puzzles "
                f"(prob={puzzle_prob}, permute={puzzle_permute})"
            )
        print("=" * 60)

    pool_opponent_fn = None
    if opponent == "pool":
        pool = OpponentPool.load(Path(cfg.opponent_pool_manifest or ""))
        if pool.size == 0:
            raise ValueError(f"opponent_pool_manifest {cfg.opponent_pool_manifest} is empty")
        pool_opponent_fn = make_pool_opponent_fn(
            pool,
            mode=cfg.opponent_pool_mode,
        )

    # Deck-specialist league: load the round pool (coupled (policy, deck) entries).
    league_entries = None
    if opponent == "league":
        from digimon_gym.agents.league_opponent import load_league_pool
        league_entries = load_league_pool(cfg.league_pool_manifest or "")
        if not league_entries:
            raise ValueError(
                f"league_pool_manifest {cfg.league_pool_manifest} is empty"
            )
        # Manifest stores opponent decks as archetype names; the env needs cards.
        _resolve_league_entry_decks(league_entries)

    _puzzle_env_kwargs: Dict[str, Any] = (
        {
            "studio_puzzles": studio_puzzles,
            "puzzle_prob": float(puzzle_prob),
            "puzzle_permute": bool(puzzle_permute),
        }
        if studio_puzzles
        else {}
    )

    # Create training environment
    if league_entries is not None:
        env = make_vec_env(
            cfg,
            deck1=deck1,
            deck2=deck2,
            curriculum_seed=curriculum_seed,
            recording_writer=recording_writer,
            mulligan_log_cfg=mulligan_log_cfg,
            reward_profile_factory=reward_profile_factory,
            league_entries=league_entries,
            league_sampling_mode=cfg.opponent_pool_mode,
            **_puzzle_env_kwargs,
        )
    elif pool_opponent_fn is not None:
        env = make_vec_env(
            cfg,
            opponent_fn=pool_opponent_fn,
            deck1=deck1,
            deck2=deck2,
            generalist_deck_pool=generalist_deck_pool,
            generalist_opponent_pool=generalist_opponent_pool,
            curriculum_seed=curriculum_seed,
            recording_writer=recording_writer,
            mulligan_log_cfg=mulligan_log_cfg,
            reward_profile_factory=reward_profile_factory,
            **_puzzle_env_kwargs,
        )
    elif cfg.n_envs > 1:
        opponent_policies = {"greedy": greedy_policy, "random": random_policy}
        if opponent not in opponent_policies:
            raise ValueError(f"cfg.n_envs > 1 currently supports greedy/random, got {opponent}")
        env = make_vec_env(
            cfg,
            opponent_fn=opponent_policies[opponent],
            deck1=deck1,
            deck2=deck2,
            generalist_deck_pool=generalist_deck_pool,
            generalist_opponent_pool=generalist_opponent_pool,
            curriculum_seed=curriculum_seed,
            recording_writer=recording_writer,
            mulligan_log_cfg=mulligan_log_cfg,
            reward_profile_factory=reward_profile_factory,
            **_puzzle_env_kwargs,
        )
    else:
        env = make_env(
            opponent=opponent,
            deck1=deck1,
            deck2=deck2,
            gauntlet=gauntlet,
            bounty_threshold=bounty_threshold,
            bounty_bonus=bounty_bonus,
            deck_pool_variants=deck_pool_variants,
            deck_pool_mode=deck_pool_mode,
            deck_pool_seed=deck_pool_seed,
            deck_pool_hybrid_max=deck_pool_hybrid_max,
            generalist_deck_pool=generalist_deck_pool,
            generalist_opponent_pool=generalist_opponent_pool,
            curriculum_seed=curriculum_seed,
            tensor_profile=cfg.tensor_profile,
            recording_writer=recording_writer,
            recording_source="train",
            mulligan_log_cfg=mulligan_log_cfg,
            digivolve_shaping=cfg.digivolve_shaping,
            digivolve_reward=cfg.digivolve_reward,
            dna_digivolve_bonus=cfg.dna_digivolve_bonus,
            match_format=cfg.match_format,
            match_env_seed=cfg.seed,
            reward_profile_factory=reward_profile_factory,
            auto_advance_forced=cfg.auto_advance_forced,
            **_puzzle_env_kwargs,
        )

    # Load autoencoder embeddings for warm-start (if available)
    pretrained_embeddings = None
    emb_path = os.path.join(
        os.path.dirname(__file__), '..', '..', '..', 'models', 'card_embeddings.npy'
    )
    if os.path.exists(emb_path):
        pretrained_embeddings = np.load(emb_path)
        if verbose:
            print(f"  Warm-start: loaded {len(pretrained_embeddings)} card embeddings")

    # Create model
    extractor_kwargs = dict(
        features_extractor_class=CardEmbeddingExtractor,
        features_extractor_kwargs=dict(
            features_dim=512,
            pretrained_embeddings=pretrained_embeddings,
            observation_layout=observation_layout,
        ),
    )
    # Optional policy/value head-width override; None -> SB3 default ([64,64]).
    _head_arch = dict(pi=cfg.net_arch, vf=cfg.net_arch) if cfg.net_arch else None

    if cfg.resume_from:
        if use_lstm:
            model = MaskableRecurrentPPO.load(
                cfg.resume_from,
                env=env,
                device=device,
                kl_anchor_path=cfg.kl_anchor_checkpoint,
                kl_coef=cfg.kl_coef,
                breeding_kl_mult=cfg.breeding_kl_mult,
                mulligan_kl_mult=cfg.mulligan_kl_mult,
                binary_phase_ent_coef=cfg.binary_phase_ent_coef,
            )
            validate_checkpoint(model)
        else:
            model = MaskablePPO.load(cfg.resume_from, env=env, device=device)
            validate_checkpoint(model)
        # SB3's load() restores the checkpoint's original tensorboard_log path.
        # Override it so the new run logs under this run's configured --log-dir
        # rather than polluting the source checkpoint's TB directory.
        model.tensorboard_log = tensorboard_log
        if verbose:
            print(f"  [resume] loaded checkpoint, num_timesteps={model.num_timesteps}")
    elif cfg.init_from:
        if use_lstm:
            model = MaskableRecurrentPPO.load(
                cfg.init_from,
                env=env,
                device=device,
                learning_rate=learning_rate,
                n_steps=n_steps,
                batch_size=n_steps,
                n_epochs=n_epochs,
                gamma=gamma,
                gae_lambda=cfg.gae_lambda,
                clip_range=cfg.clip_range,
                ent_coef=cfg.ent_coef,
                vf_coef=cfg.vf_coef,
                max_grad_norm=cfg.max_grad_norm,
                kl_anchor_path=cfg.kl_anchor_checkpoint,
                kl_coef=cfg.kl_coef,
                breeding_kl_mult=cfg.breeding_kl_mult,
                mulligan_kl_mult=cfg.mulligan_kl_mult,
                binary_phase_ent_coef=cfg.binary_phase_ent_coef,
            )
            validate_checkpoint(model)
        else:
            model = MaskablePPO.load(cfg.init_from, env=env, device=device)
            validate_checkpoint(model)
        model.tensorboard_log = tensorboard_log
        if verbose:
            print(f"  [init] loaded base checkpoint from {cfg.init_from}")
    elif use_lstm:
        if getattr(cfg, "policy_kind", "mlp_lstm") == "entity":
            from digimon_gym.agents.entity_policy import EntityAttentionRecurrentPolicy

            model = MaskableRecurrentPPO(
                EntityAttentionRecurrentPolicy,
                env,
                learning_rate=learning_rate,
                n_steps=n_steps,
                batch_size=n_steps,
                n_epochs=n_epochs,
                gamma=gamma,
                gae_lambda=cfg.gae_lambda,
                clip_range=cfg.clip_range,
                ent_coef=cfg.ent_coef,
                vf_coef=cfg.vf_coef,
                max_grad_norm=cfg.max_grad_norm,
                tensorboard_log=tensorboard_log,
                verbose=0,
                device=device,
                seed=cfg.seed,
                kl_anchor_path=cfg.kl_anchor_checkpoint,
                kl_coef=cfg.kl_coef,
                breeding_kl_mult=cfg.breeding_kl_mult,
                mulligan_kl_mult=cfg.mulligan_kl_mult,
                binary_phase_ent_coef=cfg.binary_phase_ent_coef,
                policy_kwargs=dict(
                    lstm_hidden_size=lstm_hidden_size,
                    tensor_profile_id=observation_layout.id,
                    d_model=getattr(cfg, "entity_d_model", 128),
                    n_attn_layers=getattr(cfg, "entity_n_attn_layers", 1),
                    n_heads=getattr(cfg, "entity_n_heads", 4),
                    ffn_dim=getattr(cfg, "entity_ffn_dim", 256),
                ),
            )
        else:
            model = MaskableRecurrentPPO(
                MaskableMlpLstmPolicy,
                env,
                learning_rate=learning_rate,
                n_steps=n_steps,
                batch_size=n_steps,  # RecurrentPPO requires batch_size == n_steps
                n_epochs=n_epochs,
                gamma=gamma,
                gae_lambda=cfg.gae_lambda,
                clip_range=cfg.clip_range,
                ent_coef=cfg.ent_coef,
                vf_coef=cfg.vf_coef,
                max_grad_norm=cfg.max_grad_norm,
                tensorboard_log=tensorboard_log,
                verbose=0,
                device=device,
                seed=cfg.seed,
                kl_anchor_path=cfg.kl_anchor_checkpoint,
                kl_coef=cfg.kl_coef,
                breeding_kl_mult=cfg.breeding_kl_mult,
                mulligan_kl_mult=cfg.mulligan_kl_mult,
                binary_phase_ent_coef=cfg.binary_phase_ent_coef,
                policy_kwargs=dict(
                    lstm_hidden_size=lstm_hidden_size,
                    n_lstm_layers=1,
                    enable_critic_lstm=True,
                    net_arch=(_head_arch or dict(pi=[64], vf=[64])),
                    **extractor_kwargs,
                ),
            )
    else:
        model = MaskablePPO(
            "MlpPolicy",
            env,
            learning_rate=learning_rate,
            n_steps=n_steps,
            batch_size=batch_size,
            n_epochs=n_epochs,
            gamma=gamma,
            gae_lambda=cfg.gae_lambda,
            clip_range=cfg.clip_range,
            ent_coef=cfg.ent_coef,
            vf_coef=cfg.vf_coef,
            max_grad_norm=cfg.max_grad_norm,
            tensorboard_log=tensorboard_log,
            verbose=0,
            device=device,
            seed=cfg.seed,
            policy_kwargs={**extractor_kwargs, "net_arch": _head_arch},
        )

    if cfg.resume_from or cfg.init_from:
        validate_checkpoint(model, observation_layout.id)
    else:
        model.digimon_contract = current_contract(observation_layout.id)

    if cfg.auto_advance_forced:
        model.digimon_skip_forced_steps = True
    if cfg.reward_profile_override == "terminal_strategic_v1":
        model.digimon_value_semantics = "terminal_outcome"

    # Partial warm-start: transfer ONLY the features-extractor weights (the
    # CardEmbeddingExtractor — embeddings + projection) from a checkpoint into
    # this freshly-built model, leaving the policy/value heads random. Enables a
    # fair head-width comparison across a DIFFERENT --net-arch (both widths
    # inherit the same learned representation). Validated mutually exclusive with
    # init_from / resume_from, so `model` here is always a fresh build.
    if cfg.init_extractor_from:
        # Load the source with ITS OWN architecture, which may differ from this
        # run's (e.g. warm-starting an LSTM from an MLP generalist): the shared
        # CardEmbeddingExtractor transfers across architectures, but the source
        # must be reconstructed with the class it was saved as — loading an MLP
        # checkpoint as MaskableRecurrentPPO fails (policy-kwarg mismatch). The
        # source's algorithm is read from its `.meta.json` sidecar ("mlp" default).
        _src_algo = meta_algorithm(cfg.init_extractor_from)
        _src_cls = MaskableRecurrentPPO if _src_algo == "lstm" else MaskablePPO
        _src = _src_cls.load(cfg.init_extractor_from, device=device)
        validate_checkpoint(_src)
        validate_checkpoint(_src, observation_layout.id)
        _src_sd = _src.policy.state_dict()
        _dst_sd = model.policy.state_dict()
        _fe = {
            k: v for k, v in _src_sd.items()
            if "features_extractor" in k and k in _dst_sd and _dst_sd[k].shape == v.shape
        }
        if not _fe:
            raise ValueError(
                f"--init-extractor-from {cfg.init_extractor_from}: no matching "
                "features_extractor tensors found (incompatible extractor/profile?)"
            )
        _dst_sd.update(_fe)
        model.policy.load_state_dict(_dst_sd)
        del _src
        if verbose:
            print(f"  [init] warm-started {len(_fe)} features-extractor tensors "
                  f"from {cfg.init_extractor_from}")

    # Create evaluation callback
    if pool_opponent_fn is not None:
        def eval_env_fn():
            base_env = DigimonEnv(
                deck1=deck1,
                deck2=deck2,
                tensor_profile=cfg.tensor_profile,
                record_actions=recording_writer.enabled,
                record_tensors=recording_writer.enabled and recording_writer.record_tensors,
                digivolve_shaping=cfg.digivolve_shaping,
                digivolve_reward=cfg.digivolve_reward,
                dna_digivolve_bonus=cfg.dna_digivolve_bonus,
            )
            # `add-reward-profiles` Group 8: wrap before OpponentWrapper.
            if reward_profile_factory is not None:
                base_env = reward_profile_factory(base_env)
            wrapped = OpponentWrapper(base_env, opponent_fn=pool_opponent_fn)
            if cfg.auto_advance_forced:
                wrapped = AutoAdvanceForcedWrapper(wrapped)
            # BO3 match wrapper between OpponentWrapper and deck-pool wrappers.
            if cfg.match_format == "bo3":
                from digimon_gym.agents.match_env import MatchEnv
                wrapped = MatchEnv(wrapped, seed=eval_seed)
            if generalist_deck_pool is not None:
                wrapped = GeneralistDeckPoolWrapper(
                    wrapped,
                    deck_pool=generalist_deck_pool,
                    seed=eval_seed if eval_seed is not None else curriculum_seed,
                    opponent_pool=generalist_opponent_pool,
                )
            # Panic safety rail — see comment in `make_env` above.
            wrapped = TrainingRecordingWrapper(
                wrapped,
                recording_writer,
                source="eval",
                env_index=0,
            )
            if mulligan_log_cfg is not None and mulligan_log_cfg.enabled:
                writer = MulliganLogWriter(
                    output_dir=mulligan_log_cfg.output_dir,
                    env_index=0,
                    enabled=mulligan_log_cfg.enabled,
                    run_metadata=mulligan_log_cfg.run_metadata,
                )
                wrapped = MulliganLogWrapper(
                    wrapped,
                    writer=writer,
                    source="eval",
                    env_index=0,
                )
            return ActionMasker(
                wrapped,
                lambda env: _unwrap_to_digimon_env(env).action_mask(),
            )
    else:
        eval_env_fn = lambda: make_env(
            opponent=opponent, deck1=deck1, deck2=deck2,
            gauntlet=gauntlet, bounty_threshold=bounty_threshold,
            bounty_bonus=bounty_bonus,
            deck_pool_variants=deck_pool_variants,
            deck_pool_mode=deck_pool_mode,
            deck_pool_seed=deck_pool_seed,
            deck_pool_hybrid_max=deck_pool_hybrid_max,
            generalist_deck_pool=generalist_deck_pool,
            generalist_opponent_pool=generalist_opponent_pool,
            curriculum_seed=eval_seed if eval_seed is not None else curriculum_seed,
            tensor_profile=cfg.tensor_profile,
            recording_writer=recording_writer,
            recording_source="eval",
            mulligan_log_cfg=mulligan_log_cfg,
            digivolve_shaping=cfg.digivolve_shaping,
            digivolve_reward=cfg.digivolve_reward,
            dna_digivolve_bonus=cfg.dna_digivolve_bonus,
            match_format=cfg.match_format,
            match_env_seed=cfg.eval_seed,
            reward_profile_factory=reward_profile_factory,
            league_entries=league_entries,
            league_sampling_mode=cfg.opponent_pool_mode,
            auto_advance_forced=cfg.auto_advance_forced,
        )
    eval_suite = None
    if cfg.eval_suite:
        from digimon_gym.agents.eval_suite import HeldOutEvalSuite

        eval_suite = HeldOutEvalSuite.from_yaml(
            Path(cfg.eval_suite),
            tensor_profile=cfg.tensor_profile,
        )
    eval_sidecar_path: Optional[Path] = (
        Path(tensorboard_log) / "evals.jsonl" if tensorboard_log else None
    )
    win_rate_cb = WinRateCallback(
        eval_env_fn=eval_env_fn,
        eval_freq=eval_freq,
        n_eval_episodes=n_eval_episodes,
        eval_suite=eval_suite,
        eval_suite_path=cfg.eval_suite,
        eval_sidecar_path=eval_sidecar_path,
        game_log_writer=eval_game_log_writer,
        card_eval_dir=Path(tensorboard_log) / "eval_cards",
        verbose=verbose,
    )
    action_validity_cb = ActionValidityCallback()
    callbacks: list[BaseCallback] = [win_rate_cb, action_validity_cb]

    # SubprocVecEnv torch-thread phase toggle.
    #
    # The rollout and update phases want OPPOSITE thread counts, and a global
    # OMP_NUM_THREADS can't satisfy both (verified by py-spy on an 8-core box):
    #   * Rollout collection — the main process does a TINY per-vec-step forward
    #     (n_envs samples). Multi-threaded, it pegs every core on contention
    #     overhead and the env workers starve (blocked in unix_stream_data_wait),
    #     dragging one rollout out to ~10 min. Wants 1 thread so the workers get
    #     the cores.
    #   * PPO update — big-batch backprop over the whole rollout buffer while the
    #     workers idle. Wants ALL cores.
    # So pin to 1 thread for rollout, restore to the (concurrency-adjusted) box
    # core count for the update. No-op for DummyVecEnv (no workers to starve).
    # Always run for subproc: we deliberately set OMP_NUM_THREADS=1 (worker cap in
    # make_vec_env), and torch.set_num_threads here overrides OMP for the learner's
    # intra-op, so the per-phase toggle must not be skipped just because OMP is set.
    #
    # Concurrency-aware: when the league trains N specialists at once (each its own
    # process sharing this box), each must cap UPDATE threads to cpu_count // N or
    # the N concurrent updates oversubscribe (load >> cores -> thrash, the bug that
    # made parallel topology slower than sequential). The league driver exports
    # DIGIMON_LEAGUE_CONCURRENCY=N; default 1 (solo) preserves prior behavior.
    if cfg.vec_env_backend == "subproc" and cfg.n_envs > 1:
        _concurrency = max(1, int(os.environ.get("DIGIMON_LEAGUE_CONCURRENCY", "1")))
        _update_threads = max(1, (os.cpu_count() or cfg.n_envs) // _concurrency)

        class _SubprocThreadPhaseCallback(BaseCallback):
            def _on_rollout_start(self) -> None:
                _torch.set_num_threads(1)

            def _on_rollout_end(self) -> None:
                _torch.set_num_threads(_update_threads)

            def _on_step(self) -> bool:
                return True

        callbacks.append(_SubprocThreadPhaseCallback())

    # In-training anchored panel (`harden-training-pipeline` D2).
    # freq == 0 means the callback is never attached — no anchored
    # artifacts are produced at all.
    anchored_cb = None
    if cfg.anchored_eval_freq > 0:
        from digimon_gym.agents.anchored_eval_callback import (
            ANCHORED_SIDECAR_FILENAME,
            AnchoredEvalCallback,
            build_anchored_deck_pool,
        )

        _anchored_pool_args = (generalist_deck_pool, deck1, deck2)

        def _anchored_deck_pool_factory(_args=_anchored_pool_args):
            return build_anchored_deck_pool(*_args)

        anchored_cb = AnchoredEvalCallback(
            freq=cfg.anchored_eval_freq,
            games=cfg.anchored_eval_games,
            registry_path=cfg.champions_registry,
            layout_hash=observation_layout.layout_hash,
            tensor_profile=cfg.tensor_profile,
            deck_pool_factory=_anchored_deck_pool_factory,
            sidecar_path=(
                Path(tensorboard_log) / ANCHORED_SIDECAR_FILENAME
                if tensorboard_log
                else None
            ),
            verbose=verbose,
        )
        callbacks.append(anchored_cb)

    checkpoint_cb = None
    if cfg.checkpoint_every > 0:
        checkpoint_cb = PeriodicCheckpointCallback(
            save_freq=cfg.checkpoint_every,
            save_dir=Path(save_dir),
            run_name=run_name,
            keep_last=cfg.keep_last_checkpoints,
        )
        callbacks.append(checkpoint_cb)

    # Train
    wandb_run = _maybe_init_wandb(cfg, run_name)
    start = time.time()
    try:
        model.learn(
            total_timesteps=total_timesteps,
            callback=callbacks,
            reset_num_timesteps=cfg.resume_from is None,
        )
    finally:
        win_rate_cb.close()
        _finish_wandb(wandb_run)
    elapsed = time.time() - start

    if verbose:
        print()
        print(f"Training complete in {elapsed:.1f}s")
        print(f"  Steps/sec: {total_timesteps / elapsed:,.0f}")

    # Save model
    if config_driven:
        run_dir.mkdir(parents=True, exist_ok=True)
        final_path = run_dir / "final.zip"
        validate_checkpoint(model, observation_layout.id)
        model.save(str(final_path))
        model_path = str(final_path)
    else:
        model_path = save_model(model, save_dir, job_id=job_id)
    if verbose:
        print(f"  Model saved to: {model_path}")

    # Save training run metadata as JSON sidecar
    from digimon_gym.agents.training_metrics import (
        TrainingRunMetadata,
        resolve_git_sha,
    )

    run_id = Path(model_path).stem
    if generalist_deck_pool is not None:
        training_mode = "generalist"
        sampling_policy = "uniform_archetype_then_deck"
        eligible_archetypes = generalist_deck_pool.archetype_names
        eligible_deck_count = generalist_deck_pool.deck_count
        snapshot_path = generalist_deck_pool.snapshot_path
        snapshot_hash = generalist_deck_pool.snapshot_hash
    elif cfg.init_from:
        training_mode = "fine_tune"
        sampling_policy = ""
        eligible_archetypes = []
        eligible_deck_count = 0
        snapshot_path = ""
        snapshot_hash = ""
    else:
        training_mode = "standard"
        sampling_policy = ""
        eligible_archetypes = []
        eligible_deck_count = 0
        snapshot_path = ""
        snapshot_hash = ""

    meta = TrainingRunMetadata(
        run_id=run_id,
        started_at=datetime.fromtimestamp(start).isoformat(),
        finished_at=datetime.now().isoformat(),
        algorithm="LSTM" if use_lstm else "MLP",
        total_timesteps=total_timesteps,
        opponent_type=opponent,
        model_path=model_path,
        tensorboard_log_dir=tensorboard_log,
        observation_profile=observation_layout.id,
        tensor_version=observation_layout.tensor_version,
        feature_schema_version=observation_layout.feature_schema_version,
        tensor_size=observation_layout.tensor_size,
        tensor_layout_hash=observation_layout.layout_hash,
        action_space_size=ACTION_SPACE_SIZE,
        action_schema_version=model.digimon_contract["action_schema_version"],
        card_registry_capacity=REGISTRY_CAPACITY,
        embedding_dim=EMBEDDING_DIM,
        training_mode=training_mode,
        sampling_policy=sampling_policy,
        training_seed=cfg.seed,
        curriculum_seed=curriculum_seed,
        eval_seed=eval_seed,
        deck_pool_snapshot_path=snapshot_path,
        deck_pool_snapshot_hash=snapshot_hash,
        eligible_archetypes=eligible_archetypes,
        eligible_deck_count=eligible_deck_count,
        base_checkpoint=cfg.init_from or "",
        fine_tune_deck_config={
            "deck1_card_count": len(deck1) if deck1 is not None else 0,
            "deck2_card_count": len(deck2) if deck2 is not None else 0,
            "uses_gauntlet": gauntlet is not None,
        } if cfg.init_from else {},
        final_win_rate=win_rate_cb.last_win_rate,
        final_mean_reward=win_rate_cb.last_mean_reward,
        final_draw_rate=win_rate_cb.last_draw_rate,
        final_mean_eval_terminal_score=win_rate_cb.last_mean_eval_terminal_score,
        final_mean_eval_dense_reward=win_rate_cb.last_mean_eval_dense_reward,
        final_mean_eval_episode_length=win_rate_cb.last_mean_eval_episode_length,
        total_games=win_rate_cb.games_played,
        archetype_results=win_rate_cb.get_archetype_results(),
        hyperparameters={
            **cfg.to_dict(),
            # Record the float base LR, NOT the resolved value — for
            # lr_schedule="linear", _resolve_learning_rate returns a callable
            # (progress->lr) which is not JSON-serializable and crashes the
            # metadata sidecar write post-training. The schedule itself is
            # already captured by cfg.to_dict()["lr_schedule"].
            "learning_rate": float(cfg.learning_rate),
            "n_steps": n_steps,
            "batch_size": batch_size,
            "n_epochs": n_epochs,
            "gamma": gamma,
        },
        digivolve_shaping=cfg.digivolve_shaping,
        digivolve_reward=cfg.digivolve_reward,
        dna_digivolve_bonus=cfg.dna_digivolve_bonus,
        match_format=cfg.match_format,
        # add-gameplay-reward-config: persist gameplay-yaml path + hash
        # so downstream tooling can distinguish runs by their universal
        # shape without re-loading the YAML. Empty defaults when the
        # reward-profile factory isn't active (legacy run).
        reward_gameplay_path=(
            cfg.reward_gameplay_path
            if reward_profile_factory.active
            else ""
        ),
        reward_gameplay_hash=(
            reward_profile_factory.loader.profiles.gameplay_hash
            if reward_profile_factory.active
            else ""
        ),
        # `harden-training-pipeline` D5: run provenance.
        git_sha=resolve_git_sha(),
        bounty_threshold=bounty_threshold,
        bounty_bonus=bounty_bonus,
        action_space_structure=current_action_space_structure(),
        opponent_pool_manifest=(
            cfg.opponent_pool_manifest or "" if opponent == "pool" else ""
        ),
    )
    if checkpoint_cb is not None:
        meta.checkpoint_timestamps = checkpoint_cb.saved_at
    if eval_suite is not None:
        meta.eval_suite_results = win_rate_cb.get_eval_suite_results()
    meta_path = Path(model_path).with_suffix(".meta.json")
    meta.save(meta_path)
    if verbose:
        print(f"  Metadata saved to: {meta_path}")

    return model


train_pilot = train


# ─── CLI ─────────────────────────────────────────────────────────────

def _build_argparser() -> argparse.ArgumentParser:
    """Build and return the CLI argument parser for pilot training."""
    parser = argparse.ArgumentParser(
        description="Train Digimon TCG Pilot Agent (MaskablePPO / MaskableRecurrentPPO)"
    )
    parser.add_argument(
        "--config", type=str, default="configs/training/default.yaml",
        help="Path to TrainingConfig YAML."
    )
    parser.add_argument(
        "--set", action="append", default=[], dest="overrides",
        help="Override one config field, e.g. --set seed=42 (repeatable)."
    )
    parser.add_argument(
        "--resume", type=str, default=None,
        help="Resume from a saved checkpoint .zip."
    )
    parser.add_argument(
        "--reward-profiles-override-mismatch", action="store_true",
        default=False,
        help=(
            "Bypass the resume-time reward-profile hash check when the "
            "current `profiles.yaml` differs from the checkpoint's snapshot. "
            "Use only when you intend to switch reward shape mid-run."
        ),
    )
    parser.add_argument(
        "--init-from", type=str, default=None,
        help="Initialize a fine-tune run from a compatible base checkpoint .zip."
    )
    parser.add_argument(
        "--init-extractor-from", type=str, default=None,
        help="Warm-start ONLY the features extractor (CardEmbeddingExtractor) from "
             "this checkpoint into a fresh model, leaving the policy/value heads "
             "random. Transfers the learned representation across a DIFFERENT "
             "--net-arch (fair head-width comparison). Excl. with --init-from."
    )
    parser.add_argument(
        "--net-arch", type=str, default=None,
        help="Policy/value head hidden sizes, comma-separated (e.g. '256,256'), "
             "applied to both pi and vf. Default keeps the SB3 [64,64] league net."
    )
    parser.add_argument(
        "--timesteps", type=int, default=None,
        help="Total training timesteps."
    )
    opponent_group = parser.add_mutually_exclusive_group()
    opponent_group.add_argument(
        "--opponent", choices=["greedy", "random", "pool", "league"],
        default=None,
        help="Opponent policy. 'pool' samples frozen opponents from "
             "--opponent-pool-manifest (pool-based fictitious self-play). "
             "'league' samples coupled (policy, deck) opponents from "
             "--league-pool-manifest (deck-specialist league)."
    )
    opponent_group.add_argument(
        "--self-play", action="store_true",
        help="RETIRED — fails at startup with migration guidance "
             "(use --opponent pool with a champion-derived manifest)."
    )
    parser.add_argument(
        "--opponent-pool-manifest", type=str, default=None,
        help="OpponentPool manifest JSON for --opponent pool "
             "(emit one from the champion registry via "
             "champion_admin.py emit-pool)."
    )
    parser.add_argument(
        "--league-pool-manifest", type=str, default=None,
        help="League round-pool manifest JSON for --opponent league, carrying "
             "coupled (policy, deck) opponents (emit one via "
             "SpecialistRegistry.write_round_pool / train_specialist_league.py)."
    )
    parser.add_argument(
        "--lr", type=float, default=None,
        help="Learning rate."
    )
    parser.add_argument(
        "--lr-schedule", choices=["constant", "linear"], default=None,
        help="LR schedule: 'constant' (default) or 'linear' (decay base LR to 0 "
             "over the run; used by the deck-specialist league for per-round decay)."
    )
    parser.add_argument(
        "--batch-size", type=int, default=None,
        help="Minibatch size."
    )
    parser.add_argument(
        "--n-steps", type=int, default=None,
        help="Rollout buffer size."
    )
    parser.add_argument(
        "--eval-freq", type=int, default=None,
        help="Steps between evaluations."
    )
    parser.add_argument(
        "--eval-episodes", type=int, default=None,
        help="Games per evaluation."
    )
    parser.add_argument(
        "--anchored-eval-freq", type=int, default=None,
        help="Steps between in-training anchored panels (greedy + "
             "champions); 0 disables."
    )
    parser.add_argument(
        "--anchored-eval-games", type=int, default=None,
        help="Seat-balanced games per anchor per panel."
    )
    parser.add_argument(
        "--log-dir", type=str, default=None,
        help="TensorBoard log directory."
    )
    parser.add_argument(
        "--save-dir", type=str, default=None,
        help="Model save directory."
    )
    parser.add_argument(
        "--wandb", action="store_true",
        help="Log this run to Weights & Biases. sync_tensorboard mirrors all "
             "TensorBoard scalars to W&B with no extra instrumentation. Reads "
             "WANDB_API_KEY from the environment (auto-downgrades to offline if unset)."
    )
    parser.add_argument(
        "--wandb-project", type=str, default=None,
        help="W&B project name (default: digimon-rl)."
    )
    parser.add_argument(
        "--wandb-entity", type=str, default=None,
        help="W&B entity / team (default: your account's default entity)."
    )
    parser.add_argument(
        "--wandb-group", type=str, default=None,
        help="W&B group — ties related runs (e.g. all league specialists/rounds) "
             "under one group in the dashboard."
    )
    parser.add_argument(
        "--wandb-run-name", type=str, default=None,
        help="W&B run name (default: the run_name / log dir name)."
    )
    parser.add_argument(
        "--wandb-mode", choices=["online", "offline", "disabled"], default=None,
        help="W&B mode (default: online; auto-downgrades to offline if "
             "WANDB_API_KEY is unset)."
    )
    parser.add_argument(
        "--gauntlet", action="store_true",
        help="Enable MetaGauntlet opponent sampling from deck_library.json"
    )
    parser.add_argument(
        "--gauntlet-sampling", choices=["meta", "random"], default="meta",
        help="Gauntlet sampling mode: threat-index meta weights or uniform random decks."
    )
    parser.add_argument(
        "--generalist", action="store_true",
        help="Sample both player decks from eligible Rust DSL archetypes."
    )
    parser.add_argument(
        "--legacy-clause-gate", action="store_true",
        help="Transition comparison only: on top of the training gate (mechanics + "
             "light per-card admissibility), ALSO require every card to be ready in "
             "data/oracle_readiness.json. Never admits a deck the gate rejects."
    )
    parser.add_argument(
        "--generalist-sampling", choices=["uniform-archetype"], default="uniform-archetype",
        help="Generalist sampling mode. Currently uniform archetype, then uniform deck."
    )
    parser.add_argument(
        "--curriculum-seed", type=int, default=None,
        help="Seed controlling generalist deck-pair sampling."
    )
    parser.add_argument(
        "--eval-seed", type=int, default=None,
        help="Seed controlling evaluation deck-pair sampling."
    )
    parser.add_argument(
        "--curriculum-pool", type=str, default=None,
        help="Path to a frozen generalist deck-pool snapshot to reuse."
    )
    parser.add_argument(
        "--opponent-curriculum-pool", type=str, default=None,
        help="Optional frozen generalist deck-pool snapshot for P2 (opponent) in asymmetric specialist PPO."
    )
    parser.add_argument(
        "--curriculum-pool-out", type=str, default=None,
        help="Path to write the frozen generalist deck-pool snapshot."
    )
    parser.add_argument(
        "--archetypes", type=str, default=None,
        help=(
            "Comma-separated archetype names to scope the eligible deck pool. "
            "Applies to both generalist and gauntlet modes. Names are "
            "canonicalized via the archetype alias index; unrecognized entries "
            "log a warning but do not fail the run."
        ),
    )
    parser.add_argument(
        "--opponent-archetypes", type=str, default=None,
        help=(
            "Comma-separated archetype names to scope the OPPONENT (P2) deck "
            "pool independently of the agent (P1) pool defined by --archetypes. "
            "Use for asymmetric curricula like 'agent pilots DNA archetypes but "
            "faces the full meta'. Generalist mode only; ignored if "
            "--curriculum-pool is set. Special value 'all' (or omitting the flag) "
            "means use the same pool as the agent."
        ),
    )
    parser.add_argument(
        "--deck1", type=str, default=None,
        help="Path to player 1 deck file (TTS/text format)"
    )
    parser.add_argument(
        "--deck-json", "--deck1-json", dest="deck_json", type=str, default=None,
        help="Path to JSON file containing a flat list of player 1 card IDs"
    )
    parser.add_argument(
        "--deck2", type=str, default=None,
        help="Path to player 2 deck file (TTS/text format)"
    )
    parser.add_argument(
        "--deck2-json", type=str, default=None,
        help="Path to JSON file containing a flat list of player 2 card IDs"
    )
    parser.add_argument(
        "--bounty-threshold", type=float, default=0.15,
        help="Threat index above which bounty bonus applies (default: 0.15)"
    )
    parser.add_argument(
        "--bounty-bonus", type=float, default=0.5,
        help="Bonus reward for beating high-TI opponents (default: 0.5)"
    )
    parser.add_argument(
        "--lstm", action="store_true",
        help="Use LSTM policy (MaskableRecurrentPPO) instead of MLP"
    )
    parser.add_argument(
        "--lstm-hidden-size", type=int, default=None,
        help="LSTM hidden units per layer."
    )
    parser.add_argument(
        "--tensor-profile", type=str, default=None,
        help="Observation tensor profile, e.g. standard_lite_v2 (default) or "
             "standard_lite_deck_v2. standard_compact_v1 is retired from the "
             "training env."
    )
    parser.add_argument(
        "--record-games",
        choices=["off", "all", "sampled", "draws", "anomalies", "eval"],
        default=None,
        help="Persist selected training/eval game recording artifacts."
    )
    parser.add_argument(
        "--record-games-dir", type=str, default=None,
        help="Directory for game recording artifacts. Defaults to <run>/recordings."
    )
    parser.add_argument(
        "--record-game-tensors", action="store_true",
        help="Include per-step tensor and action-mask snapshots in recordings."
    )
    parser.add_argument(
        "--record-games-max", type=int, default=None,
        help="Maximum recording artifacts to save for this run."
    )
    parser.add_argument(
        "--record-games-sample-rate", type=float, default=None,
        help="Sample rate for --record-games sampled."
    )
    parser.add_argument(
        "--mulligan-log",
        choices=["on", "off"],
        default="on",
        help="Write per-game starting-hand + mulligan-choice records to "
             "models/<run>/mulligan_log_env_<NNN>.jsonl (one file per env, "
             "default: on, ~3 MB per 1M steps across all env files).",
    )
    parser.add_argument(
        "--match-format",
        choices=["bo3", "single"],
        default=None,
        help=(
            "Episode shape. `bo3` (default in `TrainingConfig`) makes one Gym "
            "episode = one best-of-three match (up to 3 games), enables the "
            "concede action (93) and SelectPlayOrder selection (94/95), and "
            "defaults `digivolve_shaping=True`. `single` retains the legacy "
            "one-game-per-episode behavior."
        ),
    )
    parser.add_argument(
        "--eval-game-log",
        choices=["on", "off"],
        default="on",
        help="Write per-game eval outcomes (winner, digivolves, archetypes, "
             "recording path) to models/<run>/eval_game_log.jsonl. One row "
             "per eval game. Default: on.",
    )
    parser.add_argument(
        "--auto-advance-forced",
        action="store_true",
        help="Auto-step 1-legal-action P1 states so recurrent hidden-state "
             "transitions match selfplay-shards-v1 trajectories.",
    )
    parser.add_argument(
        "--kl-anchor-checkpoint",
        type=str,
        default=None,
        help="Frozen reference MaskableRecurrentPPO .zip for masked forward KL regularization.",
    )
    parser.add_argument(
        "--kl-coef",
        type=float,
        default=None,
        help="Masked forward KL penalty weight against --kl-anchor-checkpoint.",
    )
    parser.add_argument(
        "--breeding-kl-mult",
        type=float,
        default=None,
        help="Multiplier on --kl-coef for genuine Breeding promote-vs-stay decisions (default: 1.0).",
    )
    parser.add_argument(
        "--mulligan-kl-mult",
        type=float,
        default=None,
        help="Multiplier on --kl-coef for Mulligan keep-vs-redraw decisions (default: 1.0).",
    )
    parser.add_argument(
        "--binary-phase-ent-coef",
        type=float,
        default=None,
        help="Extra entropy bonus on binary Breeding/Mulligan steps to prevent prior collapse (default: 0.0).",
    )
    parser.add_argument(
        "--ent-coef",
        type=float,
        default=None,
        help="Optional PPO entropy coefficient override (e.g. 0.015).",
    )
    parser.add_argument(
        "--reward-profile",
        type=str,
        default=None,
        help="Override reward profile name in profiles.yaml (e.g. terminal_strategic_v1).",
    )
    parser.add_argument(
        "--studio-puzzles-dir",
        type=str,
        default=None,
        help="Optional directory of studio-puzzle-v1 JSON files for puzzle curriculum resets.",
    )
    parser.add_argument(
        "--puzzle-prob",
        type=float,
        default=0.15,
        help="Probability of resetting a training episode onto a Studio puzzle (default: 0.15).",
    )
    parser.add_argument(
        "--puzzle-permute",
        action=argparse.BooleanOptionalAction,
        default=True,
        help="Enable hand/field slot-permutation augmentation on staged puzzles (default: True).",
    )
    return parser


def main():
    parser = _build_argparser()

    args = parser.parse_args()
    if args.gauntlet and (args.deck2 or args.deck2_json):
        parser.error("--deck2/--deck2-json cannot be combined with --gauntlet")
    if args.generalist and args.gauntlet:
        parser.error("--generalist cannot be combined with --gauntlet")
    if args.generalist and (args.deck1 or args.deck_json or args.deck2 or args.deck2_json):
        parser.error("--generalist samples deck1/deck2 and cannot be combined with explicit decks")
    if args.resume and args.init_from:
        parser.error("--resume and --init-from are mutually exclusive")
    if not 0.0 <= args.puzzle_prob <= 1.0:
        parser.error("--puzzle-prob must lie in [0, 1]")

    overrides = {}
    for kv in args.overrides:
        if "=" not in kv:
            parser.error(f"--set expects key=value, got {kv!r}")
        key, value = kv.split("=", 1)
        overrides[key] = yaml.safe_load(value)

    legacy_overrides = {
        "timesteps": args.timesteps,
        "learning_rate": args.lr,
        "lr_schedule": args.lr_schedule,
        "batch_size": args.batch_size,
        "n_steps": args.n_steps,
        "eval_freq": args.eval_freq,
        "eval_episodes": args.eval_episodes,
        "anchored_eval_freq": args.anchored_eval_freq,
        "anchored_eval_games": args.anchored_eval_games,
        "tensorboard_log": args.log_dir,
        "models_dir": args.save_dir,
        "lstm_hidden_size": args.lstm_hidden_size,
        "tensor_profile": args.tensor_profile,
        "curriculum_seed": args.curriculum_seed,
        "eval_seed": args.eval_seed,
        "curriculum_pool": args.curriculum_pool,
        "curriculum_pool_out": args.curriculum_pool_out,
        "init_from": args.init_from,
        "init_extractor_from": args.init_extractor_from,
        "net_arch": (
            [int(x) for x in args.net_arch.split(",") if x.strip()]
            if args.net_arch else None
        ),
        "record_games": args.record_games,
        "record_games_dir": args.record_games_dir,
        "record_games_max": args.record_games_max,
        "record_games_sample_rate": args.record_games_sample_rate,
        "kl_anchor_checkpoint": args.kl_anchor_checkpoint,
        "kl_coef": args.kl_coef,
        "breeding_kl_mult": args.breeding_kl_mult,
        "mulligan_kl_mult": args.mulligan_kl_mult,
        "binary_phase_ent_coef": args.binary_phase_ent_coef,
        "ent_coef": args.ent_coef,
        "reward_profile_override": args.reward_profile,
    }
    overrides.update({key: value for key, value in legacy_overrides.items() if value is not None})
    if args.auto_advance_forced:
        overrides["auto_advance_forced"] = True
    # --mulligan-log always has a value (choices default "on"); always propagate it.
    overrides["mulligan_log"] = args.mulligan_log
    # Same for --eval-game-log.
    overrides["eval_game_log"] = args.eval_game_log
    if args.record_game_tensors:
        overrides["record_game_tensors"] = True
    if args.self_play:
        overrides["opponent"] = "self-play"
    elif args.opponent is not None:
        overrides["opponent"] = args.opponent
    if args.opponent_pool_manifest is not None:
        overrides["opponent_pool_manifest"] = args.opponent_pool_manifest
    if args.league_pool_manifest is not None:
        overrides["league_pool_manifest"] = args.league_pool_manifest
    if args.wandb:
        overrides["wandb"] = True
    for _arg, _field in (
        ("wandb_project", "wandb_project"),
        ("wandb_entity", "wandb_entity"),
        ("wandb_group", "wandb_group"),
        ("wandb_run_name", "wandb_run_name"),
        ("wandb_mode", "wandb_mode"),
    ):
        _val = getattr(args, _arg)
        if _val is not None:
            overrides[_field] = _val
    if args.lstm:
        overrides["algorithm"] = "lstm"
    if args.resume:
        overrides["resume_from"] = args.resume
    if args.generalist:
        overrides["generalist"] = True
    if args.archetypes is not None:
        overrides["allowed_archetypes"] = [
            name.strip() for name in args.archetypes.split(",") if name.strip()
        ]
    # --opponent-archetypes plumbs through args (not config) since
    # TrainingConfig doesn't carry it; just resolve it in main() below.
    opponent_archetypes_raw = getattr(args, "opponent_archetypes", None)
    if args.match_format is not None:
        overrides["match_format"] = args.match_format

    # BO3-implies-digivolve-on default. Only applies when the user hasn't
    # explicitly set digivolve_shaping (either via --set or via YAML). The
    # check is conservative — we look at the merged overrides and the raw
    # YAML below. The cleanest approach: ALWAYS set digivolve_shaping=True
    # under bo3 unless the user explicitly opted out via --set digivolve_shaping=false.
    effective_match_format = overrides.get("match_format", "bo3")
    if effective_match_format == "bo3" and "digivolve_shaping" not in overrides:
        overrides["digivolve_shaping"] = True

    cfg = TrainingConfig.from_yaml(Path(args.config), overrides=overrides)

    # Load gauntlet if requested
    gauntlet = None
    if args.gauntlet:
        allowed_set = (
            set(cfg.allowed_archetypes) if cfg.allowed_archetypes else None
        )
        gauntlet = MetaGauntlet(
            sampling_mode=args.gauntlet_sampling,
            allowed_archetypes=allowed_set,
        )
        try:
            gauntlet.load(legacy_clause_gate=args.legacy_clause_gate)
            print(f"  MetaGauntlet: {gauntlet.archetype_count} archetypes, "
                  f"{gauntlet.deck_count} fully implemented decks loaded "
                  f"({args.gauntlet_sampling} sampling)")
            if allowed_set is not None:
                resolved = sorted(gauntlet.archetypes.keys())
                missing = sorted(
                    {canonicalize_archetype(n) for n in allowed_set}
                    - set(resolved)
                )
                print(
                    f"  Archetype filter: {len(resolved)} resolved "
                    f"(declared {len(allowed_set)})"
                )
                if missing:
                    print(f"  Filter dropped (unrecognized or unimplemented): {missing}")
        except FileNotFoundError:
            print("  WARNING: deck_library.json not found. "
                  "Run tools/meta_loader.py --build first.")
            gauntlet = None

    # Load player deck if specified
    deck1 = None
    if args.deck1:
        from digimon_engine import parse_deck
        with open(args.deck1, "r") as f:
            deck1 = parse_deck(f.read())
        print(f"  Player deck: {len(deck1)} cards from {args.deck1}")
    if args.deck_json:
        with open(args.deck_json, "r") as f:
            deck1 = json.load(f)
        print(f"  Player deck: {len(deck1)} cards from {args.deck_json}")

    deck2 = None
    if args.deck2:
        from digimon_engine import parse_deck
        with open(args.deck2, "r") as f:
            deck2 = parse_deck(f.read())
        print(f"  Opponent deck: {len(deck2)} cards from {args.deck2}")
    if args.deck2_json:
        with open(args.deck2_json, "r") as f:
            deck2 = json.load(f)
        print(f"  Opponent deck: {len(deck2)} cards from {args.deck2_json}")

    # Deck-specialist league: pin the agent deck (deck1) to the single scoped
    # archetype when not given explicitly. The opponent deck (deck2) is set
    # per-match by the LeaguePoolWrapper, so it stays unset here.
    if cfg.opponent == "league" and deck1 is None:
        archs = list(cfg.allowed_archetypes or [])
        if len(archs) != 1:
            parser.error(
                "--opponent league pins the agent deck to a single archetype: "
                "pass exactly one --archetypes (or an explicit --deck1/--deck-json)"
            )
        league_pool = load_generalist_deck_pool(
            allowed_archetypes={archs[0]},
            legacy_clause_gate=args.legacy_clause_gate,
        )
        names = league_pool.archetype_names
        if not names:
            parser.error(
                f"--opponent league: archetype {archs[0]!r} resolved to no "
                "implemented decks"
            )
        first = sorted(league_pool.archetypes[names[0]], key=lambda d: d.deck_id)[0]
        deck1 = list(first.card_ids)
        print(f"  League agent deck: {len(deck1)} cards ({names[0]})")

    try:
        implemented_ids = load_implemented_card_ids()
        _validate_explicit_deck(deck1, label="--deck1/--deck-json", implemented_card_ids=implemented_ids)
        _validate_explicit_deck(deck2, label="--deck2/--deck2-json", implemented_card_ids=implemented_ids)
    except UnimplementedDeckError as exc:
        parser.error(str(exc))

    generalist_deck_pool = None
    if cfg.generalist:
        try:
            if cfg.curriculum_pool:
                generalist_deck_pool = GeneralistDeckPool.from_snapshot(
                    cfg.curriculum_pool,
                    implemented_card_ids=load_implemented_card_ids(),
                    legacy_clause_gate=args.legacy_clause_gate,
                )
                print(
                    f"  Generalist pool: {generalist_deck_pool.archetype_count} archetypes, "
                    f"{generalist_deck_pool.deck_count} decks from {cfg.curriculum_pool}"
                )
                if cfg.allowed_archetypes:
                    print(
                        "  Note: allowed_archetypes is ignored when --curriculum-pool "
                        "is set; the snapshot defines the resolved pool."
                    )
            else:
                allowed_set = (
                    set(cfg.allowed_archetypes) if cfg.allowed_archetypes else None
                )
                generalist_deck_pool = load_generalist_deck_pool(
                    allowed_archetypes=allowed_set,
                    legacy_clause_gate=args.legacy_clause_gate,
                )
                print(
                    f"  Generalist pool: {generalist_deck_pool.archetype_count} archetypes, "
                    f"{generalist_deck_pool.deck_count} fully implemented decks loaded"
                )
                if allowed_set is not None:
                    resolved = set(generalist_deck_pool.archetype_names)
                    missing = sorted(
                        {canonicalize_archetype(n) for n in allowed_set} - resolved
                    )
                    print(
                        f"  Archetype filter: {len(resolved)} resolved "
                        f"(declared {len(allowed_set)})"
                    )
                    if missing:
                        print(
                            f"  Filter dropped (unrecognized or unimplemented): {missing}"
                        )
        except FileNotFoundError:
            print("  WARNING: deck_library.json not found. Run tools/meta_loader.py --build first.")
            generalist_deck_pool = None

    # Optional asymmetric opponent pool — agent samples from `generalist_deck_pool`,
    # opponent samples from `generalist_opponent_pool`. Used for curricula like
    # "agent pilots a restricted archetype set, opponent draws from full meta".
    generalist_opponent_pool = None
    if cfg.generalist and generalist_deck_pool is not None and getattr(args, "opponent_curriculum_pool", None):
        generalist_opponent_pool = GeneralistDeckPool.from_snapshot(
            args.opponent_curriculum_pool,
            implemented_card_ids=load_implemented_card_ids(),
            legacy_clause_gate=args.legacy_clause_gate,
        )
        print(
            f"  Opponent pool:   {generalist_opponent_pool.archetype_count} archetypes, "
            f"{generalist_opponent_pool.deck_count} decks from {args.opponent_curriculum_pool}"
        )
    elif (
        cfg.generalist
        and generalist_deck_pool is not None
        and opponent_archetypes_raw is not None
        and not cfg.curriculum_pool  # snapshot mode pins the pool; no asymmetric override
    ):
        try:
            opp_names = opponent_archetypes_raw.strip()
            if opp_names.lower() in ("all", "*"):
                # "all" = no filter for opponent
                generalist_opponent_pool = load_generalist_deck_pool(
                    allowed_archetypes=None,
                    legacy_clause_gate=args.legacy_clause_gate,
                )
            else:
                opp_set = {
                    name.strip() for name in opp_names.split(",") if name.strip()
                }
                generalist_opponent_pool = load_generalist_deck_pool(
                    allowed_archetypes=opp_set,
                    legacy_clause_gate=args.legacy_clause_gate,
                )
            print(
                f"  Opponent pool:    {generalist_opponent_pool.archetype_count} archetypes, "
                f"{generalist_opponent_pool.deck_count} decks "
                f"(P2 sampled from this; agent pool above used for P1)"
            )
        except FileNotFoundError:
            print("  WARNING: opponent pool load failed (deck_library.json missing); "
                  "falling back to symmetric agent pool.")
            generalist_opponent_pool = None

    train(
        total_timesteps=cfg.timesteps,
        opponent=cfg.opponent,
        eval_freq=cfg.eval_freq,
        n_eval_episodes=cfg.eval_episodes,
        learning_rate=cfg.learning_rate,
        n_steps=cfg.n_steps,
        batch_size=cfg.batch_size,
        tensorboard_log=cfg.tensorboard_log,
        save_dir=cfg.models_dir,
        gauntlet=gauntlet,
        deck1=deck1,
        deck2=deck2,
        bounty_threshold=args.bounty_threshold,
        bounty_bonus=args.bounty_bonus,
        use_lstm=cfg.algorithm == "lstm",
        lstm_hidden_size=cfg.lstm_hidden_size,
        generalist_deck_pool=generalist_deck_pool,
        generalist_opponent_pool=generalist_opponent_pool,
        curriculum_seed=cfg.curriculum_seed,
        eval_seed=cfg.eval_seed,
        deck_pool_snapshot_path=cfg.curriculum_pool_out,
        cfg=cfg,
        reward_profiles_override_mismatch=args.reward_profiles_override_mismatch,
        studio_puzzles_dir=args.studio_puzzles_dir,
        puzzle_prob=args.puzzle_prob,
        puzzle_permute=args.puzzle_permute,
    )


if __name__ == "__main__":
    main()
