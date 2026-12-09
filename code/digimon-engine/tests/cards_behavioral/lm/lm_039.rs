//! LM-039 Valkyrimon — Digimon, Red/Blue, Lv.6, cost 12, 12000 DP. Traits: Warrior.
//!
//! # Card text (official Bandai DB — data/card_bundles/LM-039.md)
//! [Digivolve] Red Lv.5 / Blue Lv.5: Cost 4
//! [Digivolve] [Silphymon]: Cost 3
//! [When Digivolving] ＜Blitz＞
//! [When Digivolving] [When Attacking] [Once Per Turn] Return 1 of your
//!   opponent's Digimon with 8000 DP or less to the bottom of the deck. If this
//!   effect didn't return, this Digimon gains ＜Security A. +1＞ for the turn.
//! [Your Turn] This Digimon's attack target can't change.

#![allow(dead_code)]

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::{encode_attack, encode_digivolve};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{
    CardColor, CardKind, EffectTiming, GamePhase, Keyword, ModifierType, PlaySource,
};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "LM-039";

fn digimon(id: &str, name: &str, level: u8, dp: i32, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = u16::from(level);
    c.colors = vec![color];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("LM-039 YAML loads")
        .add_card(make_test_card("FILL", "Filler"))
        .add_card(digimon("LV5-RED", "Lv5Red", 5, 7000, CardColor::Red))
        .add_card(digimon("LV5-BLUE", "Lv5Blue", 5, 7000, CardColor::Blue))
        .add_card(digimon("SILPHY", "Silphymon", 5, 8000, CardColor::Yellow))
        .add_card(digimon("LV5-GREEN", "Lv5Green", 5, 7000, CardColor::Green))
        .add_card(digimon("OPP-8K", "Opp8k", 5, 8000, CardColor::Blue))
        .add_card(digimon("OPP-9K", "Opp9k", 6, 9000, CardColor::Blue))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
}

#[test]
fn lm_039_digivolution_routes_and_blitz_and_your_turn_cannot_switch_attack_target() {
    for (base, expected_cost) in [
        ("LV5-RED", Some(4)),
        ("LV5-BLUE", Some(4)),
        ("SILPHY", Some(3)),
        ("LV5-GREEN", None),
    ] {
        let mut r = builder().hand(0, &[CARD_ID]).start();
        r.game.turn_count = 1;
        r.game.current_phase = GamePhase::Main;
        let slot = r.place_on_field(0, base, Some(0)).index as usize;
        let legal = build_action_mask(&r.game, 0)[encode_digivolve(0, slot as u16) as usize] > 0.5;
        assert_eq!(legal, expected_cost.is_some(), "{base}");
        if let Some(cost) = expected_cost {
            let mem = r.memory();
            assert!(r.game.digivolve_from_hand(0, 0, slot, PlaySource::ByHand));
            assert_eq!(mem - r.memory(), cost, "{base} costs {cost}");
        }
    }

    let mut r = builder().start();
    let me = r.place_on_field(0, CARD_ID, Some(0));
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(me, Keyword::Blitz));
    assert!(r.modifiers().has(me, ModifierType::CannotSwitchAttackTarget));

    // Off turn: [Your Turn] aura turns off.
    r.end_turn();
    r.game.tick_declarative_effects();
    assert!(!r.modifiers().has(me, ModifierType::CannotSwitchAttackTarget));
}

#[test]
fn lm_039_returns_opponent_8000_dp_or_less_and_does_not_gain_sa_plus_1() {
    let mut r = builder().start();
    let me = r.place_on_field(0, CARD_ID, Some(0));
    let opp8 = r.place_on_field(1, "OPP-8K", Some(0));
    let opp9 = r.place_on_field(1, "OPP-9K", Some(0));
    let opp_deck_before = r.deck_size(1);

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(me));
    r.game.drain_effect_queue();

    let view = r.pending_selection_view().expect("mandatory bottom-deck pick");
    assert!(!view.is_optional);
    assert!(view.valid_action_ids.contains(&encode_attack(0, opp8.index as u16)));
    assert!(!view.valid_action_ids.contains(&encode_attack(0, opp9.index as u16)));
    r.execute_action(0, encode_attack(0, opp8.index as u16)).unwrap();
    let _ = r.auto_resolve();

    assert_eq!(r.battle_area_size(1), 1, "8000 DP returned, 9000 DP stays");
    assert_eq!(r.deck_size(1), opp_deck_before + 1);
    assert_eq!(r.modifiers().sum(me, ModifierType::SecurityAttackChange), 0);
}

#[test]
fn lm_039_when_nothing_returned_gains_security_attack_plus_1_for_turn_opt() {
    let mut r = builder().start();
    let me = r.place_on_field(0, CARD_ID, Some(0));
    let _opp9 = r.place_on_field(1, "OPP-9K", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(me));
    r.game.drain_effect_queue();
    let _ = r.auto_resolve();

    assert_eq!(r.modifiers().sum(me, ModifierType::SecurityAttackChange), 1);

    // Second trigger same turn: OPT prevents a second +1.
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(me));
    r.game.drain_effect_queue();
    let _ = r.auto_resolve();
    assert_eq!(r.modifiers().sum(me, ModifierType::SecurityAttackChange), 1);
}
