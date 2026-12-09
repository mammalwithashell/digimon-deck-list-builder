//! EX6-058 Creepymon — Digimon, Lv.6, Purple/Red, Cost 12, 12000 DP,
//! Demon Lord / Seven Great Demon Lords.
//! - <Blocker>
//! - [On Play] [When Digivolving] Delete 1 opponent lowest-DP Digimon; trash
//!   cards from top of deck equal to the deleted Digimon's level.
//! - [All Turns] When leaving other than by battle, place 1 [Seven Great Demon Lords]
//!   card from trash under [Gate of Deadly Sins] in breeding area.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};
use digimon_engine::replacement::ReplacementCause;

const CARD_ID: &str = "EX6-058";

fn digimon(id: &str, name: &str, color: CardColor, level: Option<u8>, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = level;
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
fn ex6_058_has_blocker_deletes_lowest_dp_opp_and_mills_equal_to_deleted_level() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-058 compiles")
        .add_card(digimon("LOW-LV4", "Low4", CardColor::Blue, Some(4), 3000, &[]))
        .add_card(digimon("HIGH-LV6", "High6", CardColor::Blue, Some(6), 11000, &[]))
        .add_card(digimon("FILLER", "Filler", CardColor::Purple, Some(3), 1000, &[]))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();

    r.place_on_field(1, "LOW-LV4", Some(0));
    r.place_on_field(1, "HIGH-LV6", Some(0));

    let creepy = r.place_on_field(0, CARD_ID, None);
    assert!(r.game.has_keyword(creepy, Keyword::Blocker));

    let deck_before = r.deck_size(0);
    r.fire_on_play(0, creepy.index as usize);
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1, "only LOW-LV4 deleted");
    assert_eq!(
        r.game.players[1].battle_area[0].top_card().card_id(&r.game.card_data),
        "HIGH-LV6"
    );
    assert_eq!(r.deck_size(0), deck_before - 4, "milled 4 cards for Lv.4 deleted Digimon");
    assert_eq!(r.trash_size(0), 4);
}

#[test]
fn ex6_058_levelless_deleted_digimon_mills_zero_and_non_battle_leave_tucks_under_gate() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-058 compiles")
        .add_card(gate_egg())
        .add_card(digimon("NO-LV", "Eater", CardColor::White, None, 2000, &[]))
        .add_card(digimon("SGDL", "Leviamon", CardColor::Purple, Some(6), 12000, &["Seven Great Demon Lords"]))
        .add_card(digimon("FILLER", "Filler", CardColor::Purple, Some(3), 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();

    r.place_in_breeding(0, "GATE");
    r.place_on_field(1, "NO-LV", Some(0));
    let creepy = r.place_on_field(0, CARD_ID, None);
    let deck_before = r.deck_size(0);

    r.fire_on_play(0, creepy.index as usize);
    r.auto_resolve().unwrap();
    assert_eq!(r.battle_area_size(1), 0, "levelless Digimon deleted");
    assert_eq!(r.deck_size(0), deck_before, "levelless deleted Digimon mills 0 cards");

    // Non-battle leave tucks SGDL from trash under Gate.
    r.inject_trash(0, "SGDL");
    r.game
        .delete_permanent_with_cause(creepy, ReplacementCause::OpponentEffect);
    r.auto_resolve().unwrap();
    assert_eq!(
        r.game.players[0].breeding_area.as_ref().unwrap().card_sources.len(),
        2
    );
}
