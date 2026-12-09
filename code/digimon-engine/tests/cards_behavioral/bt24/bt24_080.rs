//! BT24-080 Megidramon — Digimon, Lv.6, Purple, DP 13000, Cost 13.
//! Traits: Evil Dragon, Four Great Dragons. Form: Mega. Attribute: Virus.
//! (Rule) Name: Also treated as [ChaosGallantmon].
//!
//! Printed text (data/card_bundles/BT24-080.md):
//!   {Trash} [End of Your Turn] If you have 4 or fewer cards in your hand, 1 of
//!     your [Dark Dragon] or [Evil Dragon] trait Digimon may digivolve into this
//!     card without paying the cost.
//!   ＜Blocker＞
//!   [On Play] [When Digivolving] [On Deletion] Delete all of your opponent's
//!     lowest level Digimon.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::space::encode_attack;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const CARD_ID: &str = "BT24-080";

fn digimon(id: &str, color: CardColor, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, id, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = level as u16;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT24-080 compiles")
        .add_card(digimon("DD-LV5", CardColor::Purple, 5, 7000, &["Dark Dragon"]))
        .add_card(digimon("PLAIN-LV5", CardColor::Purple, 5, 7000, &[]))
        .add_card(digimon("OPP-LV3-A", CardColor::Red, 3, 2000, &[]))
        .add_card(digimon("OPP-LV3-B", CardColor::Red, 3, 3000, &[]))
        .add_card(digimon("OPP-LV5", CardColor::Red, 5, 8000, &[]))
        .add_card(digimon("FILLER", CardColor::Purple, 3, 2000, &[]))
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
}

#[test]
fn bt24_080_has_chaosgallantmon_alias_and_blocker() {
    let mut r = base().memory(5).start();
    let compiled = r.compiled_card(CARD_ID).unwrap();
    assert!(compiled
        .also_treated_as
        .iter()
        .any(|n| n == "ChaosGallantmon"));
    let m = r.place_on_field(0, CARD_ID, Some(0));
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(m, Keyword::Blocker));
}

#[test]
fn bt24_080_on_play_and_on_deletion_delete_all_opponent_lowest_level_digimon() {
    let mut r = base().memory(5).start();
    let m = r.place_on_field(0, CARD_ID, Some(0));
    r.place_on_field(1, "OPP-LV3-A", Some(0));
    r.place_on_field(1, "OPP-LV3-B", Some(0));
    r.place_on_field(1, "OPP-LV5", Some(0));

    r.fire_on_play(0, m.index as usize);
    let _ = r.auto_resolve();

    let remaining: Vec<String> = r.game.players[1]
        .battle_area
        .iter()
        .map(|p| p.top_card().card_id(&r.game.card_data).to_string())
        .collect();
    assert_eq!(remaining, vec!["OPP-LV5".to_string()]);

    // On Deletion deletes the new lowest level (OPP-LV5).
    r.game.delete_permanent_with_effects(m);
    let _ = r.auto_resolve();
    assert_eq!(r.battle_area_size(1), 0);
}

#[test]
fn bt24_080_trash_end_of_turn_digivolves_dark_dragon_free_with_4_or_fewer_hand() {
    let mut r = base().hand(0, &["FILLER"; 4]).memory(0).start();
    r.set_first_player(0);
    r.inject_trash(0, CARD_ID);
    let dd = r.place_on_field(0, "DD-LV5", Some(0));
    let plain = r.place_on_field(0, "PLAIN-LV5", Some(0));

    r.end_turn();
    let view = r
        .pending_selection_view()
        .expect("{Trash}[End of Your Turn] digivolve prompt");
    assert!(view
        .valid_action_ids
        .contains(&encode_attack(0, dd.index as u16)));
    assert!(!view
        .valid_action_ids
        .contains(&encode_attack(0, plain.index as u16)));
    r.execute_action(0, encode_attack(0, dd.index as u16))
        .unwrap();
    let _ = r.auto_resolve();

    assert_eq!(
        r.game.players[0].battle_area[dd.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        CARD_ID
    );
}
