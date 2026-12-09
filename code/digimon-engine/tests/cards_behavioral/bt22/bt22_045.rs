//! BT22-045 WezenGammamon — Digimon, Lv.4, Green, DP 5000, Cost 4.
//! Evo: Green Lv.3 / 2; [Digivolve] [Gammamon]: Cost 2.
//!
//! Printed text (official Bandai DB bundle data/card_bundles/BT22-045.md):
//!   [On Play] [When Digivolving] By placing 1 Digimon card with [Gammamon] in
//!   its name from your hand as this Digimon's bottom digivolution card, it
//!   gains <Blocker> and +3000 DP until your opponent's turn ends.
//!   Inherited Effect: <Piercing>

#![allow(dead_code, unused_imports, unused_variables, unused_mut)]

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const ID: &str = "BT22-045";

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
        .expect("BT22-045 YAML loads")
        .add_card(digimon("RED-GAMMA", "Gammamon", CardColor::Red, 3, 2000))
        .add_card(digimon("GULUS-GAMMA", "GulusGammamon", CardColor::Purple, 4, 6000))
        .add_card(digimon("PLAIN-RED", "Agumon", CardColor::Red, 3, 2000))
        .add_card(digimon("FILL", "Filler", CardColor::Green, 3, 2000))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
}

#[test]
fn bt22_045_alt_digivolves_from_gammamon_and_grants_inherited_piercing() {
    let mut r = base().hand(0, &[ID]).start();
    let gamma = r.place_on_field(0, "RED-GAMMA", Some(0));
    let plain = r.place_on_field(0, "PLAIN-RED", Some(0));
    let mask = build_action_mask(&r.game, 0);
    assert_eq!(mask[encode_digivolve(0, gamma.index as u16) as usize], 1.0);
    assert_eq!(mask[encode_digivolve(0, plain.index as u16) as usize], 0.0);

    let host = r.place_stack(0, &[ID, "GULUS-GAMMA"]);
    assert!(r.game.has_keyword(host, Keyword::Piercing));
}

#[test]
fn bt22_045_on_play_tucks_gammamon_for_blocker_and_plus_3000_dp() {
    let mut r = base().hand(0, &[ID, "GULUS-GAMMA", "PLAIN-RED"]).start();
    r.play(0, 0).expect("play WezenGammamon");
    assert!(r.pending_is_optional());
    r.accept_optional_trigger().expect("accept tuck");
    // Only GULUS-GAMMA is legal in hand.
    let v = r.pending_selection_view().expect("hand pick");
    assert_eq!(v.valid_action_ids.len(), 1);
    r.execute_action(0, v.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    let wezen = r.perm_handle(0, 0);
    assert!(r.game.has_keyword(wezen, Keyword::Blocker));
    assert_eq!(r.effective_dp(wezen), Some(8000), "5000 + 3000 = 8000 DP");
    assert_eq!(
        r.game.players[0].battle_area[0].card_sources[0].card_id(&r.game.card_data),
        "GULUS-GAMMA"
    );
}

#[test]
fn bt22_045_on_play_without_gammamon_in_hand_grants_nothing() {
    let mut r = base().hand(0, &[ID, "PLAIN-RED"]).start();
    r.play(0, 0).expect("play WezenGammamon");
    assert!(r.pending_selection().is_none());
    let wezen = r.perm_handle(0, 0);
    assert!(!r.game.has_keyword(wezen, Keyword::Blocker));
    assert_eq!(r.effective_dp(wezen), Some(5000));
}
