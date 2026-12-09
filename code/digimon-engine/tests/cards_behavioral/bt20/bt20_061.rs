//! BT20-061 Impmon — Digimon, Lv.3, Purple/Red, DP 1000, Cost 3 (Evil, LIBERATOR).
//!
//! - Evo: Purple Lv.2 / cost 1; Red Lv.2 / cost 1; [Yaamon]: cost 0.
//! - [On Play] Reveal top 3; add 1 card with [Evil], [Dark Dragon] or
//!   [Evil Dragon] trait and 1 [Yuuki] to hand; bottom the rest.
//! - Inherited: [Your Turn] This Digimon gets +2000 DP.

use crate::alt_digivolve_support::*;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};

const ID: &str = "BT20-061";

fn digi(id: &str, name: &str, lv: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(lv);
    c.dp = Some(dp);
    c.colors = vec![CardColor::Purple];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn yuuki() -> CardData {
    let mut c = make_test_card("YUUKI", "Yuuki");
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.colors = vec![CardColor::Purple];
    c.traits = vec!["LIBERATOR".into()];
    c
}

#[test]
fn bt20_061_alt_digivolve_routes_and_cost_choice() {
    assert_single_route(ID, base("P2", "Purple Egg", 2, &[PURPLE], &["Lesser"]), 1);
    assert_single_route(ID, base("R2", "Red Egg", 2, &[RED], &["Lesser"]), 1);
    assert_single_route(ID, base("YAA-B", "Yaamon", 2, &[BLUE], &["Lesser"]), 0);
    assert_cost_choice(ID, base("YAA-P", "Yaamon", 2, &[PURPLE], &["Lesser"]), 0, 1);
    assert_not_offered(ID, base("B2", "Blue Egg", 2, &[BLUE], &["Lesser"]));
}

#[test]
fn bt20_061_on_play_reveals_3_adds_dragon_or_evil_and_yuuki() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-061 production YAML")
        .add_card(digi("DARKD", "Punkmon", 4, 5000, &["Dark Dragon"]))
        .add_card(yuuki())
        .add_card(digi("MISS", "Missmon", 3, 2000, &["Beast"]))
        .add_card(digi("FILL", "Filler", 3, 2000, &[]))
        .hand(0, &[ID])
        .deck(0, &["FILL", "FILL", "FILL", "MISS", "YUUKI", "DARKD"])
        .deck(1, &["FILL"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    r.play(0, 0).expect("play BT20-061");
    r.choose_prompt_card("DARKD", None).expect("pick Dark Dragon");
    r.choose_prompt_card("YUUKI", None).expect("pick Yuuki");
    r.auto_resolve().expect("bottom rest");

    let hand_ids: Vec<String> = r.game.players[0]
        .hand
        .iter()
        .map(|c| c.card_id(&r.game.card_data).to_string())
        .collect();
    assert!(hand_ids.contains(&"DARKD".to_string()));
    assert!(hand_ids.contains(&"YUUKI".to_string()));
    assert!(!hand_ids.contains(&"MISS".to_string()));
}

#[test]
fn bt20_061_inherited_plus_2000_dp_your_turn_only() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-061 production YAML")
        .add_card(digi("HOST", "Host", 4, 5000, &["Dark Dragon"]))
        .add_card(digi("FILL", "Filler", 3, 2000, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let host = r.place_stack(0, &[ID, "HOST"]);
    assert_eq!(r.effective_dp(host), Some(7000));
    r.end_turn();
    assert_eq!(r.effective_dp(host), Some(5000));
}
