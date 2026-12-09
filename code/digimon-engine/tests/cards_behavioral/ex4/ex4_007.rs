//! EX4-007 GeoGreymon — Digimon, Lv.4, Red/Yellow, DP 5000, Cost 5.
//!
//! Printed text (official Bandai DB — data/card_bundles/EX4-007.md):
//!   [Digivolve] Lv.3 w/[Agumon] in name and [Dinosaur] trait: Cost 2
//!   [Start of Your Main Phase] If you have a red or yellow Tamer in play,
//!   gain 1 memory.
//!   Inherited Effect:
//!   [Your Turn] [Once Per Turn] When one of your red or yellow Tamers becomes
//!   suspended, ＜Draw 1＞.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};

fn tamer(id: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![color];
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c
}

fn digimon(id: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(5);
    c.play_cost = 7;
    c.dp = Some(7000);
    c
}

#[test]
fn ex4_007_start_of_main_gains_1_memory_with_red_or_yellow_tamer() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX4-007")
        .expect("EX4-007 YAML compiles")
        .add_card(tamer("RED-TAMER", CardColor::Red))
        .add_card(tamer("GRN-TAMER", CardColor::Green))
        .add_card(digimon("PAD", CardColor::Red))
        .deck(0, &["PAD"; 8])
        .deck(1, &["PAD"; 8])
        .memory(0)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_turn(3);

    r.place_on_field(0, "EX4-007", Some(0));
    r.place_on_field(0, "GRN-TAMER", Some(0));
    r.game.enter_main_phase();
    let _ = r.auto_resolve();
    assert_eq!(r.memory(), 0, "green Tamer must not grant memory");

    r.place_on_field(0, "RED-TAMER", Some(0));
    r.game.enter_main_phase();
    let _ = r.auto_resolve();
    assert_eq!(r.memory(), 1, "red Tamer must grant +1 memory");
}

#[test]
fn ex4_007_inherited_draws_1_once_per_turn_when_red_or_yellow_tamer_suspends() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX4-007")
        .expect("EX4-007 YAML compiles")
        .add_card(digimon("HOST", CardColor::Red))
        .add_card(tamer("YEL-TAMER", CardColor::Yellow))
        .add_card(tamer("RED-TAMER", CardColor::Red))
        .add_card(tamer("GRN-TAMER", CardColor::Green))
        .add_card(digimon("PAD", CardColor::Red))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    r.place_stack(0, &["EX4-007", "HOST"]);
    let grn = r.place_on_field(0, "GRN-TAMER", Some(0));
    let yel = r.place_on_field(0, "YEL-TAMER", Some(0));
    let red = r.place_on_field(0, "RED-TAMER", Some(0));

    let hand_before = r.hand_size(0);
    r.game.suspend(grn);
    let _ = r.auto_resolve();
    assert_eq!(r.hand_size(0), hand_before, "green Tamer must not draw");

    r.game.suspend(yel);
    let _ = r.auto_resolve();
    assert_eq!(r.hand_size(0), hand_before + 1, "yellow Tamer draws 1");

    // Once Per Turn: second suspend on same turn must not draw again.
    r.game.suspend(red);
    let _ = r.auto_resolve();
    assert_eq!(r.hand_size(0), hand_before + 1, "OPT caps draw at 1");
}
