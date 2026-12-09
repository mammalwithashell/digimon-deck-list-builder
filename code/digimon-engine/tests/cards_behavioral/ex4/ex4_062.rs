//! EX4-062 Kiriha Aonuma & Nene Amano — Tamer, Blue/Black, Cost 4.
//!
//! Printed text (official Bandai DB — data/card_bundles/EX4-062.md):
//!   The name of this card/Tamer is also treated as [Kiriha Aonuma]/[Nene Amano].
//!   [Start of Your Main Phase] If there are 2 or more Digimon in play, gain 1
//!   memory.
//!   [All Turns] When you would play 1 Digimon card with the [Blue Flare] or
//!   [Twilight] trait with DigiXros requirements, by suspending this Tamer,
//!   you may place 1 card from under your Tamers and 1 card from your trash as
//!   digivolution cards for a DigiXros.
//!   [Security] Play this card without paying its memory cost.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::TriggerSource;

fn digimon(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.level = Some(4);
    c.play_cost = 4;
    c.dp = Some(4000);
    c
}

#[test]
fn ex4_062_also_treated_as_kiriha_aonuma_and_nene_amano() {
    let r = DebugRunner::builder()
        .dsl_card("EX4-062")
        .expect("EX4-062 YAML compiles")
        .start();
    let card = r.compiled_card("EX4-062").expect("compiled card");
    assert!(card.also_treated_as.iter().any(|n| n == "Kiriha Aonuma"));
    assert!(card.also_treated_as.iter().any(|n| n == "Nene Amano"));
}

#[test]
fn ex4_062_start_of_main_gains_1_memory_with_2_or_more_digimon_across_both_sides() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX4-062")
        .expect("EX4-062 YAML compiles")
        .add_card(digimon("MON"))
        .deck(0, &["MON"; 6])
        .deck(1, &["MON"; 6])
        .memory(0)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_turn(3);

    r.place_on_field(0, "EX4-062", Some(0));
    r.place_on_field(0, "MON", Some(0));
    r.game.enter_main_phase();
    let _ = r.auto_resolve();
    assert_eq!(r.memory(), 0, "only 1 Digimon in play -> no memory gain");

    // 1 own + 1 opponent = 2 total Digimon in play -> +1 memory.
    r.place_on_field(1, "MON", Some(0));
    r.game.enter_main_phase();
    let _ = r.auto_resolve();
    assert_eq!(r.memory(), 1, "2 Digimon across both sides -> +1 memory");
}

#[test]
fn ex4_062_security_plays_self_free() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX4-062")
        .expect("EX4-062 YAML compiles")
        .add_card(digimon("MON"))
        .deck(0, &["MON"; 6])
        .deck(1, &["MON"; 6])
        .security(0, &["EX4-062"])
        .memory(0)
        .start();
    r.skip_mulligan();
    r.set_first_player(1);
    r.set_phase(GamePhase::Main);
    let atk = r.place_on_field(1, "MON", Some(0));
    let _ = r.attack_player(atk, 0, false);
    r.auto_resolve().unwrap();

    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "EX4-062"));
}

#[test]
fn ex4_062_all_turns_suspends_to_unlock_under_tamer_and_trash_for_blue_flare_digixros() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX4-062")
        .expect("EX4-062 YAML compiles")
        .dsl_card("BT19-025")
        .expect("BT19-025 MetalGreymon (Blue Flare DigiXros) compiles")
        .dsl_card("EX4-016")
        .expect("EX4-016 Blue Greymon compiles")
        .dsl_card("EX4-018")
        .expect("EX4-018 MailBirdramon compiles")
        .add_card(digimon("PAD"))
        .hand(0, &["BT19-025"])
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let kn = r.place_on_field(0, "EX4-062", Some(0));
    r.push_source(kn, "EX4-016");
    r.inject_trash(0, "EX4-018");

    // Playing BT19-025 offers EX4-062's optional BeforePayCost suspend to unlock under-Tamer + trash.
    r.play(0, 0);
    r.accept_optional_trigger()
        .expect("suspend EX4-062 to unlock under-Tamer and trash");
    assert!(r.game.players[0].battle_area[kn.index as usize].is_suspended);
}
