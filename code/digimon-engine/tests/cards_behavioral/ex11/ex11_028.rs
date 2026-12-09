//! EX11-028 Galemon — Digimon, Lv.4, Green, DP 4000, Cost 4 (Bird Dragon, LIBERATOR).
//!
//! Printed:
//! - Standard digivolve: Green Lv.3 / Cost 2.
//! - [On Play] [When Digivolving] You may suspend 1 Digimon.
//! - [All Turns] [Once Per Turn] When any of your Digimon suspend, if you have
//!   1 or fewer Tamers, you may play 1 [Shoto Kazama] from your hand without
//!   paying the cost.
//! - Inherited: [Your Turn] [Once Per Turn] When this Digimon wins a battle,
//!   gain 1 memory.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::selection::SelectionKind;

const ID: &str = "EX11-028";

fn digimon(id: &str, name: &str, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.level = Some(4);
    c.dp = Some(dp);
    c.play_cost = 4;
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Green];
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c
}

fn runner() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-028 YAML loads")
        .add_card(tamer("SHOTO", "Shoto Kazama"))
        .add_card(tamer("OTHER-TAMER", "Other Tamer"))
        .add_card(digimon("ALLY", "Ally", 4000))
        .add_card(digimon("OPP", "Opp", 3000))
        .add_card(digimon("HOST", "Big Host", 8000))
        .add_card(digimon("F", "Filler", 3000))
        .deck(0, &["F"; 10])
        .deck(1, &["F"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r
}

#[test]
fn ex11_028_on_play_may_suspend_digimon() {
    let mut r = runner();
    let opp = r.place_on_field(1, "OPP", Some(0));
    r.add_to_hand(0, ID);

    r.play(0, 0).expect("Galemon plays");
    let view = r.pending_selection_view().expect("suspend prompt");
    assert!(view.is_optional);
    let pick_opp = *view
        .valid_action_ids
        .iter()
        .filter(|&&a| a != PASS)
        .max()
        .unwrap();
    r.execute_action(0, pick_opp).expect("suspend opp");
    assert!(r.game.players[1].battle_area[opp.index as usize].is_suspended);
}

#[test]
fn ex11_028_all_turns_on_own_suspend_plays_shoto_when_at_most_1_tamer() {
    let mut r = runner();
    let _galemon = r.place_on_field(0, ID, Some(0));
    let ally = r.place_on_field(0, "ALLY", Some(0));
    r.add_to_hand(0, "SHOTO");
    r.add_to_hand(0, "OTHER-TAMER");

    let mem_before = r.memory();
    r.game.suspend_with_cause(ally, true);

    if matches!(
        r.pending_kind(),
        Some(SelectionKind::Replacement | SelectionKind::TriggerOrder)
    ) {
        r.accept_optional_trigger().expect("accept EX11-028 trigger");
    }
    let view = r.pending_selection_view().expect("Shoto play prompt parks");
    assert_eq!(view.kind, SelectionKind::Hand);
    let picks: Vec<u16> = view
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&a| a != PASS)
        .collect();
    assert_eq!(picks.len(), 1, "only [Shoto Kazama] is offered");
    r.execute_action(0, picks[0]).expect("play Shoto Kazama");

    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "SHOTO"));
    assert_eq!(r.memory(), mem_before, "played without paying cost");
}

#[test]
fn ex11_028_does_not_offer_shoto_when_2_tamers_in_play() {
    let mut r = runner();
    let _galemon = r.place_on_field(0, ID, Some(0));
    let ally = r.place_on_field(0, "ALLY", Some(0));
    r.place_on_field(0, "OTHER-TAMER", Some(0));
    r.place_on_field(0, "OTHER-TAMER", Some(0));
    r.add_to_hand(0, "SHOTO");

    r.game.suspend_with_cause(ally, true);
    assert!(
        r.pending_selection().is_none(),
        "must not offer Shoto when controller already has 2 Tamers"
    );
}

#[test]
fn ex11_028_inherited_gains_1_memory_on_battle_win() {
    let mut r = runner();
    let host = r.place_stack(0, &[ID, "HOST"]);
    let opp = r.place_on_field(1, "OPP", Some(0));
    r.game.players[1].battle_area[opp.index as usize].is_suspended = true;

    r.game.memory = 5;
    let mem_before = r.memory();
    r.battle_digimon(host, opp);
    assert_eq!(r.memory(), mem_before + 1);
}
