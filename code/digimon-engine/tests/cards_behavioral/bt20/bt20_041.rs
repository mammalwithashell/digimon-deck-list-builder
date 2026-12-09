//! BT20-041 Crowmon — Digimon, Lv.5, Green/Yellow, DP 6000, Cost 6 (Mysterious Bird, ACCEL).
//!
//! - Evo: Green Lv.4 / cost 4; Yellow Lv.4 / cost 4; Lv.4 w/[ACCEL]: cost 3.
//! - [On Play] [When Digivolving] Suspend 1 of your opponent's Digimon and 1 of
//!   your Digimon gets +3000 DP for the turn. Then, 1 of your Digimon may attack.
//! - Inherited: [When Attacking] [Once Per Turn] 1 of your opponent's Digimon
//!   gets -4000 DP for the turn.

use crate::alt_digivolve_support::*;
use digimon_engine::action::space::{ATTACK_START, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};

const ID: &str = "BT20-041";

fn digi(id: &str, name: &str, lv: u8, dp: i32, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(lv);
    c.dp = Some(dp);
    c.colors = vec![color];
    c
}

#[test]
fn bt20_041_alt_digivolve_routes_and_cost_choice() {
    assert_single_route(ID, base("G4", "Green Champ", 4, &[GREEN], &["Bird"]), 4);
    assert_single_route(ID, base("Y4", "Yellow Champ", 4, &[YELLOW], &["Bird"]), 4);
    assert_single_route(ID, base("A4", "Blue Accel", 4, &[BLUE], &["ACCEL"]), 3);
    assert_cost_choice(ID, base("GA4", "Green Accel", 4, &[GREEN], &["ACCEL"]), 3, 4);
    assert_not_offered(ID, base("B4", "Blue Champ", 4, &[BLUE], &["Bird"]));
}

#[test]
fn bt20_041_on_play_suspends_opp_boosts_ally_and_allows_optional_attack() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-041 production YAML")
        .add_card(digi("ALLY", "Ready Ally", 4, 5000, CardColor::Green))
        .add_card(digi("OPP", "Opp Digimon", 5, 7000, CardColor::Blue))
        .add_card(digi("FILL", "Filler", 3, 2000, CardColor::Green))
        .hand(0, &[ID])
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .security(1, &["FILL"; 3])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 2;
    r.game.current_phase = GamePhase::Main;

    let ally = r.place_on_field(0, "ALLY", Some(1));
    let opp = r.place_on_field(1, "OPP", Some(1));

    r.play(0, 0).expect("play BT20-041");

    // 1. Suspend 1 opponent Digimon (mandatory).
    r.execute_action(0, ATTACK_START + opp.index as u16)
        .expect("suspend opp");
    assert!(r.game.players[1].battle_area[opp.index as usize].is_suspended);

    // 2. Give 1 own Digimon +3000 DP for the turn (mandatory).
    r.execute_action(0, ATTACK_START + ally.index as u16)
        .expect("boost ally");
    assert_eq!(r.effective_dp(ally), Some(8000));

    // 3. Optional attack: decline with PASS works cleanly.
    let atk_view = r.pending_selection_view().expect("optional attacker pick");
    assert!(atk_view.is_optional);
    r.execute_action(0, PASS).expect("decline attack");
    assert!(r.pending_selection().is_none());

    // DP boost expires at end of turn.
    r.end_turn();
    assert_eq!(r.effective_dp(ally), Some(5000));
}

#[test]
fn bt20_041_inherited_when_attacking_opt_gives_minus_4000_dp() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-041 production YAML")
        .add_card(digi("HOST", "Host Mega", 6, 12000, CardColor::Green))
        .add_card(digi("OPP", "Opp Digimon", 5, 9000, CardColor::Blue))
        .add_card(digi("FILL", "Filler", 3, 2000, CardColor::Green))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .security(1, &["FILL"; 3])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 2;
    r.game.current_phase = GamePhase::Main;

    let host = r.place_stack(0, &[ID, "HOST"]);
    let opp = r.place_on_field(1, "OPP", Some(1));

    let _ = r.attack_player(host, 1, false);
    r.execute_action(0, ATTACK_START + opp.index as u16)
        .expect("pick opp Digimon for -4000 DP");
    r.auto_resolve().expect("finish attack");

    assert_eq!(r.effective_dp(opp), Some(5000));
}
