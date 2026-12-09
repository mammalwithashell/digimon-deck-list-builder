//! BT15-100 Seventh Lightning — Option, Purple, Cost 7.
//! Traits: Seven Great Demon Lords.
//!
//! Printed text (official Bandai DB — data/card_official.json):
//!   [Trash] [All Turns] When one of your Digimon digivolves into [Leviamon (X
//!   Antibody)], by returning this card to the bottom of the deck, delete 1 of
//!   your opponent's level 4 and 1 of their level 6 Digimon.
//!   [Main] By trashing 1 card in your hand, delete 1 of your opponent's level 4
//!   and 1 of their level 6 Digimon.
//!   [Security] Activate this card's [Main] effect.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, PlaySource};

const CARD_ID: &str = "BT15-100";

const LEVIA_X_YAML: &str = r#"
card: T-LEVIA-X
name: "Leviamon (X Antibody)"
kind: digimon
level: 6
color: [purple]
cost: 13
dp: 13000
traits: [Demon Lord, X Antibody]
alt_paths:
  - kind: digivolve
    from: { level_eq: 5, color_is: purple }
    cost: 5
effects: []
"#;

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.play_cost = 5;
    c.dp = Some(dp);
    c
}

fn setup() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT15-100 YAML compiles")
        .from_dsl_yaml(LEVIA_X_YAML)
        .expect("T-LEVIA-X compiles")
        .add_card(digimon("PURP5", "Dragomon", CardColor::Purple, 5, 7000))
        .add_card(digimon("OPP-LV4", "OppFour", CardColor::Blue, 4, 5000))
        .add_card(digimon("OPP-LV5", "OppFive", CardColor::Blue, 5, 7000))
        .add_card(digimon("OPP-LV6", "OppSix", CardColor::Blue, 6, 11000))
        .add_card(make_test_card("FODDER", "Fodder"))
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);
    r
}

#[test]
fn bt15_100_trash_all_turns_leviamon_x_returns_to_deck_bottom_and_deletes_lv4_and_lv6() {
    // Fires on opponent's turn too ([All Turns]).
    let mut r = setup();
    let host = r.place_on_field(0, "PURP5", Some(0));
    r.place_on_field(1, "OPP-LV4", Some(0));
    r.place_on_field(1, "OPP-LV5", Some(0));
    r.place_on_field(1, "OPP-LV6", Some(0));
    r.inject_trash(0, CARD_ID);
    let evo_idx = r.add_to_hand(0, "T-LEVIA-X");
    r.pass_turn();
    r.game.memory = 10;
    let deck_before = r.deck_size(0);

    assert!(r
        .game
        .digivolve_from_hand(0, evo_idx, host.index as usize, PlaySource::ByEffect));

    assert!(r.pending_is_optional(), "[Trash] trigger is optional");
    r.accept_optional_trigger()
        .expect("accept BT15-100 [Trash] trigger on opponent's turn");

    // Pick opponent Lv.4 Digimon, then opponent Lv.6 Digimon.
    let sel4 = r
        .pending_selection_view()
        .expect("must prompt to delete opponent Lv.4 Digimon");
    assert!(!sel4.is_optional);
    assert_eq!(sel4.valid_action_ids.len(), 1);
    r.execute_action(0, sel4.valid_action_ids[0]).unwrap();

    let sel6 = r
        .pending_selection_view()
        .expect("must prompt to delete opponent Lv.6 Digimon");
    assert!(!sel6.is_optional);
    assert_eq!(sel6.valid_action_ids.len(), 1);
    r.execute_action(0, sel6.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    assert!(r.game.players[0].trash.is_empty());
    assert_eq!(r.deck_size(0), deck_before);
    assert_eq!(
        r.game.players[0]
            .deck
            .first()
            .expect("deck non-empty")
            .card_id(&r.game.card_data),
        CARD_ID,
        "BT15-100 returned to bottom of P0's deck (index 0)"
    );

    // Only OPP-LV5 survives; OPP-LV4 and OPP-LV6 both deleted.
    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-LV5"
    );
}

#[test]
fn bt15_100_main_trashes_hand_to_delete_lv4_and_lv6_partial_and_decline() {
    // Happy path: only Lv.6 present (no Lv.4) -> must still delete Lv.6 ("as many as possible").
    let mut r = setup();
    r.place_on_field(0, "PURP5", Some(0));
    r.place_on_field(1, "OPP-LV5", Some(0));
    r.place_on_field(1, "OPP-LV6", Some(0));
    r.add_to_hand(0, CARD_ID);
    r.add_to_hand(0, "FODDER");

    r.game.decode_action(0, 0);
    r.choose_prompt_card("FODDER", None)
        .expect("trash 1 hand card for [Main] cost");
    let sel6 = r
        .pending_selection_view()
        .expect("with no Lv.4, must still prompt to delete opponent Lv.6");
    assert!(!sel6.is_optional);
    r.execute_action(0, sel6.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), 3, "paid play cost 7");
    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-LV5"
    );

    // Decline path: declining to trash hand card deletes nothing.
    let mut r_dec = setup();
    r_dec.place_on_field(0, "PURP5", Some(0));
    r_dec.place_on_field(1, "OPP-LV4", Some(0));
    r_dec.place_on_field(1, "OPP-LV6", Some(0));
    r_dec.add_to_hand(0, CARD_ID);
    r_dec.add_to_hand(0, "FODDER");

    r_dec.game.decode_action(0, 0);
    let sel = r_dec
        .pending_selection_view()
        .expect("[Main] hand-trash cost prompt");
    assert!(sel.is_optional);
    r_dec.execute_action(0, PASS).expect("decline hand trash");
    r_dec.auto_resolve().unwrap();

    assert_eq!(
        r_dec.battle_area_size(1),
        2,
        "declining hand-trash cost must delete nothing"
    );
    assert_eq!(r_dec.hand_size(0), 1, "FODDER stays in hand");
}

#[test]
fn bt15_100_security_activates_main_effect() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT15-100 loads")
        .add_card(digimon("ATK-LV6", "AttackerSix", CardColor::Red, 6, 11000))
        .add_card(digimon("ATK-LV4", "AttackerFour", CardColor::Red, 4, 5000))
        .add_card(digimon("ATK-LV5", "AttackerFive", CardColor::Red, 5, 7000))
        .add_card(make_test_card("FODDER", "Fodder"))
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .hand(1, &["FODDER"])
        .security(1, &[CARD_ID])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let atk = r.place_on_field(0, "ATK-LV5", Some(0));
    r.place_on_field(0, "ATK-LV4", Some(0));
    r.place_on_field(0, "ATK-LV6", Some(0));

    r.attack_player(atk, 1, false);
    // P1 chooses to trash FODDER, then deletes ATK-LV4 and ATK-LV6.
    r.choose_prompt_card("FODDER", None)
        .expect("defender trashes FODDER for [Security] -> [Main]");
    r.auto_resolve().unwrap();

    assert_eq!(r.security_count(1), 0);
    assert_eq!(r.hand_size(1), 0, "FODDER trashed");
    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "ATK-LV5",
        "[Security] deleted both ATK-LV4 and ATK-LV6; ATK-LV5 survives"
    );
}
