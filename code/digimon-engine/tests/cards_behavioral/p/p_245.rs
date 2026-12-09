//! P-245 Kakkinmon behavioral tests (synthetic boards only).
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::EffectTiming;
use digimon_engine::selection::TriggerSource;

const ID: &str = "P-245";

#[test]
fn p_245_end_of_all_turns_suspends_black_blocker_and_draws_when_hand_lte_7() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("P-245 loads")
        .dsl_card("BT13-061")
        .expect("BT13-061 loads")
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["FILLER"; 4])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let host = r.place_stack(0, &[ID, "BT13-061"]);
    let hand_before = r.hand_size(0);
    assert!(hand_before <= 7);

    r.game.enqueue_triggered(EffectTiming::EndOfYourTurn, TriggerSource::PlayerBattleArea(0));
    r.game.drain_effect_queue();
    while let Some(v) = r.pending_selection_view() {
        let pick = v.valid_action_ids.iter().copied().find(|&a| a != 62).unwrap_or(v.valid_action_ids[0]);
        r.execute_action(v.selecting_player, pick).unwrap();
    }

    assert!(
        r.game.players[0].battle_area[host.index as usize].is_suspended,
        "cost target black Blocker suspended"
    );
    assert_eq!(r.hand_size(0), hand_before + 1, "drew 1 card because hand <= 7");
}

#[test]
fn p_245_does_not_draw_when_hand_gt_7_even_if_cost_paid() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("P-245 loads")
        .dsl_card("BT13-061")
        .expect("BT13-061 loads")
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["FILLER"; 8])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let host = r.place_stack(0, &[ID, "BT13-061"]);
    let hand_before = r.hand_size(0);
    assert_eq!(hand_before, 8);

    r.game.enqueue_triggered(EffectTiming::EndOfYourTurn, TriggerSource::PlayerBattleArea(0));
    r.game.drain_effect_queue();
    while let Some(v) = r.pending_selection_view() {
        let pick = v.valid_action_ids.iter().copied().find(|&a| a != 62).unwrap_or(v.valid_action_ids[0]);
        r.execute_action(v.selecting_player, pick).unwrap();
    }

    assert!(r.game.players[0].battle_area[host.index as usize].is_suspended);
    assert_eq!(r.hand_size(0), 8, "hand > 7 so no draw");
}
