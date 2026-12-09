//! BT21-012 Flamemon — Digimon, Lv.3, Red, Cost 3, DP 1000.
//! Form: Hybrid. Traits: Wizard. Attribute: Variable.
//!
//! [Main] By suspending this Digimon, you may play 1 red Tamer card with
//! inherited effects from your hand without paying the cost. If you did, place
//! this Digimon under the played Tamer.
//! Inherited: [Your Turn] This Digimon gets +2000 DP.

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::{
    EFFECTS_PER_PERMANENT, FIELD_EFFECT_SLOT_FOR_MAIN, FIELD_EFFECT_START,
};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::selection::SelectionKind;

fn make_red_tamer_with_ess(id: &str) -> CardData {
    let mut c = make_test_card(id, "Takuya Kanbara");
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Red];
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c.inherited_text = "[Your Turn] This Digimon gets +2000 DP.".to_string();
    c
}

fn make_red_tamer_no_ess(id: &str) -> CardData {
    let mut c = make_test_card(id, "Plain Red Tamer");
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Red];
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c
}

fn make_blue_tamer_with_ess(id: &str) -> CardData {
    let mut c = make_test_card(id, "Blue ESS Tamer");
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Blue];
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c.inherited_text = "[Your Turn] This Digimon gets +2000 DP.".to_string();
    c
}

fn make_lv4(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.level = Some(4);
    c.dp = Some(5000);
    c
}

#[test]
fn bt21_012_main_suspends_plays_red_ess_tamer_and_tucks_flamemon_under_it() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-012")
        .expect("BT21-012 registered")
        .add_card(make_red_tamer_with_ess("TAKUYA"))
        .add_card(make_red_tamer_no_ess("PLAIN-RED"))
        .add_card(make_blue_tamer_with_ess("BLUE-ESS"))
        .hand(0, &["TAKUYA", "PLAIN-RED", "BLUE-ESS"])
        .memory(3)
        .start();

    let flamemon = r.place_on_field(0, "BT21-012", Some(0));
    let main_act = FIELD_EFFECT_START
        + (flamemon.index as u16) * EFFECTS_PER_PERMANENT
        + FIELD_EFFECT_SLOT_FOR_MAIN;
    assert_eq!(build_action_mask(&r.game, 0)[main_act as usize], 1.0);

    r.game.decode_action(main_act, 0);
    r.assert_prompt(SelectionKind::Hand, true, 0);

    // Only TAKUYA (red Tamer with inherited effects) should be offered.
    let offered: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(offered, vec!["TAKUYA".to_string()]);

    r.choose_prompt_card("TAKUYA", None).unwrap();
    let _ = r.auto_resolve();

    // Flamemon moved under TAKUYA, leaving 1 permanent (TAKUYA) with BT21-012 underneath.
    assert_eq!(r.memory(), 3, "played without paying cost");
    assert_eq!(r.battle_area_size(0), 1, "Flamemon tucked under played Tamer");
    let perm = &r.game.players[0].battle_area[0];
    assert_eq!(perm.top_card().card_id(&r.game.card_data), "TAKUYA");
    assert_eq!(perm.card_sources.len(), 2, "Flamemon sits under TAKUYA");
    assert_eq!(
        perm.card_sources[0].card_id(&r.game.card_data),
        "BT21-012",
        "BT21-012 is the bottom source under TAKUYA"
    );
}

#[test]
fn bt21_012_main_declining_play_keeps_flamemon_suspended_on_field() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-012")
        .expect("BT21-012 registered")
        .add_card(make_red_tamer_with_ess("TAKUYA"))
        .hand(0, &["TAKUYA"])
        .memory(3)
        .start();

    let flamemon = r.place_on_field(0, "BT21-012", Some(0));
    let main_act = FIELD_EFFECT_START
        + (flamemon.index as u16) * EFFECTS_PER_PERMANENT
        + FIELD_EFFECT_SLOT_FOR_MAIN;

    r.game.decode_action(main_act, 0);
    r.assert_prompt(SelectionKind::Hand, true, 0);
    r.decline_prompt().unwrap();
    let _ = r.auto_resolve();

    assert_eq!(r.battle_area_size(0), 1);
    assert!(r.game.players[0].battle_area[0].is_suspended);
    assert_eq!(r.hand_size(0), 1, "Tamer remained in hand");

    // Already suspended -> cannot activate Main again.
    assert_eq!(build_action_mask(&r.game, 0)[main_act as usize], 0.0);
}

#[test]
fn bt21_012_inherited_grants_2000_dp_on_your_turn_only() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-012")
        .expect("BT21-012 registered")
        .add_card(make_lv4("HOST"))
        .deck(0, &["HOST", "HOST"])
        .deck(1, &["HOST", "HOST"])
        .memory(5)
        .start();

    let host = r.place_stack(0, &["BT21-012", "HOST"]);
    assert_eq!(r.effective_dp(host), Some(7000));
    r.end_turn();
    assert_eq!(r.effective_dp(host), Some(5000));
}
