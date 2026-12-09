//! EX6-074 Mirei Mikagura — Tamer, Purple/Yellow, Cost 4.
//! - [Your Turn] When your [Holy Beast]/[Archangel]/[Fallen Angel] Digimon is
//!   played, by suspending this Tamer, gain 1 memory; then 1 of your Digimon
//!   may digivolve into [Angewomon] or [LadyDevimon] in trash with cost -1.
//! - [End of Your Turn] [OPT] 2 of your Digimon may DNA digivolve into a
//!   Digimon card in hand.
//! - [Security] Play this card without paying the cost.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::{PendingSecurity, TriggerSource};

const CARD_ID: &str = "EX6-074";

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn ex6_074_your_turn_suspends_gains_1_memory_and_digivolves_into_angewomon_from_trash_cost_minus_1() {
    let mut angewomon = digimon("ANGE", "Angewomon", CardColor::Yellow, 5, 7000, &["Archangel"]);
    angewomon.evo_costs.push(EvoCost {
        card_color: CardColor::Yellow as u8,
        level: 4,
        memory_cost: 3,
    });

    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-074 compiles")
        .add_card(digimon("GATO", "Gatomon", CardColor::Yellow, 4, 4000, &["Holy Beast"]))
        .add_card(digimon("PLAIN", "Plain", CardColor::Yellow, 4, 4000, &["Beast"]))
        .add_card(angewomon)
        .add_card(digimon("FILLER", "Filler", CardColor::Yellow, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(3)
        .start();
    r.skip_mulligan();

    let mirei = r.place_on_field(0, CARD_ID, Some(0));
    r.inject_trash(0, "ANGE");

    // Negative: non-matching trait does NOT trigger Mirei.
    let plain = r.place_on_field(0, "PLAIN", None);
    r.fire_play_event_triggers(0, plain.index as usize, false, false);
    assert!(r.pending_selection().is_none());
    assert!(!r.game.players[0].battle_area[mirei.index as usize].is_suspended);

    // Positive: Holy Beast Digimon played -> suspend Mirei (+1 memory -> 4), then digivolve Gatomon into Angewomon from trash (cost 3 - 1 = 2 -> memory 2).
    let gato = r.place_on_field(0, "GATO", None);
    r.fire_play_event_triggers(0, gato.index as usize, false, false);
    assert!(r.pending_is_optional());
    r.accept_optional_trigger().unwrap();
    r.choose_prompt_card("GATO", None).unwrap();
    r.choose_prompt_card("ANGE", None).unwrap();
    r.auto_resolve().unwrap();

    assert!(r.game.players[0].battle_area[mirei.index as usize].is_suspended);
    assert_eq!(r.memory(), 2, "+1 memory then -2 for cost-reduced digivolve (3 - 1)");
    assert_eq!(
        r.game.players[0].battle_area[gato.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "ANGE",
        "Gatomon digivolved into Angewomon from trash"
    );
}

#[test]
fn ex6_074_eot_dna_digivolves_2_digimon_into_mastemon_and_security_plays_free() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-074 compiles")
        .dsl_card("EX6-029")
        .expect("EX6-029 Mastemon compiles")
        .add_card(digimon("YEL5", "Angewomon", CardColor::Yellow, 5, 7000, &["Archangel"]))
        .add_card(digimon("PUR5", "LadyDevimon", CardColor::Purple, 5, 7000, &["Fallen Angel"]))
        .add_card(digimon("FILLER", "Filler", CardColor::Yellow, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .security(0, &[CARD_ID])
        .memory(0)
        .start();
    r.skip_mulligan();

    let mirei = r.place_on_field(0, CARD_ID, Some(0));
    r.place_on_field(0, "YEL5", Some(0));
    r.place_on_field(0, "PUR5", Some(0));
    r.add_to_hand(0, "EX6-029");

    r.game.enqueue_triggered(EffectTiming::EndOfYourTurn, TriggerSource::Permanent(mirei));
    r.game.drain_effect_queue();
    assert!(r.pending_is_optional());
    r.accept_optional_trigger().unwrap();
    r.auto_resolve().unwrap();

    let field_ids: Vec<&str> = r.game.players[0]
        .battle_area
        .iter()
        .map(|p| p.top_card().card_id(&r.game.card_data))
        .collect();
    assert!(field_ids.contains(&"EX6-029"), "DNA digivolved into EX6-029 Mastemon at EoT");

    // [Security] plays Mirei free.
    let before_count = r.battle_area_size(0);
    let card = r.game.players[0].security.pop().unwrap();
    let handle = card.handle();
    r.game.pending_security = Some(PendingSecurity {
        defender: 0,
        card,
        played: false,
    });
    r.game.enqueue_triggered(
        EffectTiming::SecuritySkill,
        TriggerSource::SecurityRevealed {
            defender: 0,
            card: handle,
        },
    );
    r.game.drain_effect_queue();
    r.auto_resolve().unwrap();
    assert_eq!(r.battle_area_size(0), before_count + 1, "Security played Mirei free");
}
