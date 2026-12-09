//! EX8-027 Plesiomon — Digimon, Blue, Lv.6, cost 11, 11000 DP. Traits: Plesiosaur, DS.
//!
//! # Card text (official Bandai DB — data/card_bundles/EX8-027.md)
//! [Digivolve] Blue Lv.5: Cost 3
//! [Digivolve] Lv.5 w/[DS] trait: Cost 3
//! [When Digivolving] You may play 1 level 4 or lower Digimon card from this
//!   Digimon's digivolution cards without paying the cost.
//! [Your Turn] [Once Per Turn] When your Digimon are played or digivolve, if
//!   any of them have the [DS] trait, 2 of your Digimon may DNA digivolve into
//!   a Digimon card with the [DS] trait in the hand. Then, that DNA digivolved
//!   Digimon may attack.

#![allow(dead_code)]

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::{encode_digivolve, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_dna_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, PlaySource};

const CARD_ID: &str = "EX8-027";

fn digimon(id: &str, level: u8, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(1000 * level as i32);
    c.play_cost = u16::from(level);
    c.colors = vec![color];
    c.traits = traits.iter().map(|t| (*t).to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    let mut ds_dna = make_test_dna_card("DS-DNA", "Ds Dna", 6, 4, 0);
    ds_dna.traits = vec!["DS".to_string()];
    ds_dna.colors = vec![CardColor::Blue];
    ds_dna.level = Some(7);
    ds_dna.dp = Some(14000);

    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX8-027 YAML loads")
        .add_card(make_test_card("FILL", "Filler"))
        .add_card(digimon("LV5-BLUE", 5, CardColor::Blue, &["Beast"]))
        .add_card(digimon("LV5-RED-DS", 5, CardColor::Red, &["DS"]))
        .add_card(digimon("LV5-RED", 5, CardColor::Red, &["Beast"]))
        .add_card(digimon("DS-LV4", 4, CardColor::Blue, &["DS"]))
        .add_card(digimon("PLAIN-LV4", 4, CardColor::Blue, &["Beast"]))
        .add_card(ds_dna)
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .security(1, &["FILL"; 3])
        .memory(10)
}

#[test]
fn ex8_027_digivolves_from_blue_lv5_or_any_color_ds_lv5_for_3() {
    for (base, expected) in [
        ("LV5-BLUE", true),
        ("LV5-RED-DS", true),
        ("LV5-RED", false),
    ] {
        let mut r = builder().hand(0, &[CARD_ID]).start();
        r.game.turn_count = 1;
        r.game.current_phase = GamePhase::Main;
        let slot = r.place_on_field(0, base, Some(0)).index as usize;
        let legal = build_action_mask(&r.game, 0)[encode_digivolve(0, slot as u16) as usize] > 0.5;
        assert_eq!(legal, expected, "{base}");
        if expected {
            let mem = r.memory();
            assert!(r.game.digivolve_from_hand(0, 0, slot, PlaySource::ByHand));
            assert_eq!(mem - r.memory(), 3, "{base} costs 3");
        }
    }
}

#[test]
fn ex8_027_when_digivolving_plays_lv4_or_lower_digimon_from_sources_free() {
    let mut r = builder().hand(0, &[CARD_ID]).start();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;
    let host = r.place_stack(0, &["DS-LV4", "LV5-BLUE"]);
    assert!(r.game.digivolve_from_hand(0, 0, host.index as usize, PlaySource::ByHand));

    // Both [When Digivolving] and [Your Turn] [DS] DNA observer trigger simultaneously.
    if r.pending_kind() == Some(digimon_engine::selection::SelectionKind::TriggerOrder) {
        let order = r.pending_selection_view().unwrap();
        r.execute_action(0, order.valid_action_ids[0]).unwrap();
    }
    let view = r.pending_selection_view().expect("optional source play pick");
    assert!(view.is_optional);
    let mem_after_evo = r.memory();
    // Pick the Lv.4 source (not the Lv.5 source).
    let candidates = r.prompt_card_candidates();
    assert_eq!(candidates.len(), 1, "only Lv.4 source qualifies: {candidates:?}");
    assert_eq!(candidates[0].1, "DS-LV4");
    r.choose_prompt_card("DS-LV4", None).unwrap();
    let _ = r.auto_resolve();

    assert_eq!(r.memory(), mem_after_evo, "played without paying the cost");
    assert_eq!(r.battle_area_size(0), 2, "DS-LV4 entered the battle area");
}

#[test]
fn ex8_027_when_digivolving_source_play_is_optional() {
    let mut r = builder().hand(0, &[CARD_ID]).start();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;
    let host = r.place_stack(0, &["DS-LV4", "LV5-BLUE"]);
    assert!(r.game.digivolve_from_hand(0, 0, host.index as usize, PlaySource::ByHand));

    if r.pending_kind() == Some(digimon_engine::selection::SelectionKind::TriggerOrder) {
        let order = r.pending_selection_view().unwrap();
        r.execute_action(0, order.valid_action_ids[0]).unwrap();
    }
    r.execute_action(0, PASS).unwrap();
    let _ = r.auto_resolve();
    assert_eq!(r.battle_area_size(0), 1, "declining leaves source tucked");
}

#[test]
fn ex8_027_your_turn_dna_observer_ignores_non_ds_plays_and_triggers_on_ds_play() {
    let mut r = builder().hand(0, &["DS-DNA"]).start();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;
    let _plesio = r.place_on_field(0, CARD_ID, Some(0));

    // Playing a non-[DS] Digimon does NOT trigger the DNA observer.
    let plain = r.place_on_field(0, "PLAIN-LV4", Some(0));
    r.fire_play_event_triggers(0, plain.index as usize, false, false);
    assert!(r.pending_selection_view().is_none(), "non-[DS] play must not trigger");

    // Playing a [DS] Digimon triggers the optional DNA observer.
    let ds = r.place_on_field(0, "DS-LV4", Some(0));
    r.fire_play_event_triggers(0, ds.index as usize, false, false);
    assert!(r.pending_selection_view().is_some(), "[DS] play triggers DNA observer");
}
