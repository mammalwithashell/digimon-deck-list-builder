//! BT22-083 Yuuko Kamishiro — Tamer, Red/Black, Cost 4 (Trait: CS).
//!
//! Printed text (official Bandai DB bundle data/card_bundles/BT22-083.md):
//!   [Security] Play this card without paying the cost.
//!   [Start of Your Main Phase] If your opponent has a Digimon, gain 1 memory.
//!   [All Turns] When attack targets change, by suspending this Tamer, for the
//!   turn, your opponent's Digimon's effects don't affect 1 of your Digimon
//!   with [Greymon] in its name or the [CS] trait and it gets +3000 DP.
//!   Inherited Effect: [All Turns] [Once Per Turn] When attack targets change,
//!   if this Digimon is [Eater Eve], 1 of your Digimon gets +3000 DP for the
//!   turn.

#![allow(dead_code, unused_imports, unused_variables, unused_mut)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, ModifierType};
use digimon_engine::permanent::PermanentHandle;
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT22-083";

fn digimon(id: &str, name: &str, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Red];
    c.level = Some(4);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT22-083 YAML loads")
        .add_card(digimon("GREY", "Greymon", 5000, &["Dinosaur"]))
        .add_card(digimon("CS-DIGI", "CsDigi", 5000, &["CS"]))
        .add_card(digimon("PLAIN", "PlainDigi", 5000, &["Beast"]))
        .add_card(digimon("EVE", "Eater Eve", 10000, &["CS"]))
        .add_card(digimon("OPP", "OppDigi", 5000, &[]))
        .add_card(digimon("FILL", "Filler", 2000, &[]))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(5)
}

fn fire_attack_target_change(r: &mut DebugRunner, attacker: PermanentHandle) {
    let card = r.top_card(attacker);
    r.game.enqueue_triggered(
        EffectTiming::OnAttackTargetChange,
        TriggerSource::EventObserved {
            player: attacker.player,
            permanent: attacker,
            card,
            effect_initiated: false,
        },
    );
    r.game.drain_effect_queue();
}

#[test]
fn bt22_083_security_plays_self_and_start_of_main_gains_1_memory_only_with_opp_digimon() {
    // Security free play
    let mut r = base().security(1, &[ID]).start();
    let atk = r.place_on_field(0, "OPP", Some(0));
    r.attack_player(atk, 1, false);
    r.auto_resolve().unwrap();
    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == ID));

    // Start of Main Phase: +1 memory with opp Digimon, +0 without.
    let mut r = base().memory(3).start();
    let yuuko = r.place_on_field(0, ID, Some(0));
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(yuuko),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 3, "no opp Digimon -> no memory");

    r.place_on_field(1, "OPP", Some(0));
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(yuuko),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 4, "with opp Digimon -> +1 memory");
}

#[test]
fn bt22_083_on_attack_target_change_suspends_to_grant_immunity_and_plus_3000_dp() {
    let mut r = base().start();
    let yuuko = r.place_on_field(0, ID, Some(0));
    let grey = r.place_on_field(0, "GREY", Some(0));
    let _plain = r.place_on_field(0, "PLAIN", Some(0));
    let opp = r.place_on_field(1, "OPP", Some(0));

    fire_attack_target_change(&mut r, opp);
    assert!(r.pending_is_optional());
    r.accept_optional_trigger().unwrap();
    // Only GREY qualifies (PLAIN has neither Greymon name nor CS trait).
    let v = r.pending_selection_view().expect("target pick");
    assert_eq!(v.valid_action_ids.len(), 1);
    r.execute_action(0, v.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    assert!(r.game.players[0].battle_area[yuuko.index as usize].is_suspended);
    assert_eq!(r.effective_dp(grey), Some(8000));
    assert!(r.modifiers().has(grey, ModifierType::CannotBeAffected));
}

#[test]
fn bt22_083_inherited_buffs_3000_dp_only_when_carrier_is_eater_eve() {
    // Under Eater Eve -> +3000 DP
    let mut r = base().start();
    let eve = r.place_stack(0, &[ID, "EVE"]);
    let opp = r.place_on_field(1, "OPP", Some(0));
    fire_attack_target_change(&mut r, opp);
    r.auto_resolve().unwrap();
    assert_eq!(r.effective_dp(eve), Some(13000));

    // Under non-Eater Eve -> does not trigger
    let mut r = base().start();
    let plain = r.place_stack(0, &[ID, "PLAIN"]);
    let opp = r.place_on_field(1, "OPP", Some(0));
    fire_attack_target_change(&mut r, opp);
    r.auto_resolve().unwrap();
    assert_eq!(r.effective_dp(plain), Some(5000));
}
