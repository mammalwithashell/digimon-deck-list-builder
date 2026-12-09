//! EX11-030 ForgeBeemon — Digimon, Lv.4, Green/Black, DP 4000, Cost 4
//! (Cyborg, X Antibody, Royal Base, LIBERATOR, Insectoid).
//!
//! Printed:
//! - Standard digivolve: Green Lv.3 / Cost 3 OR Black Lv.3 / Cost 3.
//! - Alt digivolve: [Digivolve] Lv.3 w/[Royal Base] trait: Cost 2.
//! - {Security} [Opponent's Turn] All of your [Royal Base] trait Digimon gain
//!   <Reboot>.
//! - [On Play] [When Digivolving] Add your top face-down security card to the
//!   hand. Then, you may place 1 [Royal Base] trait Digimon card from your hand
//!   face up as the bottom security card.
//! - Inherited: [All Turns] This Digimon gets +1000 DP.

use crate::alt_digivolve_support::*;
use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};
use digimon_engine::selection::SelectionKind;

const ID: &str = "EX11-030";

#[test]
fn ex11_030_digivolve_routes_and_cost_choice() {
    assert_single_route(ID, base("G3", "Green Rookie", 3, &[GREEN], &["Beast"]), 3);
    assert_single_route(ID, base("K3", "Black Rookie", 3, &[BLACK], &["Beast"]), 3);
    assert_single_route(ID, base("RB3-B", "Blue RB", 3, &[BLUE], &["Royal Base"]), 2);
    assert_cost_choice(ID, base("RB3-G", "Green RB", 3, &[GREEN], &["Royal Base"]), 2, 3);
    assert_not_offered(ID, base("B3", "Blue Rookie", 3, &[BLUE], &["Beast"]));
}

fn digimon(id: &str, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.level = Some(4);
    c.dp = Some(4000);
    c.play_cost = 4;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn ex11_030_on_play_adds_top_face_down_security_and_may_place_royal_base_face_up_bottom() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-030 YAML loads")
        .add_card(digimon("RB-HAND", &["Royal Base"]))
        .add_card(digimon("PLAIN", &["Beast"]))
        .add_card(digimon("SEC-1", &["Beast"]))
        .add_card(digimon("SEC-2", &["Beast"]))
        .security(0, &["SEC-1", "SEC-2"])
        .hand(0, &[ID, "RB-HAND", "PLAIN"])
        .deck(0, &["PLAIN"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;

    // Mark top security (index 1 = SEC-2) face up so SEC-1 (index 0) is the top face-down card.
    let top_idx = r.game.players[0].security[1].card_index;
    r.game.players[0].face_up_security.insert(top_idx);

    r.play(0, 0).expect("ForgeBeemon plays");
    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "SEC-1"));
    assert_eq!(r.security_count(0), 1);

    let view = r.pending_selection_view().expect("placement pick parks");
    assert_eq!(view.kind, SelectionKind::Hand);
    assert!(view.is_optional);
    let picks: Vec<u16> = view.valid_action_ids.iter().copied().filter(|&a| a != PASS).collect();
    assert_eq!(picks.len(), 1, "only [Royal Base] Digimon offered");
    r.execute_action(0, picks[0]).expect("place RB-HAND face up bottom");

    assert_eq!(r.security_count(0), 2);
    let bottom = &r.game.players[0].security[0];
    assert_eq!(bottom.card_id(&r.game.card_data), "RB-HAND");
    assert!(r.game.players[0].face_up_security.contains(&bottom.card_index));
}

#[test]
fn ex11_030_security_face_up_grants_reboot_on_opponents_turn_and_inherited_plus_1000_dp() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-030 YAML loads")
        .add_card(digimon("RB", &["Royal Base"]))
        .add_card(digimon("PLAIN", &["Beast"]))
        .security(0, &[ID])
        .deck(0, &["PLAIN"; 8])
        .start();
    r.skip_mulligan();

    let rb = r.place_on_field(0, "RB", Some(0));
    let plain = r.place_on_field(0, "PLAIN", Some(0));
    let idx = r.game.players[0].security[0].card_index;
    r.game.players[0].face_up_security.insert(idx);

    r.game.turn_player_idx = 1;
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(rb, Keyword::Reboot));
    assert!(!r.game.has_keyword(plain, Keyword::Reboot));

    r.game.turn_player_idx = 0;
    r.game.tick_declarative_effects();
    assert!(!r.game.has_keyword(rb, Keyword::Reboot));

    let host = r.place_stack(0, &[ID, "PLAIN"]);
    assert_eq!(r.effective_dp(host), Some(4000 + 1000));
}
