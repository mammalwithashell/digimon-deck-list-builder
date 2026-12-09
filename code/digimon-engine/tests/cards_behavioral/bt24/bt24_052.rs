//! BT24-052 Keramon (X Antibody) — Digimon, Lv.3, Black, DP 3000, Cost 4.
//! Traits: Unidentified, X Antibody. Form: Rookie. Attribute: Unknown.
//!
//! Printed text (data/card_bundles/BT24-052.md):
//!   [Digivolve] [Keramon]: Cost 0.
//!   [When Moving] [When Digivolving] You may play 1 [Diaboromon] Token without
//!     paying the cost.
//!   Inherited: [All Turns] [Once Per Turn] When this Digimon with [Diaboromon]
//!     in its text would leave the battle area, by deleting 1 of your other
//!     [Diaboromon], it doesn't leave.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::space::{encode_attack, PASS, REPLACEMENT_ACCEPT};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, PlaySource};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::SelectionKind;

const CARD_ID: &str = "BT24-052";

fn digimon(id: &str, name: &str, level: u8, dp: i32, text: &str) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Black];
    c.dp = Some(dp);
    c.play_cost = level as u16;
    c.effect_text = text.to_string();
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT24-052 compiles")
        .add_card(digimon("KERAMON", "Keramon", 3, 2000, ""))
        .add_card(digimon(
            "DIABORO",
            "Diaboromon",
            6,
            11000,
            "Has [Diaboromon] in its text.",
        ))
        .add_card(digimon("PLAIN-HOST", "PlainHost", 5, 7000, ""))
        .add_card(digimon("FILLER", "Filler", 3, 2000, ""))
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
}

#[test]
fn bt24_052_digivolves_on_keramon_for_0_and_plays_diaboromon_token() {
    let mut r = base().memory(3).start();
    let kera = r.place_on_field(0, "KERAMON", Some(0));
    let hand_idx = r.add_to_hand(0, CARD_ID);
    assert!(r
        .game
        .digivolve_from_hand(0, hand_idx, kera.index as usize, PlaySource::ByHand));
    assert_eq!(r.memory(), 3, "alt-digivolve onto [Keramon] costs 0");

    assert!(r.pending_selection().is_some(), "optional token play prompt");
    r.accept_optional_trigger().expect("accept token play");
    let _ = r.auto_resolve();

    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_name(&r.game.card_data) == "Diaboromon"),
        "Diaboromon Token played onto battle area"
    );
}

#[test]
fn bt24_052_when_moving_triggers_only_when_this_digimon_moves() {
    let mut r = base().memory(3).start();
    r.place_in_breeding(0, CARD_ID);
    assert!(r.move_from_breeding(0));
    assert!(
        r.pending_selection().is_some(),
        "[When Moving] triggers when BT24-052 moves out of breeding"
    );
    r.decline_optional_trigger().expect("decline token play");
    assert_eq!(r.battle_area_size(0), 1);
}

#[test]
fn bt24_052_inherited_replacement_deletes_other_diaboromon_to_stay() {
    let mut r = base().memory(5).start();
    let host = r.place_stack(0, &[CARD_ID, "DIABORO"]);
    let other_diaboro = r.place_on_field(0, "DIABORO", Some(0));

    r.game
        .delete_permanent_with_cause(host, ReplacementCause::OpponentEffect);
    assert_eq!(r.pending_kind(), Some(SelectionKind::Replacement));
    r.execute_action(0, REPLACEMENT_ACCEPT).unwrap();
    r.execute_action(0, encode_attack(0, other_diaboro.index as u16))
        .unwrap();
    let _ = r.auto_resolve();

    assert_eq!(
        r.battle_area_size(0),
        1,
        "other Diaboromon deleted; host stays on field"
    );
}

#[test]
fn bt24_052_inherited_replacement_does_not_trigger_without_diaboromon_in_text() {
    let mut r = base().memory(5).start();
    let host = r.place_stack(0, &[CARD_ID, "PLAIN-HOST"]);
    r.place_on_field(0, "DIABORO", Some(0));

    r.game
        .delete_permanent_with_cause(host, ReplacementCause::OpponentEffect);
    assert!(
        r.pending_selection().is_none(),
        "host without [Diaboromon] in text does not trigger inherited replacement"
    );
}
