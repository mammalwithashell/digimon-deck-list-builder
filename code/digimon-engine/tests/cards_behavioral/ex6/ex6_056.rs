//! EX6-056 Beelzemon — Digimon, Lv.6, Purple/Black, Cost 11, 11000 DP,
//! Demon Lord / Seven Great Demon Lords.
//! - <Rush>
//! - [On Play] [When Digivolving] Trash top 4 cards of deck; if 10+ cards in
//!   trash, <De-Digivolve 2> 1 opponent Digimon.
//! - [All Turns] When this Digimon would leave battle area other than by battle,
//!   place 1 [Seven Great Demon Lords] card from trash under [Gate of Deadly Sins]
//!   in breeding area.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};
use digimon_engine::replacement::ReplacementCause;

const CARD_ID: &str = "EX6-056";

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
fn ex6_056_has_rush_and_mills_4_with_de_digivolve_2_only_at_10_plus_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-056 compiles")
        .add_card(digimon("OPP-3", "Opp3", CardColor::Blue, 3, 2000, &[]))
        .add_card(digimon("OPP-4", "Opp4", CardColor::Blue, 4, 5000, &[]))
        .add_card(digimon("OPP-5", "Opp5", CardColor::Blue, 5, 8000, &[]))
        .add_card(digimon("FILLER", "Filler", CardColor::Purple, 3, 1000, &[]))
        .deck(0, &["FILLER"; 12])
        .deck(1, &["FILLER"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();

    let opp = r.place_stack(1, &["OPP-3", "OPP-4", "OPP-5"]);
    let b1 = r.place_on_field(0, CARD_ID, None);
    assert!(r.game.has_keyword(b1, Keyword::Rush));

    // Trash starts at 0 -> mills 4 (total 4 < 10) -> NO De-Digivolve 2.
    r.fire_on_play(0, b1.index as usize);
    r.auto_resolve().unwrap();
    assert_eq!(r.trash_size(0), 4);
    assert_eq!(r.game.players[1].battle_area[opp.index as usize].card_sources.len(), 3);

    // Seed 2 more trash cards (total 6); next On Play mills 4 -> total 10 -> De-Digivolve 2!
    r.inject_trash(0, "FILLER");
    r.inject_trash(0, "FILLER");
    let b2 = r.place_on_field(0, CARD_ID, None);
    r.fire_on_play(0, b2.index as usize);
    // Pick opp target, then pick max count (2) for §16-12-1 <De-Digivolve 2> declaration.
    while let Some(v) = r.pending_selection_view() {
        let act = *v.valid_action_ids.last().unwrap();
        r.execute_action(v.selecting_player, act).unwrap();
    }
    assert_eq!(r.trash_size(0), 10);
    assert_eq!(
        r.game.players[1].battle_area[opp.index as usize].card_sources.len(),
        1,
        "De-Digivolve 2 stripped OPP-5 and OPP-4 down to Lv.3 OPP-3"
    );
}

#[test]
fn ex6_056_leaving_other_than_battle_places_sgdl_from_trash_under_breeding_gate() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-056 compiles")
        .add_card(gate_egg())
        .add_card(digimon("SGDL", "Daemon", CardColor::Purple, 6, 12000, &["Seven Great Demon Lords"]))
        .add_card(digimon("FILLER", "Filler", CardColor::Purple, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(5)
        .start();
    r.skip_mulligan();

    r.place_in_breeding(0, "GATE");
    r.inject_trash(0, "SGDL");

    // Negative: Battle deletion must NOT tuck SGDL under Gate.
    let b_battle = r.place_on_field(0, CARD_ID, Some(0));
    r.game
        .delete_permanent_with_cause(b_battle, ReplacementCause::Battle);
    r.auto_resolve().unwrap();
    assert_eq!(
        r.game.players[0].breeding_area.as_ref().unwrap().card_sources.len(),
        1,
        "battle deletion must not trigger non-battle leave effect"
    );

    // Positive: OpponentEffect deletion tucks 1 SGDL card from trash under Gate (and Beelzemon still leaves).
    let b_eff = r.place_on_field(0, CARD_ID, Some(0));
    r.game
        .delete_permanent_with_cause(b_eff, ReplacementCause::OpponentEffect);
    r.auto_resolve().unwrap();
    assert_eq!(r.battle_area_size(0), 0, "Beelzemon still leaves battle area");
    assert_eq!(
        r.game.players[0].breeding_area.as_ref().unwrap().card_sources.len(),
        2,
        "1 SGDL card placed under Gate of Deadly Sins in breeding"
    );
}
