//! EX7-004 Fluffymon — Digi-Egg, Lv.2, Green, Mini Bird/LIBERATOR.
//!
//! Printed text (data/card_bundles/EX7-004.md):
//!   Inherited Effect:
//!   [Your Turn] [Once Per Turn] When this Digimon deletes your opponent's
//!   Digimon in battle, gain 1 memory.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

fn mon(id: &str, name: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.level = Some(level);
    c.dp = Some(dp);
    c
}

#[test]
fn ex7_004_inherited_gains_memory_once_per_turn_on_your_turn_battle_deletion() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX7-004")
        .expect("EX7-004 YAML loads")
        .add_card(mon("HERO", "Hero", 5, 10000))
        .add_card(mon("OPP1", "Opp1", 3, 2000))
        .add_card(mon("OPP2", "Opp2", 3, 2000))
        .deck(0, &["OPP1"; 5])
        .deck(1, &["OPP1"; 5])
        .memory(3)
        .start();
    r.game.enter_main_phase();

    let hero = r.place_stack(0, &["EX7-004", "HERO"]);
    let opp1 = r.place_field_stack(1, &["OPP1"], true, 0);
    let opp2 = r.place_field_stack(1, &["OPP2"], true, 0);

    let _ = r.battle_digimon(hero, opp1);
    assert!(r.pending_selection().is_none());
    assert_eq!(r.memory(), 4, "deleting opponent Digimon in battle gains 1 memory");

    // Second battle deletion in the same turn -> Once Per Turn blocks second gain.
    let _ = r.battle_digimon(hero, opp2);
    assert!(r.pending_selection().is_none());
    assert_eq!(r.memory(), 4, "Once Per Turn prevents second memory gain");
}

#[test]
fn ex7_004_inherited_does_not_trigger_on_opponents_turn() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX7-004")
        .expect("EX7-004 YAML loads")
        .add_card(mon("HERO", "Hero", 5, 10000))
        .add_card(mon("OPP", "Opp", 3, 2000))
        .deck(0, &["OPP"; 5])
        .deck(1, &["OPP"; 5])
        .memory(3)
        .start();
    r.game.enter_main_phase();

    let hero = r.place_stack(0, &["EX7-004", "HERO"]);
    let opp = r.place_on_field(1, "OPP", Some(0));
    r.end_turn(); // P0 -> P1 (opponent's turn)
    let mem_before = r.memory();

    let _ = r.battle_digimon(opp, hero);
    assert!(r.pending_selection().is_none());
    assert_eq!(
        r.memory(),
        mem_before,
        "[Your Turn] inherited effect must not fire on opponent's turn"
    );
}
