//! BT22-047 Kuwagamon — Digimon, Lv.4, Green, DP 6000, Cost 6.
//! Traits: Insectoid, CS.
//! Evo: Green Lv.3 / 2; [Digivolve] Lv.3 w/[CS] trait: Cost 2.
//!
//! Printed text (official Bandai DB bundle data/card_bundles/BT22-047.md):
//!   [On Play] [When Digivolving] Suspend 1 of your opponent's Digimon. Then,
//!   if this Digimon's stack has 2 or more same-level cards, 1 of your
//!   opponent's Digimon can't unsuspend until their turn ends.
//!   Inherited Effect: [All Turns] [Once Per Turn] When this Digimon deletes
//!   your opponent's Digimon in battle, gain 1 memory.

#![allow(dead_code, unused_imports, unused_variables, unused_mut)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, ModifierType, PlaySource};

const ID: &str = "BT22-047";

fn digimon(id: &str, color: CardColor, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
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
        .expect("BT22-047 YAML loads")
        .add_card(digimon("CS-LV3", CardColor::Red, 3, 2000, &["CS"]))
        .add_card(digimon("SRC-LV4", CardColor::Green, 4, 5000, &[]))
        .add_card(digimon("BIG-TOP", CardColor::Green, 5, 9000, &["CS"]))
        .add_card(digimon("OPP-SMALL", CardColor::Red, 3, 2000, &[]))
        .add_card(digimon("FILL", CardColor::Green, 3, 2000, &[]))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
}

#[test]
fn bt22_047_when_digivolving_with_same_level_pair_suspends_and_locks_unsuspend() {
    let mut r = base().hand(0, &[ID]).start();
    r.set_first_player(0);
    let base_perm = r.place_on_field(0, "CS-LV3", Some(0));
    r.push_source(base_perm, "SRC-LV4");
    let opp = r.place_on_field(1, "OPP-SMALL", Some(0));

    assert!(r
        .game
        .digivolve_from_hand(0, 0, base_perm.index as usize, PlaySource::ByDigivolve));
    r.auto_resolve().unwrap();

    assert!(r.game.players[1].battle_area[opp.index as usize].is_suspended);
    assert!(
        r.modifiers().has(opp, ModifierType::CannotUnsuspend),
        "stack has two Lv.4 cards -> CannotUnsuspend must apply"
    );
}

#[test]
fn bt22_047_on_play_without_same_level_pair_suspends_without_lock() {
    let mut r = base().hand(0, &[ID]).start();
    let opp = r.place_on_field(1, "OPP-SMALL", Some(0));
    r.play(0, 0).expect("play Kuwagamon");
    r.auto_resolve().unwrap();

    assert!(r.game.players[1].battle_area[opp.index as usize].is_suspended);
    assert!(
        !r.modifiers().has(opp, ModifierType::CannotUnsuspend),
        "lone Kuwagamon has no same-level pair -> no CannotUnsuspend"
    );
}

#[test]
fn bt22_047_inherited_gains_1_memory_when_deleting_opponent_digimon_in_battle() {
    let mut r = base().start();
    r.game.turn_count = 1;
    let attacker = r.place_stack(0, &[ID, "BIG-TOP"]);
    let opp = r.place_on_field(1, "OPP-SMALL", Some(0));
    r.game.suspend(opp);
    r.game.memory = 5;
    let mem_before = r.memory();

    r.attack_digimon(attacker, opp, false);
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), mem_before + 1, "battle deletion gains 1 memory");
}
