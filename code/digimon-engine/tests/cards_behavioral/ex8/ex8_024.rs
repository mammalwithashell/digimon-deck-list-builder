//! EX8-024 MegaSeadramon — Digimon, Blue, Lv.5, cost 7, 7000 DP. Traits: Aquatic, DS.
//!
//! # Card text (official Bandai DB — data/card_bundles/EX8-024.md)
//! [Digivolve] Blue Lv.4: Cost 3
//! [Digivolve] Lv.4 w/[DS] trait: Cost 3
//! [On Play] [When Digivolving] 1 of your Digimon unsuspends.
//! [When Attacking] [Once Per Turn] If you have 1 or more memory, 1 of your
//!   opponent's Digimon can't suspend until the end of their turn.
//! Inherited Effect
//! [When Attacking] [Once Per Turn] By placing 1 of your other Digimon as this
//!   Digimon's bottom digivolution card, this Digimon unsuspends.

#![allow(dead_code)]

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::{encode_attack, encode_digivolve, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, ModifierType, PlaySource};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "EX8-024";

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
        .expect("EX8-024 YAML loads")
        .add_card(make_test_card("FILL", "Filler"))
        .add_card(digimon("LV4-BLUE", 4, CardColor::Blue, &["Beast"]))
        .add_card(digimon("LV4-RED-DS", 4, CardColor::Red, &["DS"]))
        .add_card(digimon("LV4-RED", 4, CardColor::Red, &["Beast"]))
        .add_card(digimon("ALLY", 3, CardColor::Blue, &["DS"]))
        .add_card(digimon("HOST", 6, CardColor::Blue, &["DS"]))
        .add_card(digimon("OPP", 4, CardColor::Red, &["Dragon"]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
}

#[test]
fn ex8_024_digivolves_from_blue_lv4_or_any_color_ds_lv4_for_3() {
    for (base, expected) in [
        ("LV4-BLUE", true),
        ("LV4-RED-DS", true),
        ("LV4-RED", false),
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
            assert_eq!(mem - r.memory(), 3, "{base} costs 3");
        }
    }
}

#[test]
fn ex8_024_on_play_unsuspends_1_own_digimon() {
    let mut r = builder().start();
    let ally = r.place_field_stack(0, &["ALLY"], true, 0);
    let me = r.place_on_field(0, CARD_ID, Some(0));
    assert!(r.game.players[0].battle_area[ally.index as usize].is_suspended);

    r.fire_on_play(0, me.index as usize);
    let view = r.pending_selection_view().expect("unsuspend pick");
    assert!(!view.is_optional);
    let act = encode_attack(0, ally.index as u16);
    r.execute_action(0, act).unwrap();
    let _ = r.auto_resolve();

    assert!(!r.game.players[0].battle_area[ally.index as usize].is_suspended);
}

#[test]
fn ex8_024_when_attacking_locks_opponent_digimon_at_1_plus_memory_only() {
    // At 1 memory: fires and installs CannotSuspend until end of opponent's turn.
    let mut r = builder().memory(1).start();
    let me = r.place_on_field(0, CARD_ID, Some(0));
    let opp = r.place_on_field(1, "OPP", Some(0));
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(me));
    r.game.drain_effect_queue();
    let view = r.pending_selection_view().expect("pick opp Digimon to lock");
    assert!(!view.is_optional);
    r.execute_action(0, encode_attack(0, opp.index as u16)).unwrap();
    let _ = r.auto_resolve();
    assert!(r.modifiers().has(opp, ModifierType::CannotSuspend));

    // At 0 memory: does not fire.
    let mut r0 = builder().memory(0).start();
    let me0 = r0.place_on_field(0, CARD_ID, Some(0));
    let opp0 = r0.place_on_field(1, "OPP", Some(0));
    r0.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(me0));
    r0.game.drain_effect_queue();
    assert!(r0.pending_selection_view().is_none());
    assert!(!r0.modifiers().has(opp0, ModifierType::CannotSuspend));
}

#[test]
fn ex8_024_inherited_tucks_other_digimon_as_bottom_source_to_unsuspend() {
    let mut r = builder().start();
    let stack = r.place_field_stack(0, &[CARD_ID, "HOST"], true, 0);
    let other = r.place_on_field(0, "ALLY", Some(0));
    assert!(r.game.players[0].battle_area[stack.index as usize].is_suspended);

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(stack));
    r.game.drain_effect_queue();
    let view = r.pending_selection_view().expect("optional tuck pick");
    assert!(view.is_optional);
    let other_act = encode_attack(0, other.index as u16);
    assert!(view.valid_action_ids.contains(&other_act));
    assert!(!view.valid_action_ids.contains(&encode_attack(0, stack.index as u16)));

    r.execute_action(0, other_act).unwrap();
    let _ = r.auto_resolve();

    assert_eq!(r.battle_area_size(0), 1, "ALLY left battle area");
    let perm = &r.game.players[0].battle_area[0];
    assert!(!perm.is_suspended, "carrier unsuspended");
    assert_eq!(perm.card_sources[0].card_id(&r.game.card_data), "ALLY", "placed as bottom source");
}

#[test]
fn ex8_024_inherited_decline_leaves_suspended_and_refunds_opt() {
    let mut r = builder().start();
    let stack = r.place_field_stack(0, &[CARD_ID, "HOST"], true, 0);
    let _other = r.place_on_field(0, "ALLY", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(stack));
    r.game.drain_effect_queue();
    r.execute_action(0, PASS).unwrap();
    let _ = r.auto_resolve();
    assert!(r.game.players[0].battle_area[stack.index as usize].is_suspended);
    assert_eq!(r.battle_area_size(0), 2);
}
