//! Behavioral tests for BT7-077 Nidhoggmon.
//!
//! Printed text (official Bandai DB):
//!   When you trash this card in your hand using one of your effects, gain 1
//!     memory.
//!   [When Digivolving] You may trash 1 card in your hand to delete 1 of your
//!     opponent's level 4 or lower Digimon.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, PlaySource};

const CARD_ID: &str = "BT7-077";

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

fn digi(id: &str, level: u8, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(7000);
    c.colors = vec![color];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT7-077 YAML compiles")
        .from_dsl_yaml(OWN_DISCARD_OPT_YAML)
        .expect("own discard opt compiles")
        .from_dsl_yaml(OPP_DISCARD_OPT_YAML)
        .expect("opp discard opt compiles")
        .add_card(digi("FILL", 3, CardColor::White))
        .add_card(digi("P-LV5", 5, CardColor::Purple))
        .add_card(digi("OPP-LV4", 4, CardColor::Red))
        .add_card(digi("OPP-LV5", 5, CardColor::Red))
        .deck(0, &["FILL"; 15])
        .deck(1, &["FILL"; 15])
        .memory(10)
}

#[test]
fn bt7_077_trashed_from_hand_by_own_effect_gains_1_memory() {
    let mut r = builder()
        .hand(0, &["TEST-OWN-DISCARD", CARD_ID])
        .start();
    r.place_on_field(0, "P-LV5", Some(0));
    r.game.memory = 5;
    r.set_phase(GamePhase::Main);

    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid, "own discard option plays");
    r.choose_prompt_card(CARD_ID, None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), 6);
}

#[test]
fn bt7_077_trashed_from_hand_by_opponent_effect_does_not_gain_memory() {
    let mut r = builder()
        .hand(0, &[CARD_ID])
        .hand(1, &["TEST-OPP-DISCARD"])
        .start();
    r.place_on_field(1, "P-LV5", Some(0));
    r.end_turn();
    r.auto_resolve().unwrap();
    r.game.memory = 5;
    r.set_phase(GamePhase::Main);

    assert_ne!(r.game.play_option_from_hand(1, 0), digimon_engine::selection::OptionPlayResult::Invalid, "opponent discard option plays");
    r.choose_prompt_card(CARD_ID, None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), 5);
}

#[test]
fn bt7_077_when_digivolving_trashes_hand_card_to_delete_opp_lv4_or_lower() {
    let mut r = builder().hand(0, &[CARD_ID, "FILL"]).start();
    let base = r.place_on_field(0, "P-LV5", Some(0));
    r.place_on_field(1, "OPP-LV4", Some(0));
    r.place_on_field(1, "OPP-LV5", Some(0));
    r.set_phase(GamePhase::Main);

    assert!(r
        .game
        .digivolve_from_hand(0, 0, base.index as usize, PlaySource::ByHand));
    r.choose_prompt_card("FILL", Some(0)).unwrap();
    let candidates = r.prompt_card_candidates();
    assert!(candidates.iter().any(|(_, id)| id == "OPP-LV4"));
    assert!(!candidates.iter().any(|(_, id)| id == "OPP-LV5"));
    r.choose_prompt_card("OPP-LV4", None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-LV5"
    );
}
