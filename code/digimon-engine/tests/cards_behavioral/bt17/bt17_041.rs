//! Behavioral tests for BT17-041 ShineGreymon: Burst Mode.
//!
//! Printed text (official Bandai DB):
//!   [Digivolve] [ShineGreymon]: Cost 4
//!   [Hand] [Counter] <Blast Digivolve>
//!   [On Play] [When Digivolving] You may play 1 Tamer card from your hand
//!     without paying the cost. Then, 1 of your opponent's Digimon gets -5000 DP
//!     for the turn for each of your Tamers.
//!   [When Attacking] By suspending up to 2 of your yellow Tamers, for each one,
//!     this Digimon gains <Security A. +1> for the turn.
//!   Special Rule: <Overflow (-5)>

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword, ModifierType, PlaySource};
use digimon_engine::replacement::ReplacementCause;

const CARD_ID: &str = "BT17-041";

fn tamer(id: &str, name: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c.colors = vec![color];
    c
}

fn digi(id: &str, name: &str, level: u8, dp: i32, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.colors = vec![color];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT17-041 YAML compiles")
        .add_card(digi("FILL", "Filler", 3, 1000, CardColor::White))
        .add_card(digi("SHINE", "ShineGreymon", 6, 11000, CardColor::Yellow))
        .add_card(digi("OPP-12K", "Opp 12K", 6, 12000, CardColor::Red))
        .add_card(tamer("Y-TAMER-1", "Marcus Damon", CardColor::Yellow))
        .add_card(tamer("Y-TAMER-2", "Kari Kamiya", CardColor::Yellow))
        .add_card(tamer("R-TAMER", "Tai Kamiya", CardColor::Red))
        .deck(0, &["FILL"; 15])
        .deck(1, &["FILL"; 15])
        .security(1, &["FILL"; 5])
        .memory(10)
}

#[test]
fn bt17_041_alt_digivolve_from_shinegreymon_for_4_and_on_play_debuff_scales_with_tamers() {
    let mut r = builder()
        .hand(0, &[CARD_ID, "Y-TAMER-1"])
        .start();
    let shine = r.place_on_field(0, "SHINE", Some(0));
    r.place_on_field(0, "R-TAMER", Some(0));
    let opp = r.place_on_field(1, "OPP-12K", Some(0));
    r.set_phase(GamePhase::Main);

    let _ = r
        .game
        .digivolve_from_hand(0, 0, shine.index as usize, PlaySource::ByHand);
    if r.pending_kind() == Some(digimon_engine::selection::SelectionKind::EffectChoice) {
        let act = r.pending_selection_view().unwrap().valid_action_ids[0];
        r.execute_action(0, act).unwrap();
    }
    // Play Y-TAMER-1 from hand -> now 2 Tamers in play -> -10000 DP!
    r.choose_prompt_card("Y-TAMER-1", None).unwrap();
    r.choose_prompt_card("OPP-12K", None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), 6); // Paid 4 for [ShineGreymon] alt-digivolve.
    assert_eq!(r.effective_dp(opp), Some(2000)); // 12000 - 2*5000 = 2000 DP.
}

#[test]
fn bt17_041_when_attacking_suspends_two_yellow_tamers_for_security_attack_plus_2() {
    let mut r = builder().start();
    let bm = r.place_on_field(0, CARD_ID, Some(0));
    let t1 = r.place_on_field(0, "Y-TAMER-1", Some(0));
    let t2 = r.place_on_field(0, "Y-TAMER-2", Some(0));
    r.place_on_field(0, "R-TAMER", Some(0));
    r.set_phase(GamePhase::Main);

    r.attack_player(bm, 1, false);
    // Suspend both yellow Tamers (red Tamer excluded).
    let candidates = r.prompt_card_candidates();
    assert!(!candidates.iter().any(|(_, id)| id == "R-TAMER"));
    r.choose_prompt_card("Y-TAMER-1", None).unwrap();
    r.choose_prompt_card("Y-TAMER-2", None).unwrap();
    r.auto_resolve().unwrap();

    assert!(r.game.players[0].battle_area[t1.index as usize].is_suspended);
    assert!(r.game.players[0].battle_area[t2.index as usize].is_suspended);
    assert_eq!(
        r.game.modifiers.sum(bm, ModifierType::SecurityAttackChange),
        2
    );
    // Base 1 + 2 = 3 security checks removed from 5 -> 2 remaining.
    assert_eq!(r.security_count(1), 2);
}

#[test]
fn bt17_041_ace_overflow_minus_5_triggers_when_leaving_field() {
    let mut r = builder().start();
    let bm = r.place_on_field(0, CARD_ID, Some(0));
    r.set_phase(GamePhase::Main);

    r.game
        .delete_permanent_with_cause(bm, ReplacementCause::OpponentEffect);
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), 5); // 10 - 5 Overflow.
}
