//! Behavioral tests for BT17-033 GeoGreymon.
//!
//! Printed text (official Bandai DB):
//!   [When Attacking] By suspending 1 of your yellow Tamers, this Digimon gets
//!     +3000 DP for the turn.
//!   Inherited: [Your Turn] All of your opponent's security Digimon get -3000 DP.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};

const CARD_ID: &str = "BT17-033";

fn tamer(id: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.colors = vec![color];
    c
}

fn digi(id: &str, dp: i32, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(5);
    c.dp = Some(dp);
    c.colors = vec![color];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT17-033 YAML compiles")
        .add_card(digi("FILL", 2000, CardColor::White))
        .add_card(tamer("Y-TAMER", CardColor::Yellow))
        .add_card(tamer("R-TAMER", CardColor::Red))
        .add_card(digi("CARRIER-5K", 5000, CardColor::Yellow))
        .add_card(digi("SEC-7K", 7000, CardColor::Red))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(5)
}

#[test]
fn bt17_033_when_attacking_suspends_yellow_tamer_for_plus_3000_dp() {
    let mut r = builder().security(1, &["SEC-7K"]).start();
    let geo = r.place_on_field(0, CARD_ID, Some(0));
    let yt = r.place_on_field(0, "Y-TAMER", Some(0));
    r.place_on_field(0, "R-TAMER", Some(0));
    r.set_phase(GamePhase::Main);

    r.attack_player(geo, 1, false);
    let candidates = r.prompt_card_candidates();
    assert!(candidates.iter().any(|(_, id)| id == "Y-TAMER"));
    assert!(!candidates.iter().any(|(_, id)| id == "R-TAMER"));

    r.choose_prompt_card("Y-TAMER", None).unwrap();
    r.auto_resolve().unwrap();

    // 5000 + 3000 = 8000 DP beats the 7000 DP security Digimon!
    assert!(r.game.players[0].battle_area[yt.index as usize].is_suspended);
    assert_eq!(r.effective_dp(geo), Some(8000));
    assert_eq!(r.security_count(1), 0);
}

#[test]
fn bt17_033_when_attacking_decline_leaves_dp_unchanged() {
    let mut r = builder().security(1, &["FILL"]).start();
    let geo = r.place_on_field(0, CARD_ID, Some(0));
    let yt = r.place_on_field(0, "Y-TAMER", Some(0));
    r.set_phase(GamePhase::Main);

    r.attack_player(geo, 1, false);
    r.decline_prompt().unwrap();
    r.auto_resolve().unwrap();

    assert!(!r.game.players[0].battle_area[yt.index as usize].is_suspended);
    assert_eq!(r.effective_dp(geo), Some(5000));
}

#[test]
fn bt17_033_inherited_reduces_opponent_security_digimon_dp_by_3000() {
    let mut r = builder().security(1, &["SEC-7K"]).start();
    let carrier = r.place_stack(0, &[CARD_ID, "CARRIER-5K"]);
    r.game.players[0].battle_area[carrier.index as usize].turn_played = 0;
    r.set_phase(GamePhase::Main);

    r.attack_player(carrier, 1, false);
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(r.security_count(1), 0);
}
