use digimon_dsl::compiled::{CompiledAltPathKind, CompiledCost};
use digimon_engine::action::space::encode_attack;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{
    make_test_card_with_level, make_test_egg, DebugRunner, DebugRunnerBuilder,
};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "BT19-074";

fn digimon(id: &str, name: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.dp = Some(dp);
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT19-074 YAML loads")
        .add_card(digimon("FILLER", "Impmon", 3, 2000))
        .add_card(digimon("OPP-LV6", "WarGreymon", 6, 12000))
        .add_card(digimon("OPP-LV7", "Omnimon", 7, 15000))
        .add_card(make_test_egg("EGG", "Pagumon"))
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
        .memory(5)
}

#[test]
fn bt19_074_metadata_ace_overflow_and_alt_paths() {
    let r = builder().start();
    let compiled = r.compiled_card(CARD_ID).expect("BT19-074 compiled");
    assert_eq!(
        (compiled.level, compiled.dp, compiled.cost, compiled.ace_overflow),
        (Some(7), Some(15000), Some(8), Some(-5))
    );
    assert!(compiled
        .alt_paths
        .iter()
        .any(|p| p.kind == CompiledAltPathKind::Digivolve && p.cost == Some(CompiledCost::Literal(4))));
    assert!(compiled
        .alt_paths
        .iter()
        .any(|p| p.kind == CompiledAltPathKind::BurstDigivolve));
}

#[test]
fn bt19_074_on_play_and_when_digivolving_respect_trash_threshold() {
    // < 10 cards in trash: can only target Lv.6 or lower (cannot delete Lv.7).
    let mut r1 = builder().start();
    r1.skip_mulligan();
    for _ in 0..9 {
        r1.inject_trash(0, "FILLER");
    }
    let bm1 = r1.place_on_field(0, CARD_ID, Some(0));
    let opp_lv6 = r1.place_on_field(1, "OPP-LV6", Some(0));
    let opp_lv7 = r1.place_on_field(1, "OPP-LV7", Some(0));

    r1.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(bm1));
    r1.game.drain_effect_queue();

    let v1 = r1.pending_selection_view().expect("delete target prompt");
    assert!(v1.valid_action_ids.contains(&encode_attack(0, opp_lv6.index as u16)));
    assert!(!v1.valid_action_ids.contains(&encode_attack(0, opp_lv7.index as u16)));
    r1.execute_action(0, encode_attack(0, opp_lv6.index as u16))
        .expect("delete opp lv6");
    r1.auto_resolve().expect("finish delete");
    assert_eq!(r1.battle_area_size(1), 1);

    // >= 10 cards in trash: can target Lv.7!
    let mut r2 = builder().start();
    r2.skip_mulligan();
    for _ in 0..10 {
        r2.inject_trash(0, "FILLER");
    }
    let bm2 = r2.place_on_field(0, CARD_ID, Some(0));
    let opp_lv7_2 = r2.place_on_field(1, "OPP-LV7", Some(0));

    r2.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(bm2));
    r2.game.drain_effect_queue();

    let v2 = r2.pending_selection_view().expect("delete any target prompt");
    assert!(v2.valid_action_ids.contains(&encode_attack(0, opp_lv7_2.index as u16)));
    r2.execute_action(0, encode_attack(0, opp_lv7_2.index as u16))
        .expect("delete opp lv7");
    r2.auto_resolve().expect("finish delete");
    assert_eq!(r2.battle_area_size(1), 0);
}

#[test]
fn bt19_074_when_attacking_returns_10_non_eggs_to_deck_top_and_trashes_opp_security() {
    // Negative: 9 non-eggs + 2 Digi-Eggs is NOT enough.
    let mut r_neg = builder().security(1, &["FILLER"]).start();
    r_neg.skip_mulligan();
    for _ in 0..9 {
        r_neg.inject_trash(0, "FILLER");
    }
    r_neg.inject_trash(0, "EGG");
    r_neg.inject_trash(0, "EGG");
    let bm_neg = r_neg.place_on_field(0, CARD_ID, Some(0));

    r_neg
        .game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(bm_neg));
    r_neg.game.drain_effect_queue();
    assert!(r_neg.pending_selection_view().is_none());
    assert_eq!(r_neg.security_count(1), 1);

    // Positive: 10 non-eggs + 1 Digi-Egg -> returns 10 non-eggs to top of deck, trashes 1 opp security.
    let mut r = builder().security(1, &["FILLER", "FILLER"]).start();
    r.skip_mulligan();
    for _ in 0..10 {
        r.inject_trash(0, "FILLER");
    }
    r.inject_trash(0, "EGG");
    let deck_before = r.deck_size(0);
    let bm = r.place_on_field(0, CARD_ID, Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(bm));
    r.game.drain_effect_queue();

    if matches!(
        r.pending_kind(),
        Some(digimon_engine::selection::SelectionKind::Replacement | digimon_engine::selection::SelectionKind::TriggerOrder)
    ) {
        r.accept_optional_trigger().expect("accept when attacking");
    }
    // Verify EGG is never offered as a candidate.
    let cands = r.prompt_card_candidates();
    assert!(cands.iter().all(|(_, id)| id != "EGG"));
    assert_eq!(cands.len(), 10);

    for _ in 0..10 {
        r.choose_prompt_card("FILLER", Some(0))
            .expect("pick non-egg trash card");
    }
    r.auto_resolve().expect("finish return and security trash");

    assert_eq!(r.deck_size(0), deck_before + 10);
    assert_eq!(r.trash_size(0), 1, "only Digi-Egg remains in trash");
    assert_eq!(r.security_count(1), 1, "opponent top security trashed");
}
