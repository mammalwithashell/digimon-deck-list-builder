//! BT13-046 Kentaurosmon — behavioral tests.
//!
//! [On Play][When Digivolving] If there're 6 or fewer total cards in both
//!   players' security stacks, gain 3 memory, and reveal 1 card in your hand.
//!   If it's yellow, place it on top of your security stack face down. If it's
//!   not, return it to the hand.
//! [When Attacking][Once Per Turn] By trashing the top card of your security
//!   stack, unsuspend this Digimon, and 1 of your opponent's Digimon gets
//!   -7000 DP for the turn.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT13-046";

fn mon(id: &str, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(5);
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = 7;
    c
}

#[test]
fn bt13_046_on_play_gains_3_and_places_yellow_card_on_top_security_or_keeps_non_yellow() {
    // 1. Yellow card revealed -> placed on top of security face down.
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT13-046 loads")
        .add_card(mon("YEL", CardColor::Yellow, 5000))
        .add_card(mon("RED", CardColor::Red, 5000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(0, &["FILLER"; 3])
        .security(1, &["FILLER"; 3])
        .hand(0, &["YEL"])
        .memory(0)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let k = r.place_on_field(0, ID, Some(0));
    r.fire_on_play(0, k.index as usize);
    while let Some(v) = r.pending_selection_view() {
        let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
        r.execute_action(v.selecting_player, pick).unwrap();
    }
    assert_eq!(r.memory(), 3, "gained 3 memory");
    assert_eq!(r.hand_size(0), 0, "yellow card moved from hand");
    assert_eq!(r.security_count(0), 4, "placed on top of security");
    assert_eq!(
        r.game.players[0].security.last().unwrap().card_id(&r.game.card_data),
        "YEL"
    );

    // 2. Non-yellow card revealed -> stays in hand, still gains 3 memory.
    let mut r2 = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("RED", CardColor::Red, 5000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(0, &["FILLER"; 3])
        .security(1, &["FILLER"; 3])
        .hand(0, &["RED"])
        .memory(0)
        .start();
    r2.skip_mulligan();
    r2.set_first_player(0);
    let k2 = r2.place_on_field(0, ID, Some(0));
    r2.fire_on_play(0, k2.index as usize);
    while let Some(v) = r2.pending_selection_view() {
        let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
        r2.execute_action(v.selecting_player, pick).unwrap();
    }
    assert_eq!(r2.memory(), 3);
    assert_eq!(r2.hand_size(0), 1, "non-yellow card returned to hand");
    assert_eq!(r2.security_count(0), 3);

    // 3. Total security > 6 (4 + 3 = 7) -> does NOT trigger.
    let mut r3 = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("YEL", CardColor::Yellow, 5000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(0, &["FILLER"; 4])
        .security(1, &["FILLER"; 3])
        .hand(0, &["YEL"])
        .memory(0)
        .start();
    r3.skip_mulligan();
    let k3 = r3.place_on_field(0, ID, Some(0));
    r3.fire_on_play(0, k3.index as usize);
    assert!(r3.pending_selection_view().is_none());
    assert_eq!(r3.memory(), 0);
}

#[test]
fn bt13_046_when_attacking_trashes_top_sec_to_unsuspend_and_debuff_7000_opt() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("OPP", CardColor::Red, 10000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(0, &["FILLER"; 2])
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let k = r.place_on_field(0, ID, Some(0));
    r.game.players[0].battle_area[0].is_suspended = true;
    let opp = r.place_on_field(1, "OPP", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(k));
    r.game.drain_effect_queue();
    while let Some(v) = r.pending_selection_view() {
        let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
        r.execute_action(v.selecting_player, pick).unwrap();
    }
    assert_eq!(r.security_count(0), 1, "trashed 1 top security");
    assert!(!r.game.players[0].battle_area[0].is_suspended, "unsuspended self");
    assert_eq!(r.effective_dp(opp), Some(3000), "10000 - 7000 = 3000 DP");

    // OPT: second WhenAttacking must not fire.
    r.game.players[0].battle_area[0].is_suspended = true;
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(k));
    r.game.drain_effect_queue();
    assert!(r.pending_selection_view().is_none());
    assert_eq!(r.security_count(0), 1);
}
