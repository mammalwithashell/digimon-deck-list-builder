//! Behavioral tests for BT17-039 ShineGreymon.
//!
//! Printed text (official Bandai DB):
//!   [When Digivolving] You may play 1 [Marcus Damon] from your hand without
//!     paying the cost.
//!   [All Turns] [Once Per Turn] When this Digimon would leave the battle area
//!     by an opponent's effect, by returning 1 of your yellow Tamers to the hand,
//!     prevent it from leaving.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, PlaySource};
use digimon_engine::replacement::ReplacementCause;

const CARD_ID: &str = "BT17-039";

fn tamer(id: &str, name: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c.colors = vec![color];
    c
}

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
        .expect("BT17-039 YAML compiles")
        .add_card(digi("FILL", 3, CardColor::White))
        .add_card(digi("Y-LV5", 5, CardColor::Yellow))
        .add_card(tamer("MARCUS", "Marcus Damon", CardColor::Yellow))
        .add_card(tamer("OTHER-Y", "Yellow Tamer", CardColor::Yellow))
        .add_card(tamer("BLUE-T", "Blue Tamer", CardColor::Blue))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
}

#[test]
fn bt17_039_when_digivolving_plays_marcus_damon_from_hand_free() {
    let mut r = builder().hand(0, &[CARD_ID, "MARCUS", "OTHER-Y"]).start();
    let base = r.place_on_field(0, "Y-LV5", Some(0));
    r.set_phase(GamePhase::Main);

    assert!(r
        .game
        .digivolve_from_hand(0, 0, base.index as usize, PlaySource::ByHand));
    let candidates = r.prompt_card_candidates();
    assert!(candidates.iter().any(|(_, id)| id == "MARCUS"));
    assert!(!candidates.iter().any(|(_, id)| id == "OTHER-Y"));

    r.choose_prompt_card("MARCUS", None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), 7); // Paid 3 for digivolve, 0 for Marcus.
    assert_eq!(r.battle_area_size(0), 2);
}

#[test]
fn bt17_039_replacement_prevents_opponent_effect_removal_by_bouncing_yellow_tamer() {
    let mut r = builder().start();
    let shine = r.place_on_field(0, CARD_ID, Some(0));
    r.place_on_field(0, "MARCUS", Some(0));
    r.place_on_field(0, "BLUE-T", Some(0));
    r.set_phase(GamePhase::Main);

    r.game
        .delete_permanent_with_cause(shine, ReplacementCause::OpponentEffect);
    // Accept optional replacement and bounce yellow Tamer (BLUE-T not eligible).
    r.accept_optional_trigger().unwrap();
    if r.pending_selection_view().is_some() {
        let candidates = r.prompt_card_candidates();
        assert!(candidates.iter().any(|(_, id)| id == "MARCUS"));
        assert!(!candidates.iter().any(|(_, id)| id == "BLUE-T"));
        r.choose_prompt_card("MARCUS", None).unwrap();
    }
    r.auto_resolve().unwrap();

    // ShineGreymon survived; MARCUS returned to hand; BLUE-T remains on field.
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == CARD_ID));
    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "MARCUS"));
}

#[test]
fn bt17_039_replacement_does_not_trigger_on_battle_deletion() {
    let mut r = builder().start();
    let shine = r.place_on_field(0, CARD_ID, Some(0));
    r.place_on_field(0, "MARCUS", Some(0));
    r.set_phase(GamePhase::Main);

    r.game
        .delete_permanent_with_cause(shine, ReplacementCause::Battle);
    assert!(r.pending_selection_view().is_none());
    assert!(!r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == CARD_ID));
}
