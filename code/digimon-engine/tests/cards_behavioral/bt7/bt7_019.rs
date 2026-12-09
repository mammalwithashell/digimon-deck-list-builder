//! Behavioral tests for BT7-019 Strabimon.
//!
//! Printed text (official Bandai DB):
//!   [On Play] Reveal the top 4 cards of your deck. Add 1 card with [Hybrid] in
//!     its traits, [Susanoomon], or [Koji Minamoto] among them to your hand.
//!     Place the remaining cards at the bottom of your deck in any order.
//!   Inherited: [On Deletion] You may play 1 [Koji Minamoto] from your hand
//!     without paying its memory cost.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};
use digimon_engine::replacement::ReplacementCause;

const CARD_ID: &str = "BT7-019";

fn digi(id: &str, name: &str, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(4);
    c.dp = Some(5000);
    c.colors = vec![CardColor::Blue];
    c.traits = traits.iter().map(|s| (*s).to_string()).collect();
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c.colors = vec![CardColor::Blue];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT7-019 YAML compiles")
        .add_card(digi("FILL", "Filler", &[]))
        .add_card(digi("HYBRID", "Lobomon", &["Hybrid"]))
        .add_card(digi("SUSANOO", "Susanoomon", &["God Man"]))
        .add_card(tamer("KOJI", "Koji Minamoto"))
        .add_card(tamer("OTHER-T", "Matt Ishida"))
        .add_card(digi("CARRIER", "Carrier", &[]))
        .deck(1, &["FILL"; 10])
        .memory(10)
}

#[test]
fn bt7_019_on_play_reveals_4_adds_hybrid_susanoomon_or_koji_and_bottom_decks_rest() {
    // Top of deck is last element in DebugRunner::deck (popped from back).
    let mut r = builder()
        .hand(0, &[CARD_ID])
        .deck(0, &["FILL", "FILL", "OTHER-T", "FILL", "SUSANOO", "HYBRID"])
        .start();
    r.set_phase(GamePhase::Main);

    r.play(0, 0).expect("Strabimon plays");
    let candidates = r.prompt_card_candidates();
    assert!(candidates.iter().any(|(_, id)| id == "HYBRID"));
    assert!(candidates.iter().any(|(_, id)| id == "SUSANOO"));
    assert!(!candidates.iter().any(|(_, id)| id == "OTHER-T"));

    r.choose_prompt_card("SUSANOO", None).unwrap();
    r.auto_resolve().unwrap();

    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "SUSANOO"));
    // 6 deck cards - 1 added to hand = 5 cards left in deck.
    assert_eq!(r.deck_size(0), 5);
}

#[test]
fn bt7_019_inherited_on_deletion_plays_koji_from_hand_free() {
    let mut r = builder()
        .hand(0, &["KOJI", "OTHER-T"])
        .deck(0, &["FILL"; 10])
        .start();
    let carrier = r.place_stack(0, &[CARD_ID, "CARRIER"]);
    r.set_phase(GamePhase::Main);

    r.game
        .delete_permanent_with_cause(carrier, ReplacementCause::OpponentEffect);
    let candidates = r.prompt_card_candidates();
    assert!(candidates.iter().any(|(_, id)| id == "KOJI"));
    assert!(!candidates.iter().any(|(_, id)| id == "OTHER-T"));

    r.choose_prompt_card("KOJI", None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), 10);
    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "KOJI"
    );
}
