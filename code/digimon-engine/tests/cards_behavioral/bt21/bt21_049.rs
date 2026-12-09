//! BT21-049 Woodmon — Digimon, Lv.4, Green, Cost 5, DP 5000.
//! Traits: Vegetation, WG.
//!
//! [Digivolve] Lv.3 w/[WG] trait: Cost 2
//! [On Play] [When Digivolving] You may suspend 1 Digimon.
//! [All Turns] [Once Per Turn] When any of your opponent's Digimon are played,
//! if this Digimon is suspended, suspend 1 of your opponent's Digimon.
//! Inherited: <Piercing>

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, Keyword};
use digimon_engine::selection::SelectionKind;

fn make_opp_digimon(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.colors = vec![CardColor::Red];
    c.level = Some(3);
    c.play_cost = 2;
    c
}

fn make_plain_lv5(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.level = Some(5);
    c
}

#[test]
fn bt21_049_on_play_may_suspend_1_digimon() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-049")
        .expect("BT21-049 registered")
        .add_card(make_opp_digimon("OPP-1"))
        .hand(0, &["BT21-049"])
        .memory(6)
        .start();

    let opp = r.place_on_field(1, "OPP-1", Some(0));
    r.play(0, 0).expect("play BT21-049");
    r.assert_prompt(SelectionKind::AnyField, true, 0);
    r.choose_prompt_card("OPP-1", None).unwrap();
    let _ = r.auto_resolve();
    assert!(r.game.players[1].battle_area[opp.index as usize].is_suspended);
}

#[test]
fn bt21_049_all_turns_opt_suspends_opponent_digimon_only_when_woodmon_is_suspended() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-049")
        .expect("BT21-049 registered")
        .add_card(make_opp_digimon("OPP-A"))
        .add_card(make_opp_digimon("OPP-B"))
        .hand(1, &["OPP-A", "OPP-B"])
        .deck(0, &["OPP-A", "OPP-A"])
        .deck(1, &["OPP-A", "OPP-A"])
        .memory(5)
        .start();

    let woodmon = r.place_on_field(0, "BT21-049", Some(0));

    // Move to opponent's turn with Woodmon UNSUSPENDED: must not trigger.
    r.end_turn();
    r.play(1, 0).expect("opponent plays OPP-A");
    assert!(
        r.pending_selection().is_none(),
        "unsuspended Woodmon must not trigger on opponent play"
    );

    // Suspend Woodmon and have opponent play OPP-B: triggers and suspends 1 opponent Digimon.
    r.game.players[0].battle_area[woodmon.index as usize].is_suspended = true;
    r.play(1, 0).expect("opponent plays OPP-B");
    r.assert_prompt(SelectionKind::OppField, false, 0);
    r.choose_prompt_card("OPP-B", None).unwrap();
    let _ = r.auto_resolve();

    let opp_b_perm = r.game.players[1]
        .battle_area
        .iter()
        .find(|p| p.top_card().card_id(&r.game.card_data) == "OPP-B")
        .expect("OPP-B on field");
    assert!(opp_b_perm.is_suspended, "Woodmon suspended OPP-B");
}

#[test]
fn bt21_049_inherited_grants_piercing() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-049")
        .expect("BT21-049 registered")
        .add_card(make_plain_lv5("HOST"))
        .memory(5)
        .start();

    let host = r.place_stack(0, &["BT21-049", "HOST"]);
    assert!(r.game.has_keyword(host, Keyword::Piercing));
}
