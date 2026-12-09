//! Behavioral tests for BT17-029 Agumon.
//!
//! Printed text (official Bandai DB):
//!   [When Attacking] By suspending 1 of your yellow Tamers, <Draw 1>.
//!   Inherited: [Your Turn] All of your opponent's security Digimon get -3000 DP.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};

const CARD_ID: &str = "BT17-029";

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
    c.level = Some(4);
    c.dp = Some(dp);
    c.colors = vec![color];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT17-029 YAML compiles")
        .add_card(digi("FILL", 2000, CardColor::White))
        .add_card(tamer("Y-TAMER", CardColor::Yellow))
        .add_card(tamer("B-TAMER", CardColor::Blue))
        .add_card(digi("CARRIER-5K", 5000, CardColor::Yellow))
        .add_card(digi("SEC-7K", 7000, CardColor::Red))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(5)
}

#[test]
fn bt17_029_when_attacking_suspends_yellow_tamer_to_draw_one() {
    let mut r = builder().security(1, &["FILL"; 3]).start();
    let agumon = r.place_on_field(0, CARD_ID, Some(0));
    let yt = r.place_on_field(0, "Y-TAMER", Some(0));
    r.place_on_field(0, "B-TAMER", Some(0));
    r.set_phase(GamePhase::Main);

    let hand_before = r.hand_size(0);
    r.attack_player(agumon, 1, false);

    // Only Y-TAMER should be offered, not B-TAMER.
    let candidates = r.prompt_card_candidates();
    assert!(candidates.iter().any(|(_, id)| id == "Y-TAMER"));
    assert!(!candidates.iter().any(|(_, id)| id == "B-TAMER"));

    r.choose_prompt_card("Y-TAMER", None).unwrap();
    r.auto_resolve().unwrap();

    assert!(r.game.players[0].battle_area[yt.index as usize].is_suspended);
    assert_eq!(r.hand_size(0), hand_before + 1);
}

#[test]
fn bt17_029_when_attacking_decline_suspends_nothing_and_draws_nothing() {
    let mut r = builder().security(1, &["FILL"; 3]).start();
    let agumon = r.place_on_field(0, CARD_ID, Some(0));
    let yt = r.place_on_field(0, "Y-TAMER", Some(0));
    r.set_phase(GamePhase::Main);

    let hand_before = r.hand_size(0);
    r.attack_player(agumon, 1, false);
    r.decline_prompt().unwrap();
    r.auto_resolve().unwrap();

    assert!(!r.game.players[0].battle_area[yt.index as usize].is_suspended);
    assert_eq!(r.hand_size(0), hand_before);
}

#[test]
fn bt17_029_inherited_reduces_opponent_security_digimon_dp_by_3000() {
    // Carrier has 5000 DP vs Security Digimon with 7000 DP.
    // With BT17-029 inherited (-3000 DP -> 4000 DP), carrier survives the security battle!
    let mut r = builder().security(1, &["SEC-7K"]).start();
    let carrier = r.place_stack(0, &[CARD_ID, "CARRIER-5K"]);
    r.game.players[0].battle_area[carrier.index as usize].turn_played = 0;
    r.set_phase(GamePhase::Main);

    r.attack_player(carrier, 1, false);
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(0), 1, "5000 DP beats 7000 - 3000 = 4000 DP security Digimon");
    assert_eq!(r.security_count(1), 0);
}
