//! BT20-072 Phantomon — Digimon, Lv.5, Purple, DP 7000, Cost 7 (Ghost, LIBERATOR).
//!
//! - Evo: Purple Lv.4 / cost 3.
//! - <Execute>
//! - [On Deletion] You may play 1 level 4 or lower Digimon card with the [Ghost]
//!   trait from your trash without paying the cost.
//! - Inherited: [On Deletion] You may play 1 level 4 or lower Digimon card with
//!   the [Ghost] trait from your trash without paying the cost.

use crate::alt_digivolve_support::*;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword};
use digimon_engine::replacement::ReplacementCause;

const ID: &str = "BT20-072";

fn digi(id: &str, name: &str, lv: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(lv);
    c.dp = Some(4000);
    c.play_cost = 4;
    c.colors = vec![CardColor::Purple];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn bt20_072_evolves_from_purple_lv4_for_3_and_has_execute() {
    assert_single_route(ID, base("P4", "Purple Champ", 4, &[PURPLE], &[]), 3);
    assert_not_offered(ID, base("R4", "Red Champ", 4, &[RED], &[]));

    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-072 production YAML")
        .add_card(digi("FILL", "Filler", 3, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    let h = r.place_on_field(0, ID, Some(0));
    assert!(r.game.has_keyword(h, Keyword::Execute));
}

#[test]
fn bt20_072_face_up_on_deletion_plays_lv4_or_lower_ghost_from_trash_free() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-072 production YAML")
        .add_card(digi("GHOST4", "Bakemon", 4, &["Ghost"]))
        .add_card(digi("GHOST5", "Big Ghost", 5, &["Ghost"]))
        .add_card(digi("PLAIN4", "Plain", 4, &["Evil"]))
        .add_card(digi("FILL", "Filler", 3, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    r.inject_trash(0, "GHOST4");
    r.inject_trash(0, "GHOST5");
    r.inject_trash(0, "PLAIN4");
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
    assert_eq!(cands, vec!["GHOST4".to_string()]);
    r.choose_prompt_card("GHOST4", None).expect("pick GHOST4");
    r.auto_resolve().expect("finish");

    assert_eq!(r.memory(), 5, "played free");
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "GHOST4"));
}

#[test]
fn bt20_072_inherited_on_deletion_plays_lv4_or_lower_ghost_from_trash_free() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-072 production YAML")
        .add_card(digi("HOST", "Necromon", 6, &["Ghost"]))
        .add_card(digi("GHOST3", "Ghostmon", 3, &["Ghost"]))
        .add_card(digi("FILL", "Filler", 3, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    r.inject_trash(0, "GHOST3");
    let host = r.place_stack(0, &[ID, "HOST"]);

    r.game
        .delete_permanent_with_cause(host, ReplacementCause::OpponentEffect);
    r.game.drain_effect_queue();

    r.accept_optional_trigger().expect("accept inherited On Deletion");
    r.choose_prompt_card("GHOST3", None).expect("pick GHOST3");
    r.auto_resolve().expect("finish");

    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "GHOST3"));
}
