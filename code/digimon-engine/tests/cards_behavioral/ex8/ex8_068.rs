//! EX8-068 Deep Savers — Option, Blue, use cost 2. Traits: [DS].
//!
//! # Card text (official Bandai DB — data/card_bundles/EX8-068.md)
//! While you have no face-up security cards, you may ignore this card's color
//!   requirements.
//! [Security] [All Turns] While you have 1 or more memory, none of your [DS]
//!   trait Digimon can be deleted in battle.
//! [Main] Add your bottom security card to the hand. Then, place this card face
//!   up as the bottom security card.
//! Security Effect:
//! [Security] You may play 1 level 5 or lower Digimon card with the [DS] trait
//!   from your hand without paying the cost.

#![allow(dead_code)]

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::card_source::CardSource;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, ModifierType};
use digimon_engine::selection::OptionPlayResult;

const CARD_ID: &str = "EX8-068";

fn ds(id: &str, level: u8, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(1000 * level as i32);
    c.play_cost = u16::from(level);
    c.colors = vec![color];
    c.traits = vec!["DS".to_string()];
    c
}

fn plain(id: &str, level: u8, color: CardColor) -> CardData {
    let mut c = ds(id, level, color);
    c.traits = vec!["Other".to_string()];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX8-068 YAML loads")
        .add_card(make_test_card("FILL", "Filler"))
        .add_card(ds("DS-LV4", 4, CardColor::Blue))
        .add_card(ds("DS-LV5", 5, CardColor::Blue))
        .add_card(ds("DS-LV6", 6, CardColor::Blue))
        .add_card(plain("PLAIN-LV4", 4, CardColor::Blue))
        .add_card(plain("RED-LV4", 4, CardColor::Red))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
}

fn seat_in_security(r: &mut DebugRunner, face_up: bool) {
    let idx = r.game.card_data.iter().position(|c| c.card_id == CARD_ID).unwrap();
    let next = r.game.next_card_index();
    let card = CardSource::new(idx, 0, next);
    let ci = card.card_index;
    r.game.players[0].security.push(card);
    if face_up {
        r.game.players[0].face_up_security.insert(ci);
    }
    r.game.tick_declarative_effects();
}

#[test]
fn ex8_068_color_bypass_when_no_face_up_security_and_main_replaces_bottom_security() {
    let mut r = builder().security(0, &["FILL", "DS-LV4"]).start();
    r.place_on_field(0, "RED-LV4", Some(0)); // no blue on field
    let bottom_ci = r.game.players[0].security[0].card_index;
    let hand_idx = r.add_to_hand(0, CARD_ID);
    let res = r.game.play_option_from_hand(0, hand_idx);
    assert_ne!(res, OptionPlayResult::Invalid, "no face-up security ignores color requirement");

    let sec = &r.game.players[0].security;
    assert_eq!(sec.len(), 2);
    assert_eq!(sec[0].card_id(&r.game.card_data), CARD_ID);
    assert!(r.game.players[0].face_up_security.contains(&sec[0].card_index));
    assert!(r.game.players[0].hand.iter().any(|c| c.card_index == bottom_ci));

    // With a face-up security card now present, a second copy cannot bypass color.
    let second_idx = r.add_to_hand(0, CARD_ID);
    let res2 = r.game.play_option_from_hand(0, second_idx);
    assert_eq!(res2, OptionPlayResult::Invalid, "face-up security closes color bypass");
}

#[test]
fn ex8_068_face_up_in_security_protects_ds_digimon_from_battle_deletion_at_1_plus_memory() {
    let mut r = builder().memory(1).start();
    let ds_mon = r.place_on_field(0, "DS-LV4", Some(0));
    let plain_mon = r.place_on_field(0, "PLAIN-LV4", Some(0));
    let opp_ds = r.place_on_field(1, "DS-LV4", Some(0));
    seat_in_security(&mut r, true);

    assert!(r.modifiers().has(ds_mon, ModifierType::CannotBeDestroyedByBattle));
    assert!(!r.modifiers().has(plain_mon, ModifierType::CannotBeDestroyedByBattle));
    assert!(!r.modifiers().has(opp_ds, ModifierType::CannotBeDestroyedByBattle));

    // At 0 memory: protection turns off.
    r.game.set_memory(0);
    r.game.tick_declarative_effects();
    assert!(!r.modifiers().has(ds_mon, ModifierType::CannotBeDestroyedByBattle));
}

#[test]
fn ex8_068_face_down_in_security_does_not_grant_battle_protection() {
    let mut r = builder().memory(3).start();
    let ds_mon = r.place_on_field(0, "DS-LV4", Some(0));
    seat_in_security(&mut r, false);
    assert!(!r.modifiers().has(ds_mon, ModifierType::CannotBeDestroyedByBattle));
}

#[test]
fn ex8_068_security_effect_plays_lv5_or_lower_ds_digimon_from_hand_free() {
    let mut r = builder().start();
    r.add_to_hand(0, "DS-LV5");
    r.add_to_hand(0, "DS-LV6");
    r.add_to_hand(0, "PLAIN-LV4");
    seat_in_security(&mut r, false);
    let atk = r.place_on_field(1, "PLAIN-LV4", Some(0));
    r.set_first_player(1);
    let mem = r.memory();
    r.attack_player(atk, 0, false);

    let view = r.pending_selection_view().expect("optional security play prompt");
    assert!(view.is_optional);
    let candidates = r.prompt_card_candidates();
    assert_eq!(candidates.len(), 1, "only DS-LV5 qualifies: {candidates:?}");
    assert_eq!(candidates[0].1, "DS-LV5");

    r.choose_prompt_card("DS-LV5", None).unwrap();
    let _ = r.auto_resolve();
    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(r.memory(), mem, "free play");

    // Verify optional decline works too.
    let mut r2 = builder().start();
    r2.add_to_hand(0, "DS-LV4");
    seat_in_security(&mut r2, false);
    let atk2 = r2.place_on_field(1, "PLAIN-LV4", Some(0));
    r2.set_first_player(1);
    r2.attack_player(atk2, 0, false);
    r2.execute_action(0, PASS).unwrap();
    let _ = r2.auto_resolve();
    assert_eq!(r2.battle_area_size(0), 0);
}
