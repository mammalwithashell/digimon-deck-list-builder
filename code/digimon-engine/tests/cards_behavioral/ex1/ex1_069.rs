//! EX1-069 Ultimate Connection! — Option, Black, Cost 1.
//!
//! Printed:
//!   [Main] You may trash 1 level 5 Digimon card with the [Cyborg] trait in
//!   your hand to gain 2 memory and <Draw 1>.
//!   [Security] Activate this card's [Main] effects.

use digimon_engine::action::space::PLAY_HAND_START;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "EX1-069";

fn digimon(id: &str, name: &str, color: CardColor, lv: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, lv);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.dp = Some(6000);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX1-069 compiles")
        .add_card(digimon("BLK3", "Hagurumon", CardColor::Black, 3, &["Machine"]))
        .add_card(digimon("CYB5", "Andromon", CardColor::Black, 5, &["Cyborg"]))
        .add_card(digimon("CYB4", "Guardromon", CardColor::Black, 4, &["Cyborg"]))
        .add_card(digimon("FILL", "Filler", CardColor::Black, 3, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
}

#[test]
fn ex1_069_main_trashes_lv5_cyborg_to_gain_2_memory_and_draw_1() {
    let mut r = base().hand(0, &[ID, "CYB5", "CYB4"]).start();
    r.skip_mulligan();
    r.place_on_field(0, "BLK3", Some(0));
    let mem_before = r.memory();
    let deck_before = r.deck_size(0);

    r.game.decode_action(PLAY_HAND_START, 0);
    let cands: Vec<String> = r.prompt_card_candidates().into_iter().map(|(_, id)| id).collect();
    assert!(cands.contains(&"CYB5".to_string()));
    assert!(!cands.contains(&"CYB4".to_string()));
    r.choose_prompt_card("CYB5", None).unwrap();
    r.auto_resolve().unwrap();

    // Paid 1 to play option, gained 2 memory -> net +1.
    assert_eq!(r.memory(), mem_before + 1);
    assert_eq!(r.deck_size(0), deck_before - 1);
}

#[test]
fn ex1_069_main_decline_gains_nothing() {
    let mut r = base().hand(0, &[ID, "CYB5"]).start();
    r.skip_mulligan();
    r.place_on_field(0, "BLK3", Some(0));
    let mem_before = r.memory();
    let deck_before = r.deck_size(0);

    r.game.decode_action(PLAY_HAND_START, 0);
    r.decline_prompt().unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), mem_before - 1);
    assert_eq!(r.deck_size(0), deck_before);
}

#[test]
fn ex1_069_security_activates_main_effect() {
    let mut r = base().hand(1, &["CYB5"]).security(1, &[ID]).start();
    r.skip_mulligan();
    let atk = r.place_on_field(0, "CYB5", Some(0));
    let mem_before = r.memory();
    let deck_before = r.deck_size(1);

    r.attack_player(atk, 1, false);
    r.choose_prompt_card("CYB5", None).unwrap();
    r.auto_resolve().unwrap();

    // Defender P1 gained 2 memory -> turn player P0 memory drops by 2.
    assert_eq!(r.memory(), mem_before - 2);
    assert_eq!(r.deck_size(1), deck_before - 1);
}
