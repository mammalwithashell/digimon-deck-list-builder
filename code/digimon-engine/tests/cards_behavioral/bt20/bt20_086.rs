//! BT20-086 Altea — Tamer, Black, Cost 4 (LIBERATOR).
//!
//! - [Start of Your Turn] If you have 2 or less memory, set it to 3.
//! - [Start of Your Main Phase] By placing 1 black Digimon card with the
//!   [Cyborg] or [Machine] trait with a play cost of 4 or less from your hand or
//!   trash at the bottom of your Digimon with such trait, flip your opponent's
//!   top face down security card face up.
//! - [Security] Play this card without paying the cost.

use digimon_engine::action::space::ATTACK_START;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT20-086";

fn digi(id: &str, name: &str, cost: u16, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(4);
    c.dp = Some(4000);
    c.play_cost = cost;
    c.colors = vec![color];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn bt20_086_start_of_turn_sets_memory_to_3_when_lte_2() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-086 production YAML")
        .add_card(digi("FILL", "Filler", 3, CardColor::Black, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(1)
        .start();
    r.skip_mulligan();
    let t = r.place_on_field(0, ID, Some(0));
    r.game
        .enqueue_triggered(EffectTiming::StartOfYourTurn, TriggerSource::Permanent(t));
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 3);
}

#[test]
fn bt20_086_start_of_main_places_black_cost4_cyborg_from_trash_and_flips_opp_top_security() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-086 production YAML")
        .add_card(digi("HOST", "Invisimon", 11, CardColor::Black, &["Cyborg"]))
        .add_card(digi("OK-TRASH", "Black Cyborg", 4, CardColor::Black, &["Cyborg"]))
        .add_card(digi("TOO-COSTLY", "Big Cyborg", 5, CardColor::Black, &["Cyborg"]))
        .add_card(digi("WRONG-COLOR", "Red Cyborg", 3, CardColor::Red, &["Cyborg"]))
        .add_card(digi("FILL", "Filler", 3, CardColor::Black, &[]))
        .hand(0, &["TOO-COSTLY", "WRONG-COLOR"])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .security(1, &["FILL", "FILL"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let t = r.place_on_field(0, ID, Some(0));
    let host = r.place_on_field(0, "HOST", Some(0));
    r.inject_trash(0, "OK-TRASH");
    let top_sec = r.game.players[1].security[1].handle();

    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(t),
    );
    r.game.drain_effect_queue();

    r.accept_optional_trigger().expect("accept optional Altea");
    r.execute_action(0, ATTACK_START + host.index as u16)
        .expect("pick Cyborg host");

    let cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(cands, vec!["OK-TRASH".to_string()]);
    r.choose_prompt_card("OK-TRASH", None)
        .expect("place OK-TRASH as bottom source");
    r.auto_resolve().expect("finish");

    assert_eq!(
        r.game.players[0].battle_area[host.index as usize]
            .card_sources
            .first()
            .unwrap()
            .card_id(&r.game.card_data),
        "OK-TRASH"
    );
    assert!(
        r.game.players[1].face_up_security.contains(&top_sec.0),
        "opponent's top face-down security card was flipped face up"
    );
}

#[test]
fn bt20_086_security_plays_self_free() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-086 production YAML")
        .add_card(digi("ATK", "Attacker", 4, CardColor::Red, &[]))
        .add_card(digi("FILL", "Filler", 3, CardColor::Black, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .security(1, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 2;
    r.game.current_phase = GamePhase::Main;

    let atk = r.place_on_field(0, "ATK", Some(1));
    let _ = r.attack_player(atk, 1, false);
    r.auto_resolve().expect("finish");
    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == ID));
}
