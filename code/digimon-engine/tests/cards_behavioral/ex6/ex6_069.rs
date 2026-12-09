//! EX6-069 Rise of the Seven Great Demon Lords — Option, Purple, Cost 4,
//! Traits: Seven Great Demon Lords.
//! - [Main] May place 1 [Seven Great Demon Lords] Digimon from hand or trash as
//!   bottom digivolution card of [Gate of Deadly Sins] in breeding area; then
//!   place this card in battle area.
//! - [All Turns] When one of your [Seven Great Demon Lords] Digimon is deleted,
//!   <Delay> -> may play 1 [Seven Great Demon Lords] Digimon from [Gate of
//!   Deadly Sins]'s digivolution cards without paying the cost.
//! - [Security] Place this card in the battle area.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::{PendingSecurity, TriggerSource};

const CARD_ID: &str = "EX6-069";

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn gate_egg() -> CardData {
    let mut c = make_test_card("GATE", "Gate of Deadly Sins");
    c.card_kind = CardKind::DigiEgg;
    c.colors = vec![CardColor::Purple];
    c.level = None;
    c.dp = None;
    c
}

#[test]
fn ex6_069_main_tucks_sgdl_under_gate_places_delay_and_delay_plays_on_sgdl_deletion() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-069 compiles")
        .add_card(gate_egg())
        .add_card(digimon("SGDL-A", "Beelzemon", CardColor::Purple, 6, 11000, &["Seven Great Demon Lords"]))
        .add_card(digimon("SGDL-B", "Leviamon", CardColor::Purple, 6, 12000, &["Seven Great Demon Lords"]))
        .add_card(digimon("FILLER", "Filler", CardColor::Purple, 3, 1000, &[]))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();

    r.place_in_breeding(0, "GATE");
    r.inject_trash(0, "SGDL-A");
    let opt_idx = r.add_to_hand(0, CARD_ID);

    // [Main] tucks SGDL-A from trash under Gate in breeding and places EX6-069 in battle area.
    r.set_phase(digimon_engine::enums::GamePhase::Main);
    assert_ne!(r.game.play_option_from_hand(0, opt_idx), digimon_engine::selection::OptionPlayResult::Invalid,
        "Purple option playable with Purple Gate in breeding");
    r.auto_resolve().unwrap();

    assert_eq!(
        r.game.players[0].breeding_area.as_ref().unwrap().card_sources.len(),
        2,
        "SGDL-A tucked under Gate of Deadly Sins"
    );
    assert_eq!(r.battle_area_size(0), 1, "EX6-069 placed in battle area");

    // Advance turn so Delay is past its placing turn.
    r.end_turn();

    // Delete one of player 0's SGDL Digimon -> triggers <Delay> on opponent's turn ([All Turns])!
    let sgdl_on_board = r.place_on_field(0, "SGDL-B", Some(0));
    r.game
        .delete_permanent_with_cause(sgdl_on_board, ReplacementCause::OpponentEffect);
    assert!(r.pending_is_optional(), "Delay trigger is optional");
    r.accept_optional_trigger().unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(
        r.game.players[0].breeding_area.as_ref().unwrap().card_sources.len(),
        1,
        "SGDL-A played out of Gate's digivolution cards"
    );
    let field_ids: Vec<&str> = r.game.players[0]
        .battle_area
        .iter()
        .map(|p| p.top_card().card_id(&r.game.card_data))
        .collect();
    assert!(field_ids.contains(&"SGDL-A"), "SGDL-A entered the battle area free");
}

#[test]
fn ex6_069_security_places_self_in_battle_area() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-069 compiles")
        .add_card(digimon("FILLER", "Filler", CardColor::Purple, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .security(0, &[CARD_ID])
        .memory(3)
        .start();
    r.skip_mulligan();

    let card = r.game.players[0].security.pop().unwrap();
    let handle = card.handle();
    r.game.pending_security = Some(PendingSecurity {
        defender: 0,
        card,
        played: false,
    });
    r.game.enqueue_triggered(
        EffectTiming::SecuritySkill,
        TriggerSource::SecurityRevealed {
            defender: 0,
            card: handle,
        },
    );
    r.game.drain_effect_queue();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(0), 1, "EX6-069 placed in battle area from security");
    assert_eq!(
        r.game.players[0].battle_area[0].top_card().card_id(&r.game.card_data),
        CARD_ID
    );
}
