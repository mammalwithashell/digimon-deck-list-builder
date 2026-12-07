"""Export SB3 MaskablePPO / MaskableRecurrentPPO models to ONNX format.

Requires PyTorch + SB3 — run on a dev machine, NOT on end-user desktops.
The resulting .onnx files can be loaded with onnxruntime (no PyTorch needed).

Usage:
    python tools/export_onnx.py --type mlp --input models/mlp_agent.zip --output models/mlp_agent.onnx
    python tools/export_onnx.py --type lstm --input models/lstm_agent.zip --output models/lstm_agent.onnx
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

import numpy as np
import torch
import torch.nn as nn

from digimon_engine import ACTION_SPACE_SIZE, EMBEDDING_DIM, REGISTRY_CAPACITY, TENSOR_SIZE


CODE_ROOT = Path(__file__).resolve().parents[1]
if str(CODE_ROOT) not in sys.path:
    sys.path.insert(0, str(CODE_ROOT))

if hasattr(sys.stdout, "reconfigure"):
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
if hasattr(sys.stderr, "reconfigure"):
    sys.stderr.reconfigure(encoding="utf-8", errors="replace")

from model_contract import validate_contract, validate_checkpoint, embed_onnx_contract
from digimon_gym.tensor_profiles import get_tensor_profile


# ---------------------------------------------------------------------------
# Wrapper modules that isolate the actor forward pass for tracing
# ---------------------------------------------------------------------------

class MlpActorWrapper(nn.Module):
    """Wraps SB3 MLP policy's actor + critic paths for ONNX export.

    Forward: obs (batch, TENSOR_SIZE) -> (logits (batch, ACTION_SPACE_SIZE),
                                          value (batch, 1))

    The value head shares the graph (one forward pass yields policy+value,
    which is what MCTS leaf evaluation wants). Adding the extra output is
    backward compatible: every consumer (onnx_policy.py, the engine's
    inference module) fetches outputs by NAME and detects model type by
    presence, not by exact output set.
    """

    def __init__(self, policy, value_activation: str = "identity"):
        super().__init__()
        self.features_extractor = policy.features_extractor
        self.pi_features_extractor = getattr(policy, "pi_features_extractor", None)
        self.vf_features_extractor = getattr(policy, "vf_features_extractor", None)
        self.mlp_extractor_policy = policy.mlp_extractor.policy_net
        self.mlp_extractor_value = policy.mlp_extractor.value_net
        self.action_net = policy.action_net
        self.value_net = policy.value_net
        # Baked into the graph so native search reads a bounded value directly.
        self.value_activation = value_activation

    def forward(self, obs: torch.Tensor) -> tuple[torch.Tensor, torch.Tensor]:
        pi_extractor = self.pi_features_extractor or self.features_extractor
        vf_extractor = self.vf_features_extractor or self.features_extractor
        latent_pi = self.mlp_extractor_policy(pi_extractor(obs))
        latent_vf = self.mlp_extractor_value(vf_extractor(obs))
        value = self.value_net(latent_vf)
        if self.value_activation == "tanh":
            value = torch.tanh(value)
        return self.action_net(latent_pi), value


class EntityLstmCombinedWrapper(nn.Module):
    """Single-graph combined actor+critic wrapper for EntityAttentionRecurrentPolicy.

    Forward: obs (B, TENSOR_SIZE), h_in (1, B, H), c_in (1, B, H)
          -> logits (B, ACTION_SPACE_SIZE), value (B, 1), h_out (1, B, H), c_out (1, B, H)

    Eliminates duplicate entity-attention trunk evaluation inside MCTS while
    remaining 100% compatible with policy-only `OnnxLstmPolicy` consumers (which
    fetch `["logits", "h_out", "c_out"]` by name and ignore `value`).
    """

    def __init__(self, policy, value_activation: str = "identity"):
        super().__init__()
        self.policy = policy
        self.value_activation = value_activation

    def forward(
        self,
        obs: torch.Tensor,
        h: torch.Tensor,
        c: torch.Tensor,
    ) -> tuple[torch.Tensor, torch.Tensor, torch.Tensor, torch.Tensor]:
        logits, value, h_out, c_out = self.policy.forward_single_step_onnx(obs, h, c)
        if self.value_activation == "tanh":
            value = torch.tanh(value)
        return logits, value, h_out, c_out


class LstmActorWrapper(nn.Module):
    """Wraps recurrent policy's actor path (LSTM + MLP head) for ONNX export.

    Forward: obs (1, TENSOR_SIZE), h (1, 1, 256), c (1, 1, 256)
          -> logits (1, ACTION_SPACE_SIZE), h_out (1, 1, 256), c_out (1, 1, 256)
    """

    def __init__(self, policy):
        super().__init__()
        self.features_extractor = policy.features_extractor
        self.lstm_actor = policy.lstm_actor
        self.mlp_extractor_policy = policy.mlp_extractor.policy_net
        self.action_net = policy.action_net

    def forward(
        self,
        obs: torch.Tensor,
        h: torch.Tensor,
        c: torch.Tensor,
    ) -> tuple[torch.Tensor, torch.Tensor, torch.Tensor]:
        features = self.features_extractor(obs)
        # LSTM expects (seq_len, batch, input_size)
        lstm_in = features.unsqueeze(0)  # (1, batch, TENSOR_SIZE)
        lstm_out, (h_out, c_out) = self.lstm_actor(lstm_in, (h, c))
        lstm_out = lstm_out.squeeze(0)  # (batch, 256)
        latent_pi = self.mlp_extractor_policy(lstm_out)
        logits = self.action_net(latent_pi)
        return logits, h_out, c_out


class LstmValueWrapper(nn.Module):
    """Wraps the recurrent policy's CRITIC path for the companion value graph.

    Forward: obs (1, TENSOR_SIZE), h (1, 1, H), c (1, 1, H)
          -> value (1, 1), h_out (1, 1, H), c_out (1, 1, H)

    Exported as a SEPARATE `<stem>.value.onnx` rather than extra outputs on
    the main graph: with `enable_critic_lstm=True` (the training default)
    the critic has its OWN LSTM state, so surfacing the value would add new
    required inputs (h_vf/c_vf) to the main graph — which would break every
    existing consumer that feeds exactly obs/h_in/c_in. The companion graph
    keeps the main contract untouched; value callers thread critic state
    independently of actor state.
    """

    def __init__(self, policy, value_activation: str = "identity"):
        super().__init__()
        self.features_extractor = policy.features_extractor
        self.vf_features_extractor = getattr(policy, "vf_features_extractor", None)
        lstm_critic = getattr(policy, "lstm_critic", None)
        if lstm_critic is not None:
            self.lstm = lstm_critic
        elif getattr(policy, "shared_lstm", False):
            self.lstm = policy.lstm_actor
        else:
            raise ValueError(
                "Recurrent policy has neither a critic LSTM nor a shared "
                "actor LSTM (enable_critic_lstm=False, shared_lstm=False); "
                "value-head export for a feedforward critic is not supported."
            )
        self.mlp_extractor_value = policy.mlp_extractor.value_net
        self.value_net = policy.value_net
        self.value_activation = value_activation

    def forward(
        self,
        obs: torch.Tensor,
        h: torch.Tensor,
        c: torch.Tensor,
    ) -> tuple[torch.Tensor, torch.Tensor, torch.Tensor]:
        extractor = self.vf_features_extractor or self.features_extractor
        features = extractor(obs)
        lstm_in = features.unsqueeze(0)  # (1, batch, TENSOR_SIZE)
        lstm_out, (h_out, c_out) = self.lstm(lstm_in, (h, c))
        lstm_out = lstm_out.squeeze(0)
        latent_vf = self.mlp_extractor_value(lstm_out)
        value = self.value_net(latent_vf)
        if self.value_activation == "tanh":
            value = torch.tanh(value)
        return value, h_out, c_out


# ---------------------------------------------------------------------------
# Export functions
# ---------------------------------------------------------------------------

def write_export_metadata(
    output_path: str | Path, observation_layout, *, training_contract, value_head: str | None = None
) -> None:
    """Write ONNX profile metadata next to the exported model."""
    metadata = {
        **validate_contract(training_contract, observation_layout.id),
        "card_registry_capacity": REGISTRY_CAPACITY,
        "embedding_dim": EMBEDDING_DIM,
    }
    if value_head is not None:
        # "inline" (MLP: `value` output on the main graph) or the companion
        # filename (LSTM: separate graph threading critic state).
        metadata["value_head"] = value_head
    validate_contract(metadata, observation_layout.id)
    embed_onnx_contract(output_path, metadata)
    meta_path = Path(f"{output_path}.meta.json")
    meta_path.write_text(json.dumps(metadata, indent=2, sort_keys=True) + "\n")
    print(f"Wrote ONNX metadata to {meta_path}")


def validate_checkpoint_observation_profile(model, observation_layout) -> None:
    """Ensure an SB3 checkpoint's observation shape matches the export profile."""
    validate_checkpoint(model, observation_layout.id)
    observation_space = getattr(model, "observation_space", None)
    shape = getattr(observation_space, "shape", None)
    profile_id = observation_layout.id
    expected_size = observation_layout.tensor_size

    if shape is None:
        raise ValueError(
            "SB3 checkpoint is missing observation_space.shape; cannot validate "
            f"requested tensor profile {profile_id!r} with expected tensor size "
            f"{expected_size}. Pass the correct --tensor-profile or retrain the "
            "checkpoint."
        )

    try:
        shape_tuple = tuple(shape)
    except TypeError as exc:
        raise ValueError(
            "SB3 checkpoint observation_space.shape is malformed; cannot validate "
            f"requested tensor profile {profile_id!r} with expected tensor size "
            f"{expected_size}. Pass the correct --tensor-profile or retrain the "
            "checkpoint."
        ) from exc

    if len(shape_tuple) != 1:
        raise ValueError(
            f"SB3 checkpoint observation_space.shape is {shape_tuple}, expected a "
            f"single unbatched dimension for requested tensor profile {profile_id!r} "
            f"with tensor size {expected_size}. Pass the correct --tensor-profile "
            "or retrain the checkpoint."
        )

    try:
        checkpoint_size = int(shape_tuple[0])
    except (TypeError, ValueError) as exc:
        raise ValueError(
            f"SB3 checkpoint observation_space.shape is {shape_tuple}, which does "
            f"not contain a valid observation size for requested tensor profile "
            f"{profile_id!r} with expected tensor size {expected_size}. Pass the "
            "correct --tensor-profile or retrain the checkpoint."
        ) from exc

    if checkpoint_size != expected_size:
        raise ValueError(
            f"SB3 checkpoint observation size {checkpoint_size} does not match "
            f"requested tensor profile {profile_id!r}: expected tensor size "
            f"{expected_size}. Pass the correct --tensor-profile or retrain the "
            "checkpoint."
        )


def export_mlp(sb3_zip_path: str, output_path: str, observation_layout=None) -> None:
    """Export MaskablePPO MLP model to ONNX."""
    from sb3_contrib import MaskablePPO

    observation_layout = observation_layout or get_tensor_profile()
    tensor_size = observation_layout.tensor_size
    model = MaskablePPO.load(sb3_zip_path, device="cpu")
    validate_checkpoint_observation_profile(model, observation_layout)
    policy = model.policy
    policy.eval()

    from digimon_gym.agents import value_activation
    activation = value_activation.get(model)
    wrapper = MlpActorWrapper(policy, activation)
    wrapper.eval()

    dummy_obs = torch.randn(1, tensor_size, dtype=torch.float32)

    with torch.no_grad():
        logits_shape = tuple(wrapper(dummy_obs)[0].shape)
    if logits_shape != (1, ACTION_SPACE_SIZE):
        raise ValueError(
            f"MLP checkpoint produces logits shape {logits_shape}, expected "
            f"(1, {ACTION_SPACE_SIZE}). The checkpoint was trained against a "
            f"stale tensor/action layout and must be retrained."
        )

    torch.onnx.export(
        wrapper,
        (dummy_obs,),
        output_path,
        input_names=["obs"],
        output_names=["logits", "value"],
        dynamic_axes={
            "obs": {0: "batch"},
            "logits": {0: "batch"},
            "value": {0: "batch"},
        },
        opset_version=17,
        dynamo=False,
    )
    print(f"Exported MLP model to {output_path}")

    # Verify round-trip
    write_export_metadata(output_path, observation_layout, training_contract=validate_checkpoint(model, observation_layout.id), value_head="inline")
    value_semantics = getattr(model, "digimon_value_semantics", None)
    if value_semantics is not None:
        import onnx
        graph = onnx.load(str(output_path))
        prop = graph.metadata_props.add()
        prop.key, prop.value = "digimon_value_semantics", value_semantics
        onnx.save(graph, str(output_path))
        meta_path = Path(f"{output_path}.meta.json")
        meta = json.loads(meta_path.read_text(encoding="utf-8"))
        meta["value_semantics"] = value_semantics
        meta_path.write_text(json.dumps(meta, indent=2), encoding="utf-8")
    information = getattr(model, "digimon_information", None)
    if information is not None:
        meta_path = Path(f"{output_path}.meta.json")
        meta = json.loads(meta_path.read_text(encoding="utf-8"))
        meta["information"] = information
        meta_path.write_text(json.dumps(meta, indent=2), encoding="utf-8")
    if activation != "identity":
        # Legacy exports carry no key, which consumers read as identity.
        import onnx
        graph = onnx.load(str(output_path))
        prop = graph.metadata_props.add()
        prop.key, prop.value = value_activation.ATTRIBUTE, activation
        onnx.save(graph, str(output_path))
        meta_path = Path(f"{output_path}.meta.json")
        meta = json.loads(meta_path.read_text(encoding="utf-8"))
        meta["value_activation"] = activation
        meta_path.write_text(json.dumps(meta, indent=2), encoding="utf-8")
    _verify_mlp(policy, wrapper, output_path, tensor_size, activation)


def export_lstm(sb3_zip_path: str, output_path: str, observation_layout=None) -> None:
    """Export MaskableRecurrentPPO LSTM model to ONNX."""
    from digimon_gym.agents.maskable_recurrent import MaskableRecurrentPPO

    observation_layout = observation_layout or get_tensor_profile()
    tensor_size = observation_layout.tensor_size
    model = MaskableRecurrentPPO.load(
        sb3_zip_path,
        device="cpu",
        custom_objects={
            "learning_rate": 0.0,
            "lr_schedule": lambda _: 0.0,
            "clip_range": lambda _: 0.2,
        },
    )
    validate_checkpoint_observation_profile(model, observation_layout)
    policy = model.policy
    policy.eval()

    from digimon_gym.agents import value_activation
    activation = value_activation.get(model)

    dummy_obs = torch.randn(1, tensor_size, dtype=torch.float32)
    hidden_size = policy.lstm_actor.hidden_size
    dummy_h = torch.zeros(1, 1, hidden_size, dtype=torch.float32)
    dummy_c = torch.zeros(1, 1, hidden_size, dtype=torch.float32)

    # Single-graph combined policy+value export for EntityAttentionRecurrentPolicy
    if hasattr(policy, "forward_single_step_onnx"):
        combined_wrapper = EntityLstmCombinedWrapper(policy, activation)
        combined_wrapper.eval()
        with torch.no_grad():
            logits_shape = tuple(combined_wrapper(dummy_obs, dummy_h, dummy_c)[0].shape)
        if logits_shape != (1, ACTION_SPACE_SIZE):
            raise ValueError(
                f"Entity LSTM checkpoint produces logits shape {logits_shape}, expected "
                f"(1, {ACTION_SPACE_SIZE})."
            )
        # Trace with batch=2 and representative sparse occupancy so TorchScript never
        # constant-folds dynamic batch indices (`arange(bsz)`) or `NonZero`/`TopK`
        # compaction dimensions to 0 or 1.
        trace_obs = torch.zeros(2, tensor_size, dtype=torch.float32)
        trunk = getattr(policy, "entity_trunk", None)
        slices = getattr(trunk, "slices", None)
        if slices is not None:
            trace_obs[:, slices.off_permanents] = 1.0
            trace_obs[:, slices.off_permanents + slices.perm_source_start] = 1.0
            trace_obs[:, slices.off_own_hand] = 1.0
            trace_obs[:, slices.off_known_zones] = 1.0
            trace_obs[:, slices.off_pending_choices] = 1.0
            if slices.off_decklist is not None and slices.decklist_rows > 0:
                trace_obs[:, slices.off_decklist] = 1.0
            if slices.off_lingering is not None and slices.lingering_rows > 0:
                trace_obs[:, slices.off_lingering] = 1.0
            trace_obs[1, slices.off_own_hand + slices.hand_row_size] = 1.0
        trace_h = torch.zeros(1, 2, hidden_size, dtype=torch.float32)
        trace_c = torch.zeros(1, 2, hidden_size, dtype=torch.float32)

        # Pre-bake SharedCardEncoder (static_table + id_embedding + proj) into a single
        # lossless lookup initializer for ONNX runtime speed, then unbake so parity
        # verification checks unbaked PyTorch against the baked ONNX graph.
        card_enc = getattr(trunk, "card_encoder", None)
        if card_enc is not None and hasattr(card_enc, "bake_for_export"):
            card_enc.bake_for_export()
        try:
            torch.onnx.export(
                combined_wrapper,
                (trace_obs, trace_h, trace_c),
                output_path,
                input_names=["obs", "h_in", "c_in"],
                output_names=["logits", "value", "h_out", "c_out"],
                dynamic_axes={
                    "obs": {0: "batch"},
                    "h_in": {1: "batch"},
                    "c_in": {1: "batch"},
                    "logits": {0: "batch"},
                    "value": {0: "batch"},
                    "h_out": {1: "batch"},
                    "c_out": {1: "batch"},
                },
                opset_version=17,
                dynamo=False,
            )
        finally:
            if card_enc is not None and hasattr(card_enc, "unbake_for_export"):
                card_enc.unbake_for_export()
        print(f"Exported combined Entity LSTM (policy+value) model to {output_path}")
        write_export_metadata(
            output_path,
            observation_layout,
            training_contract=validate_checkpoint(model, observation_layout.id),
            value_head="inline",
        )
        value_semantics = getattr(model, "digimon_value_semantics", None)
        if value_semantics is not None:
            import onnx
            graph = onnx.load(str(output_path))
            prop = graph.metadata_props.add()
            prop.key, prop.value = "digimon_value_semantics", value_semantics
            onnx.save(graph, str(output_path))
            meta_path = Path(f"{output_path}.meta.json")
            meta = json.loads(meta_path.read_text(encoding="utf-8"))
            meta["value_semantics"] = value_semantics
            meta_path.write_text(json.dumps(meta, indent=2), encoding="utf-8")
        information = getattr(model, "digimon_information", None)
        if information is not None:
            meta_path = Path(f"{output_path}.meta.json")
            meta = json.loads(meta_path.read_text(encoding="utf-8"))
            meta["information"] = information
            meta_path.write_text(json.dumps(meta, indent=2), encoding="utf-8")
        if activation != "identity":
            import onnx
            graph = onnx.load(str(output_path))
            prop = graph.metadata_props.add()
            prop.key, prop.value = value_activation.ATTRIBUTE, activation
            onnx.save(graph, str(output_path))
            meta_path = Path(f"{output_path}.meta.json")
            meta = json.loads(meta_path.read_text(encoding="utf-8"))
            meta["value_activation"] = activation
            meta_path.write_text(json.dumps(meta, indent=2), encoding="utf-8")
        _verify_lstm_combined(policy, combined_wrapper, output_path, tensor_size)
        return

    wrapper = LstmActorWrapper(policy)
    wrapper.eval()

    with torch.no_grad():
        logits_shape = tuple(wrapper(dummy_obs, dummy_h, dummy_c)[0].shape)
    if logits_shape != (1, ACTION_SPACE_SIZE):
        raise ValueError(
            f"LSTM checkpoint produces logits shape {logits_shape}, expected "
            f"(1, {ACTION_SPACE_SIZE}). The checkpoint was trained against a "
            f"stale tensor/action layout and must be retrained."
        )

    torch.onnx.export(
        wrapper,
        (dummy_obs, dummy_h, dummy_c),
        output_path,
        input_names=["obs", "h_in", "c_in"],
        output_names=["logits", "h_out", "c_out"],
        dynamic_axes={
            "obs": {0: "batch"},
            "h_in": {1: "batch"},
            "c_in": {1: "batch"},
            "logits": {0: "batch"},
            "h_out": {1: "batch"},
            "c_out": {1: "batch"},
        },
        opset_version=17,
        dynamo=False,
    )
    print(f"Exported LSTM model to {output_path}")

    # Companion value graph: same (obs, h, c) signature, threads the
    # CRITIC's own LSTM state (see LstmValueWrapper for why it is a
    # separate file rather than extra outputs on the main graph).
    value_path = Path(output_path).with_suffix(".value.onnx")
    value_wrapper = LstmValueWrapper(policy, activation)
    value_wrapper.eval()
    torch.onnx.export(
        value_wrapper,
        (dummy_obs, dummy_h.clone(), dummy_c.clone()),
        str(value_path),
        input_names=["obs", "h_in", "c_in"],
        output_names=["value", "h_out", "c_out"],
        dynamic_axes={
            "obs": {0: "batch"},
            "h_in": {1: "batch"},
            "c_in": {1: "batch"},
            "value": {0: "batch"},
            "h_out": {1: "batch"},
            "c_out": {1: "batch"},
        },
        opset_version=17,
        dynamo=False,
    )
    print(f"Exported LSTM value head to {value_path}")

    # Verify round-trip
    write_export_metadata(output_path, observation_layout, training_contract=validate_checkpoint(model, observation_layout.id), value_head=value_path.name)
    write_export_metadata(value_path, observation_layout, training_contract=validate_checkpoint(model, observation_layout.id))
    value_semantics = getattr(model, "digimon_value_semantics", None)
    if value_semantics is not None:
        import onnx
        for target_onnx in (Path(output_path), value_path):
            graph = onnx.load(str(target_onnx))
            prop = graph.metadata_props.add()
            prop.key, prop.value = "digimon_value_semantics", value_semantics
            onnx.save(graph, str(target_onnx))
            meta_path = Path(f"{target_onnx}.meta.json")
            meta = json.loads(meta_path.read_text(encoding="utf-8"))
            meta["value_semantics"] = value_semantics
            meta_path.write_text(json.dumps(meta, indent=2), encoding="utf-8")
    information = getattr(model, "digimon_information", None)
    if information is not None:
        for target_onnx in (Path(output_path), value_path):
            meta_path = Path(f"{target_onnx}.meta.json")
            meta = json.loads(meta_path.read_text(encoding="utf-8"))
            meta["information"] = information
            meta_path.write_text(json.dumps(meta, indent=2), encoding="utf-8")
    _verify_lstm(policy, wrapper, output_path, tensor_size)
    _verify_lstm_value(value_wrapper, str(value_path), policy, tensor_size)


# ---------------------------------------------------------------------------
# Verification helpers
# ---------------------------------------------------------------------------

def _verify_mlp(policy, wrapper, onnx_path: str, tensor_size: int = TENSOR_SIZE,
                activation: str = "identity") -> None:
    """Verify ONNX output matches PyTorch output."""
    import onnxruntime as ort

    dummy_obs = torch.randn(1, tensor_size, dtype=torch.float32)

    with torch.no_grad():
        pt_logits, pt_value = wrapper(dummy_obs)
        pt_logits = pt_logits.numpy()
        pt_value = pt_value.numpy()

    sess = ort.InferenceSession(onnx_path)
    ort_logits, ort_value = sess.run(["logits", "value"], {"obs": dummy_obs.numpy()})

    if ort_logits.shape != (1, ACTION_SPACE_SIZE):
        raise ValueError(
            f"Exported ONNX logits shape {ort_logits.shape} != "
            f"(1, {ACTION_SPACE_SIZE})"
        )
    if ort_value.shape != (1, 1):
        raise ValueError(f"Exported ONNX value shape {ort_value.shape} != (1, 1)")

    # Cross-check the wrapper's value path against SB3's own predict_values —
    # guards against wiring the wrong extractor/latent into the value head.
    with torch.no_grad():
        sb3_value = policy.predict_values(dummy_obs)
        if activation == "tanh":
            sb3_value = torch.tanh(sb3_value)
        sb3_value = sb3_value.numpy()

    max_diff = np.max(np.abs(pt_logits - ort_logits))
    value_diff = np.max(np.abs(pt_value - ort_value))
    sb3_diff = np.max(np.abs(sb3_value - ort_value))
    print(
        f"  MLP verification: max logit diff = {max_diff:.6e}, "
        f"value diff = {value_diff:.6e}, vs predict_values = {sb3_diff:.6e}"
    )
    assert max_diff < 1e-4, f"MLP output mismatch: max diff {max_diff}"
    assert value_diff < 1e-4, f"MLP value mismatch: max diff {value_diff}"
    assert sb3_diff < 1e-4, f"MLP value != policy.predict_values: {sb3_diff}"


def _verify_lstm_combined(
    policy, wrapper, onnx_path: str, tensor_size: int = TENSOR_SIZE
) -> None:
    """Verify combined single-graph Entity LSTM ONNX matches PyTorch outputs."""
    import onnxruntime as ort

    dummy_obs = torch.randn(2, tensor_size, dtype=torch.float32)
    hidden_size = policy.lstm_actor.hidden_size
    dummy_h = torch.randn(1, 2, hidden_size, dtype=torch.float32)
    dummy_c = torch.randn(1, 2, hidden_size, dtype=torch.float32)

    with torch.no_grad():
        pt_logits, pt_val, pt_h, pt_c = wrapper(dummy_obs, dummy_h, dummy_c)

    from model_contract import validate_session
    sess = ort.InferenceSession(onnx_path, providers=["CPUExecutionProvider"])
    validate_session(sess)
    ort_logits, ort_val, ort_h, ort_c = sess.run(
        ["logits", "value", "h_out", "c_out"],
        {"obs": dummy_obs.numpy(), "h_in": dummy_h.numpy(), "c_in": dummy_c.numpy()},
    )
    if ort_logits.shape != (2, ACTION_SPACE_SIZE):
        raise ValueError(f"Combined LSTM logits shape {ort_logits.shape} != (2, {ACTION_SPACE_SIZE})")
    if ort_val.shape != (2, 1):
        raise ValueError(f"Combined LSTM value shape {ort_val.shape} != (2, 1)")

    max_logit_diff = float(np.max(np.abs(pt_logits.numpy() - ort_logits)))
    max_val_diff = float(np.max(np.abs(pt_val.numpy() - ort_val)))
    # Also verify all-zero single-item input (Mulligan / empty board edge case for
    # dynamic compact-token ONNX export).
    zero_obs = torch.zeros(1, tensor_size, dtype=torch.float32)
    zero_h = torch.zeros(1, 1, hidden_size, dtype=torch.float32)
    zero_c = torch.zeros(1, 1, hidden_size, dtype=torch.float32)
    with torch.no_grad():
        z_pt_logits, z_pt_val, _, _ = wrapper(zero_obs, zero_h, zero_c)
    z_ort_logits, z_ort_val, _, _ = sess.run(
        ["logits", "value", "h_out", "c_out"],
        {"obs": zero_obs.numpy(), "h_in": zero_h.numpy(), "c_in": zero_c.numpy()},
    )
    max_logit_diff = max(max_logit_diff, float(np.max(np.abs(z_pt_logits.numpy() - z_ort_logits))))
    max_val_diff = max(max_val_diff, float(np.max(np.abs(z_pt_val.numpy() - z_ort_val))))
    max_h_diff = float(np.max(np.abs(pt_h.numpy() - ort_h)))
    max_c_diff = float(np.max(np.abs(pt_c.numpy() - ort_c)))
    print(
        f"  Combined Entity LSTM verification: logits={max_logit_diff:.6e}, "
        f"value={max_val_diff:.6e}, h={max_h_diff:.6e}, c={max_c_diff:.6e}"
    )
    assert max_logit_diff < 1e-4, f"Combined LSTM logit mismatch: {max_logit_diff}"
    assert max_val_diff < 1e-4, f"Combined LSTM value mismatch: {max_val_diff}"


def _verify_lstm(policy, wrapper, onnx_path: str, tensor_size: int = TENSOR_SIZE) -> None:
    """Verify ONNX output matches PyTorch output."""
    import onnxruntime as ort

    dummy_obs = torch.randn(1, tensor_size, dtype=torch.float32)
    hidden_size = policy.lstm_actor.hidden_size
    dummy_h = torch.zeros(1, 1, hidden_size, dtype=torch.float32)
    dummy_c = torch.zeros(1, 1, hidden_size, dtype=torch.float32)

    with torch.no_grad():
        pt_logits, pt_h, pt_c = wrapper(dummy_obs, dummy_h, dummy_c)
        pt_logits = pt_logits.numpy()
        pt_h = pt_h.numpy()
        pt_c = pt_c.numpy()

    sess = ort.InferenceSession(onnx_path)
    ort_out = sess.run(
        ["logits", "h_out", "c_out"],
        {"obs": dummy_obs.numpy(), "h_in": dummy_h.numpy(), "c_in": dummy_c.numpy()},
    )

    if ort_out[0].shape != (1, ACTION_SPACE_SIZE):
        raise ValueError(
            f"Exported ONNX logits shape {ort_out[0].shape} != "
            f"(1, {ACTION_SPACE_SIZE})"
        )

    max_logit_diff = np.max(np.abs(pt_logits - ort_out[0]))
    max_h_diff = np.max(np.abs(pt_h - ort_out[1]))
    max_c_diff = np.max(np.abs(pt_c - ort_out[2]))
    print(f"  LSTM verification: logits diff={max_logit_diff:.6e}, h diff={max_h_diff:.6e}, c diff={max_c_diff:.6e}")
    assert max_logit_diff < 1e-4, f"LSTM logit mismatch: {max_logit_diff}"


def _verify_lstm_value(
    value_wrapper, value_onnx_path: str, policy, tensor_size: int = TENSOR_SIZE
) -> None:
    """Verify the companion value graph matches the torch critic path."""
    import onnxruntime as ort

    hidden_size = value_wrapper.lstm.hidden_size
    dummy_obs = torch.randn(1, tensor_size, dtype=torch.float32)
    dummy_h = torch.randn(1, 1, hidden_size, dtype=torch.float32)
    dummy_c = torch.randn(1, 1, hidden_size, dtype=torch.float32)

    with torch.no_grad():
        pt_value, pt_h, pt_c = value_wrapper(dummy_obs, dummy_h, dummy_c)

    sess = ort.InferenceSession(value_onnx_path)
    ort_value, ort_h, ort_c = sess.run(
        ["value", "h_out", "c_out"],
        {"obs": dummy_obs.numpy(), "h_in": dummy_h.numpy(), "c_in": dummy_c.numpy()},
    )

    if ort_value.shape != (1, 1):
        raise ValueError(f"Exported ONNX value shape {ort_value.shape} != (1, 1)")

    value_diff = np.max(np.abs(pt_value.numpy() - ort_value))
    h_diff = np.max(np.abs(pt_h.numpy() - ort_h))
    c_diff = np.max(np.abs(pt_c.numpy() - ort_c))
    print(
        f"  LSTM value verification: value diff={value_diff:.6e}, "
        f"h diff={h_diff:.6e}, c diff={c_diff:.6e}"
    )
    assert value_diff < 1e-4, f"LSTM value mismatch: {value_diff}"


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------

def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description="Export SB3 models to ONNX")
    parser.add_argument("--type", choices=["mlp", "lstm"], required=True)
    parser.add_argument("--input", required=True, help="Path to SB3 .zip checkpoint")
    parser.add_argument("--output", required=True, help="Output .onnx path")
    parser.add_argument(
        "--tensor-profile",
        default=None,
        help="Observation profile for dummy input shape and metadata.",
    )
    return parser


def main():
    parser = build_parser()
    args = parser.parse_args()

    Path(args.output).parent.mkdir(parents=True, exist_ok=True)
    observation_layout = get_tensor_profile(args.tensor_profile)

    if args.type == "mlp":
        export_mlp(args.input, args.output, observation_layout)
    else:
        export_lstm(args.input, args.output, observation_layout)


if __name__ == "__main__":
    main()
