//! LM-002 Jellymon — Digimon, Blue, Lv.3, cost 3, 1000 DP. Traits: Mollusk.
//!
//! # Card text (official Bandai DB — data/card_bundles/LM-002.md)
//! [Digivolve] Blue Lv.2: Cost 0
//! [Start of Your Main Phase] If you have 7 or fewer cards in your hand, ＜Draw 1＞.
//! Inherited Effect
//! [When Attacking] If you have 7 or fewer cards in your hand, ＜Draw 1＞.

#![allow(dead_code)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "LM-002";

fn digimon(id: &str, level: u8, color: CardColor) -> CardData {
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
        .expect("LM-002 YAML loads")
        .add_card(make_test_card("FILL", "Filler"))
        .add_card(digimon("HOST", 4, CardColor::Blue))
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(10)
}

#[test]
fn lm_002_start_of_main_draws_at_7_or_fewer_hand_cards_and_skips_at_8() {
    let mut r = builder().hand(0, &["FILL"; 7]).start();
    let me = r.place_on_field(0, CARD_ID, Some(0));
    r.game
        .enqueue_triggered(EffectTiming::StartOfYourMainPhase, TriggerSource::Permanent(me));
    r.game.drain_effect_queue();
    assert_eq!(r.hand_size(0), 8, "drew 1 at 7 cards");

    // At 8 cards: does not draw.
    r.game
        .enqueue_triggered(EffectTiming::StartOfYourMainPhase, TriggerSource::Permanent(me));
    r.game.drain_effect_queue();
    assert_eq!(r.hand_size(0), 8, "did not draw at 8 cards");
}

#[test]
fn lm_002_inherited_when_attacking_draws_at_7_or_fewer_not_opt() {
    let mut r = builder().hand(0, &["FILL"; 6]).start();
    let stack = r.place_stack(0, &[CARD_ID, "HOST"]);

    // 1st attack at 6 cards -> draws to 7.
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(stack));
    r.game.drain_effect_queue();
    assert_eq!(r.hand_size(0), 7);

    // 2nd attack same turn at 7 cards -> draws to 8 (not Once Per Turn).
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(stack));
    r.game.drain_effect_queue();
    assert_eq!(r.hand_size(0), 8);

    // 3rd attack at 8 cards -> does not draw.
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(stack));
    r.game.drain_effect_queue();
    assert_eq!(r.hand_size(0), 8);
}
