//! EX6-060 Belphemon: Rage Mode — Digimon, Lv.6, Purple/Green, Cost 13, 13000 DP,
//! Demon Lord / Seven Great Demon Lords.
//! - [Digivolve] [Belphemon: Sleep Mode]: Cost 1
//! - [On Play] [When Digivolving] May trash up to 3 hand cards; for each, suspend
//!   1 opponent Lv.5 or lower Digimon; then delete all opponent lowest play cost
//!   suspended Digimon.
//! - [All Turns] When leaving other than by battle, place 1 [Seven Great Demon Lords]
//!   card from trash under [Gate of Deadly Sins] in breeding area.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::replacement::ReplacementCause;

const CARD_ID: &str = "EX6-060";

fn digimon(id: &str, name: &str, color: CardColor, level: u8, cost: u16, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.play_cost = cost;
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
fn ex6_060_on_play_trashes_cards_suspends_lv5_or_lower_and_deletes_lowest_cost_suspended() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-060 compiles")
        .add_card(digimon("OPP-C3A", "Opp3A", CardColor::Blue, 3, 3, 2000, &[]))
        .add_card(digimon("OPP-C3B", "Opp3B", CardColor::Blue, 4, 3, 4000, &[]))
        .add_card(digimon("OPP-C7", "Opp7", CardColor::Blue, 5, 7, 7000, &[]))
        .add_card(digimon("OPP-LV6", "OppLv6", CardColor::Blue, 6, 12, 12000, &[]))
        .add_card(digimon("FILLER", "Filler", CardColor::Purple, 3, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .hand(0, &["FILLER"])
        .memory(10)
        .start();
    r.skip_mulligan();

    // Seed exactly 2 cards in hand so auto_resolve trashes both and suspends 2 Lv.5- Digimon.
    r.game.players[0].hand.clear();
    r.add_to_hand(0, "FILLER");
    r.add_to_hand(0, "FILLER");

    r.place_on_field(1, "OPP-C3A", Some(0));
    r.place_on_field(1, "OPP-C3B", Some(0));
    r.place_on_field(1, "OPP-LV6", Some(0));

    let belph = r.place_on_field(0, CARD_ID, None);
    r.fire_on_play(0, belph.index as usize);
    r.auto_resolve().unwrap();

    assert_eq!(r.trash_size(0), 2, "trashed 2 hand cards");
    // Both cost-3 suspended Digimon tied for lowest play cost and were deleted; Lv.6 unsuspended survives.
    assert_eq!(r.battle_area_size(1), 1, "both tied lowest-cost suspended Digimon deleted");
    assert_eq!(
        r.game.players[1].battle_area[0].top_card().card_id(&r.game.card_data),
        "OPP-LV6"
    );
}

#[test]
fn ex6_060_declining_hand_trash_still_deletes_already_suspended_lowest_cost_and_leave_tucks() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-060 compiles")
        .add_card(gate_egg())
        .add_card(digimon("OPP-C4", "Opp4", CardColor::Blue, 4, 4, 4000, &[]))
        .add_card(digimon("OPP-C8", "Opp8", CardColor::Blue, 5, 8, 7000, &[]))
        .add_card(digimon("SGDL", "Belphemon", CardColor::Purple, 6, 13, 13000, &["Seven Great Demon Lords"]))
        .add_card(digimon("FILLER", "Filler", CardColor::Purple, 3, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .hand(0, &["FILLER"])
        .memory(10)
        .start();
    r.skip_mulligan();

    r.place_in_breeding(0, "GATE");
    let opp4 = r.place_on_field(1, "OPP-C4", Some(0));
    let opp8 = r.place_on_field(1, "OPP-C8", Some(0));
    r.game.players[1].battle_area[opp4.index as usize].is_suspended = true;
    r.game.players[1].battle_area[opp8.index as usize].is_suspended = true;

    let belph = r.place_on_field(0, CARD_ID, None);
    r.fire_on_play(0, belph.index as usize);
    // Decline the 1st optional hand trash -> "Then, delete all lowest play cost suspended Digimon" still runs!
    r.decline_prompt().unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1, "OPP-C4 deleted, OPP-C8 survives");
    assert_eq!(
        r.game.players[1].battle_area[0].top_card().card_id(&r.game.card_data),
        "OPP-C8"
    );

    // Non-battle leave tucks SGDL from trash under Gate.
    r.inject_trash(0, "SGDL");
    r.game
        .delete_permanent_with_cause(belph, ReplacementCause::OpponentEffect);
    r.auto_resolve().unwrap();
    assert_eq!(
        r.game.players[0].breeding_area.as_ref().unwrap().card_sources.len(),
        2
    );
}
