//! EX5-069 Biting Crush — Option, Purple, Cost 8.
//!
//! Printed text (official Bandai DB):
//!   [Main] By trashing 1 card in your hand, delete 1 of your opponent's level 6
//!     or lower Digimon. If this effect trashed a card with the [Seven Great
//!     Demon Lords] trait, place this card in the battle area.
//!   [All Turns] When an effect plays an opponent's Digimon, <Delay>.
//!     ・You may play 1 [Leviamon] from your trash without paying the cost.
//!   [Security] Activate this card's [Main] effect.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};
use digimon_engine::permanent::OptionState;
use digimon_engine::selection::OptionPlayResult;

const ID: &str = "EX5-069";

fn make_mon(id: &str, name: &str, level: u8, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(i32::from(level) * 1500);
    c.colors = vec![color];
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn ex5_069_main_trashing_sgdl_deletes_lv6_or_lower_and_places_in_battle_area_for_delay() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX5-069 YAML loads")
        .add_card(make_mon("PURP-HOST", "Impmon", 3, CardColor::Purple, &["Evil"]))
        .add_card(make_mon(
            "SGDL-LEVI",
            "Leviamon",
            6,
            CardColor::Purple,
            &["Demon Lord", "Seven Great Demon Lords"],
        ))
        .add_card(make_mon("OPP-LV6", "OppLv6", 6, CardColor::Red, &[]))
        .add_card(make_mon("OPP-LV7", "OppLv7", 7, CardColor::Red, &[]))
        .add_card(make_mon("OPP-PLAYED", "OppPlayed", 4, CardColor::Red, &[]))
        .hand(0, &[ID, "SGDL-LEVI"])
        .deck(0, &["PURP-HOST"; 8])
        .deck(1, &["OPP-PLAYED"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    r.place_on_field(0, "PURP-HOST", Some(0));
    r.place_on_field(1, "OPP-LV6", Some(0));
    r.place_on_field(1, "OPP-LV7", Some(0));

    let res = r.game.play_option_from_hand(0, 0);
    assert!(!matches!(res, OptionPlayResult::Invalid));

    // Trash SGDL-LEVI from hand.
    r.choose_prompt_card("SGDL-LEVI", None)
        .expect("trash SGDL card from hand");

    // Only OPP-LV6 is eligible (OPP-LV7 excluded).
    let view = r.pending_selection_view().expect("delete Lv6- prompt");
    assert_eq!(view.valid_action_ids.len(), 1);
    let pick = *view.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick).expect("delete OPP-LV6");

    assert_eq!(r.battle_area_size(1), 1, "OPP-LV6 deleted, OPP-LV7 remains");
    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == ID
                && matches!(p.option_state, OptionState::Delayed { .. })),
        "trashing a [Seven Great Demon Lords] card must place EX5-069 in battle area as Delay"
    );

    // Advance to next turn so <Delay> is eligible (cannot activate on placing turn).
    r.end_turn(); // P1's turn

    // Opponent plays a Digimon by EFFECT -> <Delay> triggers and may play Leviamon from trash.
    let opp_new = r.place_on_field(1, "OPP-PLAYED", Some(r.turn_count()));
    r.fire_play_event_triggers(1, opp_new.index as usize, true, false);

    r.accept_optional_trigger().expect("accept <Delay>");
    r.choose_prompt_card("SGDL-LEVI", None)
        .expect("play Leviamon from trash");

    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "SGDL-LEVI"),
        "Leviamon must be played from trash via <Delay>"
    );
    assert!(
        !r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == ID),
        "EX5-069 must be trashed when <Delay> activates"
    );
}

#[test]
fn ex5_069_main_trashing_non_sgdl_deletes_target_and_trashes_option() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX5-069 YAML loads")
        .add_card(make_mon("PURP-HOST", "Impmon", 3, CardColor::Purple, &["Evil"]))
        .add_card(make_mon("OPP-LV5", "OppLv5", 5, CardColor::Red, &[]))
        .hand(0, &[ID, "PURP-HOST"])
        .deck(0, &["PURP-HOST"; 6])
        .deck(1, &["OPP-LV5"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    r.place_on_field(0, "PURP-HOST", Some(0));
    r.place_on_field(1, "OPP-LV5", Some(0));

    let res = r.game.play_option_from_hand(0, 0);
    assert!(!matches!(res, OptionPlayResult::Invalid));

    r.choose_prompt_card("PURP-HOST", None)
        .expect("trash non-SGDL card");
    let view = r.pending_selection_view().expect("delete Lv6- prompt");
    let pick = *view.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick).expect("delete OPP-LV5");

    assert_eq!(r.battle_area_size(1), 0);
    assert!(
        !r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == ID),
        "non-SGDL trash must NOT place EX5-069 in battle area"
    );
    assert!(
        r.game.players[0]
            .trash
            .iter()
            .any(|c| c.card_id(&r.game.card_data) == ID),
        "EX5-069 must go to trash when non-SGDL card was trashed"
    );
}
