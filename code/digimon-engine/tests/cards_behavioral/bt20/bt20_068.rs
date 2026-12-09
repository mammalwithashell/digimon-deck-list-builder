//! BT20-068 Bakemon — Digimon, Lv.4, Purple, DP 4000, Cost 4 (Ghost, LIBERATOR).
//!
//! - Evo: Purple Lv.3 / cost 2.
//! - [When Digivolving] If you have 1 or fewer Tamers, you may play 1
//!   [Violet Inboots] from your hand without paying the cost.
//! - Inherited: [On Deletion] Gain 1 memory.

use crate::alt_digivolve_support::*;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, PlaySource};
use digimon_engine::replacement::ReplacementCause;

const ID: &str = "BT20-068";

fn digi(id: &str, name: &str, lv: u8) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(lv);
    c.dp = Some(3000);
    c.colors = vec![CardColor::Purple];
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c.colors = vec![CardColor::Purple];
    c
}

#[test]
fn bt20_068_evolves_from_purple_lv3_for_2() {
    assert_single_route(ID, base("P3", "Purple Rookie", 3, &[PURPLE], &[]), 2);
    assert_not_offered(ID, base("R3", "Red Rookie", 3, &[RED], &[]));
}

#[test]
fn bt20_068_when_digivolving_plays_violet_inboots_free_with_1_or_fewer_tamers() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-068 production YAML")
        .add_card(digi("P3", "Ghostmon", 3))
        .add_card(tamer("VIOLET", "Violet Inboots"))
        .add_card(tamer("OTHER-T", "Other Tamer"))
        .add_card(digi("FILL", "Filler", 3))
        .hand(0, &[ID, "VIOLET", "OTHER-T"])
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let slot = r.place_on_field(0, "P3", Some(0)).index as usize;
    r.place_on_field(0, "OTHER-T", Some(0)); // 1 Tamer already in play (<= 1 OK)

    r.game.digivolve_from_hand(0, 0, slot, PlaySource::ByHand);
    r.accept_optional_trigger().expect("accept optional WD");
    let cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(cands, vec!["VIOLET".to_string()]);
    r.choose_prompt_card("VIOLET", None).expect("pick Violet Inboots");
    r.auto_resolve().expect("finish");

    assert_eq!(r.memory(), 8, "paid only digivolve cost 2, Tamer played free");
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "VIOLET"));
}

#[test]
fn bt20_068_when_digivolving_blocked_with_2_tamers() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-068 production YAML")
        .add_card(digi("P3", "Ghostmon", 3))
        .add_card(tamer("VIOLET", "Violet Inboots"))
        .add_card(tamer("OTHER-T", "Other Tamer"))
        .add_card(digi("FILL", "Filler", 3))
        .hand(0, &[ID, "VIOLET"])
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let slot = r.place_on_field(0, "P3", Some(0)).index as usize;
    r.place_on_field(0, "OTHER-T", Some(0));
    r.place_on_field(0, "OTHER-T", Some(0)); // 2 Tamers (> 1)

    r.game.digivolve_from_hand(0, 0, slot, PlaySource::ByHand);
    assert!(r.pending_selection().is_none());
}

#[test]
fn bt20_068_inherited_on_deletion_gains_1_memory() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-068 production YAML")
        .add_card(digi("HOST", "Phantomon", 5))
        .add_card(digi("FILL", "Filler", 3))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(1)
        .start();
    r.skip_mulligan();
    let host = r.place_stack(0, &[ID, "HOST"]);
    r.game
        .delete_permanent_with_cause(host, ReplacementCause::OpponentEffect);
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 2);
}
