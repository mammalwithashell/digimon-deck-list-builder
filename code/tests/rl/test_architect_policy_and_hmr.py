"""Phase 3 tests: MetaAttentionSwapPolicy, HMR, HybridProposer, and CoTrainer v3."""

from __future__ import annotations

import json
from collections import Counter
from typing import Dict, List
from unittest.mock import MagicMock, patch

import numpy as np
import pytest
import torch

from digimon_gym.agents.architect_card_features import CardFeatureBank
from digimon_gym.agents.architect_cotraining import CoTrainer
from digimon_gym.agents.architect_curve import load_cards_db
from digimon_gym.agents.architect_field import build_field_from_custom
from digimon_gym.agents.architect_hmr import (
    HindsightMetaReplayBuffer,
    MetaIndependentMatchupStore,
    SwapTransitionRecord,
    compute_hindsight_reward,
    sample_synthetic_meta_weights,
)
from digimon_gym.agents.architect_policy import (
    MetaAttentionDQNAgent,
    MetaAttentionSwapPolicy,
    build_policy_state,
)
from digimon_gym.agents.architect_pool import CandidatePool
from digimon_gym.agents.architect_proposer import HybridProposer
from digimon_gym.agents.architect_simulator import DeckEvalReport, MatchupDiagnostics


def _pick_real_cards(n: int = 12) -> Dict[str, List[str]]:
    db = load_cards_db()
    out: Dict[str, List[str]] = {"egg": [], "3": [], "4": [], "5": [], "6": []}
    for cid, c in sorted(db.items()):
        kind = c.get("card_kind")
        lv = c.get("level")
        if kind == 3 and len(out["egg"]) < 4:
            out["egg"].append(cid)
        elif kind == 0 and lv in (3, 4, 5, 6) and len(out[str(lv)]) < n:
            out[str(lv)].append(cid)
    return out


def test_meta_attention_policy_variable_n_k_and_opponent_permutation_equivariance():
    """MetaAttentionSwapPolicy is permutation-equivariant over opponents and supports variable N/K."""
    cards = _pick_real_cards(10)
    lv3s, lv4s, lv5s, lv6s, eggs = cards["3"], cards["4"], cards["5"], cards["6"], cards["egg"]
    base_main = (
        [lv3s[0]] * 4 + [lv3s[1]] * 4 + [lv3s[2]] * 4
        + [lv4s[0]] * 4 + [lv4s[1]] * 4 + [lv4s[2]] * 4
        + [lv5s[0]] * 4 + [lv5s[1]] * 4
        + [lv6s[0]] * 4 + [lv6s[1]] * 4 + [lv6s[2]] * 4 + [lv6s[3]] * 4 + [lv6s[4]] * 2
    )
    egg_deck = [eggs[0]] * 4
    opp_a = [lv3s[3]] * 12 + [lv4s[3]] * 12 + [lv5s[2]] * 12 + [lv6s[5]] * 14
    opp_b = [lv3s[4]] * 12 + [lv4s[4]] * 12 + [lv5s[3]] * 12 + [lv6s[6]] * 14
    opp_c = [lv3s[5]] * 12 + [lv4s[5]] * 12 + [lv5s[4]] * 12 + [lv6s[7]] * 14

    pool = CandidatePool(
        base_deck=base_main + egg_deck,
        archetype_name="NonExistentForEquivarianceTest",
        extra_cards=[lv3s[6], lv4s[6]],
        use_restricted_list=False,
    )
    snap_abc = build_field_from_custom(
        [
            {"archetype": "OppA", "weight": 0.5, "deck": opp_a},
            {"archetype": "OppB", "weight": 0.3, "deck": opp_b},
            {"archetype": "OppC", "weight": 0.2, "deck": opp_c},
        ],
        implemented_cards=set(opp_a + opp_b + opp_c),
    )
    snap_cba = build_field_from_custom(
        [
            {"archetype": "OppC", "weight": 0.2, "deck": opp_c},
            {"archetype": "OppB", "weight": 0.3, "deck": opp_b},
            {"archetype": "OppA", "weight": 0.5, "deck": opp_a},
        ],
        implemented_cards=set(opp_a + opp_b + opp_c),
    )

    bank = CardFeatureBank()
    torch.manual_seed(0)
    agent = MetaAttentionDQNAgent(policy=MetaAttentionSwapPolicy(d_model=64, n_heads=4, ffn_dim=128))

    st_abc = build_policy_state(
        pool=pool,
        deck_counts=Counter(base_main),
        egg_counts=Counter(egg_deck),
        field_snapshot=snap_abc,
        feature_bank=bank,
    )
    st_cba = build_policy_state(
        pool=pool,
        deck_counts=Counter(base_main),
        egg_counts=Counter(egg_deck),
        field_snapshot=snap_cba,
        feature_bank=bank,
    )

    q_abc = agent.predict_q(st_abc)
    q_cba = agent.predict_q(st_cba)
    valid = st_abc.action_mask > 0.5
    max_diff = float(np.max(np.abs(q_abc[valid] - q_cba[valid])))
    assert max_diff < 1e-4, f"Expected opponent permutation equivariance, got max_diff={max_diff}"

    # Now add a brand-new unseen candidate card to the pool -> variable N works with zero shape errors
    pool_bigger = CandidatePool(
        base_deck=base_main + egg_deck,
        archetype_name="NonExistentForEquivarianceTest",
        extra_cards=[lv3s[6], lv4s[6], lv5s[5], lv6s[8]],
        use_restricted_list=False,
    )
    assert pool_bigger.n_candidates > pool.n_candidates
    st_big = build_policy_state(
        pool=pool_bigger,
        deck_counts=Counter(base_main),
        egg_counts=Counter(egg_deck),
        field_snapshot=snap_abc,
        feature_bank=bank,
    )
    q_big = agent.predict_q(st_big)
    assert q_big.shape == (pool_bigger.action_size,)
    action = agent.select_action(st_big, deterministic=True)
    assert st_big.action_mask[action] > 0.5


def test_hmr_store_synthetic_weights_and_meta_sensitivity(tmp_path):
    """MetaIndependentMatchupStore round-trips SQLite/JSONL, and HMR trains meta-sensitive swaps."""
    cards = _pick_real_cards(10)
    lv3s, lv4s, lv5s, lv6s, eggs = cards["3"], cards["4"], cards["5"], cards["6"], cards["egg"]
    base_main = (
        [lv3s[0]] * 4 + [lv3s[1]] * 4 + [lv3s[2]] * 4
        + [lv4s[0]] * 4 + [lv4s[1]] * 4 + [lv4s[2]] * 4
        + [lv5s[0]] * 4 + [lv5s[1]] * 4
        + [lv6s[0]] * 4 + [lv6s[1]] * 4 + [lv6s[2]] * 4 + [lv6s[3]] * 4 + [lv6s[4]] * 2
    )
    egg_deck = [eggs[0]] * 4
    tech_a = lv3s[6]
    tech_b = lv4s[6]
    pool = CandidatePool(
        base_deck=base_main + egg_deck,
        archetype_name="NonExistentHmrArch",
        extra_cards=[tech_a, tech_b],
        use_restricted_list=False,
    )

    opp_a = [lv3s[3]] * 12 + [lv4s[3]] * 12 + [lv5s[2]] * 12 + [lv6s[5]] * 14
    opp_b = [lv3s[4]] * 12 + [lv4s[4]] * 12 + [lv5s[3]] * 12 + [lv6s[6]] * 14
    snap = build_field_from_custom(
        [
            {"archetype": "SwarmRoom", "weight": 0.5, "deck": opp_a},
            {"archetype": "TallRoom", "weight": 0.5, "deck": opp_b},
        ],
        implemented_cards=set(opp_a + opp_b),
    )

    # 1. Verify MetaIndependentMatchupStore SQLite + JSONL persistence
    db_path = tmp_path / "matchups.sqlite"
    store = MetaIndependentMatchupStore(db_path)
    fake_rep = DeckEvalReport(
        weighted_wr=0.55,
        weighted_wr_se=0.04,
        games_played=20,
        pilot_id="greedy",
        critic_calibrated=None,
        value_diagnostics_trusted=False,
        seed=42,
        matchups={
            "SwarmRoom": MatchupDiagnostics(
                archetype="SwarmRoom", weight=0.5, wins=6, losses=4, draws=0, wr=0.6,
                loss_mass=0.2, wr_first=0.6, wr_second=0.6, avg_turns_win=7.0, avg_turns_loss=7.0,
                avg_sec_margin=1.0, avg_opp_sec_on_loss=2.0, brick_rate=0.1,
                avg_v0=None, avg_min_dv=None, avg_min_dv_turn=None, opponent_pilot_id="greedy",
            ),
            "TallRoom": MatchupDiagnostics(
                archetype="TallRoom", weight=0.5, wins=5, losses=5, draws=0, wr=0.5,
                loss_mass=0.25, wr_first=0.5, wr_second=0.5, avg_turns_win=7.0, avg_turns_loss=7.0,
                avg_sec_margin=0.0, avg_opp_sec_on_loss=2.0, brick_rate=0.1,
                avg_v0=None, avg_min_dv=None, avg_min_dv_turn=None, opponent_pilot_id="greedy",
            ),
        },
        cards={},
    )
    inserted = store.record_eval_report(base_main, snap, fake_rep)
    assert inserted == 2
    jsonl_path = tmp_path / "matchups.jsonl"
    exported = store.export_jsonl(jsonl_path)
    assert exported == 2
    assert len(jsonl_path.read_text(encoding="utf-8").strip().splitlines()) == 2
    store.close()

    # 2. Verify synthetic meta weights + analytical hindsight reward
    weights = sample_synthetic_meta_weights(
        ["SwarmRoom", "TallRoom"],
        {"SwarmRoom": 0.5, "TallRoom": 0.5},
        n_samples=8,
        rng=np.random.default_rng(7),
    )
    assert len(weights) == 8
    for w in weights:
        assert abs(sum(w.values()) - 1.0) < 1e-6

    r_pos = compute_hindsight_reward(
        {"SwarmRoom": 0.4, "TallRoom": 0.5},
        {"SwarmRoom": 0.7, "TallRoom": 0.5},
        {"SwarmRoom": 1.0, "TallRoom": 0.0},
    )
    assert r_pos > 0.0

    # 3. Behavioral Meta-Sensitivity Test: train MetaAttentionDQNAgent with HMR on two opposite tech swaps
    # Cut lv6s[4] -> add tech_a crushes SwarmRoom (+0.35 WR), hurts TallRoom (-0.15 WR)
    # Cut lv6s[4] -> add tech_b crushes TallRoom (+0.35 WR), hurts SwarmRoom (-0.15 WR)
    act_a = pool.encode_action(lv6s[4], tech_a)
    act_b = pool.encode_action(lv6s[4], tech_b)

    base_counts = Counter(base_main)
    next_a = Counter(base_main)
    next_a[lv6s[4]] -= 1
    next_a[tech_a] += 1
    next_b = Counter(base_main)
    next_b[lv6s[4]] -= 1
    next_b[tech_b] += 1

    buf = HindsightMetaReplayBuffer(capacity=100, hmr_k=8, reward_amplification=2.0, seed=42)
    buf.add(
        SwapTransitionRecord(
            deck_before=dict(base_counts),
            deck_after=dict(next_a),
            egg_counts=dict(Counter(egg_deck)),
            action_id=act_a,
            done=True,
            step=0,
            max_swaps=1,
            field_snapshot=snap,
            wr_before_by_arch={"SwarmRoom": 0.45, "TallRoom": 0.45},
            wr_after_by_arch={"SwarmRoom": 0.80, "TallRoom": 0.30},
        )
    )
    buf.add(
        SwapTransitionRecord(
            deck_before=dict(base_counts),
            deck_after=dict(next_b),
            egg_counts=dict(Counter(egg_deck)),
            action_id=act_b,
            done=True,
            step=0,
            max_swaps=1,
            field_snapshot=snap,
            wr_before_by_arch={"SwarmRoom": 0.45, "TallRoom": 0.45},
            wr_after_by_arch={"SwarmRoom": 0.30, "TallRoom": 0.80},
        )
    )

    bank = CardFeatureBank()
    torch.manual_seed(42)
    agent = MetaAttentionDQNAgent(
        policy=MetaAttentionSwapPolicy(d_model=64, n_heads=4, ffn_dim=128),
        lr=3e-3,
    )
    for _ in range(80):
        batch = buf.sample_batch(batch_size=8, pool=pool, feature_bank=bank)
        agent.train_on_transitions(batch)

    # Zero-retraining inference on two opposite rooms!
    st_swarm = build_policy_state(
        pool=pool,
        deck_counts=base_counts,
        egg_counts=Counter(egg_deck),
        field_snapshot=snap,
        feature_bank=bank,
        opp_weight_override={"SwarmRoom": 0.95, "TallRoom": 0.05},
    )
    st_tall = build_policy_state(
        pool=pool,
        deck_counts=base_counts,
        egg_counts=Counter(egg_deck),
        field_snapshot=snap,
        feature_bank=bank,
        opp_weight_override={"SwarmRoom": 0.05, "TallRoom": 0.95},
    )
    q_swarm = agent.predict_q(st_swarm)
    q_tall = agent.predict_q(st_tall)
    assert q_swarm[act_a] > q_swarm[act_b], "In SwarmRoom, tech_a should outscore tech_b"
    assert q_tall[act_b] > q_tall[act_a], "In TallRoom, tech_b should outscore tech_a"


def test_hybrid_proposer_fuses_beam_and_policy():
    """HybridProposer combines SurrogateBeamSearch and MetaAttentionSwapPolicy plans cleanly."""
    cards = _pick_real_cards(10)
    lv3s, lv4s, lv5s, lv6s, eggs = cards["3"], cards["4"], cards["5"], cards["6"], cards["egg"]
    base_main = (
        [lv3s[0]] * 4 + [lv3s[1]] * 4 + [lv3s[2]] * 4
        + [lv4s[0]] * 4 + [lv4s[1]] * 4 + [lv4s[2]] * 4
        + [lv5s[0]] * 4 + [lv5s[1]] * 4
        + [lv6s[0]] * 4 + [lv6s[1]] * 4 + [lv6s[2]] * 4 + [lv6s[3]] * 4 + [lv6s[4]] * 2
    )
    egg_deck = [eggs[0]] * 4
    opp_a = [lv3s[3]] * 12 + [lv4s[3]] * 12 + [lv5s[2]] * 12 + [lv6s[5]] * 14
    snap = build_field_from_custom(
        [{"archetype": "OppA", "weight": 1.0, "deck": opp_a}],
        implemented_cards=set(opp_a),
    )
    pool = CandidatePool(
        base_deck=base_main + egg_deck,
        archetype_name="NonExistentHybridArch",
        extra_cards=[lv3s[6], lv4s[6]],
        use_restricted_list=False,
    )
    bank = CardFeatureBank()
    policy = MetaAttentionSwapPolicy(d_model=64, n_heads=4, ffn_dim=128)
    proposer = HybridProposer(
        pool=pool,
        feature_bank=bank,
        field_snapshot=snap,
        surrogate=None,
        policy=policy,
        beam_width=6,
    )
    res = proposer.propose(base_main, egg_deck, mode="hybrid", max_swaps=2, top_k=5)
    assert len(res.plans) >= 1
    assert res.elapsed_ms >= 0.0
    sources = {p.source for p in res.plans}
    assert sources.issubset({"surrogate_beam", "attention_policy", "hybrid"})


def test_cotrainer_v3_recipe_calibration_sidecar_and_sprt_gate(tmp_path):
    """CoTrainer v3 recipe runs KL-PPO fork -> calibrate-critic-only -> ONNX sidecar -> SPRT gate."""
    gen_zip = tmp_path / "v3_gen6.zip"
    gen_zip.write_bytes(b"fake-zip")
    shards = tmp_path / "shards"
    shards.mkdir()

    trainer = CoTrainer(
        archetype_name="TestArch",
        base_deck=["BT1-010"] * 50,
        meta_config={"archetypes": {"OppA": {"local_meta_share": 1.0}}},
        output_dir=str(tmp_path / "cotrain_out"),
        use_v3_recipe=True,
        v3_generalist_zip=str(gen_zip),
        calibration_shards_dir=str(shards),
    )

    def _fake_subprocess_run(cmd, **kwargs):
        from pathlib import Path
        cmd_list = [str(c) for c in cmd]
        for flag in ("--output", "--save-path", "--model-out", "--out"):
            if flag in cmd_list:
                out_path = Path(cmd_list[cmd_list.index(flag) + 1])
                out_path.parent.mkdir(parents=True, exist_ok=True)
                out_path.write_bytes(b"fake-artifact")
        if any("pilot_training" in c for c in cmd_list):
            if "--save-dir" in cmd_list:
                sd = Path(cmd_list[cmd_list.index("--save-dir") + 1])
                sd.mkdir(parents=True, exist_ok=True)
                (sd / "pilot_cycle_1.zip").write_bytes(b"fake-zip")
        return MagicMock(returncode=0, stdout="", stderr="")

    cycle_dir = tmp_path / "cotrain_out" / "cycle_1"
    cycle_dir.mkdir(parents=True, exist_ok=True)
    with patch("subprocess.run", side_effect=_fake_subprocess_run):
        result_path = trainer._run_pilot_cycle_v3(
            cycle=1,
            deck=["BT1-010"] * 50,
            cycle_dir=cycle_dir,
            timesteps=1000,
            seed=42,
        )

    assert result_path is not None
    # Verify _export_onnx stamps critic_calibrated=True on calibrated checkpoints
    cal_zip = cycle_dir / "pilot_v3_calibrated.zip"
    cal_zip.write_bytes(b"fake-cal-zip")
    cal_onnx = str(cycle_dir / "pilot_v3_calibrated.onnx")
    with patch("subprocess.run", side_effect=_fake_subprocess_run):
        exported = trainer._export_onnx(str(cal_zip), cal_onnx)
    assert exported == cal_onnx
    meta = json.loads(open(f"{cal_onnx}.meta.json", "r", encoding="utf-8").read())
    assert meta["critic_calibrated"] is True
    assert meta["training_stage"] == "v3_specialist_calibrated"

    # Verify SPRT promotion helper
    decision = trainer.evaluate_sprt_promotion(
        stage_a_wr=0.62,
        challenger_wins=31,
        champion_wins=9,
        pairs_played=20,
    )
    assert decision["promote"] is True
