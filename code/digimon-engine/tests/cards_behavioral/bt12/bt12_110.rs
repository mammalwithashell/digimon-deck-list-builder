//! BT12-110 Seventh Full Cluster — Option, Purple, Cost 7.
//! Traits: Seven Great Demon Lords.
//!
//! Printed text (official Bandai DB — data/card_official.json):
//!   [Trash][Your Turn] When one of your Digimon digivolves into [Beelzemon (X
//!   Antibody)], by returning this card to the bottom of your deck, delete 1 of
//!   your opponent's Digimon with the lowest level.
//!   [Main] Delete 1 of your opponent's Digimon with the lowest level.
//!   [Security] Activate this card's [Main] effect.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, PlaySource};

const CARD_ID: &str = "BT12-110";

const BEELZE_X_YAML: &str = r#"
card: T-BEELZE-X
name: "Beelzemon (X Antibody)"
kind: digimon
level: 6
color: [purple]
cost: 12
dp: 12000
traits: [Demon Lord, X Antibody]
alt_paths:
  - kind: digivolve
    from: { level_eq: 5, color_is: purple }
    cost: 4
effects: []
"#;

const OTHER_EVO_YAML: &str = r#"
card: T-BEELZE
name: "Beelzemon"
kind: digimon
level: 6
color: [purple]
cost: 12
dp: 11000
traits: [Demon Lord]
alt_paths:
  - kind: digivolve
    from: { level_eq: 5, color_is: purple }
    cost: 4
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
        .expect("BT12-110 YAML compiles")
        .from_dsl_yaml(BEELZE_X_YAML)
        .expect("T-BEELZE-X compiles")
        .from_dsl_yaml(OTHER_EVO_YAML)
        .expect("T-BEELZE compiles")
        .add_card(digimon("PURP5", "Baalmon", CardColor::Purple, 5, 7000))
        .add_card(digimon("OPP-LV3", "OppLow", CardColor::Blue, 3, 3000))
        .add_card(digimon("OPP-LV5", "OppHigh", CardColor::Blue, 5, 8000))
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
fn bt12_110_trash_your_turn_beelzemon_x_returns_to_deck_bottom_and_deletes_lowest_level() {
    let mut r = setup();
    let host = r.place_on_field(0, "PURP5", Some(0));
    r.place_on_field(1, "OPP-LV3", Some(0));
    r.place_on_field(1, "OPP-LV5", Some(0));
    r.inject_trash(0, CARD_ID);
    let evo_idx = r.add_to_hand(0, "T-BEELZE-X");
    let deck_before = r.deck_size(0);

    assert!(r
        .game
        .digivolve_from_hand(0, evo_idx, host.index as usize, PlaySource::ByDigivolve));

    // Optional [Trash] trigger appears.
    assert!(r.pending_is_optional(), "[Trash] cost-effect is optional");
    r.accept_optional_trigger()
        .expect("accept BT12-110 [Trash] trigger");

    // Must prompt to delete ONLY OPP-LV3 (lowest level).
    let sel = r
        .pending_selection_view()
        .expect("must prompt to delete opponent's lowest-level Digimon");
    assert!(!sel.is_optional);
    assert_eq!(
        sel.valid_action_ids.len(),
        1,
        "only OPP-LV3 (lowest level) is eligible"
    );
    r.execute_action(0, sel.valid_action_ids[0])
        .expect("delete OPP-LV3");
    r.auto_resolve().unwrap();

    // BT12-110 moved from trash to bottom of deck (remember deck_before - 1 draw + 1 bottom return).
    assert!(
        r.game.players[0].trash.is_empty(),
        "BT12-110 left trash to pay cost"
    );
    assert_eq!(r.deck_size(0), deck_before);
    assert_eq!(
        r.game.players[0]
            .deck
            .first()
            .expect("deck non-empty")
            .card_id(&r.game.card_data),
        CARD_ID,
        "BT12-110 returned to the bottom of P0's deck (index 0)"
    );

    // Opponent: OPP-LV3 deleted, OPP-LV5 survives.
    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-LV5"
    );
}

#[test]
fn bt12_110_trash_does_not_trigger_for_other_digivolve_or_opponents_turn() {
    // Non-[Beelzemon (X Antibody)] digivolve must not trigger.
    let mut r = setup();
    let host = r.place_on_field(0, "PURP5", Some(0));
    r.place_on_field(1, "OPP-LV3", Some(0));
    r.inject_trash(0, CARD_ID);
    let evo_idx = r.add_to_hand(0, "T-BEELZE");
    assert!(r
        .game
        .digivolve_from_hand(0, evo_idx, host.index as usize, PlaySource::ByDigivolve));
    assert!(
        r.pending_selection().is_none(),
        "digivolving into plain [Beelzemon] must not trigger BT12-110"
    );
    assert_eq!(r.game.players[0].trash.len(), 1);

    // Opponent's turn must not trigger ([Your Turn] gate).
    let mut r2 = setup();
    let host2 = r2.place_on_field(0, "PURP5", Some(0));
    r2.place_on_field(1, "OPP-LV3", Some(0));
    r2.inject_trash(0, CARD_ID);
    let evo_idx2 = r2.add_to_hand(0, "T-BEELZE-X");
    r2.pass_turn();
    assert!(r2
        .game
        .digivolve_from_hand(0, evo_idx2, host2.index as usize, PlaySource::ByEffect));
    assert!(
        r2.pending_selection().is_none(),
        "[Your Turn] gate must prevent triggering on opponent's turn"
    );
}

#[test]
fn bt12_110_main_and_security_delete_lowest_level_opponent_digimon() {
    // [Main] played from hand.
    let mut r = setup();
    r.place_on_field(0, "PURP5", Some(0)); // purple color requirement
    r.place_on_field(1, "OPP-LV3", Some(0));
    r.place_on_field(1, "OPP-LV5", Some(0));
    r.add_to_hand(0, CARD_ID);

    r.game.decode_action(0, 0);
    let sel = r
        .pending_selection_view()
        .expect("[Main] must prompt to delete opponent's lowest-level Digimon");
    assert_eq!(sel.valid_action_ids.len(), 1);
    r.execute_action(0, sel.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), 3, "paid play cost 7");
    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-LV5"
    );

    // [Security] activates [Main] effect.
    let mut r_sec = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT12-110 loads")
        .add_card(digimon("ATK-LV5", "AttackerHigh", CardColor::Red, 5, 8000))
        .add_card(digimon("ATK-LV3", "AttackerLow", CardColor::Red, 3, 3000))
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .security(1, &[CARD_ID])
        .memory(10)
        .start();
    r_sec.skip_mulligan();
    r_sec.set_first_player(0);
    r_sec.set_phase(GamePhase::Main);
    r_sec.set_turn(3);

    let atk = r_sec.place_on_field(0, "ATK-LV5", Some(0));
    r_sec.place_on_field(0, "ATK-LV3", Some(0));

    r_sec.attack_player(atk, 1, false);
    r_sec.auto_resolve().unwrap();

    assert_eq!(r_sec.security_count(1), 0);
    assert_eq!(r_sec.battle_area_size(0), 1);
    assert_eq!(
        r_sec.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r_sec.game.card_data),
        "ATK-LV5",
        "[Security] deleted P0's lowest-level Digimon (ATK-LV3)"
    );
}
