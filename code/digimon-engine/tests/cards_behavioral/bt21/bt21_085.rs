//! BT21-085 Davis Motomiya — Tamer, Blue/Red, Cost 4.
//! Traits: Hero.
//!
//! [Start of Your Main Phase] If your opponent has a Digimon, gain 1 memory.
//! [Main] By suspending this Tamer and trashing the top stacked card of 1 of
//! your [Armor Form] trait Digimon, <Draw 1> and gain 1 memory.
//! [Security] Play this card without paying the cost.

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::{
    EFFECTS_PER_PERMANENT, FIELD_EFFECT_SLOT_FOR_MAIN, FIELD_EFFECT_START,
};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::CardColor;
use digimon_engine::selection::SelectionKind;

fn make_armor_lv4(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.colors = vec![CardColor::Blue];
    c.level = Some(4);
    c.dp = Some(7000);
    c.traits = vec!["Armor Form".to_string()];
    c
}

fn make_plain_lv3(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.colors = vec![CardColor::Blue];
    c.level = Some(3);
    c.dp = Some(2000);
    c
}

#[test]
fn bt21_085_start_of_main_gains_1_memory_only_when_opponent_has_digimon() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-085")
        .expect("BT21-085 registered")
        .add_card(make_plain_lv3("OPP-DIGI"))
        .deck(0, &["OPP-DIGI", "OPP-DIGI", "OPP-DIGI"])
        .deck(1, &["OPP-DIGI", "OPP-DIGI", "OPP-DIGI"])
        .memory(3)
        .start();

    r.place_on_field(0, "BT21-085", Some(0));

    // Without opponent Digimon: starting P0's main phase at 3 memory stays 3.
    r.end_turn(); // P1's turn
    r.game.set_memory(-3);
    r.end_turn(); // Back to P0's turn at memory 3
    assert_eq!(r.memory(), 3, "no bonus without opponent Digimon");

    // With opponent Digimon: +1 memory (3 -> 4).
    r.place_on_field(1, "OPP-DIGI", Some(0));
    r.end_turn(); // P1's turn
    r.game.set_memory(-3);
    r.end_turn(); // Back to P0's turn at memory 3 -> +1 = 4
    assert_eq!(r.memory(), 4, "gained 1 memory with opponent Digimon");
}

#[test]
fn bt21_085_main_suspends_trashes_top_stacked_card_of_armor_form_draws_1_and_gains_1_memory() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-085")
        .expect("BT21-085 registered")
        .add_card(make_armor_lv4("MAGNA"))
        .add_card(make_armor_lv4("BARE-ARMOR"))
        .add_card(make_plain_lv3("VEEMON"))
        .deck(0, &["VEEMON", "VEEMON", "VEEMON"])
        .memory(2)
        .start();

    let davis = r.place_on_field(0, "BT21-085", Some(0));
    let _stacked_armor = r.place_stack(0, &["VEEMON", "MAGNA"]);
    let _bare_armor = r.place_on_field(0, "BARE-ARMOR", Some(0));

    let main_act = FIELD_EFFECT_START
        + (davis.index as u16) * EFFECTS_PER_PERMANENT
        + FIELD_EFFECT_SLOT_FOR_MAIN;
    assert_eq!(build_action_mask(&r.game, 0)[main_act as usize], 1.0);

    let hand_before = r.hand_size(0);
    r.game.decode_action(main_act, 0);

    // Only stacked MAGNA (has >= 1 digivolution card) is offered; bare Armor Form excluded.
    r.assert_prompt(SelectionKind::OwnField, false, 0);
    let offered: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(offered, vec!["MAGNA".to_string()]);

    r.choose_prompt_card("MAGNA", None).unwrap();
    let _ = r.auto_resolve();

    assert!(r.game.players[0].battle_area[davis.index as usize].is_suspended);
    assert_eq!(r.trash_size(0), 1, "top stacked card (MAGNA) trashed");
    assert_eq!(
        r.game.players[0].battle_area[1]
            .top_card()
            .card_id(&r.game.card_data),
        "VEEMON",
        "VEEMON exposed as new top card"
    );
    assert_eq!(r.hand_size(0), hand_before + 1, "drew 1");
    assert_eq!(r.memory(), 3, "gained 1 memory");
}

#[test]
fn bt21_085_security_plays_self_without_paying_cost() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-085")
        .expect("BT21-085 registered")
        .add_card(make_plain_lv3("ATTACKER"))
        .security(0, &["BT21-085"])
        .deck(0, &["ATTACKER", "ATTACKER"])
        .deck(1, &["ATTACKER", "ATTACKER"])
        .memory(3)
        .start();

    r.end_turn();
    let attacker = r.place_on_field(1, "ATTACKER", Some(0));
    r.attack_player(attacker, 0, false);
    let _ = r.auto_resolve();

    assert_eq!(r.security_count(0), 0);
    assert_eq!(r.battle_area_size(0), 1, "Davis Motomiya played from security");
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "BT21-085"
    );
}
