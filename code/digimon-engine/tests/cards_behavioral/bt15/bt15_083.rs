//! Behavioral tests for BT15-083 Matt Ishida.
//!
//! Printed text (data/cards.json & data/card_official.json):
//!   [On Play] Reveal the top 3 cards of your deck. Add 1 card with [Gabumon]
//!     or [Garurumon] in its name among them to the hand. Return the rest to
//!     the bottom of the deck.
//!   [Your Turn] When one of your Digimon's effects adds cards to your hand,
//!     by suspending this Tamer, gain 1 memory.
//!   [Security] Play this card without paying the cost.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};
use digimon_engine::selection::SelectionKind;

const CARD_ID: &str = "BT15-083";

const DIGI_DRAW_YAML: &str = r#"
card: TEST-DIGI-DRAW
name: "Test Digimon Drawer"
kind: digimon
level: 3
color: [blue]
cost: 0
dp: 2000
effects:
  - when: on_play
    summary: "[On Play] Draw 1"
    process:
      - draw: { of: you, count: 1 }
"#;

const OPT_DRAW_YAML: &str = r#"
card: TEST-OPT-DRAW
name: "Test Option Drawer"
kind: option
color: [blue]
cost: 0
effects:
  - when: main_from_hand
    summary: "[Main] Draw 1"
    process:
      - draw: { of: you, count: 1 }
"#;

fn digi(id: &str, name: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(3);
    c.dp = Some(2000);
    c.play_cost = 3;
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT15-083 YAML compiles")
        .from_dsl_yaml(DIGI_DRAW_YAML)
        .expect("helper digimon drawer compiles")
        .from_dsl_yaml(OPT_DRAW_YAML)
        .expect("helper option drawer compiles")
        .add_card(digi("GABU", "Gabumon", CardColor::Blue))
        .add_card(digi("GARU", "MetalGarurumon", CardColor::Blue))
        .add_card(digi("PAD", "Agumon", CardColor::Red))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .memory(5)
}

#[test]
fn bt15_083_on_play_reveals_top_3_adds_gabumon_or_garurumon_and_does_not_self_trigger() {
    let mut r = builder()
        .hand(0, &[CARD_ID])
        // Top of deck is last index: reveal top 3 sees GABU, GARU, PAD.
        .deck(0, &["PAD", "PAD", "PAD", "PAD", "GARU", "GABU"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    r.play(0, 0).expect("play BT15-083");
    let candidates = r.prompt_card_candidates();
    assert!(candidates.iter().any(|(_, id)| id == "GABU"));
    assert!(candidates.iter().any(|(_, id)| id == "GARU"));
    assert!(!candidates.iter().any(|(_, id)| id == "PAD"));

    r.choose_prompt_card("GABU", None)
        .expect("add Gabumon to hand");
    r.auto_resolve().unwrap();

    assert_eq!(r.hand_size(0), 1, "Gabumon added to hand");
    assert_eq!(
        r.game.players[0].hand[0].card_id(&r.game.card_data),
        "GABU"
    );
    // Matt Ishida is a Tamer, not a Digimon, so its own [On Play] add must NOT trigger [Your Turn].
    assert_eq!(r.memory(), 2, "5 - 3 play cost, no +1 memory from own Tamer effect");
    assert!(!r.game.players[0].battle_area[0].is_suspended);
}

#[test]
fn bt15_083_your_turn_suspends_for_1_memory_only_on_digimon_effect_add() {
    let mut r = builder()
        .hand(0, &["TEST-OPT-DRAW", "TEST-DIGI-DRAW", "TEST-DIGI-DRAW"])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let matt = r.place_on_field(0, CARD_ID, Some(0));

    // 1) Option effect draws 1 -> NOT a Digimon effect -> Matt must NOT trigger.
    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid, "play option drawer");
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), 3, "option draw must not grant memory");
    assert!(!r.game.players[0].battle_area[matt.index as usize].is_suspended);

    // 2) Digimon effect draws 1 -> Matt DOES trigger; accepting suspends Matt and gains +1 memory.
    r.play(0, 0).expect("play first digimon drawer");
    assert!(
        r.pending_is_optional(),
        "Matt's suspend-cost trigger must offer an optional prompt"
    );
    r.accept_optional_trigger().expect("accept Matt trigger");
    r.auto_resolve().unwrap();
    assert!(
        r.game.players[0].battle_area[matt.index as usize].is_suspended,
        "Matt must suspend to pay cost"
    );
    assert_eq!(r.memory(), 4, "Matt grants +1 memory");

    // 3) Second Digimon effect draw while Matt is already suspended -> cannot pay suspend cost.
    r.play(0, 0).expect("play second digimon drawer");
    assert!(
        r.pending_selection().is_none(),
        "already-suspended Matt must not re-trigger"
    );
    assert_eq!(r.memory(), 4);
}

#[test]
fn bt15_083_security_plays_self_without_paying_cost() {
    let mut r = builder()
        .security(1, &[CARD_ID])
        .deck(1, &["PAD", "PAD", "PAD", "PAD", "PAD", "PAD"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let atk = r.place_on_field(0, "PAD", Some(0));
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
