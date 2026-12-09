//! EX11-031 Vespamon — Digimon, Lv.5, Green/Black, DP 8000, Cost 8
//! (Cyborg, X Antibody, Royal Base, LIBERATOR, Insectoid).
//!
//! Printed:
//! - Standard digivolve: Green Lv.4 / Cost 4 OR Black Lv.4 / Cost 4.
//! - Alt digivolve: [Digivolve] Lv.4 w/[Royal Base] trait: Cost 3.
//! - {Security} [Opponent's Turn] All of your [Royal Base] trait Digimon gain
//!   <Blocker>.
//! - [On Play] [When Digivolving] For each of your face-up security cards,
//!   suspend 1 of your opponent's Digimon or Tamers. Then, 1 of their Digimon
//!   or Tamers can't unsuspend until their turn ends.
//! - Inherited: [All Turns] [Once Per Turn] When any of your [Royal Base]
//!   trait Digimon would leave the battle area other than by your effects, by
//!   flipping your top face-up security card face down, 1 of those Digimon
//!   doesn't leave.

use crate::alt_digivolve_support::*;
use digimon_engine::action::space::{PASS, REPLACEMENT_ACCEPT};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword, ModifierType};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::SelectionKind;

const ID: &str = "EX11-031";

fn digimon(id: &str, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn tamer(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Green];
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c
}

#[test]
fn ex11_031_digivolve_routes_and_cost_choice() {
    assert_single_route(ID, base("G4", "Green Champ", 4, &[GREEN], &["Beast"]), 4);
    assert_single_route(ID, base("K4", "Black Champ", 4, &[BLACK], &["Beast"]), 4);
    assert_single_route(ID, base("RB4-B", "Blue RB", 4, &[BLUE], &["Royal Base"]), 3);
    assert_cost_choice(ID, base("RB4-G", "Green RB", 4, &[GREEN], &["Royal Base"]), 3, 4);
    assert_not_offered(ID, base("B4", "Blue Champ", 4, &[BLUE], &["Beast"]));
}

#[test]
fn ex11_031_security_face_up_grants_blocker_on_opponents_turn_only() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-031 YAML loads")
        .add_card(digimon("RB", 4, 4000, &["Royal Base"]))
        .add_card(digimon("PLAIN", 4, 4000, &["Beast"]))
        .security(0, &[ID])
        .deck(0, &["PLAIN"; 8])
        .start();
    r.skip_mulligan();

    let rb = r.place_on_field(0, "RB", Some(0));
    let plain = r.place_on_field(0, "PLAIN", Some(0));

    r.game.turn_player_idx = 1;
    r.game.tick_declarative_effects();
    assert!(!r.game.has_keyword(rb, Keyword::Blocker));

    let idx = r.game.players[0].security[0].card_index;
    r.game.players[0].face_up_security.insert(idx);
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(rb, Keyword::Blocker));
    assert!(!r.game.has_keyword(plain, Keyword::Blocker));

    r.game.turn_player_idx = 0;
    r.game.tick_declarative_effects();
    assert!(!r.game.has_keyword(rb, Keyword::Blocker));
}

#[test]
fn ex11_031_on_play_suspends_per_face_up_security_then_locks_one_until_opp_turn_ends() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-031 YAML loads")
        .add_card(digimon("OPP-D1", 4, 4000, &["Beast"]))
        .add_card(digimon("OPP-D2", 4, 4000, &["Beast"]))
        .add_card(tamer("OPP-T1"))
        .add_card(digimon("SEC-1", 3, 2000, &["Beast"]))
        .add_card(digimon("SEC-2", 3, 2000, &["Beast"]))
        .add_card(digimon("SEC-3", 3, 2000, &["Beast"]))
        .security(0, &["SEC-1", "SEC-2", "SEC-3"])
        .hand(0, &[ID])
        .deck(0, &["SEC-1"; 8])
        .deck(1, &["SEC-1"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    // 2 of 3 security cards face up -> must suspend exactly 2 opponent Digimon/Tamers.
    let s0 = r.game.players[0].security[0].card_index;
    let s1 = r.game.players[0].security[1].card_index;
    r.game.players[0].face_up_security.insert(s0);
    r.game.players[0].face_up_security.insert(s1);

    let opp_d1 = r.place_on_field(1, "OPP-D1", Some(0));
    let opp_d2 = r.place_on_field(1, "OPP-D2", Some(0));
    let opp_t1 = r.place_on_field(1, "OPP-T1", Some(0));

    r.play(0, 0).expect("Vespamon plays");

    // Pick 2 opponent permanents to suspend (mandatory min(2, 3) = 2; no early PASS).
    for step in 0..2 {
        let view = r
            .pending_selection_view()
            .expect("suspend multi-select prompt");
        assert!(
            matches!(view.kind, SelectionKind::OppField),
            "step {step}: expected OppField, got {:?}",
            view.kind
        );
        assert!(
            !view.is_optional && !view.valid_action_ids.contains(&PASS),
            "step {step}: cannot stop before picking 2 targets"
        );
        let action = if step == 0 {
            view.valid_action_ids[0] // OPP-D1
        } else {
            *view.valid_action_ids.last().unwrap() // OPP-T1
        };
        r.execute_action(0, action).expect("pick target to suspend");
    }
    // Finish multi-select if confirmation step is presented.
    if let Some(view) = r.pending_selection_view() {
        if matches!(view.kind, SelectionKind::CountCappedMultiSelect { .. }) {
            r.execute_action(0, PASS).expect("confirm 2 picks");
        }
    }

    assert!(r.game.players[1].battle_area[opp_d1.index as usize].is_suspended);
    assert!(!r.game.players[1].battle_area[opp_d2.index as usize].is_suspended);
    assert!(r.game.players[1].battle_area[opp_t1.index as usize].is_suspended);

    // Step 2: mandatory single pick for CannotUnsuspend until opponent's turn ends.
    let lock_view = r
        .pending_selection_view()
        .expect("CannotUnsuspend target selection");
    assert_eq!(lock_view.kind, SelectionKind::OppField);
    assert!(!lock_view.is_optional);
    assert_eq!(lock_view.valid_action_ids.len(), 3, "all 3 opp Digimon/Tamers are valid stun targets");
    let lock_tamer = *lock_view.valid_action_ids.last().unwrap();
    r.execute_action(0, lock_tamer).expect("lock OPP-T1");

    assert!(r.game.modifiers.has(opp_t1, ModifierType::CannotUnsuspend));
    assert!(!r.game.modifiers.has(opp_d1, ModifierType::CannotUnsuspend));

    // Persists through opponent's turn, expires at end of opponent's turn.
    r.end_turn();
    assert!(r.game.modifiers.has(opp_t1, ModifierType::CannotUnsuspend));
    r.end_turn();
    assert!(!r.game.modifiers.has(opp_t1, ModifierType::CannotUnsuspend));
}

#[test]
fn ex11_031_on_play_with_zero_face_up_security_still_locks_one_target() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-031 YAML loads")
        .add_card(digimon("OPP-D1", 4, 4000, &["Beast"]))
        .add_card(digimon("FILL", 3, 2000, &["Beast"]))
        .hand(0, &[ID])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let opp_d1 = r.place_on_field(1, "OPP-D1", Some(0));

    r.play(0, 0).expect("Vespamon plays with 0 face-up security");

    // Suspend step skips cleanly (max = 0) straight to the mandatory stun pick.
    let lock_view = r
        .pending_selection_view()
        .expect("stun pick runs even with 0 face-up security");
    assert_eq!(lock_view.kind, SelectionKind::OppField);
    assert!(!lock_view.is_optional);
    r.execute_action(0, lock_view.valid_action_ids[0])
        .expect("lock OPP-D1");

    assert!(!r.game.players[1].battle_area[opp_d1.index as usize].is_suspended);
    assert!(r.game.modifiers.has(opp_d1, ModifierType::CannotUnsuspend));
}

#[test]
fn ex11_031_inherited_protects_royal_base_digimon_by_flipping_top_face_up_security_opt() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-031 YAML loads")
        .add_card(digimon("HOST", 6, 12000, &["Royal Base"]))
        .add_card(digimon("RB-ALLY", 4, 4000, &["Royal Base"]))
        .add_card(digimon("PLAIN", 4, 4000, &["Beast"]))
        .add_card(digimon("SEC-1", 3, 2000, &["Beast"]))
        .add_card(digimon("SEC-2", 3, 2000, &["Beast"]))
        .security(0, &["SEC-1", "SEC-2"])
        .deck(0, &["SEC-1"; 8])
        .start();
    r.skip_mulligan();

    let s1 = r.game.players[0].security[0].card_index;
    let s2 = r.game.players[0].security[1].card_index;
    r.game.players[0].face_up_security.insert(s1);
    r.game.players[0].face_up_security.insert(s2);

    let _host = r.place_stack(0, &[ID, "HOST"]);
    let rb_ally = r.place_on_field(0, "RB-ALLY", Some(0));
    let plain = r.place_on_field(0, "PLAIN", Some(0));

    // Plain Digimon is not protected.
    r.game
        .delete_permanent_with_cause(plain, ReplacementCause::OpponentEffect);
    assert!(r.pending_selection().is_none());
    assert_eq!(r.battle_area_size(0), 2);

    // Opponent-effect deletion of [Royal Base] ally offers protection; accept flips top face-up security face down.
    r.game
        .delete_permanent_with_cause(rb_ally, ReplacementCause::OpponentEffect);
    let view = r
        .pending_selection_view()
        .expect("inherited leave prevention must offer");
    assert_eq!(view.kind, SelectionKind::Replacement);
    assert!(view.is_optional);
    r.execute_action(0, REPLACEMENT_ACCEPT)
        .expect("accept inherited protection");
    r.auto_resolve().expect("finish prevented deletion");

    assert_eq!(r.battle_area_size(0), 2, "RB-ALLY survives");
    assert!(!r.game.players[0].face_up_security.contains(&s2));
    assert!(r.game.players[0].face_up_security.contains(&s1));

    // Second opponent-effect deletion same turn -> OPT prevents re-use.
    r.game
        .delete_permanent_with_cause(rb_ally, ReplacementCause::OpponentEffect);
    assert!(r.pending_selection().is_none(), "ESS OPT prevents second save");
    assert_eq!(r.battle_area_size(0), 1);
    assert!(r.game.players[0].face_up_security.contains(&s1));
}
