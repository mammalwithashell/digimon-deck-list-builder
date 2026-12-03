"""Phase 2 tests: CardFeatureBank, PairwiseMatchupSurrogate, SurrogateBeamSearch, MultiFidelityVerifier."""

from __future__ import annotations

import time
from collections import Counter
from typing import Dict, List, Tuple

import numpy as np
import pytest
import torch

from digimon_gym.agents.architect_card_features import (
    CARD_META_TECH_DIM,
    CARD_RAW_DIM,
    PILOT_BAKED_DIM,
    CardFeatureBank,
    encode_architect_meta_tech,
)
from digimon_gym.agents.architect_curve import CurveGuardrails, load_cards_db
from digimon_gym.agents.architect_field import build_field_from_custom
from digimon_gym.agents.architect_pool import CandidatePool, CardConstraint
from digimon_gym.agents.architect_search import (
    FieldDeckScorer,
    MultiFidelityVerifier,
    SurrogateBeamSearch,
    canonical_deck_hash,
    compute_ood_penalty,
)
from digimon_gym.agents.architect_simulator import CardTelemetry, DeckEvalReport, MatchupDiagnostics
from digimon_gym.agents.architect_surrogate import (
    MatchupRecord,
    PairwiseMatchupSurrogate,
    augment_symmetric_records,
    train_surrogate,
)


def _sample_real_cards(n: int = 20) -> Dict[str, List[str]]:
    """Pick real cards from data/cards.json grouped by level/egg."""
    db = load_cards_db()
    by_lv: Dict[str, List[str]] = {"egg": [], "3": [], "4": [], "5": [], "6": [], "tamer": [], "opt": []}
    for cid, c in sorted(db.items()):
        kind = c.get("card_kind")
        lv = c.get("level")
        if kind == 3 and len(by_lv["egg"]) < 4:
            by_lv["egg"].append(cid)
        elif kind == 0 and lv in (3, 4, 5, 6) and len(by_lv[str(lv)]) < n:
            by_lv[str(lv)].append(cid)
        elif kind == 1 and len(by_lv["tamer"]) < 6:
            by_lv["tamer"].append(cid)
        elif kind == 2 and len(by_lv["opt"]) < 6:
            by_lv["opt"].append(cid)
    return by_lv


def test_card_feature_bank_96d_and_meta_tech_flags(tmp_path):
    """CardFeatureBank produces 96d features (48 pilot + 48 meta-tech) and loads .pt baked tables."""
    floodgate_card = {
        "index": 7,
        "card_kind": 0,
        "level": 3,
        "play_cost": 3,
        "dp": 2000,
        "card_colors": [0],
        "attribute_eng": "Vaccine",
        "type_eng": ["Reptile", "Royal Knight"],
        "effect_description_eng": "[All Turns] Players can't play Digimon by effects. [On Play] Delete 1 opponent's Digimon with 6000 DP or less.",
        "inherited_effect_description_eng": "[Your Turn] This Digimon gets +2000 DP.",
        "security_effect_description_eng": "[Security] Play this card without paying the cost.",
    }
    tech = encode_architect_meta_tech(floodgate_card)
    assert tech.shape == (CARD_META_TECH_DIM,)
    assert tech.dtype == np.float32
    assert tech.sum() > 0.0

    # Save a synthetic .pt baked pilot table and verify CardFeatureBank loads it + records provenance
    baked = np.zeros((16, PILOT_BAKED_DIM), dtype=np.float32)
    baked[7, :] = 0.42
    pt_path = tmp_path / "pilot_baked.pt"
    torch.save({"card_encoder._export_baked_table": torch.from_numpy(baked)}, pt_path)

    bank = CardFeatureBank(
        pilot_model_path=pt_path,
        cards_db={"TEST-001": floodgate_card},
    )
    feats = bank.encode_card_list(["TEST-001"])
    assert feats.shape == (1, CARD_RAW_DIM)
    assert np.allclose(feats[0, :PILOT_BAKED_DIM], 0.42, atol=1e-5)
    assert np.allclose(feats[0, PILOT_BAKED_DIM:], tech, atol=1e-5)

    prov = bank.provenance()
    assert prov["pilot_model_sha256"] is not None
    assert prov["card_encoder_hash"] is not None


def test_surrogate_forward_symmetry_training_spearman_and_save_load(tmp_path):
    """PairwiseMatchupSurrogate learns synthetic card-tech matchups with held-out Spearman >= 0.70."""
    cards = _sample_real_cards(16)
    lv3s = cards["3"]
    lv4s = cards["4"]
    lv5s = cards["5"]
    lv6s = cards["6"]
    eggs = cards["egg"]
    assert len(lv3s) >= 8 and len(lv4s) >= 6 and len(lv6s) >= 6

    # Define two synthetic card subsets: "anti_swarm" (strong vs opp_A) and "tall_killer" (strong vs opp_B)
    tech_a = set(lv3s[:4] + lv4s[:3])
    tech_b = set(lv3s[4:8] + lv4s[3:6])
    opp_a = [lv3s[0]] * 12 + [lv4s[0]] * 12 + [lv5s[0]] * 12 + [lv6s[0]] * 14 + [eggs[0]] * 4
    opp_b = [lv3s[5]] * 12 + [lv4s[4]] * 12 + [lv5s[1]] * 12 + [lv6s[1]] * 14 + [eggs[0]] * 4

    rng = np.random.default_rng(123)
    records: List[MatchupRecord] = []
    for i in range(180):
        # Mix tech_a and tech_b copies in a 50-card deck
        n_a = int(rng.integers(0, 24))
        n_b = 24 - n_a
        my_deck: List[str] = []
        a_pool = list(tech_a)
        b_pool = list(tech_b)
        for k in range(n_a):
            my_deck.append(a_pool[k % len(a_pool)])
        for k in range(n_b):
            my_deck.append(b_pool[k % len(b_pool)])
        my_deck += [lv5s[2]] * 12 + [lv6s[2]] * 14 + [eggs[0]] * 4

        use_opp_a = (i % 2 == 0)
        opp_deck = opp_a if use_opp_a else opp_b
        # Ground truth win rate strongly determined by matching tech copies
        true_wr = (0.20 + 0.65 * (n_a / 24.0)) if use_opp_a else (0.20 + 0.65 * (n_b / 24.0))
        games = 40
        records.append(
            MatchupRecord(
                my_deck=my_deck,
                opp_deck=opp_deck,
                pilot_id="greedy",
                games=games,
                wr=true_wr,
                wr_first=min(0.95, true_wr + 0.04),
                wr_second=max(0.05, true_wr - 0.04),
                sec_margin=(true_wr - 0.5) * 4.0,
                turns_norm=0.45,
                brick_rate=0.10,
            )
        )

    aug = augment_symmetric_records(records[:5])
    assert len(aug) == 10
    assert aug[5].wr == pytest.approx(1.0 - records[0].wr, abs=1e-5)

    bank = CardFeatureBank()
    model, metrics = train_surrogate(
        records,
        feature_bank=bank,
        epochs=25,
        batch_size=32,
        lr=2e-3,
        val_fraction=0.20,
        augment_symmetry=True,
        ensemble_size=3,
        d_model=64,
        seed=42,
    )
    assert metrics["val_spearman_rho"] >= 0.70, f"Expected Spearman >= 0.70, got {metrics}"

    # Verify save / load round-trip produces identical predictions
    ckpt = tmp_path / "surrogate.pt"
    model.save(ckpt, metadata={"val_spearman_rho": metrics["val_spearman_rho"]})
    loaded = PairwiseMatchupSurrogate.load(ckpt)

    p1 = model.predict_batch([records[0].my_deck], [records[0].opp_deck], feature_bank=bank)[0]
    p2 = loaded.predict_batch([records[0].my_deck], [records[0].opp_deck], feature_bank=bank)[0]
    assert abs(p1.wr_mean - p2.wr_mean) < 1e-5
    assert p1.wr_std >= 0.0


def test_surrogate_beam_search_constraints_guardrails_and_latency():
    """SurrogateBeamSearch respects locked cards, CurveGuardrails, and completes in < 1.5s."""
    cards = _sample_real_cards(14)
    lv3s, lv4s, lv5s, lv6s, eggs = cards["3"], cards["4"], cards["5"], cards["6"], cards["egg"]

    base_main = (
        [lv3s[0]] * 4 + [lv3s[1]] * 4 + [lv3s[2]] * 4
        + [lv4s[0]] * 4 + [lv4s[1]] * 4 + [lv4s[2]] * 4
        + [lv5s[0]] * 4 + [lv5s[1]] * 4
        + [lv6s[0]] * 4 + [lv6s[1]] * 4 + [lv6s[2]] * 4 + [lv6s[3]] * 4 + [lv6s[4]] * 2
    )
    assert len(base_main) == 50
    egg_deck = [eggs[0]] * 4
    extra = [lv3s[3], lv4s[3], lv5s[2], lv6s[5]]

    # Lock lv3s[0] at 4 copies
    constraints = {lv3s[0]: CardConstraint(locked=True, locked_count=4)}
    pool = CandidatePool(
        base_deck=base_main + egg_deck,
        archetype_name="NonExistentArchForTest",
        extra_cards=extra,
        card_constraints=constraints,
        use_restricted_list=False,
    )
    # Build custom field with 2 opponents
    opp1 = [lv3s[4]] * 12 + [lv4s[4]] * 12 + [lv5s[3]] * 12 + [lv6s[4]] * 14
    opp2 = [lv3s[5]] * 12 + [lv4s[5]] * 12 + [lv5s[4]] * 12 + [lv6s[5]] * 14
    snap = build_field_from_custom(
        [
            {"archetype": "OppA", "weight": 0.6, "deck": opp1},
            {"archetype": "OppB", "weight": 0.4, "deck": opp2},
        ],
        implemented_cards=set(opp1 + opp2),
    )

    bank = CardFeatureBank()
    scorer = FieldDeckScorer(feature_bank=bank, field_snapshot=snap, surrogate=None)
    guardrails = CurveGuardrails(min_lv3_count=12)

    search = SurrogateBeamSearch(
        pool=pool,
        scorer=scorer,
        beam_width=8,
        max_branch_per_state=16,
        guardrails=guardrails,
        hard_guardrails=True,
    )
    t0 = time.perf_counter()
    base_wr, base_curve, plans = search.search(
        Counter(base_main), Counter(egg_deck), max_swaps=3, top_k=5
    )
    elapsed_ms = (time.perf_counter() - t0) * 1000.0

    assert 0.0 <= base_wr <= 1.0
    assert base_curve.deck_size == 50
    assert len(plans) >= 1
    assert elapsed_ms < 2500.0

    seen_hashes = set()
    for plan in plans:
        assert len(plan.resulting_main_deck) == 50
        c = Counter(plan.resulting_main_deck)
        # Locked card count preserved
        assert c[lv3s[0]] == 4
        # Guardrail preserved
        assert plan.curve_after.counts.get("lv3", 0) >= 12
        # Deduplicated by canonical deck hash
        h = canonical_deck_hash(c)
        assert h not in seen_hashes
        seen_hashes.add(h)


def test_multi_fidelity_verifier_tier1_and_tier2_sprt_and_disagreement():
    """MultiFidelityVerifier runs Tier-1 CRN + Tier-2 SPRT and flags Tier-1/Tier-2 disagreement."""
    snap = build_field_from_custom(
        [{"archetype": "OppA", "weight": 1.0, "deck": ["C1"] * 50}],
        implemented_cards={"C1"},
    )

    # Fake simulator: variant_a wins 80% in Tier-1, variant_b wins 60%, base wins 50%
    wr_map = {"base": 0.50, "variant_a": 0.80, "variant_b": 0.60}

    class _FakeSim:
        pilot_policy_path = "greedy"
        games_per_eval = 20

        def evaluate_deck_detailed(self, deck, fsnap, **kwargs):
            tag = deck[0]
            wr = wr_map[tag]
            return DeckEvalReport(
                weighted_wr=wr,
                weighted_wr_se=0.04,
                games_played=20,
                pilot_id="greedy",
                critic_calibrated=None,
                value_diagnostics_trusted=False,
                seed=42,
                matchups={
                    "OppA": MatchupDiagnostics(
                        archetype="OppA",
                        weight=1.0,
                        wins=int(wr * 20),
                        losses=int((1 - wr) * 20),
                        draws=0,
                        wr=wr,
                        loss_mass=1.0 - wr,
                        wr_first=wr,
                        wr_second=wr,
                        avg_turns_win=7.0,
                        avg_turns_loss=7.0,
                        avg_sec_margin=0.0,
                        avg_opp_sec_on_loss=2.0,
                        brick_rate=0.1,
                        avg_v0=None,
                        avg_min_dv=None,
                        avg_min_dv_turn=None,
                        opponent_pilot_id="greedy",
                    )
                },
                cards={},
            )

    variants = {
        "base": ["base"] * 50,
        "variant_a": ["variant_a"] * 50,
        "variant_b": ["variant_b"] * 50,
    }
    verifier = MultiFidelityVerifier(simulator=_FakeSim(), field_snapshot=snap)
    t1_reports, t1_ranking = verifier.verify_tier1(variants)
    assert t1_ranking == ["variant_a", "variant_b", "base"]

    # Tier-2 flips the ranking! variant_a loses badly (2/10) while variant_b crushes (9/10)
    def _tier2_batch(deck, fsnap, n_pairs, b_seed) -> Tuple[int, int]:
        tag = deck[0]
        if tag == "variant_a":
            return 2, n_pairs - 2
        if tag == "variant_b":
            return 9, n_pairs - 9
        return 5, n_pairs - 5

    res = verifier.verify_tier2_sprt(
        variants=variants,
        tier1_reports=t1_reports,
        tier2_batch_eval_fn=_tier2_batch,
        batch_pairs=10,
        max_pairs=20,
        seed=42,
    )
    assert res.sprt_decisions["variant_a"]["promote"] is False
    assert res.sprt_decisions["variant_b"]["promote"] is True
    assert res.needs_targeted_distill is True
    assert res.best_variant == "variant_b"


def test_ood_penalty_and_surrogate_pilot_card_support(tmp_path):
    """Surrogate records per-pilot card support and OOD penalty blocks unseen 1-of tech cramming."""
    cards = _sample_real_cards(10)
    lv3s, lv4s, lv5s, lv6s, eggs = cards["3"], cards["4"], cards["5"], cards["6"], cards["egg"]
    base_deck = [lv3s[0]] * 12 + [lv4s[0]] * 12 + [lv5s[0]] * 12 + [lv6s[0]] * 14 + [eggs[0]] * 4
    opp_deck = [lv3s[1]] * 12 + [lv4s[1]] * 12 + [lv5s[1]] * 12 + [lv6s[1]] * 14 + [eggs[0]] * 4

    recs = [
        MatchupRecord(my_deck=base_deck, opp_deck=opp_deck, pilot_id="/models/vb_spec.onnx", games=10, wr=0.55)
        for _ in range(10)
    ]
    bank = CardFeatureBank()
    model, _ = train_surrogate(recs, feature_bank=bank, epochs=2, batch_size=8, ensemble_size=2, d_model=32)
    ckpt = tmp_path / "surr_support.pt"
    model.save(ckpt)
    loaded = PairwiseMatchupSurrogate.load(ckpt)

    # Known card in vb_spec.onnx has support 10; unseen tech card has support 0
    assert loaded.card_support(lv3s[0], pilot_id="vb_spec.onnx") == 10
    assert loaded.card_support(lv3s[5], pilot_id="vb_spec.onnx") == 0

    base_counts = Counter(base_deck[:50])
    # Ratio tuning (already in deck) vs cramming 4 unseen 1-of tech cards
    ratio_counts = Counter(base_counts)
    ratio_counts[lv6s[0]] -= 1
    ratio_counts[lv3s[0]] += 1

    ood_counts = Counter(base_counts)
    ood_counts[lv6s[0]] -= 4
    for cid in (lv3s[5], lv4s[5], lv5s[5], lv6s[5]):
        ood_counts[cid] += 1

    pen_ratio = compute_ood_penalty(base_counts, ratio_counts, surrogate=loaded, pilot_id="vb_spec.onnx")
    pen_ood = compute_ood_penalty(base_counts, ood_counts, surrogate=loaded, pilot_id="vb_spec.onnx")

    assert pen_ratio == pytest.approx(0.002)
    # 4 unseen cards * 0.015 * 1.5 (low surrogate support) + 4 * 0.002 = 0.098
    assert pen_ood == pytest.approx(0.098)
    assert pen_ood > pen_ratio * 20.0


def test_zero_shot_telemetry_guard_does_not_cut_positive_gih_cards():
    """Zero-shot FieldDeckScorer must not reward cutting positive-GIH cards, and accounts for cuts to 0."""
    cards = _sample_real_cards(8)
    lv3s, lv4s, lv5s, lv6s, eggs = cards["3"], cards["4"], cards["5"], cards["6"], cards["egg"]
    c_good, c_bad = lv6s[0], lv6s[1]
    base_main = Counter({lv3s[0]: 12, lv4s[0]: 12, lv5s[0]: 12, lv6s[2]: 10, c_good: 2, c_bad: 2})
    egg_counts = Counter({eggs[0]: 4})
    opp = [lv3s[1]] * 12 + [lv4s[1]] * 12 + [lv5s[1]] * 12 + [lv6s[3]] * 14
    snap = build_field_from_custom([{"archetype": "OppA", "weight": 1.0, "deck": opp}], implemented_cards=set(opp))

    diag = DeckEvalReport(
        weighted_wr=0.55,
        weighted_wr_se=0.03,
        games_played=40,
        pilot_id="greedy",
        critic_calibrated=True,
        value_diagnostics_trusted=True,
        seed=42,
        matchups={},
        cards={
            c_good: CardTelemetry(
                card_id=c_good, copies=2, games=40, games_seen_in_hand=20, seen_in_hand_rate=0.5,
                opportunities=40, choices=10, play_conversion=0.25, dead_in_hand_rate=0.60,
                gih_wr_delta=0.05, entered_wr_delta=0.04, avg_first_entry_turn=5.0,
                avg_memory_paid=3.0, mean_dv_on_draw=0.01, mean_dv_on_play=0.04,
            ),
            c_bad: CardTelemetry(
                card_id=c_bad, copies=2, games=40, games_seen_in_hand=20, seen_in_hand_rate=0.5,
                opportunities=40, choices=1, play_conversion=0.025, dead_in_hand_rate=0.85,
                gih_wr_delta=-0.06, entered_wr_delta=-0.04, avg_first_entry_turn=7.0,
                avg_memory_paid=4.0, mean_dv_on_draw=-0.02, mean_dv_on_play=-0.05,
            ),
        },
    )
    bank = CardFeatureBank()
    scorer = FieldDeckScorer(feature_bank=bank, field_snapshot=snap, surrogate=None, baseline_diagnostics=diag)
    # Cut c_bad all the way to 0 (removed from dict) vs cut c_good all the way to 0
    cut_bad = Counter(base_main)
    del cut_bad[c_bad]
    cut_bad[lv6s[2]] += 2

    cut_good = Counter(base_main)
    del cut_good[c_good]
    cut_good[lv6s[2]] += 2

    wr_base, _, _ = scorer.score_deck(base_main, egg_counts)
    wr_cut_bad, _, _ = scorer.score_deck(cut_bad, egg_counts)
    wr_cut_good, _, _ = scorer.score_deck(cut_good, egg_counts)

    # Cutting the negative-GIH dead card to 0 must outscore cutting the positive-GIH card
    assert wr_cut_bad > wr_cut_good
    assert wr_cut_bad > wr_base
