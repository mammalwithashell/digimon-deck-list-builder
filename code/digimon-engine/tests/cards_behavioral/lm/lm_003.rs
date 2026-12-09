//! LM-003 TeslaJellymon — Digimon, Blue, Lv.4, cost 4, 4000 DP. Traits: Mollusk.
//!
//! # Card text (official Bandai DB — data/card_bundles/LM-003.md)
//! [Digivolve] Blue Lv.3: Cost 2
//! [When Attacking] By trashing 1 blue card in your hand, this Digimon can't be
//!   deleted in battle for the turn.
//! Inherited Effect
//! [When Attacking] If you have 7 or fewer cards in your hand, ＜Draw 1＞.

#![allow(dead_code)]

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, ModifierType};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "LM-003";

fn card(id: &str, level: u8, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(1000 * level as i32);
    c.play_cost = u16::from(level);
    c.colors = vec![color];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("LM-003 YAML loads")
        .add_card(make_test_card("FILL", "Filler"))
        .add_card(card("BLUE-CARD", 3, CardColor::Blue))
        .add_card(card("RED-CARD", 3, CardColor::Red))
        .add_card(card("HOST", 5, CardColor::Blue))
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(10)
}

#[test]
fn lm_003_when_attacking_trashes_1_blue_hand_card_for_battle_protection() {
    let mut r = builder().hand(0, &["BLUE-CARD", "RED-CARD"]).start();
    let me = r.place_on_field(0, CARD_ID, Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(me));
    r.game.drain_effect_queue();

    // Accept outer optional trigger if shown, then pick BLUE-CARD.
    if r.pending_selection_view().is_some() {
        let _ = r.accept_optional_trigger();
    }
    if r.pending_selection_view().is_some() {
        let candidates = r.prompt_card_candidates();
        assert_eq!(candidates.len(), 1, "only blue card is selectable: {candidates:?}");
        assert_eq!(candidates[0].1, "BLUE-CARD");
        r.choose_prompt_card("BLUE-CARD", None).unwrap();
    }
    let _ = r.auto_resolve();

    assert_eq!(r.trash_size(0), 1, "trashed BLUE-CARD");
    assert!(r.modifiers().has(me, ModifierType::CannotBeDestroyedByBattle));

    // Expires at end of turn.
    r.end_turn();
    assert!(!r.modifiers().has(me, ModifierType::CannotBeDestroyedByBattle));
}

#[test]
fn lm_003_when_attacking_no_blue_in_hand_or_decline_grants_no_protection() {
    // Only red card in hand -> does not prompt or grant protection.
    let mut r = builder().hand(0, &["RED-CARD"]).start();
    let me = r.place_on_field(0, CARD_ID, Some(0));
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(me));
    r.game.drain_effect_queue();
    assert!(r.pending_selection_view().is_none());
    assert!(!r.modifiers().has(me, ModifierType::CannotBeDestroyedByBattle));

    // Blue card in hand, but player declines -> no trash, no protection.
    let mut r2 = builder().hand(0, &["BLUE-CARD"]).start();
    let me2 = r2.place_on_field(0, CARD_ID, Some(0));
    r2.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(me2));
    r2.game.drain_effect_queue();
    if r2.pending_selection_view().is_some() {
        r2.execute_action(0, PASS).unwrap();
    }
    let _ = r2.auto_resolve();
    assert_eq!(r2.trash_size(0), 0);
    assert!(!r2.modifiers().has(me2, ModifierType::CannotBeDestroyedByBattle));
}

#[test]
fn lm_003_inherited_when_attacking_draws_at_7_or_fewer_hand_cards() {
    let mut r = builder().hand(0, &["FILL"; 7]).start();
    let stack = r.place_stack(0, &[CARD_ID, "HOST"]);
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(stack));
    r.game.drain_effect_queue();
    assert_eq!(r.hand_size(0), 8);
}
