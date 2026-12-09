//! EX6-005 Kakkinmon — Digi-Egg, Lv.2, Black, Armor.
//! Inherited: [Start of Your Main Phase] By returning 1 card with the
//! [Legend-Arms] trait from this Digimon's digivolution cards to the hand,
//! gain 1 memory.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "EX6-005";

fn digimon(id: &str, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Black];
    c.level = Some(level);
    c.dp = Some(dp);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn ex6_005_inherited_returns_legend_arms_source_to_hand_and_gains_1_memory() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-005 compiles")
        .add_card(digimon("LA-SRC", 3, 2000, &["Legend-Arms"]))
        .add_card(digimon("HOST", 4, 5000, &["Armor"]))
        .add_card(digimon("FILLER", 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(2)
        .start();
    r.skip_mulligan();

    let host = r.place_stack(0, &[CARD_ID, "LA-SRC", "HOST"]);
    let hand_before = r.hand_size(0);
    let mem_before = r.memory();

    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(host),
    );
    r.game.drain_effect_queue();
    assert!(r.pending_is_optional(), "returning source is optional");
    r.accept_optional_trigger().unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), mem_before + 1, "must gain 1 memory");
    assert_eq!(r.hand_size(0), hand_before + 1, "LA-SRC returned to hand");
    let stack = &r.game.players[0].battle_area[host.index as usize].card_sources;
    assert_eq!(stack.len(), 2, "LA-SRC removed from digivolution stack");
}

#[test]
fn ex6_005_inherited_does_not_trigger_without_legend_arms_source_and_can_decline() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-005 compiles")
        .add_card(digimon("PLAIN-SRC", 3, 2000, &["Machine"]))
        .add_card(digimon("LA-SRC", 3, 2000, &["Legend-Arms"]))
        .add_card(digimon("HOST", 4, 5000, &["Armor"]))
        .add_card(digimon("FILLER", 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(2)
        .start();
    r.skip_mulligan();

    // Negative: no Legend-Arms source -> no prompt and no memory gain.
    let no_la = r.place_stack(0, &[CARD_ID, "PLAIN-SRC", "HOST"]);
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(no_la),
    );
    r.game.drain_effect_queue();
    assert!(r.pending_selection().is_none(), "no prompt when no Legend-Arms source");
    assert_eq!(r.memory(), 2);

    // Decline path: Legend-Arms source present, player declines -> no memory gain.
    let with_la = r.place_stack(0, &[CARD_ID, "LA-SRC", "HOST"]);
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(with_la),
    );
    r.game.drain_effect_queue();
    assert!(r.pending_is_optional());
    r.decline_optional_trigger().unwrap();
    assert_eq!(r.memory(), 2);
    assert_eq!(
        r.game.players[0].battle_area[with_la.index as usize].card_sources.len(),
        3
    );
}
