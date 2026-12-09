//! BT20-030 Liollmon — Digimon, Lv.3, Yellow/Black, DP 1000, Cost 3 (Holy Beast, ACCEL).
//!
//! - Evo: Yellow Lv.2 / cost 1; Black Lv.2 / cost 1; [Frimon] or Lv.2 w/[ACCEL]: cost 0.
//! - [On Play] Reveal top 3; add 1 Digimon with [Chaosmon] in name or [ACCEL]
//!   trait and 1 Option with [ACCEL] trait to hand; bottom the rest.
//! - Inherited: <Barrier>.

use crate::alt_digivolve_support::*;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword};

const ID: &str = "BT20-030";

fn digi(id: &str, name: &str, lv: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(lv);
    c.dp = Some(4000);
    c.colors = vec![CardColor::Yellow];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn opt(id: &str, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Option;
    c.level = None;
    c.dp = None;
    c.colors = vec![CardColor::White];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn bt20_030_alt_digivolve_routes_and_cost_choice() {
    assert_single_route(ID, base("Y2", "Yellow Egg", 2, &[YELLOW], &["Beast"]), 1);
    assert_single_route(ID, base("K2", "Black Egg", 2, &[BLACK], &["Beast"]), 1);
    assert_single_route(ID, base("A2", "Blue Accel Egg", 2, &[BLUE], &["ACCEL"]), 0);
    assert_single_route(ID, base("FRI", "Frimon", 2, &[BLUE], &["Lesser"]), 0);
    assert_cost_choice(ID, base("YA2", "Yellow Accel", 2, &[YELLOW], &["ACCEL"]), 0, 1);
    assert_not_offered(ID, base("B2", "Blue Egg", 2, &[BLUE], &["Lesser"]));
}

#[test]
fn bt20_030_on_play_reveals_3_adds_chaosmon_or_accel_digimon_and_accel_option() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-030 production YAML")
        .add_card(digi("CHAOS", "Chaosmon", 7, &["Unique"]))
        .add_card(opt("ACCEL-OPT", &["ACCEL"]))
        .add_card(digi("MISS", "Missmon", 3, &["Beast"]))
        .add_card(digi("FILL", "Filler", 3, &[]))
        .hand(0, &[ID])
        // Last element of `.deck(...)` is pushed last via `put_on_deck_top` -> top of deck.
        .deck(0, &["FILL", "FILL", "FILL", "MISS", "ACCEL-OPT", "CHAOS"])
        .deck(1, &["FILL"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    r.play(0, 0).expect("play BT20-030");
    r.choose_prompt_card("CHAOS", None).expect("pick Chaosmon Digimon");
    r.choose_prompt_card("ACCEL-OPT", None).expect("pick ACCEL Option");
    r.auto_resolve().expect("bottom remainder");

    let hand_ids: Vec<String> = r.game.players[0]
        .hand
        .iter()
        .map(|c| c.card_id(&r.game.card_data).to_string())
        .collect();
    assert!(hand_ids.contains(&"CHAOS".to_string()));
    assert!(hand_ids.contains(&"ACCEL-OPT".to_string()));
    assert!(!hand_ids.contains(&"MISS".to_string()));
    assert_eq!(
        r.game.players[0]
            .deck
            .first()
            .unwrap()
            .card_id(&r.game.card_data),
        "MISS"
    );
}

#[test]
fn bt20_030_inherited_barrier_only_when_under_host() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-030 production YAML")
        .add_card(digi("HOST", "Host", 4, &["ACCEL"]))
        .add_card(digi("FILL", "Filler", 3, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    let host = r.place_stack(0, &[ID, "HOST"]);
    let solo = r.place_on_field(0, ID, Some(0));
    assert!(r.game.has_keyword(host, Keyword::Barrier));
    assert!(!r.game.has_keyword(solo, Keyword::Barrier));
}
