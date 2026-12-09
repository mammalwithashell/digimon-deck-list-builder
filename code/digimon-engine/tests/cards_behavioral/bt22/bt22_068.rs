//! BT22-068 Agumon (X Antibody) — Digimon, Lv.3, Purple/Green, DP 2000, Cost 3.
//! Traits: Reptile, X Antibody.
//! Evo: Purple/Green Lv.2 / 1; [Digivolve] [Koromon]/[Agumon]: Cost 0.
//!
//! Printed text (official Bandai DB bundle data/card_bundles/BT22-068.md):
//!   [On Play] [When Digivolving] You may return 1 Digimon card with
//!   [Tyrannomon] in its name or the [Dinosaur] trait from your trash to the
//!   hand.
//!   Inherited Effect: [All Turns] [Once Per Turn] When this Digimon deletes
//!   your opponent's Digimon in battle, gain 1 memory.

#![allow(dead_code, unused_imports, unused_variables, unused_mut)]

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, PlaySource};

const ID: &str = "BT22-068";

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT22-068 YAML loads")
        .add_card(digimon("RED-AGU", "Agumon", CardColor::Red, 3, 2000, &["Reptile"]))
        .add_card(digimon("RED-KORO", "Koromon", CardColor::Red, 2, 1000, &["Lesser"]))
        .add_card(digimon("TYRANNO", "DarkTyrannomon", CardColor::Red, 4, 6000, &["Dinosaur"]))
        .add_card(digimon("DINO", "DinoRexmon", CardColor::Green, 6, 12000, &["Dinosaur"]))
        .add_card(digimon("PLAIN", "Gabumon", CardColor::Blue, 3, 2000, &["Reptile"]))
        .add_card(digimon("OPP-SMALL", "OppSmall", CardColor::Red, 3, 2000, &[]))
        .add_card(digimon("FILL", "Filler", CardColor::Purple, 3, 2000, &[]))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
}

#[test]
fn bt22_068_alt_digivolves_from_agumon_or_koromon_for_cost_0() {
    for base_id in ["RED-AGU", "RED-KORO"] {
        let mut r = base().hand(0, &[ID]).start();
        let host = r.place_on_field(0, base_id, Some(0));
        let mem_before = r.memory();
        let mask = build_action_mask(&r.game, 0);
        assert_eq!(mask[encode_digivolve(0, host.index as u16) as usize], 1.0);
        assert!(r
            .game
            .digivolve_from_hand(0, 0, host.index as usize, PlaySource::ByDigivolve));
        assert_eq!(r.memory(), mem_before, "{base_id} alt digivolve costs 0");
    }
}

#[test]
fn bt22_068_on_play_returns_tyrannomon_or_dinosaur_from_trash_only() {
    let mut r = base().hand(0, &[ID]).start();
    r.inject_trash(0, "TYRANNO");
    r.inject_trash(0, "PLAIN");
    r.play(0, 0).expect("play Agumon (X Antibody)");

    let v = r.pending_selection_view().expect("trash pick");
    assert!(v.is_optional, "'You may return'");
    // Only TYRANNO (plus PASS) — PLAIN is filtered out.
    let non_pass: Vec<u16> = v
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&a| a != digimon_engine::action::space::PASS)
        .collect();
    assert_eq!(non_pass.len(), 1);
    r.execute_action(0, non_pass[0]).unwrap();
    r.auto_resolve().unwrap();

    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "TYRANNO"));
}

#[test]
fn bt22_068_inherited_gains_1_memory_on_battle_deletion() {
    let mut r = base().start();
    r.game.turn_count = 1;
    let attacker = r.place_stack(0, &[ID, "DINO"]);
    let opp = r.place_on_field(1, "OPP-SMALL", Some(0));
    r.game.suspend(opp);
    r.game.memory = 5;
    let mem_before = r.memory();

    r.attack_digimon(attacker, opp, false);
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), mem_before + 1);
}
