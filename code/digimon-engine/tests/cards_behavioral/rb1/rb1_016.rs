//! RB1-016 Amphimon — Digimon, Lv.6, Blue, DP 12000, Cost 12.
//!
//! Printed:
//!   [When Digivolving] [When Attacking] You may trash up to 2 blue cards in
//!   your hand. For each one, trash any 1 card under your opponent's Digimon or
//!   Tamers. Then, you may return 1 of your opponent's Digimon with no
//!   digivolution cards to the bottom of the deck.
//!   [All Turns] [Once Per Turn] When one of your blue Digimon would be
//!   deleted, by returning 3 cards with [Jellymon] in their texts from your
//!   trash to the bottom of your deck in any order, prevent its deletion.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "RB1-016";

fn digimon(id: &str, name: &str, color: CardColor, lv: u8, text: &str) -> CardData {
    let mut c = make_test_card_with_level(id, name, lv);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.dp = Some(5000);
    c.effect_text = text.to_string();
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("RB1-016 compiles")
        .add_card(digimon("BLUE5", "Thetismon", CardColor::Blue, 5, "[Jellymon]"))
        .add_card(digimon("BLUE-ALLY", "Jellymon", CardColor::Blue, 3, "[Jellymon]"))
        .add_card(digimon("BLUE-H1", "Blue A", CardColor::Blue, 3, "[Jellymon]"))
        .add_card(digimon("BLUE-H2", "Blue B", CardColor::Blue, 3, "[Jellymon]"))
        .add_card(digimon("RED-H", "Red Card", CardColor::Red, 3, ""))
        .add_card(digimon("OPP-SRC", "Opp Src", CardColor::Red, 3, ""))
        .add_card(digimon("OPP-DIGI", "Opp Digi", CardColor::Red, 4, ""))
        .deck(0, &["RED-H"; 6])
        .deck(1, &["RED-H"; 6])
        .memory(10)
}

#[test]
fn rb1_016_wd_trashes_blue_hand_strips_source_and_bottom_decks_sourceless_digimon() {
    let mut r = base().hand(0, &[ID, "BLUE-H1"]).start();
    r.skip_mulligan();
    let host = r.place_on_field(0, "BLUE5", Some(0));
    r.place_stack(1, &["OPP-SRC", "OPP-DIGI"]);
    let opp_deck_before = r.deck_size(1);

    r.game.decode_action(encode_digivolve(0, host.index as u16), 0);
    r.choose_prompt_card("BLUE-H1", None).unwrap();
    // Mandatory source strip after trashing 1 blue card.
    r.choose_prompt_card("OPP-DIGI", None).unwrap();
    r.choose_prompt_card("OPP-SRC", None).unwrap();
    // Optional bottom-deck of opponent's now sourceless Digimon.
    r.choose_prompt_card("OPP-DIGI", None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 0);
    assert_eq!(r.deck_size(1), opp_deck_before + 1);
}

#[test]
fn rb1_016_all_turns_opt_prevents_own_blue_digimon_deletion_by_returning_3_jellymon_text() {
    let mut r = base().start();
    r.skip_mulligan();
    r.place_on_field(0, ID, Some(0));
    let ally = r.place_on_field(0, "BLUE-ALLY", Some(0));
    r.inject_trash(0, "BLUE5");
    r.inject_trash(0, "BLUE-H1");
    r.inject_trash(0, "BLUE-H2");
    let deck_before = r.deck_size(0);

    r.game.delete_permanent_with_effects(ally);
    assert!(r.pending_is_optional(), "replacement prevention offered");
    r.accept_optional_trigger().unwrap();
    r.choose_prompt_card("BLUE5", None).unwrap();
    r.choose_prompt_card("BLUE-H1", None).unwrap();
    r.choose_prompt_card("BLUE-H2", None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(0), 2, "blue ally survived deletion");
    assert_eq!(r.trash_size(0), 0);
    assert_eq!(r.deck_size(0), deck_before + 3);
}
