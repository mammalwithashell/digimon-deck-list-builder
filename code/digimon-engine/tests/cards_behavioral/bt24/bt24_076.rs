//! BT24-076 WarGrowlmon — Digimon, Lv.5, Purple, DP 7000, Cost 7.
//! Traits: Cyborg, Dark Dragon (Rule-granted). Form: Ultimate. Attribute: Virus.
//!
//! Printed text (data/card_bundles/BT24-076.md):
//!   {Trash} [Main] If you have 4 or fewer cards in your hand, play this card
//!     with the play cost reduced by 2.
//!   [On Play] [When Digivolving] Delete 1 of your opponent's level 4 or lower
//!     Digimon.
//!   (Rule) Trait: Has [Dark Dragon] Type.
//!   Inherited: [On Deletion] You may play 1 level 4 or lower [Dark Dragon] or
//!     [Evil Dragon] trait Digimon card from your trash without paying the cost.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::space::encode_attack;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind};

const CARD_ID: &str = "BT24-076";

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
        .expect("BT24-076 compiles")
        .add_card(digimon("DD-LV4", CardColor::Purple, 4, 5000, &["Dark Dragon"]))
        .add_card(digimon("DD-LV5", CardColor::Purple, 5, 7000, &["Dark Dragon"]))
        .add_card(digimon("HOST-LV6", CardColor::Purple, 6, 12000, &["Evil Dragon"]))
        .add_card(digimon("OPP-LV4", CardColor::Red, 4, 5000, &[]))
        .add_card(digimon("OPP-LV5", CardColor::Red, 5, 8000, &[]))
        .add_card(digimon("FILLER", CardColor::Purple, 3, 2000, &[]))
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
}

#[test]
fn bt24_076_trash_main_plays_self_at_minus_2_with_4_or_fewer_in_hand() {
    let mut r = base().hand(0, &["FILLER"; 4]).memory(6).start();
    r.set_first_player(0);
    r.inject_trash(0, CARD_ID);
    assert!(r.game.activate_trash_main(0, 0));
    let _ = r.auto_resolve();

    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == CARD_ID));
    assert_eq!(r.memory(), 6 - (7 - 2), "play cost reduced by 2 (7 -> 5)");
}

#[test]
fn bt24_076_trash_main_blocked_with_5_in_hand() {
    let mut r = base().hand(0, &["FILLER"; 5]).memory(6).start();
    r.set_first_player(0);
    r.inject_trash(0, CARD_ID);
    assert!(!r.game.activate_trash_main(0, 0));
    assert_eq!(r.battle_area_size(0), 0);
}

#[test]
fn bt24_076_on_play_deletes_opponent_level_4_or_lower_only() {
    let mut r = base().memory(5).start();
    let wg = r.place_on_field(0, CARD_ID, Some(0));
    let lv4 = r.place_on_field(1, "OPP-LV4", Some(0));
    let lv5 = r.place_on_field(1, "OPP-LV5", Some(0));

    r.fire_on_play(0, wg.index as usize);
    let view = r.pending_selection_view().expect("Lv.4- delete prompt");
    assert!(view
        .valid_action_ids
        .contains(&encode_attack(0, lv4.index as u16)));
    assert!(!view
        .valid_action_ids
        .contains(&encode_attack(0, lv5.index as u16)));
    r.execute_action(0, encode_attack(0, lv4.index as u16))
        .unwrap();
    let _ = r.auto_resolve();
    assert_eq!(r.battle_area_size(1), 1);
}

#[test]
fn bt24_076_inherited_on_deletion_plays_lv4_or_lower_dark_or_evil_dragon_from_trash() {
    let mut r = base().memory(2).start();
    r.inject_trash(0, "DD-LV4");
    r.inject_trash(0, "DD-LV5");
    let stack = r.place_stack(0, &[CARD_ID, "HOST-LV6"]);

    r.game.delete_permanent_with_effects(stack);
    let candidates: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(candidates, vec!["DD-LV4".to_string()]);
    r.choose_prompt_card("DD-LV4", None).unwrap();
    let _ = r.auto_resolve();

    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "DD-LV4"));
    assert_eq!(r.memory(), 2);
}
