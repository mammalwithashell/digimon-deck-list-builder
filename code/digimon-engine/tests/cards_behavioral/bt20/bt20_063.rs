//! BT20-063 Ghostmon — Digimon, Lv.3, Purple, DP 1000, Cost 3 (Ghost, LIBERATOR).
//!
//! - Evo: Purple Lv.2 / cost 0.
//! - [On Play] Reveal top 3; add 1 card with [Ghost] trait and 1 card with
//!   [LIBERATOR] trait to hand; bottom the rest.
//! - Inherited: [On Deletion] Gain 1 memory.

use crate::alt_digivolve_support::*;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};
use digimon_engine::replacement::ReplacementCause;

const ID: &str = "BT20-063";

fn digi(id: &str, name: &str, lv: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(lv);
    c.dp = Some(3000);
    c.colors = vec![CardColor::Purple];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn bt20_063_evolves_from_purple_lv2_for_0() {
    assert_single_route(ID, base("P2", "Purple Egg", 2, &[PURPLE], &[]), 0);
    assert_not_offered(ID, base("R2", "Red Egg", 2, &[RED], &[]));
}

#[test]
fn bt20_063_on_play_reveals_3_adds_ghost_and_liberator() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-063 production YAML")
        .add_card(digi("GHOST", "Bakemon", 4, &["Ghost"]))
        .add_card(digi("LIB", "Liberator", 4, &["LIBERATOR"]))
        .add_card(digi("MISS", "Missmon", 3, &["Beast"]))
        .add_card(digi("FILL", "Filler", 3, &[]))
        .hand(0, &[ID])
        .deck(0, &["FILL", "FILL", "FILL", "MISS", "LIB", "GHOST"])
        .deck(1, &["FILL"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    r.play(0, 0).expect("play BT20-063");
    r.choose_prompt_card("GHOST", None).expect("pick Ghost");
    r.choose_prompt_card("LIB", None).expect("pick LIBERATOR");
    r.auto_resolve().expect("bottom rest");

    let hand_ids: Vec<String> = r.game.players[0]
        .hand
        .iter()
        .map(|c| c.card_id(&r.game.card_data).to_string())
        .collect();
    assert!(hand_ids.contains(&"GHOST".to_string()));
    assert!(hand_ids.contains(&"LIB".to_string()));
    assert!(!hand_ids.contains(&"MISS".to_string()));
}

#[test]
fn bt20_063_inherited_on_deletion_gains_1_memory() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-063 production YAML")
        .add_card(digi("HOST", "Host", 4, &["Ghost"]))
        .add_card(digi("FILL", "Filler", 3, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(2)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let host = r.place_stack(0, &[ID, "HOST"]);
    r.game
        .delete_permanent_with_cause(host, ReplacementCause::OpponentEffect);
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 3);
}
