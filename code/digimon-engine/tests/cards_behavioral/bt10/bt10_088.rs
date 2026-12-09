//! BT10-088 Kiriha Aonuma — Tamer, Blue, Cost 4, General/Blue Flare.
//!
//! Printed text (data/card_bundles/BT10-088.md):
//!   [Start of Your Turn] If you have 2 memory or less, set your memory to 3.
//!   [Your Turn] When you would play 1 Digimon with DigiXros requirements, by
//!   suspending this Tamer, you may place cards from under your Tamers as
//!   digivolution cards for a DigiXros.
//!   [Security] Play this card without paying its memory cost.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

fn xros_material(card_id: &str, name: &str, level: u8) -> CardData {
    let mut card = make_test_card_with_level(card_id, name, level);
    card.colors = vec![CardColor::Red];
    card.traits = vec!["Xros Heart".to_string()];
    card
}

#[test]
fn bt10_088_start_of_turn_sets_memory_to_three_when_two_or_less() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT10-088")
        .expect("BT10-088 YAML loads")
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .memory(1)
        .start();
    r.game.enter_main_phase();
    r.place_on_field(0, "BT10-088", Some(0));

    // End P0 turn, set memory so P0 starts with 1 memory after P1 passes.
    r.end_turn(); // P0 -> P1
    r.game.set_memory(-1); // P1 ends turn -> P0 starts with +1 memory <= 2 -> set to 3.
    r.end_turn();
    assert_eq!(r.memory(), 3, "Kiriha sets memory to 3 when <= 2");
}

#[test]
fn bt10_088_suspends_to_allow_under_tamer_digixros_materials() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT10-088")
        .expect("BT10-088 YAML loads")
        .dsl_card("BT10-009")
        .expect("BT10-009 YAML loads")
        .add_card(xros_material("BT10-008", "Shoutmon", 3))
        .add_card(xros_material("BT10-049", "Ballistamon", 4))
        .memory(15)
        .hand(0, &["BT10-009"])
        .deck(0, &["BT10-008", "BT10-049"])
        .start();
    r.game.enter_main_phase();

    let kiriha = r.place_on_field(0, "BT10-088", Some(0));
    r.push_source(kiriha, "BT10-008");
    let ballistamon = r.place_on_field(0, "BT10-049", Some(0));

    let _ = r.play(0, 0);
    let modifier_prompt = r
        .pending_selection()
        .expect("Kiriha must offer optional DigiXros material zone modifier");
    assert!(modifier_prompt.is_optional);
    let accept = modifier_prompt.valid_action_ids[0];
    r.execute_action(0, accept).unwrap();
    assert!(r.game.players[0].battle_area[kiriha.index as usize].is_suspended);

    let under_tamer_action = physical_menu::source_action(&r.game, kiriha, 0);
    r.execute_action(0, under_tamer_action).unwrap();
    let ballistamon_action = physical_menu::battle_top_action(&r.game, ballistamon);
    r.execute_action(0, ballistamon_action).unwrap();

    let x4 = r.game.players[0]
        .battle_area
        .iter()
        .find(|p| p.top_card().card_id(&r.game.card_data) == "BT10-009")
        .expect("Shoutmon X4 played");
    assert!(x4
        .card_sources
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "BT10-008"));
}

#[test]
fn bt10_088_security_plays_itself_without_paying_cost() {
    let mut attacker = make_test_card("ATK", "Attacker");
    attacker.card_kind = CardKind::Digimon;
    attacker.level = Some(4);
    attacker.dp = Some(8000);

    let mut r = DebugRunner::builder()
        .dsl_card("BT10-088")
        .expect("BT10-088 YAML loads")
        .add_card(attacker)
        .security(1, &["BT10-088"])
        .deck(0, &["ATK"; 5])
        .deck(1, &["ATK"; 5])
        .memory(5)
        .start();
    r.game.enter_main_phase();

    let atk = r.place_on_field(0, "ATK", Some(0));
    let _ = r.attack_player(atk, 1, false);
    assert!(r.pending_selection().is_none());
    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "BT10-088"));
}

#[path = "../../support/owned_card_choice.rs"]
mod physical_menu;
