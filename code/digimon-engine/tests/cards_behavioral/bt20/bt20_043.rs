//! BT20-043 Varodurumon — Digimon, Lv.6, Green/Yellow, DP 12000, Cost 12 (Holy Bird, ACCEL).
//!
//! - Evo: Green Lv.5 / cost 4; Yellow Lv.5 / cost 4; Lv.5 w/[ACCEL]: cost 3.
//! - When this card would be played, if you have a Digimon with the [ACCEL]
//!   trait, reduce the play cost by 5.
//! - [On Play] [When Digivolving] Suspend all of your opponent's Digimon and 1
//!   of your Digimon gets +3000 DP for the turn. Then, 1 of your Digimon may
//!   attack.
//! - [End of Your Turn] This Digimon and any of your other Digimon may DNA
//!   digivolve into a Digimon card with [Chaosmon] in its name in the hand.
//!   Then, the DNA digivolved Digimon may attack.
//! - Inherited: [When Attacking] [Once Per Turn] 1 of your opponent's Digimon
//!   gets -4000 DP for the turn.

use crate::alt_digivolve_support::*;
use digimon_engine::action::space::{ATTACK_START, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_dna_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};

const ID: &str = "BT20-043";

fn digi(id: &str, name: &str, lv: u8, dp: i32, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(lv);
    c.dp = Some(dp);
    c.colors = vec![color];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn bt20_043_alt_digivolve_routes_and_cost_choice() {
    assert_single_route(ID, base("G5", "Green Ult", 5, &[GREEN], &["Bird"]), 4);
    assert_single_route(ID, base("Y5", "Yellow Ult", 5, &[YELLOW], &["Bird"]), 4);
    assert_single_route(ID, base("A5", "Blue Accel", 5, &[BLUE], &["ACCEL"]), 3);
    assert_cost_choice(ID, base("GA5", "Green Accel", 5, &[GREEN], &["ACCEL"]), 3, 4);
    assert_not_offered(ID, base("B5", "Blue Ult", 5, &[BLUE], &["Bird"]));
}

#[test]
fn bt20_043_play_cost_reduced_by_5_when_accel_digimon_in_play_and_suspends_all_opp() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-043 production YAML")
        .add_card(digi("ACCEL3", "Liollmon", 3, 2000, CardColor::Yellow, &["ACCEL"]))
        .add_card(digi("OPP1", "Opp 1", 4, 5000, CardColor::Blue, &[]))
        .add_card(digi("OPP2", "Opp 2", 4, 5000, CardColor::Blue, &[]))
        .add_card(digi("FILL", "Filler", 3, 2000, CardColor::Green, &[]))
        .hand(0, &[ID])
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 2;
    r.game.current_phase = GamePhase::Main;

    let accel = r.place_on_field(0, "ACCEL3", Some(1));
    let o1 = r.place_on_field(1, "OPP1", Some(1));
    let o2 = r.place_on_field(1, "OPP2", Some(1));

    r.play(0, 0).expect("play BT20-043 with -5 cost");
    // Cost 12 - 5 = 7 -> memory 10 - 7 = 3.
    assert_eq!(r.memory(), 3);
    // Both opponent Digimon suspended without prompting.
    assert!(r.game.players[1].battle_area[o1.index as usize].is_suspended);
    assert!(r.game.players[1].battle_area[o2.index as usize].is_suspended);

    // Boost own Digimon +3000 DP, then decline optional attack.
    r.execute_action(0, ATTACK_START + accel.index as u16)
        .expect("boost ACCEL3");
    assert_eq!(r.effective_dp(accel), Some(5000));
    r.execute_action(0, PASS).expect("decline attack");
    assert!(r.pending_selection().is_none());
}

#[test]
fn bt20_043_play_cost_not_reduced_without_accel_digimon() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-043 production YAML")
        .add_card(digi("PLAIN", "Plain", 3, 2000, CardColor::Green, &["Bird"]))
        .add_card(digi("FILL", "Filler", 3, 2000, CardColor::Green, &[]))
        .hand(0, &[ID])
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 2;
    r.game.current_phase = GamePhase::Main;

    r.place_on_field(0, "PLAIN", Some(1));
    r.play(0, 0).expect("play BT20-043 at full cost");
    assert_eq!(r.memory(), -2, "10 - 12 = -2 (no reduction)");
}

#[test]
fn bt20_043_end_of_turn_dna_into_chaosmon_from_hand() {
    let mut chaos = make_test_dna_card("CHAOS", "Chaosmon: Valdur Arm", 6, 6, 0);
    chaos.level = Some(7);
    chaos.dp = Some(15000);
    chaos.colors = vec![CardColor::Yellow];
    chaos.traits = vec!["Unique".into(), "ACCEL".into()];

    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-043 production YAML")
        .add_card(digi("PARTNER6", "BanchoLeomon", 6, 12000, CardColor::Yellow, &["ACCEL"]))
        .add_card(chaos)
        .add_card(digi("FILL", "Filler", 3, 2000, CardColor::Green, &[]))
        .hand(0, &["CHAOS"])
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .security(1, &["FILL"; 3])
        .memory(0)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 2;
    r.game.current_phase = GamePhase::Main;

    r.place_on_field(0, ID, Some(1));
    r.place_on_field(0, "PARTNER6", Some(1));

    // Trigger End of Turn by passing memory to opponent.
    r.pass_turn();
    r.choose_prompt_card("CHAOS", None).expect("pick Chaosmon");
    r.auto_resolve().expect("DNA merge + attack resolves");

    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "CHAOS"));
}
