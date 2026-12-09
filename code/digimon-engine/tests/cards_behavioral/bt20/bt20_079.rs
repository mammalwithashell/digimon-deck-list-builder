//! BT20-079 Necromon — Digimon, Lv.6, Purple, DP 12000, Cost 12 (Ghost, LIBERATOR).
//!
//! - Evo: Purple Lv.5 / cost 4.
//! - <Security A. +1>, <Execute>
//! - [On Play] [When Digivolving] Delete 1 of your opponent's Digimon with the
//!   lowest level.
//! - [On Play] [On Deletion] You may play 1 level 5 or lower Digimon card with
//!   the [Ghost] trait from your trash without paying the cost.

use crate::alt_digivolve_support::*;
use digimon_engine::action::space::ATTACK_START;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword};
use digimon_engine::replacement::ReplacementCause;

const ID: &str = "BT20-079";

fn digi(id: &str, name: &str, lv: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(lv);
    c.dp = Some(5000);
    c.play_cost = 5;
    c.colors = vec![CardColor::Purple];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn bt20_079_evolves_from_purple_lv5_for_4_and_has_sa_plus_1_and_execute() {
    assert_single_route(ID, base("P5", "Purple Ult", 5, &[PURPLE], &[]), 4);
    assert_not_offered(ID, base("R5", "Red Ult", 5, &[RED], &[]));

    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-079 production YAML")
        .add_card(digi("FILL", "Filler", 3, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    let h = r.place_on_field(0, ID, Some(0));
    assert!(r.game.has_keyword(h, Keyword::Execute));
    assert!(r.game.has_keyword(h, Keyword::SecurityAttackPlus(1)));
}

#[test]
fn bt20_079_when_digivolving_deletes_only_lowest_level_opponent_digimon() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-079 production YAML")
        .add_card(digi("P5", "Phantomon", 5, &["Ghost"]))
        .add_card(digi("OPP3", "Opp Lv3", 3, &[]))
        .add_card(digi("OPP5", "Opp Lv5", 5, &[]))
        .add_card(digi("FILL", "Filler", 3, &[]))
        .hand(0, &[ID])
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let slot = r.place_on_field(0, "P5", Some(0)).index as usize;
    let opp3 = r.place_on_field(1, "OPP3", Some(0));
    r.place_on_field(1, "OPP5", Some(0));

    r.game
        .digivolve_from_hand(0, 0, slot, digimon_engine::enums::PlaySource::ByHand);
    let view = r.pending_selection_view().expect("lowest level delete pick");
    assert_eq!(view.valid_action_ids, vec![ATTACK_START + opp3.index as u16]);
    r.execute_action(0, ATTACK_START + opp3.index as u16)
        .expect("delete lowest level");
    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP5"
    );
}

#[test]
fn bt20_079_on_deletion_plays_lv5_or_lower_ghost_from_trash_free() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-079 production YAML")
        .add_card(digi("GHOST5", "Phantomon", 5, &["Ghost"]))
        .add_card(digi("GHOST6", "Other Necromon", 6, &["Ghost"]))
        .add_card(digi("PLAIN5", "Plain Lv5", 5, &["Evil"]))
        .add_card(digi("FILL", "Filler", 3, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    r.inject_trash(0, "GHOST5");
    r.inject_trash(0, "GHOST6");
    r.inject_trash(0, "PLAIN5");
    let h = r.place_on_field(0, ID, Some(0));

    r.game
        .delete_permanent_with_cause(h, ReplacementCause::OpponentEffect);
    r.game.drain_effect_queue();

    r.accept_optional_trigger().expect("accept optional On Deletion");
    let cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(cands, vec!["GHOST5".to_string()]);
    r.choose_prompt_card("GHOST5", None).expect("play GHOST5 free");
    r.auto_resolve().expect("finish");
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "GHOST5"));
}
