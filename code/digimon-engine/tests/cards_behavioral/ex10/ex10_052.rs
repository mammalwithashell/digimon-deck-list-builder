//! EX10-052 Lucemon: Chaos Mode — Digimon, Lv.5, Purple/Yellow, Cost 13, 13000 DP.
//! - [Digivolve] [Lucemon]: Cost 5 (standard: Purple/Yellow Lv.4 / Cost 7).
//! - [When Digivolving] [When Attacking] By trashing 1 card in your hand, your opponent
//!   may delete 1 of their Digimon or Tamers. If this effect didn't delete,
//!   <Recovery +1 (Deck)>.
//! - [All Turns] [Once Per Turn] When this Digimon would leave the battle area, your
//!   opponent may delete 1 of their Digimon or Tamers. If this effect didn't delete,
//!   it doesn't leave.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, PlaySource};
use digimon_engine::replacement::ReplacementCause;

const CARD_ID: &str = "EX10-052";

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 5;
    c
}

fn tamer(id: &str, name: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![color];
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c
}

fn setup() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX10-052 compiles")
        .add_card(digimon("LUCEMON", "Lucemon", CardColor::Yellow, 3, 10000))
        .add_card(digimon("OPP-MON", "OppMon", CardColor::Blue, 4, 5000))
        .add_card(tamer("OPP-TAMER", "OppTamer", CardColor::Blue))
        .add_card(digimon("FILLER", "Filler", CardColor::Purple, 3, 2000))
        .deck(0, &["FILLER"; 12])
        .deck(1, &["FILLER"; 12])
        .security(0, &["FILLER"; 2])
        .security(1, &["FILLER"; 3])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);
    r
}

#[test]
fn ex10_052_alt_digivolve_from_lucemon_costs_5_and_wd_recovers_when_opp_declines() {
    let mut r = setup();
    r.place_on_field(1, "OPP-MON", Some(0));
    let base = r.place_on_field(0, "LUCEMON", Some(0));
    r.add_to_hand(0, "FILLER");
    let idx = r.add_to_hand(0, CARD_ID);

    assert!(r
        .game
        .digivolve_from_hand(0, idx, base.index as usize, PlaySource::ByDigivolve));
    assert_eq!(r.memory(), 5, "[Digivolve] [Lucemon]: Cost 5");

    // Player 0 chooses a hand card to trash as cost.
    let v0 = r
        .pending_selection_view()
        .expect("player 0 discard cost prompt");
    assert_eq!(v0.selecting_player, 0);
    let discard = *v0.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, discard).unwrap();

    // Opponent declines deleting their Digimon -> Player 0 triggers <Recovery +1>.
    let v1 = r
        .pending_selection_view()
        .expect("opponent delete prompt");
    assert_eq!(v1.selecting_player, 1);
    assert!(v1.is_optional);
    r.execute_action(1, PASS).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1, "opponent Digimon survives");
    assert_eq!(r.security_count(0), 3, "player 0 recovered +1 security");
}

#[test]
fn ex10_052_wa_opponent_deletes_tamer_skips_recovery() {
    let mut r = setup();
    r.place_on_field(1, "OPP-TAMER", Some(0));
    let me = r.place_on_field(0, CARD_ID, Some(0));
    r.add_to_hand(0, "FILLER");

    let _ = r.attack_player(me, 1, false);

    // Player 0 trashes 1 hand card.
    let v0 = r.pending_selection_view().expect("discard cost prompt");
    assert_eq!(v0.selecting_player, 0);
    let discard = *v0.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, discard).unwrap();

    // Opponent deletes their Tamer -> NO recovery.
    let v1 = r
        .pending_selection_view()
        .expect("opponent delete prompt");
    assert_eq!(v1.selecting_player, 1);
    let pick = *v1.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(1, pick).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 0, "opponent Tamer was deleted");
    assert_eq!(
        r.security_count(0),
        2,
        "effect deleted a Tamer, so no <Recovery +1>"
    );
}

#[test]
fn ex10_052_all_turns_opt_would_leave_stays_when_opp_declines_and_opt_spends() {
    let mut r = setup();
    r.place_on_field(1, "OPP-MON", Some(0));
    let me = r.place_on_field(0, CARD_ID, Some(0));

    // First leave attempt: opponent declines -> EX10-052 doesn't leave!
    r.game
        .delete_permanent_with_cause(me, ReplacementCause::OpponentEffect);
    let v = r
        .pending_selection_view()
        .expect("opponent delete prompt during replacement");
    assert_eq!(v.selecting_player, 1);
    assert!(v.is_optional);
    r.execute_action(1, PASS).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(
        r.battle_area_size(0),
        1,
        "opponent declined, so EX10-052 did not leave"
    );
    assert_eq!(r.battle_area_size(1), 1, "opponent Digimon survived");

    // Second leave attempt in the same turn: OPT already spent -> leaves immediately.
    r.game
        .delete_permanent_with_cause(me, ReplacementCause::OpponentEffect);
    assert!(
        r.pending_selection_view().is_none(),
        "OPT already spent this turn"
    );
    assert_eq!(
        r.battle_area_size(0),
        0,
        "EX10-052 left on second removal attempt in the same turn"
    );
}

#[test]
fn ex10_052_all_turns_would_leave_leaves_when_opp_deletes_tamer() {
    let mut r = setup();
    r.place_on_field(1, "OPP-TAMER", Some(0));
    let me = r.place_on_field(0, CARD_ID, Some(0));

    r.game
        .delete_permanent_with_cause(me, ReplacementCause::OpponentEffect);
    let v = r
        .pending_selection_view()
        .expect("opponent delete prompt during replacement");
    assert_eq!(v.selecting_player, 1);
    let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(1, pick).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 0, "opponent deleted their Tamer");
    assert_eq!(
        r.battle_area_size(0),
        0,
        "opponent deleted a permanent, so EX10-052 leaves the battle area"
    );
}
