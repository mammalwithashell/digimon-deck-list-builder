//! BT20-077 HeavyMetaldramon — Digimon, Lv.6, Purple/Red, DP 12000, Cost 7 (ACE, Evil Dragon, LIBERATOR).
//!
//! - Evo: Purple Lv.5 / cost 4; Red Lv.5 / cost 4; Lv.5 w/[Dark Dragon]/[Evil Dragon]: cost 3.
//! - [Hand] [Counter] <Blast Digivolve>
//! - [On Play] [When Digivolving] Trash cards in your hand until it has 4 left.
//!   Then, play 1 8000 DP or lower Digimon card from your trash without paying
//!   the cost. For each card this effect trashed, remove 2000 from this effect's
//!   DP maximum.
//! - [All Turns] All of your [Dark Dragon] or [Evil Dragon] trait Digimon gain
//!   <Rush> and <Blocker> and get +2000 DP.
//! - Ace Overflow <-4>.

use crate::alt_digivolve_support::*;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword};
use digimon_engine::replacement::ReplacementCause;

const ID: &str = "BT20-077";

fn digi(id: &str, name: &str, lv: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(lv);
    c.dp = Some(dp);
    c.play_cost = 5;
    c.colors = vec![CardColor::Purple];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn bt20_077_alt_digivolve_routes_and_cost_choice() {
    assert_single_route(ID, base("P5", "Purple Ult", 5, &[PURPLE], &["Beast"]), 4);
    assert_single_route(ID, base("R5", "Red Ult", 5, &[RED], &["Beast"]), 4);
    assert_single_route(ID, base("DD5", "Blue DarkD", 5, &[BLUE], &["Dark Dragon"]), 3);
    assert_single_route(ID, base("ED5", "Blue EvilD", 5, &[BLUE], &["Evil Dragon"]), 3);
    assert_cost_choice(ID, base("PDD5", "Purple DarkD", 5, &[PURPLE], &["Dark Dragon"]), 3, 4);
    assert_not_offered(ID, base("B5", "Blue Ult", 5, &[BLUE], &["Beast"]));
}

#[test]
fn bt20_077_on_play_trashes_to_4_and_reduces_trash_play_dp_cap_by_2000_per_trashed() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-077 production YAML")
        .add_card(digi("D4000", "Small Trash", 4, 4000, &["Dark Dragon"]))
        .add_card(digi("D6000", "Mid Trash", 5, 6000, &["Dark Dragon"]))
        .add_card(digi("D8000", "Big Trash", 5, 8000, &["Dark Dragon"]))
        .add_card(digi("FILL", "Filler", 3, 2000, &[]))
        // After playing ID, 6 cards remain -> must trash 2 -> DP cap = 8000 - 4000 = 4000.
        .hand(0, &[ID, "FILL", "FILL", "FILL", "FILL", "FILL", "FILL"])
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    r.inject_trash(0, "D4000");
    r.inject_trash(0, "D6000");
    r.inject_trash(0, "D8000");

    r.play(0, 0).expect("play BT20-077");
    // Trash 2 cards to reach 4 cards in hand.
    r.choose_prompt_card("FILL", Some(0)).expect("trash 1st");
    r.choose_prompt_card("FILL", Some(0)).expect("trash 2nd");
    assert_eq!(r.hand_size(0), 4);

    // Only <= 4000 DP Digimon (D4000 and the trashed 2000 DP FILL) are eligible; D6000 & D8000 excluded.
    let cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert!(cands.contains(&"D4000".to_string()));
    assert!(!cands.contains(&"D6000".to_string()));
    assert!(!cands.contains(&"D8000".to_string()));

    r.choose_prompt_card("D4000", None).expect("play D4000 free");
    r.auto_resolve().expect("finish");

    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "D4000"));
}

#[test]
fn bt20_077_on_play_with_hand_lte_4_trashes_0_and_allows_8000_dp() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-077 production YAML")
        .add_card(digi("D8000", "Loudmon", 5, 8000, &["Dark Dragon"]))
        .add_card(digi("D9000", "TooBig", 6, 9000, &["Dark Dragon"]))
        .add_card(digi("FILL", "Filler", 3, 2000, &[]))
        .hand(0, &[ID, "FILL", "FILL"])
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    r.inject_trash(0, "D8000");
    r.inject_trash(0, "D9000");

    r.play(0, 0).expect("play BT20-077");
    let cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(cands, vec!["D8000".to_string()]);
    r.choose_prompt_card("D8000", None).expect("play D8000");
    r.auto_resolve().expect("finish");
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "D8000"));
}

#[test]
fn bt20_077_all_turns_aura_and_ace_overflow_minus_4() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-077 production YAML")
        .add_card(digi("DARKD", "Punkmon", 4, 5000, &["Dark Dragon"]))
        .add_card(digi("PLAIN", "Plain", 4, 5000, &["Beast"]))
        .add_card(digi("FILL", "Filler", 3, 2000, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(6)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let h = r.place_on_field(0, ID, Some(0));
    let darkd = r.place_on_field(0, "DARKD", Some(0));
    let plain = r.place_on_field(0, "PLAIN", Some(0));
    r.game.tick_declarative_effects();

    // HeavyMetaldramon (Evil Dragon) & Punkmon (Dark Dragon) get Rush, Blocker, +2000 DP.
    assert!(r.game.has_keyword(h, Keyword::Rush));
    assert!(r.game.has_keyword(h, Keyword::Blocker));
    assert_eq!(r.effective_dp(h), Some(14000));
    assert!(r.game.has_keyword(darkd, Keyword::Rush));
    assert!(r.game.has_keyword(darkd, Keyword::Blocker));
    assert_eq!(r.effective_dp(darkd), Some(7000));
    assert!(!r.game.has_keyword(plain, Keyword::Rush));
    assert!(!r.game.has_keyword(plain, Keyword::Blocker));
    assert_eq!(r.effective_dp(plain), Some(5000));

    // Leaving the field triggers Ace Overflow <-4>.
    r.game
        .delete_permanent_with_cause(h, ReplacementCause::OpponentEffect);
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 2, "6 - 4 = 2 from Ace Overflow <-4>");
}
