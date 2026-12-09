//! EX2-038 Justimon Blitz Arm — Digimon, Lv.6, Black, DP 11000, Cost 12.
//!
//! Printed text (official Bandai DB — data/card_bundles/EX2-038.md):
//!   [When Digivolving] Activate 1 of the effects below.
//!   ・This Digimon gets +2000 DP for the turn.
//!   ・Unsuspend this Digimon.
//!   ・Delete 1 of your opponent's Digimon with a play cost of 5 or less.
//!   [When Attacking] [Once Per Turn] For each Tamer you have in play, activate
//!   this Digimon's [When Digivolving] effect.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::{SelectionKind, TriggerSource};

fn digimon(id: &str, cost: u16, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Black];
    c.level = Some(4);
    c.play_cost = cost;
    c.dp = Some(dp);
    c
}

fn tamer(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Black];
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c
}

fn setup() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card("EX2-038")
        .expect("EX2-038 YAML compiles")
        .add_card(digimon("OPP-C5", 5, 5000))
        .add_card(digimon("OPP-C6", 6, 7000))
        .add_card(tamer("TAMER-A"))
        .add_card(tamer("TAMER-B"))
        .add_card(digimon("PAD", 3, 2000))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .security(1, &["PAD"; 3])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);
    r
}

#[test]
fn ex2_038_when_digivolving_mode_0_gives_plus_2000_dp() {
    let mut r = setup();
    let justimon = r.place_on_field(0, "EX2-038", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(justimon));
    r.game.drain_effect_queue();

    r.assert_prompt(SelectionKind::EffectChoice, false, 0);
    r.execute_branch(0).expect("choose +2000 DP");
    assert_eq!(r.effective_dp(justimon), Some(13000));
}

#[test]
fn ex2_038_when_digivolving_mode_1_unsuspends_self() {
    let mut r = setup();
    let justimon = r.place_field_stack(0, &["EX2-038"], true, 0);
    assert!(r.game.players[0].battle_area[justimon.index as usize].is_suspended);

    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(justimon));
    r.game.drain_effect_queue();

    r.assert_prompt(SelectionKind::EffectChoice, false, 0);
    r.execute_branch(1).expect("choose Unsuspend");
    assert!(!r.game.players[0].battle_area[justimon.index as usize].is_suspended);
}

#[test]
fn ex2_038_when_digivolving_mode_2_deletes_only_cost_5_or_less() {
    let mut r = setup();
    let justimon = r.place_on_field(0, "EX2-038", Some(0));
    r.place_on_field(1, "OPP-C5", Some(0));
    r.place_on_field(1, "OPP-C6", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(justimon));
    r.game.drain_effect_queue();

    r.assert_prompt(SelectionKind::EffectChoice, false, 0);
    r.execute_branch(2).expect("choose Delete cost <= 5");

    let sel = r.pending_selection_view().expect("delete target prompt");
    assert_eq!(
        sel.valid_action_ids.len(),
        1,
        "only play cost 5 Digimon should be eligible"
    );
    r.execute_action(0, sel.valid_action_ids[0])
        .expect("delete OPP-C5");

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-C6"
    );
}

#[test]
fn ex2_038_when_attacking_refires_when_digivolving_once_per_tamer() {
    let mut r = setup();
    let justimon = r.place_field_stack(0, &["EX2-038"], true, 0);
    r.place_on_field(0, "TAMER-A", Some(0));
    r.place_on_field(0, "TAMER-B", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(justimon));
    r.game.drain_effect_queue();

    // Tamer 1 activation: choose +2000 DP
    r.assert_prompt(SelectionKind::EffectChoice, false, 0);
    r.execute_branch(0).expect("first activation: +2000 DP");
    // Tamer 2 activation: choose Unsuspend
    r.assert_prompt(SelectionKind::EffectChoice, false, 0);
    r.execute_branch(1).expect("second activation: Unsuspend");

    assert!(r.pending_selection().is_none());
    assert_eq!(r.effective_dp(justimon), Some(13000));
    assert!(!r.game.players[0].battle_area[justimon.index as usize].is_suspended);
}
