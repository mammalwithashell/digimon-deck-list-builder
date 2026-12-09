//! EX2-060 Rika Nonaka — Tamer, Yellow, Cost 4.
//!
//! Printed text (official Bandai DB — data/card_bundles/EX2-060.md):
//!   [Start of Your Turn] If you have 2 memory or less, set your memory to 3.
//!   [Your Turn] When you attack with a Digimon with [Renamon], [Kyubimon],
//!   [Taomon], or [Sakuyamon] in its name, you may suspend this Tamer to use 1
//!   Option card with [Plug-In] in its name from your hand without paying its
//!   memory cost.
//!   [Security] Play this card without paying its memory cost.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::TriggerSource;

fn digimon(id: &str, name: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(3);
    c.play_cost = 3;
    c.dp = Some(3000);
    c
}

#[test]
fn ex2_060_start_of_turn_sets_memory_to_3_when_2_or_less() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX2-060")
        .expect("EX2-060 YAML compiles")
        .add_card(digimon("PAD", "Pad", CardColor::Yellow))
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .memory(1)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_turn(3);
    let rika = r.place_on_field(0, "EX2-060", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::StartOfYourTurn, TriggerSource::Permanent(rika));
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 3);
}

#[test]
fn ex2_060_on_renamon_attack_suspends_to_use_plugin_from_hand_free() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX2-060")
        .expect("EX2-060 YAML compiles")
        .dsl_card("EX2-068")
        .expect("EX2-068 High-Speed Plug-In D compiles")
        .add_card(digimon("RENA", "Renamon", CardColor::Yellow))
        .add_card(digimon("PAD", "Pad", CardColor::Yellow))
        .hand(0, &["EX2-068"])
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .security(1, &["PAD"; 3])
        .memory(0)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let rika = r.place_on_field(0, "EX2-060", Some(0));
    let rena = r.place_on_field(0, "RENA", Some(0));

    r.attack_player(rena, 1, false);
    // Accept Rika's optional trigger.
    r.accept_optional_trigger().expect("accept Rika suspend");
    assert!(r.game.players[0].battle_area[rika.index as usize].is_suspended);

    // Choose EX2-068 from hand to use free, then pick Renamon as EX2-068 target.
    r.choose_prompt_card("EX2-068", None)
        .expect("use High-Speed Plug-In D free");
    let _ = r.auto_resolve();

    assert_eq!(r.memory(), 0, "Plug-In must be used without paying cost");
    assert_eq!(r.hand_size(0), 0);
}

#[test]
fn ex2_060_security_plays_self_without_cost() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX2-060")
        .expect("EX2-060 YAML compiles")
        .add_card(digimon("PAD", "Pad", CardColor::Yellow))
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .security(0, &["EX2-060"])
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
        .any(|p| p.top_card().card_id(&r.game.card_data) == "EX2-060"));
}
