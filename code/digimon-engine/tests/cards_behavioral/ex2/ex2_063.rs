//! EX2-063 Kazu Shioda — Tamer, Black, Cost 3.
//!
//! Printed text (official Bandai DB — data/card_bundles/EX2-063.md):
//!   [Start of Your Main Phase] If you have a Digimon with [Cyborg] or
//!   [Machine] in its traits in play, gain 1 memory.
//!   [All Turns] When one of your Digimon with [Cyborg] or [Machine] in its
//!   traits becomes suspended, you may suspend this Tamer to <Draw 1>. Then,
//!   trash 1 card in your hand.
//!   [Security] Play this card without paying its memory cost.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::TriggerSource;

fn digimon(id: &str, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Black];
    c.level = Some(4);
    c.play_cost = 4;
    c.dp = Some(4000);
    c.traits = traits.iter().map(|t| (*t).to_string()).collect();
    c
}

#[test]
fn ex2_063_start_of_main_gains_memory_with_cyborg_or_machine_only() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX2-063")
        .expect("EX2-063 YAML compiles")
        .add_card(digimon("CYB", &["Cyborg"]))
        .add_card(digimon("PLAIN", &["Beast"]))
        .deck(0, &["PLAIN"; 8])
        .deck(1, &["PLAIN"; 8])
        .memory(0)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_turn(3);
    r.place_on_field(0, "EX2-063", Some(0));
    r.place_on_field(0, "PLAIN", Some(0));

    r.game.enter_main_phase();
    let _ = r.auto_resolve();
    assert_eq!(r.memory(), 0, "non-Cyborg/Machine must not grant memory");

    r.place_on_field(0, "CYB", Some(0));
    r.game.enter_main_phase();
    let _ = r.auto_resolve();
    assert_eq!(r.memory(), 1, "Cyborg Digimon in play grants +1 memory");
}

#[test]
fn ex2_063_on_machine_suspend_suspends_tamer_to_draw_1_and_trash_1() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX2-063")
        .expect("EX2-063 YAML compiles")
        .add_card(digimon("MACH", &["Machine"]))
        .add_card(digimon("CARD-A", &["Beast"]))
        .add_card(digimon("CARD-B", &["Beast"]))
        .hand(0, &["CARD-A"])
        .deck(0, &["CARD-B"; 6])
        .deck(1, &["CARD-B"; 6])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let kazu = r.place_on_field(0, "EX2-063", Some(0));
    let mach = r.place_on_field(0, "MACH", Some(0));

    r.game.suspend(mach);
    r.accept_optional_trigger().expect("accept Kazu trigger");
    assert!(r.game.players[0].battle_area[kazu.index as usize].is_suspended);
    assert_eq!(r.hand_size(0), 2, "drew 1 card before trashing");

    r.choose_prompt_card("CARD-A", None)
        .expect("trash 1 card from hand");
    assert_eq!(r.hand_size(0), 1);
    assert_eq!(r.trash_size(0), 1);
}

#[test]
fn ex2_063_security_plays_self_free() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX2-063")
        .expect("EX2-063 YAML compiles")
        .add_card(digimon("PAD", &["Beast"]))
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .security(0, &["EX2-063"])
        .memory(0)
        .start();
    r.skip_mulligan();
    r.set_first_player(1);
    r.set_phase(GamePhase::Main);
    let atk = r.place_on_field(1, "PAD", Some(0));
    let _ = r.attack_player(atk, 0, false);
    r.auto_resolve().unwrap();
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "EX2-063"));
}
