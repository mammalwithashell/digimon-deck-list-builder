//! BT20-033 LoaderLeomon — Digimon, Lv.5, Yellow/Black, DP 6000, Cost 6 (Machine, ACCEL).
//!
//! - Evo: Yellow Lv.4 / cost 4; Black Lv.4 / cost 4; Lv.4 w/[ACCEL]: cost 3.
//! - [On Play] [When Digivolving] Until the end of your opponent's turn, 1 of
//!   their Digimon can't activate [When Digivolving] effects and gets -3000 DP.
//! - Inherited: [Opponent's Turn] [Once Per Turn] When one of your opponent's
//!   Digimon attacks, you may change the attack target to this Digimon.

use crate::alt_digivolve_support::*;
use digimon_engine::action::space::ATTACK_START;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, ModifierType};

const ID: &str = "BT20-033";

fn digi(id: &str, name: &str, lv: u8, dp: i32, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(lv);
    c.dp = Some(dp);
    c.colors = vec![color];
    c
}

#[test]
fn bt20_033_alt_digivolve_routes_and_cost_choice() {
    assert_single_route(ID, base("Y4", "Yellow Champ", 4, &[YELLOW], &["Beast"]), 4);
    assert_single_route(ID, base("K4", "Black Champ", 4, &[BLACK], &["Beast"]), 4);
    assert_single_route(ID, base("A4", "Blue Accel", 4, &[BLUE], &["ACCEL"]), 3);
    assert_cost_choice(ID, base("YA4", "Yellow Accel", 4, &[YELLOW], &["ACCEL"]), 3, 4);
    assert_not_offered(ID, base("B4", "Blue Champ", 4, &[BLUE], &["Beast"]));
}

#[test]
fn bt20_033_on_play_applies_cannot_activate_wd_and_minus_3000_until_opp_turn_end() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-033 production YAML")
        .add_card(digi("OPP", "Opp Digimon", 5, 7000, CardColor::Blue))
        .add_card(digi("FILL", "Filler", 3, 2000, CardColor::Yellow))
        .hand(0, &[ID])
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let opp = r.place_on_field(1, "OPP", Some(0));
    r.play(0, 0).expect("play BT20-033");

    let view = r.pending_selection_view().expect("mandatory opp target");
    assert!(!view.is_optional);
    r.execute_action(0, ATTACK_START + opp.index as u16)
        .expect("pick opp Digimon");

    assert_eq!(r.effective_dp(opp), Some(4000));
    assert!(r
        .modifiers()
        .has(opp, ModifierType::CannotActivateWhenDigivolvingEffects));

    // Persists through opponent's turn; expires when opponent's turn ends.
    r.end_turn();
    assert_eq!(r.effective_dp(opp), Some(4000));
    assert!(r
        .modifiers()
        .has(opp, ModifierType::CannotActivateWhenDigivolvingEffects));
    r.end_turn();
    assert_eq!(r.effective_dp(opp), Some(7000));
    assert!(!r
        .modifiers()
        .has(opp, ModifierType::CannotActivateWhenDigivolvingEffects));
}

#[test]
fn bt20_033_inherited_redirects_opponent_attack_to_host_once_per_turn() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-033 production YAML")
        .add_card(digi("HOST", "Host Mega", 6, 12000, CardColor::Yellow))
        .add_card(digi("ATK1", "Opp Attacker 1", 5, 6000, CardColor::Red))
        .add_card(digi("ATK2", "Opp Attacker 2", 5, 6000, CardColor::Red))
        .add_card(digi("FILL", "Filler", 3, 2000, CardColor::Yellow))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .security(0, &["FILL"; 3])
        .security(1, &["FILL"; 3])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let _host = r.place_stack(0, &[ID, "HOST"]);
    let atk1 = r.place_on_field(1, "ATK1", Some(0));
    let atk2 = r.place_on_field(1, "ATK2", Some(0));

    // Switch to opponent's turn (player 1).
    r.end_turn();
    assert_eq!(r.turn_player(), 1);
    r.game.current_phase = GamePhase::Main;

    let _ = r.attack_player(atk1, 0, false);
    r.accept_optional_trigger()
        .expect("player 0 accepts redirect to host");
    r.auto_resolve().expect("battle resolves against 12000 DP host");

    // Attacker 1 (6000 DP) lost battle to redirected 12000 DP host; security untouched!
    assert_eq!(r.security_count(0), 3);
    assert_eq!(r.battle_area_size(1), 1);

    // Once Per Turn: second attack in same turn does not trigger redirect.
    // atk1 was deleted in battle, shifting atk2 to battle_area index 0.
    let _ = atk2;
    let atk2_live = r.perm_handle(1, 0);
    let _ = r.attack_player(atk2_live, 0, false);
    assert!(r.pending_selection().is_none());
    assert_eq!(r.security_count(0), 2);
}
