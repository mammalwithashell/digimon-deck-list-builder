"""End-to-end tests for standard_v3, EntityAttentionRecurrentPolicy, cross-profile
frozen opponents, enhanced LSTM distillation, phased v3 campaign, and Architect fidelity."""

from __future__ import annotations

import json
import time
from pathlib import Path

import numpy as np
import pytest
import torch

from digimon_engine import ACTION_SPACE_SIZE, RustHeadlessGame, get_observation_layout


def _basic_deck() -> list[str]:
    return ["ST1-01"] * 4 + ["ST1-03"] * 50


def _write_synthetic_v3_shard(
    shard_root: Path,
    *,
    profile: str = "standard_v3",
    n_games: int = 4,
    steps_per_seat: int = 4,
    seed: int = 0,
) -> Path:
    from digimon_gym.tensor_profiles import get_tensor_profile
    from model_contract import current_contract

    rng = np.random.default_rng(seed)
    layout = get_tensor_profile(profile)
    obs_dim = int(layout.tensor_size)
    contract = current_contract(profile)

    shard_dir = shard_root / "shard-000"
    shard_dir.mkdir(parents=True, exist_ok=True)

    rows = n_games * 2 * steps_per_seat
    obs = np.zeros((rows, obs_dim), dtype=np.float32)
    # Populate a valid own battle permanent and hand card per row so attention is non-trivial
    sec_map = {s.name: s.offset for s in layout.sections}
    perm_off = sec_map["permanent_slots"]
    hand_off = sec_map["own_hand"]
    obs[:, perm_off] = 1.0
    obs[:, perm_off + 8] = 3.0  # card index 3
    obs[:, hand_off] = 1.0
    obs[:, hand_off + 1] = 5.0  # card index 5

    offsets = [0]
    actions = []
    visits = []
    policy_weight = np.ones(rows, dtype=np.float32)
    forced_selection = np.zeros(rows, dtype=np.uint8)
    chain_anchor_idx = np.full(rows, -1, dtype=np.int64)
    root_q = rng.uniform(-0.8, 0.8, size=rows).astype(np.float32)
    sec_margin = rng.uniform(-1.0, 1.0, size=rows).astype(np.float32)
    turns_remaining = rng.uniform(0.0, 1.0, size=rows).astype(np.float32)
    opp_archetype_id = rng.integers(0, 6, size=rows, dtype=np.int32)
    z = np.zeros(rows, dtype=np.float32)
    terminated = np.ones(rows, dtype=np.uint8)
    mover = np.zeros(rows, dtype=np.uint8)
    game_id = np.zeros(rows, dtype=np.int32)

    idx = 0
    for g in range(n_games):
        winner = g % 2
        for m in (0, 1):
            for _ in range(steps_per_seat):
                acts = [0, 61, 62]
                vis = [10.0, 4.0, 2.0] if m == winner else [2.0, 4.0, 10.0]
                actions.extend(acts)
                visits.extend(vis)
                offsets.append(len(actions))
                z[idx] = 1.0 if m == winner else -1.0
                mover[idx] = m
                game_id[idx] = g
                idx += 1

    np.save(shard_dir / "obs.npy", obs)
    np.save(shard_dir / "policy_offsets.npy", np.asarray(offsets, dtype=np.int64))
    np.save(shard_dir / "policy_actions.npy", np.asarray(actions, dtype=np.int32))
    np.save(shard_dir / "policy_visits.npy", np.asarray(visits, dtype=np.float32))
    np.save(shard_dir / "policy_weight.npy", policy_weight)
    np.save(shard_dir / "forced_selection.npy", forced_selection)
    np.save(shard_dir / "chain_anchor_idx.npy", chain_anchor_idx)
    np.save(shard_dir / "root_q.npy", root_q)
    np.save(shard_dir / "sec_margin.npy", sec_margin)
    np.save(shard_dir / "turns_remaining.npy", turns_remaining)
    np.save(shard_dir / "opp_archetype_id.npy", opp_archetype_id)
    np.save(shard_dir / "z.npy", z)
    np.save(shard_dir / "terminated.npy", terminated)
    np.save(shard_dir / "mover.npy", mover)
    np.save(shard_dir / "game_id.npy", game_id)

    manifest = {
        "schema": "selfplay-shards-v1",
        "observation_profile": profile,
        "obs_dim": obs_dim,
        "action_dim": int(ACTION_SPACE_SIZE),
        "value_target": "terminal_outcome",
        "model_contract": contract,
        "information": {"regime": "open_decklist", "knowledge_schema": 2},
        "shards": [{"dir": "shard-000", "rows": rows}],
    }
    (shard_root / "manifest.json").write_text(json.dumps(manifest, indent=2), encoding="utf-8")
    return shard_root


def test_standard_v3_profile_and_cross_profile_tensor_getter():
    from digimon_gym.tensor_profiles import (
        get_tensor_profile,
        get_tensor_profile_for_observation_shape,
    )

    p3 = get_tensor_profile("standard_v3")
    assert p3.id == "standard_v3"
    assert p3.tensor_version == 3
    assert p3.tensor_size == 9746
    assert get_tensor_profile_for_observation_shape((9746,)).id == "standard_v3"
    assert get_tensor_profile_for_observation_shape((9874,)).id == "standard_lite_deck_v2"

    deck = _basic_deck()
    runner = RustHeadlessGame(deck, deck, seed=11, observation_profile="standard_v3")
    obs_v3 = np.asarray(runner.get_board_tensor(1), dtype=np.float32)
    obs_v2 = np.asarray(runner.get_board_tensor_for_profile(2, "standard_lite_v2"), dtype=np.float32)
    assert obs_v3.shape == (9746,)
    assert obs_v2.shape == (9434,)
    assert obs_v3[0] == 3.0
    assert obs_v2[0] == 2.0


def test_fuzz_tensor_standard_v3_zero_collisions():
    from tools.puzzle_lab.tensor_fuzzer import CORE_RULE_FAMILIES, run_tensor_completeness_fuzz

    report = run_tensor_completeness_fuzz(
        profile="standard_v3",
        families=list(CORE_RULE_FAMILIES),
    )
    collisions = [r.family for r in report.results if r.status != "distinguished"]
    assert not collisions, f"standard_v3 still has tensor collisions: {collisions}"


def test_entity_policy_permutation_equivariance():
    import gymnasium as gym
    from digimon_gym.agents.entity_policy import EntityAttentionRecurrentPolicy
    from digimon_gym.tensor_profiles import get_tensor_profile

    prof = get_tensor_profile("standard_v3")
    sec = {s.name: s.offset for s in prof.sections}

    obs_space = gym.spaces.Box(-10.0, 20001.0, (prof.tensor_size,), np.float32)
    act_space = gym.spaces.Discrete(ACTION_SPACE_SIZE)
    torch.manual_seed(42)
    policy = EntityAttentionRecurrentPolicy(
        obs_space,
        act_space,
        lr_schedule=lambda _: 1e-4,
        tensor_profile_id="standard_v3",
        d_model=64,
        card_dim=32,
        n_heads=4,
        n_attn_layers=1,
        ffn_dim=128,
        lstm_hidden_size=64,
    )
    policy.eval()

    # Build a synthetic board with 2 distinct hand cards (slots 0 and 5) and 2 distinct battle perms (slots 0 and 3)
    obs_a = torch.zeros((1, prof.tensor_size), dtype=torch.float32)
    hand_off = sec["own_hand"]
    perm_off = sec["permanent_slots"]

    # Hand slot 0 vs Hand slot 5
    h0 = torch.zeros(32)
    h0[0] = 1.0
    h0[1] = 10.0
    h0[3] = 0.5
    h5 = torch.zeros(32)
    h5[0] = 1.0
    h5[1] = 25.0
    h5[3] = 0.8
    obs_a[0, hand_off : hand_off + 32] = h0
    obs_a[0, hand_off + 5 * 32 : hand_off + 6 * 32] = h5

    # Battle slot 0 vs Battle slot 3 (keep slot index float = 0 to test pure content equivariance)
    p0 = torch.zeros(99)
    p0[0] = 1.0
    p0[1] = 1.0
    p0[3] = 1.0
    p0[8] = 12.0
    p0[21] = 0.4
    p3 = torch.zeros(99)
    p3[0] = 1.0
    p3[1] = 1.0
    p3[3] = 1.0
    p3[8] = 44.0
    p3[21] = 0.9
    obs_a[0, perm_off : perm_off + 99] = p0
    obs_a[0, perm_off + 3 * 99 : perm_off + 4 * 99] = p3

    # Permuted observation: swap hand 0 <-> 5 and battle 0 <-> 3
    obs_b = obs_a.clone()
    obs_b[0, hand_off : hand_off + 32] = h5
    obs_b[0, hand_off + 5 * 32 : hand_off + 6 * 32] = h0
    obs_b[0, perm_off : perm_off + 99] = p3
    obs_b[0, perm_off + 3 * 99 : perm_off + 4 * 99] = p0

    h0_in = torch.zeros((1, 1, 64))
    c0_in = torch.zeros((1, 1, 64))
    with torch.no_grad():
        logits_a, val_a, _, _ = policy.forward_single_step_onnx(obs_a, h0_in, c0_in)
        logits_b, val_b, _, _ = policy.forward_single_step_onnx(obs_b, h0_in, c0_in)

    # Value is permutation-invariant
    assert abs(float(val_a.item()) - float(val_b.item())) < 1e-4
    # PLAY_HAND logits swap 0 <-> 5
    assert abs(float(logits_a[0, 0]) - float(logits_b[0, 5])) < 1e-4
    assert abs(float(logits_a[0, 5]) - float(logits_b[0, 0])) < 1e-4
    # DIGIVOLVE(hand 0 -> field 0) swaps with DIGIVOLVE(hand 5 -> field 3)
    evo_a_00 = float(logits_a[0, 400 + 0 * 15 + 0])
    evo_b_53 = float(logits_b[0, 400 + 5 * 15 + 3])
    assert abs(evo_a_00 - evo_b_53) < 1e-4
    # ATTACK(attacker 0 -> security 14) swaps with ATTACK(attacker 3 -> security 14)
    atk_a_0 = float(logits_a[0, 100 + 0 * 15 + 14])
    atk_b_3 = float(logits_b[0, 100 + 3 * 15 + 14])
    assert abs(atk_a_0 - atk_b_3) < 1e-4


def test_entity_distill_export_onnx_and_critic_calibration(tmp_path: Path):
    import onnxruntime as ort
    from digimon_gym.agents.azero_lstm_distill import distill_lstm
    from digimon_gym.agents.maskable_recurrent import MaskableRecurrentPPO
    from digimon_gym.inference.onnx_policy import OnnxLstmPolicy

    shards = _write_synthetic_v3_shard(tmp_path / "shards")
    out_zip = tmp_path / "entity_v3.zip"
    out_onnx = tmp_path / "entity_v3.onnx"

    summary = distill_lstm(
        shard_dirs=[shards],
        out=out_zip,
        policy_kind="entity",
        d_model=128,
        card_dim=48,
        n_heads=4,
        n_attn_layers=1,
        ffn_dim=256,
        lstm_hidden_size=192,
        epochs=2,
        seq_batch_size=4,
        lr=3e-4,
        cosine_lr=True,
        q_mix=0.40,
        consistency_coef=0.25,
        holdout_fraction=0.25,
        device="cpu",
        seed=7,
        export_onnx=out_onnx,
    )
    assert out_zip.is_file()
    assert out_onnx.is_file()
    # Combined single-graph export must NOT require companion .value.onnx
    meta = json.loads(Path(f"{out_onnx}.meta.json").read_text(encoding="utf-8"))
    assert meta["value_head"] == "inline"
    assert meta["observation_profile"] == "standard_v3"
    assert summary["lstm_hidden_size"] == 192

    # OnnxLstmPolicy auto-detects hidden_size=192 and works seamlessly on combined graph
    pol = OnnxLstmPolicy(str(out_onnx))
    assert pol.hidden_size == 192
    dummy_obs = np.zeros((9746,), dtype=np.float32)
    mask = np.zeros((ACTION_SPACE_SIZE,), dtype=np.int8)
    mask[62] = 1
    assert pol.predict(dummy_obs, mask) == 62

    # Quick 1-thread CPU ONNX throughput benchmark
    so = ort.SessionOptions()
    so.intra_op_num_threads = 1
    so.inter_op_num_threads = 1
    sess = ort.InferenceSession(str(out_onnx), sess_options=so, providers=["CPUExecutionProvider"])
    obs_b = np.zeros((1, 9746), dtype=np.float32)
    h_b = np.zeros((1, 1, 192), dtype=np.float32)
    c_b = np.zeros((1, 1, 192), dtype=np.float32)
    for _ in range(5):
        sess.run(["logits", "value", "h_out", "c_out"], {"obs": obs_b, "h_in": h_b, "c_in": c_b})
    n_iters = 50
    t0 = time.perf_counter()
    for _ in range(n_iters):
        sess.run(["logits", "value", "h_out", "c_out"], {"obs": obs_b, "h_in": h_b, "c_in": c_b})
    dec_per_sec = n_iters / max(1e-6, time.perf_counter() - t0)
    print(f"[benchmark] EntityAttention(d=128,1L,H=192) combined ONNX 1-thread CPU: {dec_per_sec:.1f} dec/s")
    assert dec_per_sec > 50.0

    # Test --calibrate-critic-only freezes actor/trunk weights bit-identically
    before_model = MaskableRecurrentPPO.load(str(out_zip), device="cpu")
    before_actor = before_model.policy.pointer_head.play_head.weight.detach().clone()
    before_critic = before_model.policy.entity_value_head[0].weight.detach().clone()

    cal_zip = tmp_path / "entity_v3_cal.zip"
    distill_lstm(
        shard_dirs=[shards],
        out=cal_zip,
        init_from=out_zip,
        epochs=2,
        seq_batch_size=4,
        lr=1e-3,
        q_mix=0.40,
        calibrate_critic_only=True,
        holdout_fraction=0.25,
        device="cpu",
        seed=9,
    )
    after_model = MaskableRecurrentPPO.load(str(cal_zip), device="cpu")
    assert torch.equal(before_actor, after_model.policy.pointer_head.play_head.weight.detach())
    assert not torch.equal(before_critic, after_model.policy.entity_value_head[0].weight.detach())

    # End-to-end KL-anchored MaskableRecurrentPPO step on EntityAttentionRecurrentPolicy
    from sb3_contrib.common.wrappers import ActionMasker
    from digimon_gym.digimon_gym import DigimonEnv

    deck = _basic_deck()
    ppo_env = ActionMasker(
        DigimonEnv(deck1=deck, deck2=deck, tensor_profile="standard_v3"),
        lambda e: e.action_mask(),
    )
    ppo_model = MaskableRecurrentPPO.load(
        str(out_zip),
        env=ppo_env,
        device="cpu",
        kl_anchor_path=str(out_zip),
        kl_coef=0.03,
        custom_objects={"n_steps": 16, "batch_size": 16, "n_epochs": 1},
    )
    ppo_model.learn(total_timesteps=16)
    assert ppo_model.num_timesteps >= 16


def test_cross_profile_python_opponent_v3_env_vs_v2_onnx(tmp_path: Path):
    from digimon_gym.agents.azero_lstm_distill import distill_lstm
    from digimon_gym.agents.pilot_training import make_agent_opponent_fn
    from digimon_gym.digimon_gym import DigimonEnv

    # Create a tiny frozen standard_lite_v2 LSTM ONNX model
    shards_v2 = _write_synthetic_v3_shard(tmp_path / "shards_v2", profile="standard_lite_v2", n_games=2, steps_per_seat=2)
    v2_zip = tmp_path / "frozen_v2.zip"
    v2_onnx = tmp_path / "frozen_v2.onnx"
    distill_lstm(
        shard_dirs=[shards_v2],
        out=v2_zip,
        policy_kind="mlp_lstm",
        lstm_hidden_size=32,
        net_arch=[32],
        features_dim=32,
        epochs=1,
        seq_batch_size=2,
        holdout_fraction=0.0,
        device="cpu",
        seed=1,
        export_onnx=v2_onnx,
    )

    # Run a standard_v3 DigimonEnv with the frozen v2 ONNX on Seat 2
    deck = _basic_deck()
    env = DigimonEnv(deck1=deck, deck2=deck, tensor_profile="standard_v3")
    obs, info = env.reset(seed=5)
    assert obs.shape == (9746,)

    opp_fn = make_agent_opponent_fn(str(v2_onnx), algorithm="lstm")
    action = opp_fn(env)
    mask = env.action_mask()
    assert mask[action] > 0


def test_v3_campaign_plan_sprt_and_architect_fidelity(tmp_path: Path):
    from tools.architect_fidelity_eval import compute_fidelity_report, kendall_tau, spearman_rho
    from tools.run_v3_hybrid_campaign import (
        V3CampaignConfig,
        evaluate_sprt_gate_decision,
        generate_campaign_plan,
        pfsp_weight,
    )

    # Campaign plan enforces delayed frozen v2 introduction (off in Phase 0 & 1, ramped in Phase 2)
    cfg = V3CampaignConfig(
        work_dir=tmp_path / "run",
        decks_json=tmp_path / "decks.json",
        frozen_v2_models=[tmp_path / "v2_champ.onnx"],
        phase1_gens=2,
        total_gens=4,
        dry_run=True,
    )
    plan = generate_campaign_plan(cfg)
    assert plan["phases"][0]["legacy_opponents_enabled"] is False
    assert plan["phases"][1]["legacy_opponents_enabled"] is False
    assert plan["phases"][2]["legacy_opponents_enabled"] is False
    assert plan["phases"][3]["legacy_opponents_enabled"] is True
    assert plan["phases"][3]["legacy_opponent_share"] == pytest.approx(0.15)
    assert plan["phases"][4]["legacy_opponent_share"] == pytest.approx(0.30)
    assert pfsp_weight(0.2) > pfsp_weight(0.8)

    # Two-stage SPRT gate logic
    d_stage_a = evaluate_sprt_gate_decision(
        stage_a_wr=0.35, stage_a_reject_wr=0.43, challenger_wins=0, champion_wins=0, pairs_played=0, max_pairs=80
    )
    assert d_stage_a["status"] == "decided" and d_stage_a["promote"] is False and d_stage_a["keep_warm_start"] is False
    d_early_prom = evaluate_sprt_gate_decision(
        stage_a_wr=0.55, stage_a_reject_wr=0.43, challenger_wins=14, champion_wins=6, pairs_played=20, max_pairs=80
    )
    assert d_early_prom["status"] == "decided" and d_early_prom["promote"] is True
    d_close_tie = evaluate_sprt_gate_decision(
        stage_a_wr=0.51, stage_a_reject_wr=0.43, challenger_wins=39, champion_wins=41, pairs_played=80, max_pairs=80
    )
    assert d_close_tie["status"] == "decided" and d_close_tie["promote"] is False and d_close_tie["keep_warm_start"] is True

    # Architect fidelity metrics
    assert spearman_rho([0.9, 0.7, 0.5, 0.2], [0.85, 0.65, 0.55, 0.1]) == pytest.approx(1.0)
    assert kendall_tau([0.9, 0.7, 0.5, 0.2], [0.2, 0.5, 0.7, 0.9]) == pytest.approx(-1.0)
    rep = compute_fidelity_report(
        variant_names=["base", "good_tech", "bad_cut", "brick"],
        tier2_win_rates={"good_tech": 0.65, "base": 0.55, "bad_cut": 0.45, "brick": 0.25},
        tier1_results={
            "v3_entity": {"win_rates": {"good_tech": 0.63, "base": 0.54, "bad_cut": 0.46, "brick": 0.28}, "elapsed_seconds": 1.2, "games_per_variant": 40},
            "greedy": {"win_rates": {"good_tech": 0.40, "base": 0.55, "bad_cut": 0.60, "brick": 0.30}, "elapsed_seconds": 0.3, "games_per_variant": 40},
        },
    )
    assert rep["pilots"]["v3_entity"]["spearman_rho"] == pytest.approx(1.0)
    assert rep["pilots"]["v3_entity"]["top1_match"] is True
    assert len(rep["pilots"]["v3_entity"]["disagreements"]) == 0
    assert rep["pilots"]["greedy"]["top1_match"] is False
    assert len(rep["pilots"]["greedy"]["disagreements"]) >= 1
