//! Behavioral tests for BT7-086 Tommy Himi.
//!
//! Printed text (official Bandai DB):
//!   [Security] Play this card without paying its memory cost.
//!   [On Play] Trash 3 digivolution cards from the bottom of 1 of your
//!     opponent's Digimon.
//!   Inherited: [When Attacking][Once Per Turn] Until the end of your opponent's
//!     next turn, 1 of your opponent's Digimon with no digivolution cards can't
//!     attack or block.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, ModifierType};

const CARD_ID: &str = "BT7-086";

fn digi(id: &str, level: u8, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(6000);
    c.colors = vec![color];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT7-086 YAML compiles")
        .add_card(digi("FILL", 3, CardColor::White))
        .add_card(digi("SRC-1", 2, CardColor::Blue))
        .add_card(digi("SRC-2", 3, CardColor::Blue))
        .add_card(digi("SRC-3", 4, CardColor::Blue))
        .add_card(digi("SRC-4", 5, CardColor::Blue))
        .add_card(digi("OPP-TOP", 6, CardColor::Blue))
        .add_card(digi("OPP-NO-SRC", 4, CardColor::Red))
        .add_card(digi("CARRIER", 4, CardColor::Blue))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .security(1, &["FILL"; 5])
        .memory(10)
}

#[test]
fn bt7_086_on_play_trashes_3_digivolution_cards_from_bottom() {
    let mut r = builder().hand(0, &[CARD_ID]).start();
    r.place_stack(1, &["SRC-1", "SRC-2", "SRC-3", "SRC-4", "OPP-TOP"]);
    r.set_phase(GamePhase::Main);

    r.play(0, 0).expect("Tommy plays");
    r.auto_resolve().unwrap();

    // Bottom 3 (SRC-1, SRC-2, SRC-3) trashed; SRC-4 and OPP-TOP remain.
    let remaining: Vec<_> = r.game.players[1].battle_area[0]
        .card_sources
        .iter()
        .map(|c| c.card_id(&r.game.card_data))
        .collect();
    assert_eq!(remaining, vec!["SRC-4", "OPP-TOP"]);
    assert_eq!(r.trash_size(1), 3);
}

#[test]
fn bt7_086_inherited_locks_no_source_digimon_cannot_attack_or_block() {
    let mut r = builder().start();
    let carrier = r.place_stack(0, &[CARD_ID, "CARRIER"]);
    r.game.players[0].battle_area[carrier.index as usize].turn_played = 0;
    let no_src = r.place_on_field(1, "OPP-NO-SRC", Some(0));
    let with_src = r.place_stack(1, &["SRC-1", "OPP-TOP"]);
    r.set_phase(GamePhase::Main);

    r.attack_player(carrier, 1, false);
    // Only OPP-NO-SRC is eligible; OPP-TOP (with source) is excluded.
    if r.pending_selection_view().is_some() {
        let candidates = r.prompt_card_candidates();
        assert!(candidates.iter().any(|(_, id)| id == "OPP-NO-SRC"));
        assert!(!candidates.iter().any(|(_, id)| id == "OPP-TOP"));
        r.choose_prompt_card("OPP-NO-SRC", None).unwrap();
    }
    r.auto_resolve().unwrap();

    assert!(r.game.modifiers.has(no_src, ModifierType::CannotAttack));
    assert!(r.game.modifiers.has(no_src, ModifierType::CannotBlock));
    assert!(!r.game.modifiers.has(with_src, ModifierType::CannotAttack));
}

#[test]
fn bt7_086_security_plays_self_without_paying_cost() {
    let mut r = builder().security(1, &[CARD_ID]).start();
    let atk = r.place_on_field(0, "CARRIER", Some(0));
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
