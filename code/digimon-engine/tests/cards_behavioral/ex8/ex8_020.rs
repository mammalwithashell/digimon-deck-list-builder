//! EX8-020 Dolphmon — Digimon, Blue, Lv.4, cost 4, 4000 DP. Traits: Sea Animal, DS.
//!
//! # Card text (official Bandai DB — data/card_bundles/EX8-020.md)
//! [Digivolve] Blue Lv.3: Cost 1
//! [Digivolve] Lv.3 w/[DS] trait: Cost 1
//! Inherited Effect
//! [When Attacking] [Once Per Turn] If you have 7 or fewer cards in your hand, ＜Draw 1＞.

#![allow(dead_code)]

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, PlaySource};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "EX8-020";

fn digimon(id: &str, level: u8, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(1000 * level as i32);
    c.play_cost = u16::from(level);
    c.colors = vec![color];
    c.traits = traits.iter().map(|t| (*t).to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX8-020 YAML loads")
        .add_card(make_test_card("FILL", "Filler"))
        .add_card(digimon("LV3-BLUE", 3, CardColor::Blue, &["Beast"]))
        .add_card(digimon("LV3-RED-DS", 3, CardColor::Red, &["DS"]))
        .add_card(digimon("LV3-RED", 3, CardColor::Red, &["Beast"]))
        .add_card(digimon("HOST", 5, CardColor::Blue, &["DS"]))
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .security(1, &["FILL"; 3])
        .memory(10)
}

#[test]
fn ex8_020_digivolves_from_blue_lv3_or_any_color_ds_lv3_for_1() {
    for (base, expected) in [
        ("LV3-BLUE", true),
        ("LV3-RED-DS", true),
        ("LV3-RED", false),
    ] {
        let mut r = builder().hand(0, &[CARD_ID]).start();
        r.game.turn_count = 1;
        r.game.current_phase = GamePhase::Main;
        let slot = r.place_on_field(0, base, Some(0)).index as usize;
        let legal = build_action_mask(&r.game, 0)[encode_digivolve(0, slot as u16) as usize] > 0.5;
        assert_eq!(legal, expected, "{base}");
        if expected {
            let mem = r.memory();
            assert!(r.game.digivolve_from_hand(0, 0, slot, PlaySource::ByHand));
            assert_eq!(mem - r.memory(), 1, "{base} costs 1");
        }
    }
}

#[test]
fn ex8_020_inherited_draws_1_at_7_or_fewer_hand_cards_once_per_turn() {
    let mut r = builder().hand(0, &["FILL"; 7]).start();
    let stack = r.place_stack(0, &[CARD_ID, "HOST"]);
    assert_eq!(r.hand_size(0), 7);

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(stack));
    r.game.drain_effect_queue();
    assert_eq!(r.hand_size(0), 8, "drew 1 card at hand size 7");

    // Second attack same turn: OPT prevents a second draw even if hand drops <= 7.
    r.game.players[0].hand.truncate(5);
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(stack));
    r.game.drain_effect_queue();
    assert_eq!(r.hand_size(0), 5, "OPT suppresses second draw in same turn");
}

#[test]
fn ex8_020_inherited_does_not_draw_at_8_hand_cards() {
    let mut r = builder().hand(0, &["FILL"; 8]).start();
    let stack = r.place_stack(0, &[CARD_ID, "HOST"]);
    assert_eq!(r.hand_size(0), 8);

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(stack));
    r.game.drain_effect_queue();
    assert_eq!(r.hand_size(0), 8, "8 cards in hand fails <= 7 check");
}
