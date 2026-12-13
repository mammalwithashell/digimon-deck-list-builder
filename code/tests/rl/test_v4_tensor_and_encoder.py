"""Tests for `standard_v4` tensor profile, `SharedCardEncoder` v2, and `EntityAttentionRecurrentPolicy`."""

from __future__ import annotations

import json
from pathlib import Path

import numpy as np
import onnxruntime as ort
import torch
from gymnasium import spaces
from torch import nn

import digimon_engine
from digimon_gym.agents.entity_policy.card_metadata import (
    CARD_STATIC_DIM_V1,
    CARD_STATIC_DIM_V2,
    CURATED_META_TRAITS,
    build_card_static_table,
)
from digimon_gym.agents.entity_policy.entity_encoder import SharedCardEncoder
from digimon_gym.agents.entity_policy.policy import EntityAttentionRecurrentPolicy
from digimon_gym.digimon_gym import DigimonEnv
from digimon_gym.tensor_profiles import get_tensor_profile


def test_card_metadata_v2_encodes_traits_and_granular_timings():
    t1 = build_card_static_table(digimon_engine.REGISTRY_CAPACITY, feature_version=1)
    t2 = build_card_static_table(digimon_engine.REGISTRY_CAPACITY, feature_version=2)
    assert t1.shape == (digimon_engine.REGISTRY_CAPACITY, CARD_STATIC_DIM_V1)
    assert t2.shape == (digimon_engine.REGISTRY_CAPACITY, CARD_STATIC_DIM_V2)
    assert np.all(t2[0] == 0.0)

    cards = json.loads(Path("data/cards.json").read_text(encoding="utf-8"))
    jup_idx = int(cards["BT24-101"]["index"])
    yosh_idx = int(cards["BT26-091"]["index"])
    elec_idx = int(cards["BT24-031"]["index"])

    ts_col = 67 + CURATED_META_TRAITS.index("ts")
    iliad_col = 67 + CURATED_META_TRAITS.index("iliad")
    ds_col = 67 + CURATED_META_TRAITS.index("data squad")

    # BT24-101 Jupitermon: [TS], [Iliad], [All Turns], trash opponent security, DP minus
    assert t2[jup_idx, ts_col] == 1.0
    assert t2[jup_idx, iliad_col] == 1.0
    assert t2[jup_idx, 23] == 1.0  # [All Turns]
    assert t2[jup_idx, 49] == 1.0  # trash opp security
    assert t2[jup_idx, 52] == 1.0  # DP minus

    # BT24-031 Elecmon: [When Attacking] inherited + add top security to hand
    assert t2[elec_idx, 22] == 1.0  # inherited [When Attacking]
    assert t2[elec_idx, 50] == 1.0  # add top security to hand

    # BT26-091 Yoshino Fujieda: [DATA SQUAD], SOMP, face-down under tamer, digivolve by effect
    assert t2[yosh_idx, ds_col] == 1.0
    assert t2[yosh_idx, 27] == 1.0  # [Start of Your Main Phase]
    assert t2[yosh_idx, 60] == 1.0  # digivolve by effect
    assert t2[yosh_idx, 62] == 1.0  # face down under tamer


def test_shared_card_encoder_refresh_static_table_works():
    enc = SharedCardEncoder(
        vocab_size=digimon_engine.REGISTRY_CAPACITY,
        card_dim=32,
        id_embed_dim=8,
        card_feature_version=2,
    )
    assert enc.card_static_table.shape == (digimon_engine.REGISTRY_CAPACITY, CARD_STATIC_DIM_V2)
    enc.card_static_table.zero_()
    assert float(enc.card_static_table.abs().sum()) == 0.0
    enc.refresh_static_table()
    assert float(enc.card_static_table.abs().sum()) > 0.0


def test_standard_v4_profile_env_and_entity_policy_forward_and_v3_compat():
    prof_v4 = get_tensor_profile("standard_v4")
    assert prof_v4.tensor_version == 4
    assert prof_v4.tensor_size == 6450
    assert prof_v4.card_id_slot_count == 775
    assert prof_v4.scalar_slot_count == 5675
    sec_names = [s.name for s in prof_v4.sections]
    assert "queued_effects" in sec_names

    env = DigimonEnv(tensor_profile="standard_v4")
    obs, info = env.reset(seed=7)
    assert obs.shape == (6450,)
    assert info["tensor_profile"] == "standard_v4"

    # Build both v4 (128-dim card features + queued_effects + pending host card)
    # and v3 (32-dim card features — untouched backward compatibility!)
    for profile_id, expected_dim, expected_static_dim, expected_zones in [
        ("standard_v4", 6450, CARD_STATIC_DIM_V2, 8),
        ("standard_v3", 5890, CARD_STATIC_DIM_V1, 7),
    ]:
        obs_space = spaces.Box(low=-10.0, high=20001.0, shape=(expected_dim,), dtype=np.float32)
        act_space = spaces.Discrete(digimon_engine.ACTION_SPACE_SIZE)
        pol = EntityAttentionRecurrentPolicy(
            obs_space,
            act_space,
            lr_schedule=lambda _: 1e-4,
            tensor_profile_id=profile_id,
            d_model=64,
            card_dim=32,
            id_embed_dim=8,
            n_heads=4,
            n_attn_layers=2,
            ffn_dim=128,
            lstm_hidden_size=64,
        )
        pol.eval()
        assert pol.entity_trunk.card_encoder.static_dim == expected_static_dim
        assert pol.entity_trunk.n_zone_tokens == expected_zones

        batch_obs = torch.zeros((2, expected_dim), dtype=torch.float32)
        if profile_id == "standard_v4":
            batch_obs[0] = torch.from_numpy(obs)
        h0 = torch.zeros((1, 2, 64), dtype=torch.float32)
        c0 = torch.zeros((1, 2, 64), dtype=torch.float32)
        with torch.no_grad():
            logits, values, h_out, c_out = pol.forward_single_step_onnx(batch_obs, h0, c0)
        assert logits.shape == (2, digimon_engine.ACTION_SPACE_SIZE)
        assert values.shape == (2, 1)
        assert h_out.shape == (1, 2, 64)
        assert c_out.shape == (1, 2, 64)
        assert torch.isfinite(logits).all()
        assert torch.isfinite(values).all()


def test_standard_v4_permutation_equivariance():
    prof = get_tensor_profile("standard_v4")
    sec = {s.name: s.offset for s in prof.sections}
    obs_space = spaces.Box(-10.0, 20001.0, (prof.tensor_size,), np.float32)
    act_space = spaces.Discrete(digimon_engine.ACTION_SPACE_SIZE)
    torch.manual_seed(17)
    pol = EntityAttentionRecurrentPolicy(
        obs_space,
        act_space,
        lr_schedule=lambda _: 1e-4,
        tensor_profile_id="standard_v4",
        d_model=64,
        card_dim=32,
        n_heads=4,
        n_attn_layers=1,
        ffn_dim=128,
        lstm_hidden_size=64,
    ).eval()

    hand_off = sec["own_hand"]
    perm_off = sec["permanent_slots"]
    slot_size = int(prof.slot_size)  # 100
    hand_stride = 16

    obs_a = torch.zeros((1, prof.tensor_size), dtype=torch.float32)
    h0 = torch.zeros(hand_stride)
    h0[0], h0[1], h0[6], h0[14] = 1.0, 10.0, 0.5, 1.0
    h5 = torch.zeros(hand_stride)
    h5[0], h5[1], h5[6], h5[15] = 1.0, 25.0, 0.8, 1.0
    obs_a[0, hand_off : hand_off + hand_stride] = h0
    obs_a[0, hand_off + 5 * hand_stride : hand_off + 6 * hand_stride] = h5

    p0 = torch.zeros(slot_size)
    p0[0], p0[1], p0[2], p0[4], p0[6], p0[58], p0[59] = 1.0, 1.0, 1.0, 12.0, 0.4, 1.0, 1.0
    p3 = torch.zeros(slot_size)
    p3[0], p3[1], p3[2], p3[4], p3[6], p3[62] = 1.0, 1.0, 1.0, 44.0, 0.9, 1.0
    obs_a[0, perm_off : perm_off + slot_size] = p0
    obs_a[0, perm_off + 3 * slot_size : perm_off + 4 * slot_size] = p3

    obs_b = obs_a.clone()
    obs_b[0, hand_off : hand_off + hand_stride] = h5
    obs_b[0, hand_off + 5 * hand_stride : hand_off + 6 * hand_stride] = h0
    obs_b[0, perm_off : perm_off + slot_size] = p3
    obs_b[0, perm_off + 3 * slot_size : perm_off + 4 * slot_size] = p0

    h_in = torch.zeros((1, 1, 64))
    c_in = torch.zeros((1, 1, 64))
    with torch.no_grad():
        logits_a, val_a, _, _ = pol.forward_single_step_onnx(obs_a, h_in, c_in)
        logits_b, val_b, _, _ = pol.forward_single_step_onnx(obs_b, h_in, c_in)

    assert abs(float(val_a.item()) - float(val_b.item())) < 1e-4
    assert abs(float(logits_a[0, 0]) - float(logits_b[0, 5])) < 1e-4
    assert abs(float(logits_a[0, 5]) - float(logits_b[0, 0])) < 1e-4
    assert abs(float(logits_a[0, 400 + 0 * 15 + 0]) - float(logits_b[0, 400 + 5 * 15 + 3])) < 1e-4


def test_standard_v4_onnx_export_and_ort_parity(tmp_path):
    """Export a standard_v4 EntityAttentionRecurrentPolicy to single-graph ONNX and verify ORT parity."""

    class _Wrapper(nn.Module):
        def __init__(self, policy: EntityAttentionRecurrentPolicy):
            super().__init__()
            self.policy = policy

        def forward(self, obs, h_in, c_in):
            return self.policy.forward_single_step_onnx(obs, h_in, c_in)

    env = DigimonEnv(tensor_profile="standard_v4")
    obs, _ = env.reset(seed=11)
    obs_space = spaces.Box(low=-10.0, high=20001.0, shape=(6450,), dtype=np.float32)
    act_space = spaces.Discrete(digimon_engine.ACTION_SPACE_SIZE)
    pol = EntityAttentionRecurrentPolicy(
        obs_space,
        act_space,
        lr_schedule=lambda _: 1e-4,
        tensor_profile_id="standard_v4",
        d_model=64,
        card_dim=32,
        id_embed_dim=8,
        n_heads=4,
        n_attn_layers=2,
        ffn_dim=128,
        lstm_hidden_size=64,
    ).eval()
    pol.entity_trunk.card_encoder.bake_for_export()
    wrapper = _Wrapper(pol).eval()

    x = torch.from_numpy(obs).unsqueeze(0)
    h = torch.zeros((1, 1, 64), dtype=torch.float32)
    c = torch.zeros((1, 1, 64), dtype=torch.float32)
    with torch.no_grad():
        pt_logits, pt_val, pt_h, pt_c = wrapper(x, h, c)

    onnx_path = tmp_path / "entity_v4.onnx"
    torch.onnx.export(
        wrapper,
        (x, h, c),
        str(onnx_path),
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
    sess = ort.InferenceSession(str(onnx_path), providers=["CPUExecutionProvider"])
    ort_logits, ort_val, ort_h, ort_c = sess.run(
        ["logits", "value", "h_out", "c_out"],
        {"obs": x.numpy(), "h_in": h.numpy(), "c_in": c.numpy()},
    )
    np.testing.assert_allclose(ort_logits, pt_logits.numpy(), atol=1e-4, rtol=1e-4)
    np.testing.assert_allclose(ort_val, pt_val.numpy(), atol=1e-4, rtol=1e-4)
    np.testing.assert_allclose(ort_h, pt_h.numpy(), atol=1e-4, rtol=1e-4)
    np.testing.assert_allclose(ort_c, pt_c.numpy(), atol=1e-4, rtol=1e-4)


def test_policy_label_smoothing_preserves_simplex_and_floors_rare_branches():
    from digimon_gym.agents.azero_lstm_distill import _normalize_policy_target

    # Binary prompt with 100% mass on one action (e.g. Decline=100, Accept=0)
    vis = np.array([100.0, 0.0], dtype=np.float32)
    raw = _normalize_policy_target(vis, policy_target_power=1.75, policy_prune_min_share=0.03)
    np.testing.assert_allclose(raw, [1.0, 0.0], atol=1e-6)

    smoothed = _normalize_policy_target(
        vis,
        policy_target_power=1.75,
        policy_prune_min_share=0.03,
        policy_label_smoothing=0.02,
    )
    assert abs(float(smoothed.sum()) - 1.0) < 1e-6
    np.testing.assert_allclose(smoothed, [0.99, 0.01], atol=1e-6)

    # Single legal action stays 1.0
    solo = _normalize_policy_target(np.array([5.0], dtype=np.float32), policy_label_smoothing=0.05)
    np.testing.assert_allclose(solo, [1.0], atol=1e-6)

