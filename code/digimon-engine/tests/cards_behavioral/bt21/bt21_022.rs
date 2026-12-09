//! BT21-022 Canoweissmon — Digimon, Lv.5, Red, Cost 7, DP 7000.
//! Traits: Sky Dragon.
//!
//! [Digivolve] Lv.4 w/[Gammamon] in text: Cost 3
//! [On Play] [When Digivolving] By placing 1 Digimon card with [Gammamon] in
//! its text from your hand as this Digimon's bottom digivolution card, delete
//! 1 of your opponent's Digimon with 7000 DP or less.
//! Inherited: [All Turns] [Once Per Turn] When this Digimon with [Gammamon] in
//! its text would leave the battle area by your opponent's effects, by trashing
//! 3 Digimon cards from its digivolution cards, it doesn't leave.

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::{encode_digivolve, PASS, REPLACEMENT_ACCEPT};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::CardColor;
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::SelectionKind;

fn make_gammamon_digimon(id: &str, level: u8, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.effect_text = "If this Digimon has [Gammamon] in its text.".to_string();
    c
}

fn make_plain_digimon(id: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.colors = vec![CardColor::Blue];
    c.level = Some(level);
    c.dp = Some(dp);
    c
}

#[test]
fn bt21_022_alt_digivolves_onto_any_color_lv4_with_gammamon_text_for_cost_3() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-022")
        .expect("BT21-022 registered")
        .add_card(make_gammamon_digimon("PURPLE-LV4", 4, CardColor::Purple, 5000))
        .add_card(make_plain_digimon("PLAIN-LV4", 4, 5000))
        .hand(0, &["BT21-022"])
        .deck(0, &["PLAIN-LV4", "PLAIN-LV4"])
        .memory(5)
        .start();

    let ok_base = r.place_on_field(0, "PURPLE-LV4", Some(0));
    let bad_base = r.place_on_field(0, "PLAIN-LV4", Some(0));
    let mask = build_action_mask(&r.game, 0);
    assert_eq!(mask[encode_digivolve(0, ok_base.index as u16) as usize], 1.0);
    assert_eq!(mask[encode_digivolve(0, bad_base.index as u16) as usize], 0.0);

    r.game.decode_action(encode_digivolve(0, ok_base.index as u16), 0);
    assert_eq!(r.memory(), 2, "alt digivolve costs 3");
}

#[test]
fn bt21_022_on_play_places_gammamon_text_card_under_self_and_deletes_7000_dp_or_less() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-022")
        .expect("BT21-022 registered")
        .add_card(make_gammamon_digimon("GAMMA-HAND", 3, CardColor::Red, 2000))
        .add_card(make_plain_digimon("OPP-7K", 4, 7000))
        .add_card(make_plain_digimon("OPP-8K", 5, 8000))
        .hand(0, &["BT21-022", "GAMMA-HAND"])
        .memory(10)
        .start();

    r.place_on_field(1, "OPP-7K", Some(0));
    r.place_on_field(1, "OPP-8K", Some(0));

    r.play(0, 0).expect("play BT21-022");
    r.assert_prompt(SelectionKind::Hand, true, 0);
    r.choose_prompt_card("GAMMA-HAND", None).unwrap();

    // Only OPP-7K (<= 7000 DP) should be offered for deletion.
    r.assert_prompt(SelectionKind::OppField, false, 0);
    let targets: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(targets, vec!["OPP-7K".to_string()]);

    r.choose_prompt_card("OPP-7K", None).unwrap();
    let _ = r.auto_resolve();

    assert_eq!(r.battle_area_size(1), 1, "OPP-7K deleted, OPP-8K survives");
    assert_eq!(
        r.game.players[0].battle_area[0].card_sources.len(),
        2,
        "GAMMA-HAND placed as bottom digivolution card"
    );
    assert_eq!(
        r.game.players[0].battle_area[0].card_sources[0].card_id(&r.game.card_data),
        "GAMMA-HAND"
    );
}

#[test]
fn bt21_022_on_play_declining_cost_does_not_delete() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-022")
        .expect("BT21-022 registered")
        .add_card(make_gammamon_digimon("GAMMA-HAND", 3, CardColor::Red, 2000))
        .add_card(make_plain_digimon("OPP-7K", 4, 7000))
        .hand(0, &["BT21-022", "GAMMA-HAND"])
        .memory(10)
        .start();

    r.place_on_field(1, "OPP-7K", Some(0));
    r.play(0, 0).expect("play BT21-022");
    r.assert_prompt(SelectionKind::Hand, true, 0);
    r.decline_prompt().unwrap();
    let _ = r.auto_resolve();

    assert_eq!(r.battle_area_size(1), 1, "declining placement leaves opponent Digimon untouched");
}

#[test]
fn bt21_022_inherited_prevents_opponent_effect_leave_by_trashing_3_digimon_sources() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-022")
        .expect("BT21-022 registered")
        .add_card(make_gammamon_digimon("SIRIUS", 6, CardColor::Red, 12000))
        .add_card(make_plain_digimon("SRC1", 3, 2000))
        .add_card(make_plain_digimon("SRC2", 4, 4000))
        .memory(5)
        .start();

    // Stack has 3 Digimon sources under SIRIUS: SRC1, SRC2, BT21-022.
    let carrier = r.place_stack(0, &["SRC1", "SRC2", "BT21-022", "SIRIUS"]);
    r.game.set_effect_source_player_for_test(Some(1));
    r.game
        .delete_permanent_with_cause(carrier, ReplacementCause::OpponentEffect);
    r.game.set_effect_source_player_for_test(None);

    r.assert_prompt(SelectionKind::Replacement, true, 0);
    r.execute_action(0, REPLACEMENT_ACCEPT).unwrap();

    // Pick 3 Digimon digivolution cards to trash.
    for _ in 0..3 {
        let view = r.pending_selection_view().expect("source pick pending");
        let pick = view
            .valid_action_ids
            .into_iter()
            .find(|&a| a != PASS)
            .expect("source candidate");
        r.execute_action(0, pick).unwrap();
    }
    let _ = r.auto_resolve();

    assert_eq!(r.battle_area_size(0), 1, "SIRIUS stayed on the battle area");
    assert_eq!(r.trash_size(0), 3, "3 Digimon digivolution cards trashed");
    assert_eq!(
        r.game.players[0].battle_area[0].card_sources.len(),
        1,
        "only SIRIUS remains in the stack"
    );
}

#[test]
fn bt21_022_inherited_does_not_fire_on_battle_or_without_gammamon_text_or_fewer_than_3_sources() {
    // 1. Battle deletion must not trigger.
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-022")
        .expect("BT21-022 registered")
        .add_card(make_gammamon_digimon("SIRIUS", 6, CardColor::Red, 12000))
        .add_card(make_plain_digimon("SRC1", 3, 2000))
        .add_card(make_plain_digimon("SRC2", 4, 4000))
        .memory(5)
        .start();
    let carrier = r.place_stack(0, &["SRC1", "SRC2", "BT21-022", "SIRIUS"]);
    r.game
        .delete_permanent_with_cause(carrier, ReplacementCause::Battle);
    assert!(r.pending_selection().is_none(), "battle deletion must not offer replacement");
    assert_eq!(r.battle_area_size(0), 0);

    // 2. Non-Gammamon-text top card must not trigger.
    let mut r2 = DebugRunner::builder()
        .dsl_card("BT21-022")
        .expect("BT21-022 registered")
        .add_card(make_plain_digimon("PLAIN-LV6", 6, 12000))
        .add_card(make_plain_digimon("SRC1", 3, 2000))
        .add_card(make_plain_digimon("SRC2", 4, 4000))
        .memory(5)
        .start();
    let plain_carrier = r2.place_stack(0, &["SRC1", "SRC2", "BT21-022", "PLAIN-LV6"]);
    r2.game
        .delete_permanent_with_cause(plain_carrier, ReplacementCause::OpponentEffect);
    assert!(r2.pending_selection().is_none(), "carrier without [Gammamon] text cannot trigger");
    assert_eq!(r2.battle_area_size(0), 0);
}
