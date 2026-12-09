//! EX11-062 Shoto Kazama — Tamer, Green, Cost 4 (LIBERATOR).
//!
//! Printed:
//! - [Start of Your Turn] If you have 2 or less memory, set it to 3.
//! - [All Turns] When any Digimon suspend, by suspending this Tamer, if effects
//!   suspended those Digimon, <Draw 1>. After, 1 of your Digimon with [Avian]
//!   or [Bird] in any of its traits or the [Vortex Warriors] trait gets +3000 DP
//!   until your opponent's turn ends.
//! - [Your Turn] While your opponent has no unsuspended Digimon, your <Vortex>
//!   can also attack players.
//! - [Security] Play this card without paying the cost.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, ModifierType};
use digimon_engine::selection::{SelectionKind, TriggerSource};

const ID: &str = "EX11-062";

fn digimon(id: &str, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.level = Some(4);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn ex11_062_memory_setter_and_vortex_can_attack_player_aura() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-062 YAML loads")
        .add_card(digimon("BIRD", 4000, &["Bird Dragon"]))
        .add_card(digimon("OPP", 4000, &["Beast"]))
        .deck(0, &["BIRD"; 6])
        .memory(1)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;

    let shoto = r.place_on_field(0, ID, Some(0));
    let bird = r.place_on_field(0, "BIRD", Some(0));
    let opp = r.place_on_field(1, "OPP", Some(0));

    // Memory setter: 1 -> 3 at Start of Your Turn.
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourTurn,
        TriggerSource::Permanent(shoto),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 3);

    // Opponent has an unsuspended Digimon -> VortexCanAttackPlayer inactive.
    r.game.tick_declarative_effects();
    assert!(!r.game.modifiers.has(bird, ModifierType::VortexCanAttackPlayer));

    // Suspend opponent's only Digimon -> VortexCanAttackPlayer active on Your Turn.
    r.game.players[1].battle_area[opp.index as usize].is_suspended = true;
    r.game.tick_declarative_effects();
    assert!(r.game.modifiers.has(bird, ModifierType::VortexCanAttackPlayer));
}

#[test]
fn ex11_062_on_suspend_by_effect_draws_1_and_buffs_bird_3000_dp() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-062 YAML loads")
        .add_card(digimon("BIRD", 4000, &["Bird Dragon"]))
        .add_card(digimon("OPP", 4000, &["Beast"]))
        .deck(0, &["BIRD"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;

    let shoto = r.place_on_field(0, ID, Some(0));
    let bird = r.place_on_field(0, "BIRD", Some(0));
    let opp = r.place_on_field(1, "OPP", Some(0));
    let hand_before = r.hand_size(0);

    // Effect-initiated suspend triggers Shoto -> accept -> suspends Shoto, draws 1, buffs BIRD +3000.
    r.game.suspend_with_cause(opp, true);
    if r.pending_kind() == Some(SelectionKind::TriggerOrder) {
        r.accept_optional_trigger().unwrap();
    }
    if r.pending_kind() == Some(SelectionKind::OwnField) {
        let v = r.pending_selection_view().unwrap();
        r.execute_action(0, v.valid_action_ids[0]).unwrap();
    }

    assert!(r.game.players[0].battle_area[shoto.index as usize].is_suspended);
    assert_eq!(r.hand_size(0), hand_before + 1, "drew 1 because suspend was by effect");
    assert_eq!(r.effective_dp(bird), Some(4000 + 3000));
}

#[test]
fn ex11_062_on_suspend_not_by_effect_does_not_draw_but_still_buffs_3000_dp() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-062 YAML loads")
        .add_card(digimon("BIRD", 4000, &["Bird Dragon"]))
        .add_card(digimon("OPP", 4000, &["Beast"]))
        .deck(0, &["BIRD"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;

    let _shoto = r.place_on_field(0, ID, Some(0));
    let bird = r.place_on_field(0, "BIRD", Some(0));
    let opp = r.place_on_field(1, "OPP", Some(0));
    let hand_before = r.hand_size(0);

    // Non-effect suspend (e.g., attack/rule suspend): no Draw 1, still +3000 DP.
    r.game.suspend_with_cause(opp, false);
    if r.pending_kind() == Some(SelectionKind::TriggerOrder) {
        r.accept_optional_trigger().unwrap();
    }
    if r.pending_kind() == Some(SelectionKind::OwnField) {
        let v = r.pending_selection_view().unwrap();
        r.execute_action(0, v.valid_action_ids[0]).unwrap();
    }

    assert_eq!(r.hand_size(0), hand_before, "no draw when suspend was not by effect");
    assert_eq!(r.effective_dp(bird), Some(4000 + 3000));
}

#[test]
fn ex11_062_security_plays_itself_free() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-062 YAML loads")
        .add_card(digimon("ATK", 9000, &["Beast"]))
        .security(1, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    let atk = r.place_on_field(0, "ATK", Some(0));
    r.attack_player(atk, 1, false);
    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == ID));
}
