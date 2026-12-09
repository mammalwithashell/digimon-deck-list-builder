//! ST15-02 Agumon — Lv.3 Black Digimon, Cost 3, DP 1000.
//!
//! Printed:
//! - [Digivolve] [Koromon]: Cost 0
//! - [Start of Your Main Phase] If your opponent has a Digimon, gain 1 memory.
//! - Inherited: [All Turns] [Once Per Turn] When an attack target is switched,
//!   gain 1 memory.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::build_action_mask;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const ID: &str = "ST15-02";

fn mon(id: &str, name: &str, level: u8, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = 3;
    c
}

fn egg(id: &str, name: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::DigiEgg;
    c.level = Some(2);
    c.colors = vec![color];
    c.play_cost = 0;
    c.dp = None;
    c
}

#[test]
fn st15_02_alt_digivolves_over_red_koromon_for_cost_0() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST15-02 loads")
        .add_card(egg("KORO-R", "Koromon", CardColor::Red))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let koro = r.place_on_field(0, "KORO-R", Some(0));
    let act = encode_digivolve(0, koro.index as u16);
    let mask = build_action_mask(&r.game, 0);
    assert!(
        mask[act as usize] > 0.5,
        "ST15-02 must alt-digivolve over any-color [Koromon] for cost 0"
    );
    r.game.decode_action(act, 0);
    assert_eq!(r.memory(), 5, "alt-digivolve over [Koromon] costs 0");
}

#[test]
fn st15_02_start_of_main_gains_1_memory_only_when_opponent_has_digimon() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST15-02 loads")
        .add_card(mon("FOE", "Gabumon", 3, CardColor::Blue, 2000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let _agu = r.place_on_field(0, ID, Some(0));

    // Negative: opponent has no Digimon in battle area.
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::PlayerBattleArea(0),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 3, "no memory gain without an opponent Digimon");

    // Positive: opponent has a Digimon in battle area.
    r.place_on_field(1, "FOE", Some(0));
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::PlayerBattleArea(0),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 4, "gains 1 memory when opponent has a Digimon");
}

#[test]
fn st15_02_inherited_gains_1_memory_opt_on_attack_target_switch() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST15-02 loads")
        .add_card(mon("HOST", "Greymon", 4, CardColor::Black, 5000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let _host = r.place_stack(0, &[ID, "HOST"]);
    r.game.enqueue_triggered(
        EffectTiming::OnAttackTargetChange,
        TriggerSource::PlayerBattleArea(0),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 4, "gains 1 memory on attack target switch");

    // OPT: second trigger same turn does not gain memory.
    r.game.enqueue_triggered(
        EffectTiming::OnAttackTargetChange,
        TriggerSource::PlayerBattleArea(0),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 4, "OPT blocks second memory gain on the same turn");
}
