//! Behavioral tests for BT17-083 Koji Minamoto.
//!
//! Printed text (official Bandai DB):
//!   [Security] Play this card without paying the cost.
//!   [Start of Your Turn] If you have 2 or less memory, set it to 3.
//!   Inherited: [Your Turn] [Once Per Turn] When an effect adds cards to your
//!     hand, gain 1 memory. Then, this Digimon gains <Jamming> for the turn.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword};

const CARD_ID: &str = "BT17-083";

const DRAW_OPTION_YAML: &str = r#"
card: TEST-DRAW-OPT
name: Test Draw Option
kind: option
color: [blue]
cost: 0
effects:
  - when: main_from_hand
    process:
      - draw: { of: you, count: 1 }
"#;

fn digi(id: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(4);
    c.dp = Some(6000);
    c.colors = vec![color];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT17-083 YAML compiles")
        .from_dsl_yaml(DRAW_OPTION_YAML)
        .expect("draw option compiles")
        .add_card(digi("FILL", CardColor::White))
        .add_card(digi("CARRIER", CardColor::Blue))
        .add_card(digi("OPP-ATK", CardColor::Red))
        .deck(0, &["FILL"; 15])
        .deck(1, &["FILL"; 15])
        .memory(1)
}

#[test]
fn bt17_083_start_of_your_turn_sets_memory_to_3_when_2_or_less() {
    let mut r = builder().memory(1).start();
    r.place_on_field(0, CARD_ID, Some(0));
    // End P0's turn, then end P1's turn to enter P0's Start of Turn with memory <= 2.
    r.game.memory = -1; // P1 gets 1 memory
    r.end_turn();
    r.auto_resolve().unwrap();
    // Now P1's turn with 1 memory; set memory to -2 so P0 starts with 2.
    r.game.memory = -2;
    r.end_turn();
    r.auto_resolve().unwrap();

    assert_eq!(r.turn_player(), 0);
    assert_eq!(r.memory(), 3);
}

#[test]
fn bt17_083_inherited_gains_memory_and_jamming_once_per_turn_on_effect_add() {
    let mut r = builder()
        .hand(0, &["TEST-DRAW-OPT", "TEST-DRAW-OPT"])
        .memory(3)
        .start();
    let carrier = r.place_stack(0, &[CARD_ID, "CARRIER"]);
    r.set_phase(GamePhase::Main);

    assert!(!r.game.has_keyword(carrier, Keyword::Jamming));

    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid, "first draw option");
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), 4);
    assert!(r.game.has_keyword(carrier, Keyword::Jamming));

    // Second effect draw in the same turn does not gain memory again (OPT).
    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid, "second draw option");
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), 4);
}

#[test]
fn bt17_083_security_plays_self_without_paying_cost() {
    let mut r = builder().security(1, &[CARD_ID]).memory(5).start();
    let atk = r.place_on_field(0, "OPP-ATK", Some(0));
    r.set_phase(GamePhase::Main);

    r.attack_player(atk, 1, false);
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        CARD_ID
    );
}
