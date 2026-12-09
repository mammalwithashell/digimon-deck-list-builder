//! Behavioral tests for BT17-096 Crimson Savior.
//!
//! Printed text (official Bandai DB):
//!   [Main] You may play 1 [Guilmon] or [Takato Matsuki] from your hand or trash
//!     without paying the cost. Then, place this card in the battle area.
//!   [All Turns] When an opponent's level 5 or higher Digimon is played, <Delay>.
//!     ・1 of your Digimon may digivolve into a Digimon card with [Gallantmon]
//!       in its name in the hand without paying the cost.
//!   Security Effect: [Security] Activate this card's [Main] effect.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};

const CARD_ID: &str = "BT17-096";

fn digi(id: &str, name: &str, level: u8, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(5000);
    c.play_cost = 3;
    c.colors = vec![color];
    c
}

fn tamer(id: &str, name: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c.colors = vec![color];
    c
}

fn builder() -> DebugRunnerBuilder {
    let mut gallant = digi("GALLANT", "Gallantmon", 6, CardColor::Red);
    gallant.evo_costs = vec![EvoCost {
        card_color: 0,
        level: 5,
        memory_cost: 3,
    }];
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT17-096 YAML compiles")
        .add_card(digi("FILL", "Filler", 3, CardColor::White))
        .add_card(digi("GUILMON", "Guilmon", 3, CardColor::Red))
        .add_card(digi("WARGROWL", "WarGrowlmon", 5, CardColor::Red))
        .add_card(gallant)
        .add_card(digi("OPP-LV5", "Opp Lv5", 5, CardColor::Blue))
        .add_card(digi("OPP-LV4", "Opp Lv4", 4, CardColor::Blue))
        .add_card(tamer("TAKATO", "Takato Matsuki", CardColor::Red))
        .deck(0, &["FILL"; 15])
        .deck(1, &["FILL"; 15])
        .memory(10)
}

#[test]
fn bt17_096_main_plays_guilmon_from_trash_free_and_places_self_as_delay() {
    let mut r = builder().hand(0, &[CARD_ID]).start();
    r.place_on_field(0, "TAKATO", Some(0)); // satisfies Red color req
    r.inject_trash(0, "GUILMON");
    r.set_phase(GamePhase::Main);

    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid, "Crimson Savior plays");
    r.choose_prompt_card("GUILMON", None).unwrap();
    r.auto_resolve().unwrap();

    // Paid 3 for Crimson Savior; Guilmon played free; Crimson Savior sits in battle area.
    assert_eq!(r.memory(), 7);
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "GUILMON"));
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == CARD_ID));
}

#[test]
fn bt17_096_delay_fires_on_opponent_lv5_play_after_placing_turn_and_digivolves_gallantmon_free() {
    let mut r = builder()
        .hand(0, &[CARD_ID, "GALLANT"])
        .hand(1, &["OPP-LV4", "OPP-LV5"])
        .start();
    r.place_on_field(0, "WARGROWL", Some(0));
    r.set_phase(GamePhase::Main);

    // Place Crimson Savior on Turn 1 (decline Guilmon/Takato play since none in hand/trash).
    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid, "Crimson Savior plays");
    r.auto_resolve().unwrap();

    // Advance to opponent's turn so Delay is past its placing turn.
    r.end_turn();
    r.auto_resolve().unwrap();
    r.game.memory = 10;
    r.set_phase(GamePhase::Main);

    // Negative: opponent plays Lv.4 Digimon -> Delay does NOT trigger.
    r.play(1, 0).expect("OPP-LV4 plays");
    assert!(r.pending_selection_view().is_none());

    // Positive: opponent plays Lv.5 Digimon -> Delay triggers!
    r.play(1, 0).expect("OPP-LV5 plays");
    r.accept_optional_trigger().unwrap();
    r.choose_prompt_card("WARGROWL", None).unwrap();
    r.choose_prompt_card("GALLANT", None).unwrap();
    r.auto_resolve().unwrap();

    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "GALLANT"));
    assert!(!r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == CARD_ID));
}

#[test]
fn bt17_096_security_activates_main_effect_and_places_self_in_battle_area() {
    let mut r = builder()
        .security(1, &[CARD_ID])
        .hand(1, &["TAKATO"])
        .start();
    let atk = r.place_on_field(0, "WARGROWL", Some(0));
    r.set_phase(GamePhase::Main);

    r.attack_player(atk, 1, false);
    r.choose_prompt_card("TAKATO", None).unwrap();
    r.auto_resolve().unwrap();

    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "TAKATO"));
    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == CARD_ID));
}
