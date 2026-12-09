//! Behavioral tests for BT7-109 Dead or Alive.
//!
//! Printed text (official Bandai DB):
//!   [Main] Play 1 purple level 5 Digimon card from your trash without paying
//!     the cost. If there are 10 or more cards in your trash, instead you may
//!     play 1 Digimon card with [Lucemon] in its name without paying the cost.
//!   Security Effect: [Security] Activate this card's [Main] effects.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};

const CARD_ID: &str = "BT7-109";

fn digi(id: &str, name: &str, level: u8, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(7000);
    c.play_cost = 7;
    c.colors = vec![color];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT7-109 YAML compiles")
        .add_card(digi("FILL", "Filler", 3, CardColor::White))
        .add_card(digi("P-ALLY", "Purple Ally", 3, CardColor::Purple))
        .add_card(digi("P-LV5", "LadyDevimon", 5, CardColor::Purple))
        .add_card(digi("R-LV5", "MetalGreymon", 5, CardColor::Red))
        .add_card(digi("LUCEMON", "Lucemon", 3, CardColor::Yellow))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
}

#[test]
fn bt7_109_main_under_10_trash_plays_purple_lv5_and_excludes_lucemon_and_non_purple() {
    let mut r = builder().hand(0, &[CARD_ID]).start();
    r.place_on_field(0, "P-ALLY", Some(0)); // satisfies Purple color req
    r.inject_trash(0, "P-LV5");
    r.inject_trash(0, "R-LV5");
    r.inject_trash(0, "LUCEMON");
    r.set_phase(GamePhase::Main);

    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid, "Dead or Alive plays");
    if r.pending_selection_view().is_some() {
        let candidates = r.prompt_card_candidates();
        assert!(candidates.iter().any(|(_, id)| id == "P-LV5"));
        assert!(!candidates.iter().any(|(_, id)| id == "R-LV5"));
        assert!(!candidates.iter().any(|(_, id)| id == "LUCEMON"));
        r.choose_prompt_card("P-LV5", None).unwrap();
    }
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), 2); // Paid 8 for Dead or Alive, 0 for P-LV5.
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "P-LV5"));
}

#[test]
fn bt7_109_main_at_10_or_more_trash_allows_playing_lucemon_from_trash() {
    let mut r = builder().hand(0, &[CARD_ID]).start();
    r.place_on_field(0, "P-ALLY", Some(0));
    r.inject_trash(0, "LUCEMON");
    for _ in 0..9 {
        r.inject_trash(0, "FILL");
    }
    r.set_phase(GamePhase::Main);

    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid, "Dead or Alive plays");
    if r.pending_selection_view().is_some() {
        r.choose_prompt_card("LUCEMON", None).unwrap();
    }
    r.auto_resolve().unwrap();

    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "LUCEMON"));
}

#[test]
fn bt7_109_security_activates_main_effect() {
    let mut r = builder().security(1, &[CARD_ID]).start();
    let atk = r.place_on_field(0, "P-ALLY", Some(0));
    r.inject_trash(1, "P-LV5");
    r.set_phase(GamePhase::Main);

    r.attack_player(atk, 1, false);
    if r.pending_selection_view().is_some() {
        r.choose_prompt_card("P-LV5", None).unwrap();
    }
    r.auto_resolve().unwrap();

    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "P-LV5"));
}
