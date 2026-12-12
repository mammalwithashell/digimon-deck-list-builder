"""Unit tests for v3.4 deep-search 3L-wide training infrastructure."""
from __future__ import annotations

import math
from pathlib import Path

import numpy as np
import torch

from digimon_gym.agents.azero_lstm_distill import SeatSequence, _cached_anchor_kl_loss
from digimon_gym.agents.pilot_training import _build_argparser
from digimon_gym.agents.training_config import TrainingConfig
from tools import eval_mastery_gates, v34_coevolution_driver


def test_training_config_and_cli_expose_binary_phase_protections() -> None:
    cfg = TrainingConfig()
    assert cfg.breeding_kl_mult == 1.0
    assert cfg.mulligan_kl_mult == 1.0
    assert cfg.binary_phase_ent_coef == 0.0

    parser = _build_argparser()
    args = parser.parse_args(
        [
            "--breeding-kl-mult",
            "4.0",
            "--mulligan-kl-mult",
            "4.5",
            "--binary-phase-ent-coef",
            "0.03",
        ]
    )
    assert args.breeding_kl_mult == 4.0
    assert args.mulligan_kl_mult == 4.5
    assert args.binary_phase_ent_coef == 0.03


def test_cached_anchor_kl_loss_no_nan_with_zero_prob_neg_inf() -> None:
    seq = SeatSequence(
        game_id=0,
        mover=1,
        obs=np.zeros((2, 4), dtype=np.float32),
        offsets=np.array([0, 2, 4], dtype=np.int64),
        actions=np.array([0, 1, 0, 1], dtype=np.int32),
        visits=np.array([1.0, 1.0, 1.0, 1.0], dtype=np.float32),
        z=np.array([1.0, 1.0], dtype=np.float32),
        policy_weight=np.array([1.0, 1.0], dtype=np.float32),
        terminated=True,
        root_q=np.array([0.0, 0.0], dtype=np.float32),
        sec_margin=np.array([0.0, 0.0], dtype=np.float32),
        turns_remaining=np.array([0.5, 0.25], dtype=np.float32),
        opp_archetype_id=np.array([0, 0], dtype=np.int32),
        is_extra=False,
    )
    # p_t = 0.0 paired with lp_t = -inf previously risked 0.0 * -inf = NaN in backward
    et = np.array([0, 0, 1, 1], dtype=np.int32)
    ea = np.array([0, 1, 0, 1], dtype=np.int32)
    ep = np.array([1.0, 0.0, 0.5, 0.5], dtype=np.float32)
    elp = np.array([0.0, float("-inf"), -0.693147, -0.693147], dtype=np.float32)
    cache = {id(seq): (et, ea, ep, elp, 2)}

    logits = torch.zeros((2, 1, 2), dtype=torch.float32, requires_grad=True)
    logp = torch.log_softmax(logits, dim=-1)
    loss = _cached_anchor_kl_loss(logp, [seq], cache, torch.device("cpu"))
    assert torch.isfinite(loss), f"non-finite anchor KL loss: {loss}"
    # Step 0: KL([1,0] || [0.5,0.5]) = ln(2); Step 1: KL([0.5,0.5] || [0.5,0.5]) = 0 -> mean = 0.5*ln(2)
    expected_kl = 0.5 * math.log(2.0)
    assert abs(float(loss.item()) - expected_kl) < 1e-4, f"expected {expected_kl}, got {loss.item()}"
    loss.backward()
    assert logits.grad is not None and torch.isfinite(logits.grad).all(), f"non-finite grad: {logits.grad}"
    assert float(logits.grad.abs().sum().item()) > 0.0, "expected nonzero gradient from positive-prob anchor entry"


def test_v34_driver_dry_run_all_modes(tmp_path: Path, capsys) -> None:
    decks = tmp_path / "decks.json"
    heldout = tmp_path / "heldout.json"
    decks.write_text("[]", encoding="utf-8")
    heldout.write_text("[]", encoding="utf-8")

    # 1. Bootstrap dry-run
    rc0 = v34_coevolution_driver.main(
        [
            "--mode",
            "bootstrap",
            "--work-dir",
            str(tmp_path / "work"),
            "--decks",
            str(decks),
            "--heldout-decks",
            str(heldout),
            "--dry-run",
        ]
    )
    assert rc0 == 0
    out0 = capsys.readouterr().out
    assert "3L-wide (3L, d=192, ffn=384, heads=6, H=256)" in out0

    # 2. Coevolve dry-run
    rc1 = v34_coevolution_driver.main(
        [
            "--mode",
            "coevolve",
            "--work-dir",
            str(tmp_path / "work"),
            "--decks",
            str(decks),
            "--heldout-decks",
            str(heldout),
            "--start-gen",
            "1",
            "--end-gen",
            "1",
            "--dry-run",
        ]
    )
    assert rc1 == 0
    out1 = capsys.readouterr().out
    assert "--workers 32" in out1
    assert "--sims 640" in out1
    assert "--worlds 8" in out1
    assert "--full-search-strategic-phases" in out1

    # 3. Specialist dry-run
    rc2 = v34_coevolution_driver.main(
        [
            "--mode",
            "specialist",
            "--archetype",
            "Adventure Omni",
            "--work-dir",
            str(tmp_path / "work"),
            "--decks",
            str(decks),
            "--heldout-decks",
            str(heldout),
            "--specialist-iters",
            "1",
            "--dry-run",
        ]
    )
    assert rc2 == 0
    out2 = capsys.readouterr().out
    assert "--breeding-kl-mult 4.0" in out2
    assert "--mulligan-kl-mult 4.0" in out2
    assert "--binary-phase-ent-coef 0.03" in out2


def test_mastery_gate_thresholds_match_runbook() -> None:
    t = eval_mastery_gates.MASTERY_THRESHOLDS
    assert t["min_breeding_stay_rate"] == 0.15
    assert t["max_pinned_mulligan_decks"] == 0
    assert t["max_early_mem_dumps_per_game"] == 0.05
    assert t["min_t1_3_value_sign_acc"] == 0.68
    assert t["max_t1_3_value_mse"] == 0.75
    assert t["min_t4_6_value_sign_acc"] == 0.78
    assert t["max_otk_blindspot_rate"] == 0.02
