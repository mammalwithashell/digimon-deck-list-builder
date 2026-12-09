//! RB1-033 Kiyoshiro Higashimitarai — Tamer, Blue, Cost 3.
//!
//! Printed:
//!   [All Turns] When your Digimon with [Jellymon] in its text or when your
//!   opponent's level 5 or higher Digimon attacks, if you have 7 or fewer cards
//!   in your hand, by suspending this Tamer, <Draw 1>.
//!   [Your Turn] When this Tamer becomes unsuspended, gain 1 memory.
//!   [Security] Play this card without paying the cost.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "RB1-033";

fn digimon(id: &str, name: &str, lv: u8, dp: i32, text: &str) -> CardData {
    let mut c = make_test_card_with_level(id, name, lv);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.dp = Some(dp);
    c.effect_text = text.to_string();
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("RB1-033 compiles")
        .add_card(digimon("JEL", "TeslaJellymon", 4, 5000, "[Jellymon]"))
        .add_card(digimon("OPP5", "Opp Lv5", 5, 8000, ""))
        .add_card(digimon("OPP4", "Opp Lv4", 4, 5000, ""))
        .add_card(digimon("FILL", "Filler", 3, 2000, ""))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .security(0, &["FILL", "FILL"])
        .security(1, &["FILL", "FILL"])
        .memory(5)
}

#[test]
fn rb1_033_suspends_to_draw_1_when_own_jellymon_text_digimon_attacks() {
    let mut r = base().hand(0, &["FILL"; 7]).start();
    r.skip_mulligan();
    let kiyo = r.place_on_field(0, ID, Some(0));
    let attacker = r.place_on_field(0, "JEL", Some(0));
    let deck_before = r.deck_size(0);

    r.attack_player(attacker, 1, false);
    assert!(r.pending_is_optional());
    r.accept_optional_trigger().unwrap();
    r.auto_resolve().unwrap();

    assert!(r.game.players[0].battle_area[kiyo.index as usize].is_suspended);
    assert_eq!(r.deck_size(0), deck_before - 1);
}

#[test]
fn rb1_033_does_not_trigger_with_8_cards_in_hand() {
    let mut r = base().hand(0, &["FILL"; 8]).start();
    r.skip_mulligan();
    let kiyo = r.place_on_field(0, ID, Some(0));
    let attacker = r.place_on_field(0, "JEL", Some(0));

    r.attack_player(attacker, 1, false);
    r.auto_resolve().unwrap();

    assert!(!r.game.players[0].battle_area[kiyo.index as usize].is_suspended);
}

#[test]
fn rb1_033_gains_1_memory_when_unsuspended_on_your_turn() {
    let mut r = base().start();
    r.skip_mulligan();
    let kiyo = r.place_on_field(0, ID, Some(0));
    r.game.players[0].battle_area[kiyo.index as usize].is_suspended = true;
    let before = r.memory();

    r.game.unsuspend(kiyo);
    r.game.drain_effect_queue();

    assert_eq!(r.memory(), before + 1);
}
