//! BT20-069 Punkmon — Digimon, Lv.4, Purple/Red, DP 5000, Cost 5 (Dark Dragon, LIBERATOR).
//!
//! - Evo: Purple Lv.3 / cost 3; Red Lv.3 / cost 3; Lv.3 w/[Evil]: cost 2.
//! - [On Play] [When Digivolving] Trash 1 card in your hand. Then, until the end
//!   of your opponent's turn, 1 of your Digimon gains <Blocker> and <Retaliation>.
//! - Inherited: [Your Turn] This Digimon gets +2000 DP.

use crate::alt_digivolve_support::*;
use digimon_engine::action::space::ATTACK_START;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword};

const ID: &str = "BT20-069";

fn digi(id: &str, name: &str, lv: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(lv);
    c.dp = Some(dp);
    c.colors = vec![CardColor::Purple];
    c
}

#[test]
fn bt20_069_alt_digivolve_routes_and_cost_choice() {
    assert_single_route(ID, base("P3", "Purple Rookie", 3, &[PURPLE], &["Beast"]), 3);
    assert_single_route(ID, base("R3", "Red Rookie", 3, &[RED], &["Beast"]), 3);
    assert_single_route(ID, base("E3", "Blue Evil", 3, &[BLUE], &["Evil"]), 2);
    assert_cost_choice(ID, base("PE3", "Purple Evil", 3, &[PURPLE], &["Evil"]), 2, 3);
    assert_not_offered(ID, base("B3", "Blue Rookie", 3, &[BLUE], &["Beast"]));
}

#[test]
fn bt20_069_on_play_trashes_1_and_grants_blocker_and_retaliation_until_opp_turn_end() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-069 production YAML")
        .add_card(digi("ALLY", "Ally", 4, 4000))
        .add_card(digi("DISCARD", "Discard Card", 3, 2000))
        .add_card(digi("FILL", "Filler", 3, 2000))
        .hand(0, &[ID, "DISCARD"])
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let ally = r.place_on_field(0, "ALLY", Some(0));
    r.play(0, 0).expect("play BT20-069");

    // 1. Mandatory trash 1 card from hand.
    assert!(!r.pending_is_optional());
    r.choose_prompt_card("DISCARD", None).expect("trash DISCARD");
    assert_eq!(r.trash_size(0), 1);

    // 2. Mandatory pick own Digimon to gain Blocker + Retaliation.
    assert!(!r.pending_is_optional());
    r.execute_action(0, ATTACK_START + ally.index as u16)
        .expect("pick ALLY");
    assert!(r.game.has_keyword(ally, Keyword::Blocker));
    assert!(r.game.has_keyword(ally, Keyword::Retaliation));

    // Persists during opponent's turn; expires after opponent's turn ends.
    r.end_turn();
    assert!(r.game.has_keyword(ally, Keyword::Blocker));
    assert!(r.game.has_keyword(ally, Keyword::Retaliation));
    r.end_turn();
    assert!(!r.game.has_keyword(ally, Keyword::Blocker));
    assert!(!r.game.has_keyword(ally, Keyword::Retaliation));
}

#[test]
fn bt20_069_on_play_with_empty_hand_still_grants_keywords() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-069 production YAML")
        .add_card(digi("FILL", "Filler", 3, 2000))
        .hand(0, &[ID])
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    r.play(0, 0).expect("play BT20-069 with no other cards in hand");
    let punk = r.perm_handle(0, 0);
    r.execute_action(0, ATTACK_START + punk.index as u16)
        .expect("grant to self");
    assert!(r.game.has_keyword(punk, Keyword::Blocker));
    assert!(r.game.has_keyword(punk, Keyword::Retaliation));
}

#[test]
fn bt20_069_inherited_plus_2000_dp_your_turn_only() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-069 production YAML")
        .add_card(digi("HOST", "Loudmon", 5, 8000))
        .add_card(digi("FILL", "Filler", 3, 2000))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    let host = r.place_stack(0, &[ID, "HOST"]);
    assert_eq!(r.effective_dp(host), Some(10000));
    r.end_turn();
    assert_eq!(r.effective_dp(host), Some(8000));
}
