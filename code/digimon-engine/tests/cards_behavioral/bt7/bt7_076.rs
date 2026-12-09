//! Behavioral tests for BT7-076 Orochimon.
//!
//! Printed text (official Bandai DB):
//!   When you trash this card in your hand using one of your effects, <Draw 1>.
//!   Inherited: [When Attacking][Once Per Turn] You may trash 1 card in your
//!     hand to gain 1 memory.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};

const CARD_ID: &str = "BT7-076";

const OWN_DISCARD_OPT_YAML: &str = r#"
card: TEST-OWN-DISCARD
name: Own Discard Option
kind: option
color: [purple]
cost: 0
effects:
  - when: main_from_hand
    process:
      - select_hand:
          of: you
          bind_as: pick
          optional: false
          filter: {}
          prompt: "Trash 1 card from your hand"
      - trash_from_hand_by_index: { of: you, hand_index: pick }
"#;

const OPP_DISCARD_OPT_YAML: &str = r#"
card: TEST-OPP-DISCARD
name: Opp Discard Option
kind: option
color: [purple]
cost: 0
effects:
  - when: main_from_hand
    process:
      - as_selecting_player:
          of: opponent
          body:
            - select_hand:
                of: opponent
                bind_as: pick
                optional: false
                filter: {}
                prompt: "Opponent trashes 1 card from their hand"
            - trash_from_hand_by_index: { of: opponent, hand_index: pick }
"#;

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
        .expect("BT7-076 YAML compiles")
        .from_dsl_yaml(OWN_DISCARD_OPT_YAML)
        .expect("own discard opt compiles")
        .from_dsl_yaml(OPP_DISCARD_OPT_YAML)
        .expect("opp discard opt compiles")
        .add_card(digi("FILL", CardColor::White))
        .add_card(digi("P-CARRIER", CardColor::Purple))
        .deck(0, &["FILL"; 15])
        .deck(1, &["FILL"; 15])
        .security(1, &["FILL"; 5])
        .memory(5)
}

#[test]
fn bt7_076_trashed_from_hand_by_own_effect_draws_one() {
    let mut r = builder()
        .hand(0, &["TEST-OWN-DISCARD", CARD_ID])
        .start();
    r.place_on_field(0, "P-CARRIER", Some(0));
    r.set_phase(GamePhase::Main);

    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid, "own discard option plays");
    r.choose_prompt_card(CARD_ID, None).unwrap();
    r.auto_resolve().unwrap();

    // Discarded BT7-076 -> drew 1 card from deck!
    assert_eq!(r.hand_size(0), 1);
    assert_eq!(r.deck_size(0), 14);
}

#[test]
fn bt7_076_trashed_from_hand_by_opponent_effect_does_not_draw() {
    let mut r = builder()
        .hand(0, &[CARD_ID])
        .hand(1, &["TEST-OPP-DISCARD"])
        .start();
    r.place_on_field(1, "P-CARRIER", Some(0));
    // Advance to opponent's turn so opponent plays the discard option.
    r.end_turn();
    r.auto_resolve().unwrap();
    r.game.memory = 5;
    r.set_phase(GamePhase::Main);

    let deck_before = r.deck_size(0);
    assert_ne!(r.game.play_option_from_hand(1, 0), digimon_engine::selection::OptionPlayResult::Invalid, "opponent discard option plays");
    r.choose_prompt_card(CARD_ID, None).unwrap();
    r.auto_resolve().unwrap();

    // Opponent's effect trashed BT7-076 -> P0 must NOT draw.
    assert_eq!(r.hand_size(0), 0);
    assert_eq!(r.deck_size(0), deck_before);
}

#[test]
fn bt7_076_inherited_when_attacking_trashes_hand_card_for_plus_1_memory() {
    let mut r = builder().hand(0, &["FILL"]).start();
    let carrier = r.place_stack(0, &[CARD_ID, "P-CARRIER"]);
    r.game.players[0].battle_area[carrier.index as usize].turn_played = 0;
    r.set_phase(GamePhase::Main);

    r.attack_player(carrier, 1, false);
    r.choose_prompt_card("FILL", None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.hand_size(0), 0);
    assert_eq!(r.memory(), 6);
}
