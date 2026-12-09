//! EX3-070 Avalon's Gate — Option, Green/Blue, Cost 3.
//!
//! Printed text (official Bandai DB):
//!   [Main] Activate 1 of the effects below. If you have a Digimon with [Examon]
//!     in its name in play, activate all of the effects below instead.
//!     ・Suspend 1 of your opponent's Digimon, and 1 of your Digimon gains
//!       <Piercing> for the turn.
//!     ・Unsuspend 1 of your Digimon.
//!   [Security] Suspend 1 of your opponent's Digimon, and unsuspend 1 of your
//!     Digimon.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword};
use digimon_engine::selection::{OptionPlayResult, SelectionKind};

const ID: &str = "EX3-070";

fn make_mon(id: &str, name: &str, colors: Vec<CardColor>) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(6);
    c.dp = Some(12000);
    c.colors = colors;
    c
}

#[test]
fn ex3_070_main_without_examon_activates_only_chosen_branch() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX3-070 YAML loads")
        .add_card(make_mon("GB-ALLY", "Imperialdramon", vec![CardColor::Green, CardColor::Blue]))
        .add_card(make_mon("OPP", "OppMon", vec![CardColor::Red]))
        .hand(0, &[ID])
        .deck(0, &["OPP"; 6])
        .deck(1, &["OPP"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let ally = r.place_field_stack(0, &["GB-ALLY"], true, 0);
    let opp = r.place_on_field(1, "OPP", Some(0));

    let res = r.game.play_option_from_hand(0, 0);
    assert!(!matches!(res, OptionPlayResult::Invalid));
    assert_eq!(r.pending_kind(), Some(SelectionKind::EffectChoice));

    // Choose branch 0: suspend opp + grant Piercing (does NOT unsuspend ally).
    r.execute_branch(0).expect("choose branch 0");
    let v1 = r.pending_selection_view().expect("suspend opp prompt");
    let p1 = *v1.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, p1).expect("suspend opp");
    let v2 = r.pending_selection_view().expect("piercing target prompt");
    let p2 = *v2.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, p2).expect("grant piercing");

    assert!(r.pending_selection().is_none());
    assert!(r.game.players[1].battle_area[opp.index as usize].is_suspended);
    assert!(r.game.has_keyword(ally, Keyword::Piercing));
    assert!(
        r.game.players[0].battle_area[ally.index as usize].is_suspended,
        "without Examon, branch 1 (unsuspend) must NOT run"
    );
}

#[test]
fn ex3_070_main_with_examon_activates_both_branches_in_chosen_order() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX3-070 YAML loads")
        .add_card(make_mon("EXAMON", "Examon", vec![CardColor::Green, CardColor::Blue]))
        .add_card(make_mon("OPP", "OppMon", vec![CardColor::Red]))
        .hand(0, &[ID])
        .deck(0, &["OPP"; 6])
        .deck(1, &["OPP"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let examon = r.place_field_stack(0, &["EXAMON"], true, 0);
    let opp = r.place_on_field(1, "OPP", Some(0));

    let res = r.game.play_option_from_hand(0, 0);
    assert!(!matches!(res, OptionPlayResult::Invalid));
    assert_eq!(r.pending_kind(), Some(SelectionKind::EffectChoice));

    // Choose branch 1: Unsuspend first, then Suspend + Piercing.
    r.execute_branch(1).expect("choose unsuspend first");
    let v1 = r.pending_selection_view().expect("unsuspend prompt");
    let p1 = *v1.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, p1).expect("unsuspend examon");
    let v2 = r.pending_selection_view().expect("suspend opp prompt");
    let p2 = *v2.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, p2).expect("suspend opp");
    let v3 = r.pending_selection_view().expect("piercing prompt");
    let p3 = *v3.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, p3).expect("grant piercing");

    assert!(r.pending_selection().is_none());
    assert!(!r.game.players[0].battle_area[examon.index as usize].is_suspended);
    assert!(r.game.players[1].battle_area[opp.index as usize].is_suspended);
    assert!(r.game.has_keyword(examon, Keyword::Piercing));
}
