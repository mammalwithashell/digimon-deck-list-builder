//! EX11-026 Pteromon — Digimon, Lv.3, Green, DP 1000, Cost 3 (Bird Dragon, LIBERATOR).
//!
//! Printed:
//! - Standard digivolve: Green Lv.2 / Cost 0.
//! - [When Moving] [On Play] You may suspend 1 Digimon. If this effect suspended
//!   your Digimon, 1 of your Digimon with [Avian] or [Bird] in any of its traits
//!   or the [Vortex Warriors] trait gets +3000 DP until your opponent's turn ends.
//! - Inherited: [Your Turn] [Once Per Turn] When this Digimon wins a battle,
//!   gain 1 memory.

use digimon_engine::action::space::{ATTACK_START as OWN_FIELD_START, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::selection::SelectionKind;

const ID: &str = "EX11-026";

fn digimon(id: &str, name: &str, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.level = Some(4);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn runner() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-026 YAML loads")
        .add_card(digimon("BIRD", "Bird Buddy", 4000, &["Giant Bird"]))
        .add_card(digimon("VW", "Vortex Buddy", 5000, &["Vortex Warriors"]))
        .add_card(digimon("BEAST", "Beast Buddy", 4000, &["Beast"]))
        .add_card(digimon("OPP", "Opp Mon", 3000, &["Beast"]))
        .add_card(digimon("HOST", "Big Host", 8000, &["Beast"]))
        .add_card(digimon("F", "Filler", 3000, &["Beast"]))
        .deck(0, &["F"; 10])
        .deck(1, &["F"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r
}

#[test]
fn ex11_026_on_play_suspend_own_grants_3000_dp_to_bird_or_vortex_warriors() {
    let mut r = runner();
    let bird = r.place_on_field(0, "BIRD", Some(0));
    let _beast = r.place_on_field(0, "BEAST", Some(0));
    let _opp = r.place_on_field(1, "OPP", Some(0));
    r.add_to_hand(0, ID);

    r.play(0, 0).expect("Pteromon plays");
    let view = r.pending_selection_view().expect("suspend pick parks");
    assert!(view.is_optional, "You may suspend 1 Digimon");

    // Pick own BIRD (slot 0) to suspend.
    let pick_bird = OWN_FIELD_START + bird.index as u16;
    assert!(view.valid_action_ids.contains(&pick_bird));
    r.execute_action(0, pick_bird).expect("suspend own BIRD");
    assert!(r.game.players[0].battle_area[bird.index as usize].is_suspended);

    // Next selection must offer only [Avian]/[Bird]/[Vortex Warriors] own Digimon (BIRD + Pteromon, NOT BEAST).
    let dp_view = r.pending_selection_view().expect("DP target pick parks");
    assert_eq!(dp_view.kind, SelectionKind::OwnField);
    assert!(!dp_view.is_optional, "DP boost is mandatory once own Digimon was suspended");
    assert_eq!(dp_view.valid_action_ids.len(), 2, "BIRD + Pteromon only (BEAST excluded)");
    r.execute_action(0, pick_bird).expect("buff BIRD");

    assert_eq!(r.effective_dp(bird), Some(4000 + 3000));
    // Persists through opponent's turn and expires at end of opponent's turn.
    r.end_turn();
    assert_eq!(r.effective_dp(bird), Some(4000 + 3000));
    r.end_turn();
    assert_eq!(r.effective_dp(bird), Some(4000));
}

#[test]
fn ex11_026_on_play_suspend_opponent_does_not_grant_dp() {
    let mut r = runner();
    let bird = r.place_on_field(0, "BIRD", Some(0));
    let opp = r.place_on_field(1, "OPP", Some(0));
    r.add_to_hand(0, ID);

    r.play(0, 0).expect("Pteromon plays");
    let view = r.pending_selection_view().expect("suspend pick parks");
    // Pick the opponent Digimon (highest valid non-PASS id belongs to opponent).
    let pick_opp = *view
        .valid_action_ids
        .iter()
        .filter(|&&a| a != PASS)
        .max()
        .unwrap();
    r.execute_action(0, pick_opp).expect("suspend opp");

    assert!(r.game.players[1].battle_area[opp.index as usize].is_suspended);
    assert!(r.pending_selection().is_none(), "no DP boost when opponent Digimon was suspended");
    assert_eq!(r.effective_dp(bird), Some(4000));
}

#[test]
fn ex11_026_when_moving_triggers_for_pteromon() {
    let mut r = runner();
    r.place_in_breeding(0, ID);
    assert!(r.move_from_breeding(0));
    let view = r.pending_selection_view().expect("[When Moving] parks suspend pick");
    assert!(view.is_optional);
    r.execute_action(0, PASS).expect("decline suspend");
    assert!(r.pending_selection().is_none());
}

#[test]
fn ex11_026_inherited_gains_1_memory_once_per_turn_when_winning_battle_on_your_turn() {
    let mut r = runner();
    let host = r.place_stack(0, &[ID, "HOST"]);
    let opp1 = r.place_on_field(1, "OPP", Some(0));
    let opp2 = r.place_on_field(1, "OPP", Some(0));
    r.game.players[1].battle_area[opp1.index as usize].is_suspended = true;
    r.game.players[1].battle_area[opp2.index as usize].is_suspended = true;

    r.game.memory = 5;
    let mem_before = r.memory();
    r.battle_digimon(host, opp1);
    assert_eq!(r.memory(), mem_before + 1, "winning battle on Your Turn gains 1 memory");

    // Second battle win in the same turn must not gain memory again (OPT).
    r.game.players[0].battle_area[host.index as usize].is_suspended = false;
    let mem_after_first = r.memory();
    r.battle_digimon(host, opp2);
    assert_eq!(r.memory(), mem_after_first, "OPT prevents second memory gain in same turn");
}
