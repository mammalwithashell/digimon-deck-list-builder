//! Behavioral tests for BT17-037 RizeGreymon.
//!
//! Printed text (official Bandai DB):
//!   [Your Turn] While you have a suspended Tamer, this Digimon gets +3000 DP
//!     and gains <Piercing>.
//!   [When Digivolving] [When Attacking] By suspending 1 of your yellow Tamers,
//!     1 of your opponent's Digimon gets -3000 DP for the turn.
//!   Inherited: [All Turns] [Once Per Turn] When one of your yellow or red Tamers
//!     is deleted, place 1 [Marcus Damon] from your trash on top of your security
//!     stack.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword, PlaySource};
use digimon_engine::replacement::ReplacementCause;

const CARD_ID: &str = "BT17-037";

fn tamer(id: &str, name: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.colors = vec![color];
    c
}

fn digi(id: &str, dp: i32, level: u8, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.colors = vec![color];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT17-037 YAML compiles")
        .add_card(digi("FILL", 2000, 3, CardColor::White))
        .add_card(digi("Y-LV4", 5000, 4, CardColor::Yellow))
        .add_card(digi("CARRIER", 11000, 6, CardColor::Yellow))
        .add_card(digi("OPP-6K", 6000, 4, CardColor::Red))
        .add_card(tamer("MARCUS", "Marcus Damon", CardColor::Yellow))
        .add_card(tamer("RED-TAMER", "Red Tamer", CardColor::Red))
        .add_card(tamer("BLUE-TAMER", "Blue Tamer", CardColor::Blue))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .security(1, &["FILL"; 3])
        .memory(10)
}

#[test]
fn bt17_037_your_turn_aura_requires_suspended_tamer() {
    let mut r = builder().start();
    let rize = r.place_on_field(0, CARD_ID, Some(0));
    let t = r.place_on_field(0, "MARCUS", Some(0));
    r.set_phase(GamePhase::Main);

    // Unsuspended Tamer -> no aura.
    assert_eq!(r.effective_dp(rize), Some(7000));
    assert!(!r.game.has_keyword(rize, Keyword::Piercing));

    // Suspended Tamer on Your Turn -> +3000 DP and <Piercing>.
    r.game.players[0].battle_area[t.index as usize].is_suspended = true;
    r.game.tick_declarative_effects();
    assert_eq!(r.effective_dp(rize), Some(10000));
    assert!(r.game.has_keyword(rize, Keyword::Piercing));
}

#[test]
fn bt17_037_when_digivolving_suspends_yellow_tamer_for_minus_3000_dp() {
    let mut r = builder().hand(0, &[CARD_ID]).start();
    let base = r.place_on_field(0, "Y-LV4", Some(0));
    let marcus = r.place_on_field(0, "MARCUS", Some(0));
    let opp = r.place_on_field(1, "OPP-6K", Some(0));
    r.set_phase(GamePhase::Main);

    assert!(r
        .game
        .digivolve_from_hand(0, 0, base.index as usize, PlaySource::ByHand));
    r.choose_prompt_card("MARCUS", None).unwrap();
    r.choose_prompt_card("OPP-6K", None).unwrap();
    r.auto_resolve().unwrap();

    assert!(r.game.players[0].battle_area[marcus.index as usize].is_suspended);
    assert_eq!(r.effective_dp(opp), Some(3000));
}

#[test]
fn bt17_037_inherited_places_marcus_from_trash_to_top_security_on_yellow_or_red_tamer_deletion() {
    let mut r = builder().security(0, &["FILL"]).start();
    r.place_stack(0, &[CARD_ID, "CARRIER"]);
    let red_t = r.place_on_field(0, "RED-TAMER", Some(0));
    let blue_t = r.place_on_field(0, "BLUE-TAMER", Some(0));
    r.inject_trash(0, "MARCUS");
    r.set_phase(GamePhase::Main);

    // Negative: deleting a blue Tamer does NOT trigger.
    r.game
        .delete_permanent_with_cause(blue_t, ReplacementCause::OpponentEffect);
    r.auto_resolve().unwrap();
    assert_eq!(r.security_count(0), 1);

    // Positive: deleting a red Tamer places MARCUS from trash on top of security.
    r.game
        .delete_permanent_with_cause(red_t, ReplacementCause::OpponentEffect);
    r.auto_resolve().unwrap();
    assert_eq!(r.security_count(0), 2);
    assert_eq!(
        r.game.players[0]
            .security
            .last()
            .unwrap()
            .card_id(&r.game.card_data),
        "MARCUS"
    );
}
