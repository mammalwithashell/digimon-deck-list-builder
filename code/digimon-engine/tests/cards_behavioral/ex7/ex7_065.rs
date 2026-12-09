//! EX7-065 Yuuki — Tamer, Purple, Cost 3, LIBERATOR.
//!
//! Printed text (data/card_bundles/EX7-065.md):
//!   [Start of Your Main Phase] If your opponent has a Digimon, gain 1 memory.
//!   [Main] If you have 4 or fewer cards in your hand, by suspending this
//!   Tamer, 1 of your Digimon may digivolve into a Digimon card with the
//!   [Dark Dragon] or [Evil Dragon] trait in the trash.
//!   [Security] Play this card without paying the cost.

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::{
    EFFECTS_PER_PERMANENT, FIELD_EFFECT_SLOT_FOR_MAIN, FIELD_EFFECT_START,
};
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::selection::SelectionKind;

fn purple_mon(id: &str, name: &str, level: u8, traits: &[&str], evo_cost: u16) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(level);
    c.dp = Some(4000);
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    if level >= 4 {
        c.evo_costs = vec![EvoCost {
            card_color: 6, // Purple
            level: level - 1,
            memory_cost: evo_cost,
        }];
    }
    c
}

#[test]
fn ex7_065_main_suspends_and_digivolves_from_trash_when_hand_four_or_fewer() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX7-065")
        .expect("EX7-065 YAML loads")
        .add_card(purple_mon("LV3", "Impmon", 3, &["Evil"], 0))
        .add_card(purple_mon("DARK4", "Punkmon", 4, &["Dark Dragon"], 3))
        .add_card(purple_mon("BEAST4", "BeastMon", 4, &["Beast"], 2))
        .hand(0, &["LV3", "LV3", "LV3", "LV3"]) // exactly 4 cards in hand
        .deck(0, &["LV3"; 5])
        .deck(1, &["LV3"; 5])
        .memory(6)
        .start();
    r.game.enter_main_phase();

    let yuuki = r.place_on_field(0, "EX7-065", Some(0));
    let base = r.place_on_field(0, "LV3", Some(0));
    r.inject_trash(0, "DARK4");
    r.inject_trash(0, "BEAST4");

    let main_act =
        FIELD_EFFECT_START + (yuuki.index as u16) * EFFECTS_PER_PERMANENT + FIELD_EFFECT_SLOT_FOR_MAIN;
    assert_eq!(build_action_mask(&r.game, 0)[main_act as usize], 1.0);
    r.game.decode_action(main_act, 0);

    assert!(r.game.players[0].battle_area[yuuki.index as usize].is_suspended);
    r.assert_prompt(SelectionKind::OwnField, true, 0);
    r.choose_prompt_card("LV3", None).unwrap();
    r.assert_prompt(SelectionKind::Trash, true, 0);
    let ids: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(ids, vec!["DARK4"], "only [Dark Dragon]/[Evil Dragon] offered");
    r.choose_prompt_card("DARK4", None).unwrap();
    assert!(r.pending_selection().is_none());

    assert_eq!(r.memory(), 3, "paid printed digivolution cost 3");
    assert_eq!(
        r.game.players[0].battle_area[base.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "DARK4"
    );
}

#[test]
fn ex7_065_main_unavailable_with_five_cards_in_hand_and_security_plays_self() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX7-065")
        .expect("EX7-065 YAML loads")
        .add_card(purple_mon("LV3", "Impmon", 3, &["Evil"], 0))
        .add_card(purple_mon("DARK4", "Punkmon", 4, &["Dark Dragon"], 3))
        .hand(0, &["LV3"; 5]) // 5 cards in hand -> blocked
        .security(1, &["EX7-065"])
        .deck(0, &["LV3"; 5])
        .deck(1, &["LV3"; 5])
        .memory(6)
        .start();
    r.game.enter_main_phase();

    let yuuki = r.place_on_field(0, "EX7-065", Some(0));
    let atk = r.place_on_field(0, "LV3", Some(0));
    r.inject_trash(0, "DARK4");

    let main_act =
        FIELD_EFFECT_START + (yuuki.index as u16) * EFFECTS_PER_PERMANENT + FIELD_EFFECT_SLOT_FOR_MAIN;
    assert_eq!(
        build_action_mask(&r.game, 0)[main_act as usize],
        0.0,
        "5 cards in hand blocks Yuuki's [Main]"
    );

    // Security plays Yuuki free.
    let _ = r.attack_player(atk, 1, false);
    assert!(r.pending_selection().is_none());
    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "EX7-065"));
}
