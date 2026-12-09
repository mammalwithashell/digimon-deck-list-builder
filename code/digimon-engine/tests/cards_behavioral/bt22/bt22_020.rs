//! BT22-020 KausGammamon — Digimon, Lv.4, Blue, DP 5000, Cost 4.
//! Evo: Blue Lv.3 / 2; [Digivolve] [Gammamon]: Cost 2.
//!
//! Printed text (official Bandai DB bundle data/card_bundles/BT22-020.md):
//!   [When Attacking] [Once Per Turn] By placing 1 Digimon card with
//!   [Gammamon] in its name from your hand as this Digimon's bottom
//!   digivolution card, <Draw 1>.
//!   Inherited Effect: <Jamming>

#![allow(dead_code, unused_imports, unused_variables, unused_mut)]

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const ID: &str = "BT22-020";

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 4;
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT22-020 YAML loads")
        .add_card(digimon("RED-GAMMA", "Gammamon", CardColor::Red, 3, 2000))
        .add_card(digimon("BETEL-GAMMA", "BetelGammamon", CardColor::Red, 4, 6000))
        .add_card(digimon("PLAIN-RED", "Agumon", CardColor::Red, 3, 2000))
        .add_card(digimon("OPP-DIGI", "OppDigi", CardColor::Red, 3, 2000))
        .add_card(digimon("FILL", "Filler", CardColor::Blue, 3, 2000))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .security(1, &["FILL"; 3])
        .memory(10)
}

#[test]
fn bt22_020_alt_digivolves_from_gammamon_any_color_and_grants_inherited_jamming() {
    let mut r = base().hand(0, &[ID]).start();
    let gamma = r.place_on_field(0, "RED-GAMMA", Some(0));
    let plain = r.place_on_field(0, "PLAIN-RED", Some(0));
    let mask = build_action_mask(&r.game, 0);
    assert_eq!(mask[encode_digivolve(0, gamma.index as u16) as usize], 1.0);
    assert_eq!(mask[encode_digivolve(0, plain.index as u16) as usize], 0.0);

    let host = r.place_stack(0, &[ID, "BETEL-GAMMA"]);
    assert!(r.game.has_keyword(host, Keyword::Jamming));
}

#[test]
fn bt22_020_when_attacking_tucks_gammamon_from_hand_and_draws_1() {
    let mut r = base().hand(0, &["BETEL-GAMMA", "PLAIN-RED"]).start();
    r.game.turn_count = 1;
    let kaus = r.place_on_field(0, ID, Some(0));
    let opp = r.place_on_field(1, "OPP-DIGI", Some(0));
    let deck_before = r.deck_size(0);

    r.attack_digimon(kaus, opp, false);
    assert!(r.pending_is_optional());
    r.accept_optional_trigger().expect("accept tuck");
    // Only BETEL-GAMMA (contains "Gammamon") is legal; PLAIN-RED is filtered out.
    let v = r.pending_selection_view().expect("hand pick");
    assert_eq!(v.valid_action_ids.len(), 1);
    r.execute_action(0, v.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.deck_size(0), deck_before - 1, "must draw 1");
    let perm = &r.game.players[0].battle_area[kaus.index as usize];
    assert_eq!(perm.card_sources[0].card_id(&r.game.card_data), "BETEL-GAMMA");
}

#[test]
fn bt22_020_when_attacking_no_gammamon_in_hand_does_not_prompt() {
    let mut r = base().hand(0, &["PLAIN-RED"]).start();
    r.game.turn_count = 1;
    let kaus = r.place_on_field(0, ID, Some(0));
    let opp = r.place_on_field(1, "OPP-DIGI", Some(0));
    let deck_before = r.deck_size(0);

    r.attack_digimon(kaus, opp, false);
    r.auto_resolve().unwrap();
    assert_eq!(r.deck_size(0), deck_before);
}
