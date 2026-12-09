//! LM-041 Regalecusmon — Digimon, Blue/Black, Lv.6, cost 12, 12000 DP.
//! Traits: Aquatic, DS. Attribute: Virus.
//!
//! # Card text (official Bandai DB — data/card_bundles/LM-041.md)
//! [Digivolve] Blue Lv.5 / Black Lv.5: Cost 4
//! [Digivolve] Lv.5 w/[DS] trait: Cost 3
//! [On Play] [When Digivolving] 1 of your Digimon with the [DS] trait unsuspends.
//! [When Digivolving] [When Attacking] [Once Per Turn] If you have 1 or more
//!   memory, your opponent adds their top security card to the hand. Then, if
//!   you have 1 or less, until your opponent's turn ends, 1 of their Digimon or
//!   Tamers can't suspend.

#![allow(dead_code)]

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::{encode_attack, encode_digivolve};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{
    CardColor, CardKind, EffectTiming, GamePhase, ModifierType, PlaySource,
};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "LM-041";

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

fn opp_tamer() -> CardData {
    let mut c = make_test_card("OPP-TAMER", "OppTamer");
    c.card_kind = CardKind::Tamer;
    c.play_cost = 4;
    c.colors = vec![CardColor::Blue];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("LM-041 YAML loads")
        .add_card(make_test_card("FILL", "Filler"))
        .add_card(digimon("LV5-BLUE", 5, CardColor::Blue, &["Beast"]))
        .add_card(digimon("LV5-BLACK", 5, CardColor::Black, &["Machine"]))
        .add_card(digimon("LV5-RED-DS", 5, CardColor::Red, &["DS"]))
        .add_card(digimon("LV5-RED", 5, CardColor::Red, &["Beast"]))
        .add_card(digimon("ALLY-DS", 4, CardColor::Blue, &["DS"]))
        .add_card(digimon("ALLY-PLAIN", 4, CardColor::Blue, &["Beast"]))
        .add_card(opp_tamer())
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .security(1, &["FILL", "FILL"])
        .memory(10)
}

#[test]
fn lm_041_digivolution_routes_blue_black_4_and_ds_3() {
    for (base, expected_cost) in [
        ("LV5-BLUE", Some(4)),
        ("LV5-BLACK", Some(4)),
        ("LV5-RED-DS", Some(3)),
        ("LV5-RED", None),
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
}

#[test]
fn lm_041_on_play_unsuspends_ds_digimon_only() {
    let mut r = builder().start();
    let ds = r.place_field_stack(0, &["ALLY-DS"], true, 0);
    let plain = r.place_field_stack(0, &["ALLY-PLAIN"], true, 0);
    let me = r.place_on_field(0, CARD_ID, Some(0));

    r.fire_on_play(0, me.index as usize);
    let view = r.pending_selection_view().expect("mandatory [DS] unsuspend pick");
    assert!(view.valid_action_ids.contains(&encode_attack(0, ds.index as u16)));
    assert!(!view.valid_action_ids.contains(&encode_attack(0, plain.index as u16)));
    r.execute_action(0, encode_attack(0, ds.index as u16)).unwrap();
    let _ = r.auto_resolve();

    assert!(!r.game.players[0].battle_area[ds.index as usize].is_suspended);
    assert!(r.game.players[0].battle_area[plain.index as usize].is_suspended);
}

#[test]
fn lm_041_when_attacking_at_exact_1_memory_triggers_both_branches() {
    let mut r = builder().memory(1).start();
    let me = r.place_on_field(0, CARD_ID, Some(0));
    let opp_t = r.place_on_field(1, "OPP-TAMER", Some(0));
    let opp_sec_before = r.security_count(1);
    let opp_hand_before = r.hand_size(1);

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(me));
    r.game.drain_effect_queue();
    r.execute_action(0, encode_attack(0, opp_t.index as u16)).unwrap();
    let _ = r.auto_resolve();

    assert_eq!(r.security_count(1), opp_sec_before - 1, "1+ memory: opp adds top security to hand");
    assert_eq!(r.hand_size(1), opp_hand_before + 1);
    assert!(r.modifiers().has(opp_t, ModifierType::CannotSuspend), "1 or less memory: locks Tamer");
}

#[test]
fn lm_041_when_attacking_at_2_memory_only_adds_security_and_at_0_only_locks() {
    // At 2 memory: adds security, does NOT lock.
    let mut r2 = builder().memory(2).start();
    let me2 = r2.place_on_field(0, CARD_ID, Some(0));
    let opp_t2 = r2.place_on_field(1, "OPP-TAMER", Some(0));
    r2.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(me2));
    r2.game.drain_effect_queue();
    assert!(r2.pending_selection_view().is_none(), "2 memory fails <= 1 check");
    assert_eq!(r2.security_count(1), 1);
    assert!(!r2.modifiers().has(opp_t2, ModifierType::CannotSuspend));

    // At 0 memory: does NOT add security, DOES lock.
    let mut r0 = builder().memory(0).start();
    let me0 = r0.place_on_field(0, CARD_ID, Some(0));
    let opp_t0 = r0.place_on_field(1, "OPP-TAMER", Some(0));
    r0.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(me0));
    r0.game.drain_effect_queue();
    r0.execute_action(0, encode_attack(0, opp_t0.index as u16)).unwrap();
    let _ = r0.auto_resolve();
    assert_eq!(r0.security_count(1), 2, "0 memory fails >= 1 check");
    assert!(r0.modifiers().has(opp_t0, ModifierType::CannotSuspend));
}
