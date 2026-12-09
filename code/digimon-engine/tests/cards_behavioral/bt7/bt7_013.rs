//! Behavioral tests for BT7-013 MetalGreymon.
//!
//! Printed text (official Bandai DB):
//!   [On Play] If you have a Tamer in play, gain 2 memory. If you don't have a
//!     Tamer in play, you may play 1 red Tamer card from your hand without
//!     paying its memory cost.
//!   Inherited: [Your Turn][Once Per Turn] When one of your opponent's Digimon
//!     is deleted, gain 1 memory.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};
use digimon_engine::replacement::ReplacementCause;

const CARD_ID: &str = "BT7-013";

fn tamer(id: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c.colors = vec![color];
    c
}

fn digi(id: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(6);
    c.dp = Some(11000);
    c.colors = vec![color];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT7-013 YAML compiles")
        .add_card(digi("FILL", CardColor::White))
        .add_card(digi("CARRIER", CardColor::Red))
        .add_card(digi("OPP-1", CardColor::Blue))
        .add_card(digi("OPP-2", CardColor::Blue))
        .add_card(tamer("RED-TAMER", CardColor::Red))
        .add_card(tamer("BLUE-TAMER", CardColor::Blue))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
}

#[test]
fn bt7_013_on_play_with_tamer_in_play_gains_2_memory_and_does_not_play_tamer() {
    let mut r = builder().hand(0, &[CARD_ID, "RED-TAMER"]).start();
    r.place_on_field(0, "BLUE-TAMER", Some(0));
    r.set_phase(GamePhase::Main);

    r.play(0, 0).expect("MetalGreymon plays");
    r.auto_resolve().unwrap();

    // Paid 7, gained 2 -> memory = 5; RED-TAMER stayed in hand.
    assert_eq!(r.memory(), 5);
    assert_eq!(r.hand_size(0), 1);
}

#[test]
fn bt7_013_on_play_without_tamer_plays_red_tamer_free_and_excludes_non_red() {
    let mut r = builder()
        .hand(0, &[CARD_ID, "RED-TAMER", "BLUE-TAMER"])
        .start();
    r.set_phase(GamePhase::Main);

    r.play(0, 0).expect("MetalGreymon plays");
    let candidates = r.prompt_card_candidates();
    assert!(candidates.iter().any(|(_, id)| id == "RED-TAMER"));
    assert!(!candidates.iter().any(|(_, id)| id == "BLUE-TAMER"));

    r.choose_prompt_card("RED-TAMER", None).unwrap();
    r.auto_resolve().unwrap();

    // Paid 7 for MetalGreymon, 0 for RED-TAMER, no +2 memory.
    assert_eq!(r.memory(), 3);
    assert_eq!(r.battle_area_size(0), 2);
}

#[test]
fn bt7_013_inherited_gains_1_memory_once_per_turn_on_opponent_digimon_deletion() {
    let mut r = builder().memory(5).start();
    r.place_stack(0, &[CARD_ID, "CARRIER"]);
    let opp1 = r.place_on_field(1, "OPP-1", Some(0));
    let opp2 = r.place_on_field(1, "OPP-2", Some(0));
    r.set_phase(GamePhase::Main);

    // Delete opp2 (index 1) first so opp1 stays at index 0.
    r.game
        .delete_permanent_with_cause(opp2, ReplacementCause::OwnEffect);
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), 6);

    // Second deletion same turn must NOT gain memory again (OPT).
    r.game
        .delete_permanent_with_cause(opp1, ReplacementCause::OwnEffect);
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), 6);
}
