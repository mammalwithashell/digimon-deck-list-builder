//! Behavioral tests for BT17-026 Beowolfmon.
//!
//! Printed text (official Bandai DB bundle `data/card_bundles/BT17-026.md`):
//!   Standard circles: Blue Lv.4 / Cost 4, Yellow Lv.4 / Cost 4
//!   [Hand] [Main] By placing 1 [Lobomon] and 1 [KendoGarurumon] from your trash
//!     under 1 of your [Koji Minamoto]s, digivolve it into this card as if that
//!     card is a level 4 blue Digimon for a digivolution cost of 3.
//!   [When Digivolving] By returning 1 card with the [Hybrid] trait from this
//!     Digimon's digivolution cards to the hand, 1 of your opponent's Digimon or
//!     Tamers can't suspend until the end of their turn.
//!   Inherited: [When Attacking] [Once Per Turn] If this Digimon has the [Hybrid]
//!     or [Ten Warriors] trait, return 1 of your opponent's level 4 or lower
//!     Digimon to the hand.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::mask::build_action_mask;
use digimon_engine::action::space::{encode_digivolve, HAND_EFFECT_START, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{
    CardColor, CardKind, EffectTiming, GamePhase, ModifierType, PlaySource,
};
use digimon_engine::permanent::PermanentHandle;
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "BT17-026";

fn digi(id: &str, name: &str, level: u8, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(6000);
    c.colors = vec![color];
    c.traits = traits.iter().map(|s| (*s).to_string()).collect();
    c
}

fn tamer(id: &str, name: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.colors = vec![color];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT17-026 YAML compiles")
        .add_card(digi("FILL", "Fill", 3, CardColor::White, &[]))
        .add_card(tamer("KOJI", "Koji Minamoto", CardColor::Blue))
        .add_card(tamer("OTHER-TAMER", "Other Tamer", CardColor::Blue))
        .add_card(digi(
            "LOBO",
            "Lobomon",
            4,
            CardColor::Blue,
            &["Hybrid", "Warrior"],
        ))
        .add_card(digi(
            "KENDO",
            "KendoGarurumon",
            4,
            CardColor::Blue,
            &["Hybrid", "Cyborg"],
        ))
        .add_card(digi("BLUE-LV4", "Blue Lv4", 4, CardColor::Blue, &[]))
        .add_card(digi("YELLOW-LV4", "Yellow Lv4", 4, CardColor::Yellow, &[]))
        .add_card(digi("RED-LV4", "Red Lv4", 4, CardColor::Red, &[]))
        .add_card(digi(
            "CARRIER-HYB",
            "Carrier Hybrid",
            6,
            CardColor::Blue,
            &["Hybrid"],
        ))
        .add_card(digi(
            "CARRIER-TW",
            "Carrier Ten Warriors",
            6,
            CardColor::Blue,
            &["Ten Warriors"],
        ))
        .add_card(digi(
            "CARRIER-PLAIN",
            "Carrier Plain",
            6,
            CardColor::Blue,
            &["Cyborg"],
        ))
        .add_card(digi("OPP-LV4", "Opp Lv4", 4, CardColor::Red, &[]))
        .add_card(digi("OPP-LV5", "Opp Lv5", 5, CardColor::Red, &[]))
        .add_card(tamer("OPP-TAMER", "Opp Tamer", CardColor::Red))
        .deck(0, &["FILL"; 15])
        .deck(1, &["FILL"; 15])
        .security(0, &["FILL"; 4])
        .security(1, &["FILL"; 4])
        .memory(10)
}

fn stack_ids(r: &DebugRunner, h: PermanentHandle) -> Vec<String> {
    r.game.players[h.player as usize].battle_area[h.index as usize]
        .card_sources
        .iter()
        .map(|c| c.card_id(&r.game.card_data).to_string())
        .collect()
}

#[test]
fn bt17_026_metadata_and_standard_evo_circles() {
    let r = builder().start();
    let c = r.compiled_card(CARD_ID).expect("compiled");
    assert_eq!(c.name, "Beowolfmon");
    assert_eq!(c.level, Some(5));
    assert_eq!(c.dp, Some(8000));
    assert_eq!(c.cost, Some(8));
    assert_eq!(c.alt_paths.len(), 2);

    for (base_id, expected_legal) in [("BLUE-LV4", true), ("YELLOW-LV4", true), ("RED-LV4", false)] {
        let mut r = builder().hand(0, &[CARD_ID]).start();
        let base = r.place_on_field(0, base_id, Some(0));
        r.set_phase(GamePhase::Main);
        let action = encode_digivolve(0, base.index as u16);
        assert_eq!(
            build_action_mask(&r.game, 0)[action as usize] > 0.5,
            expected_legal,
            "standard circle legality for {base_id}"
        );
        if expected_legal {
            assert!(r
                .game
                .digivolve_from_hand(0, 0, base.index as usize, PlaySource::ByHand));
            r.auto_resolve().unwrap();
            assert_eq!(r.memory(), 6, "printed digivolve cost is 4");
        }
    }
}

#[test]
fn bt17_026_hand_main_mask_requires_koji_lobomon_and_kendogarurumon() {
    for trash in [vec![], vec!["LOBO"], vec!["KENDO"], vec!["LOBO", "LOBO"]] {
        let mut r = builder().hand(0, &[CARD_ID]).start();
        for id in &trash {
            r.inject_trash(0, id);
        }
        r.place_on_field(0, "KOJI", Some(0));
        r.set_phase(GamePhase::Main);
        assert_eq!(
            build_action_mask(&r.game, 0)[HAND_EFFECT_START as usize],
            0.0,
            "missing required trash pair ({trash:?}) must hide [Hand][Main]"
        );
    }

    // Wrong Tamer on field (not [Koji Minamoto]) -> hidden.
    let mut r = builder().hand(0, &[CARD_ID]).start();
    r.inject_trash(0, "LOBO");
    r.inject_trash(0, "KENDO");
    r.place_on_field(0, "OTHER-TAMER", Some(0));
    r.set_phase(GamePhase::Main);
    assert_eq!(
        build_action_mask(&r.game, 0)[HAND_EFFECT_START as usize],
        0.0
    );

    // Koji Minamoto + Lobomon + KendoGarurumon in trash -> offered.
    let mut r = builder().hand(0, &[CARD_ID]).start();
    r.inject_trash(0, "LOBO");
    r.inject_trash(0, "KENDO");
    r.place_on_field(0, "KOJI", Some(0));
    r.set_phase(GamePhase::Main);
    assert_eq!(
        build_action_mask(&r.game, 0)[HAND_EFFECT_START as usize],
        1.0
    );
}

#[test]
fn bt17_026_hand_main_places_spirits_under_koji_and_digivolves_for_3() {
    let mut r = builder().hand(0, &[CARD_ID]).start();
    r.inject_trash(0, "LOBO");
    r.inject_trash(0, "LOBO");
    r.inject_trash(0, "KENDO");
    let koji = r.place_on_field(0, "KOJI", Some(0));
    r.set_phase(GamePhase::Main);

    assert!(r.game.activate_hand_main(0, 0));
    // Pick Koji Minamoto.
    r.choose_prompt_card("KOJI", None).unwrap();
    // Pick 1 Lobomon first (so Lobomon sits right under Koji).
    r.choose_prompt_card("LOBO", Some(0)).unwrap();
    // Duplicate Lobomon must be excluded by distinct_by: name; only KendoGarurumon remains.
    assert_eq!(r.pending_action_count(), 1);
    r.choose_prompt_card("KENDO", None).unwrap();

    // Digivolution completes and fires [When Digivolving] (since Lobomon & KendoGarurumon are Hybrid sources).
    assert!(r.pending_is_optional());
    r.decline_prompt().unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(
        stack_ids(&r, koji),
        vec!["KENDO", "LOBO", "KOJI", CARD_ID],
        "KendoGarurumon bottom-most, Lobomon above it, Koji above that, Beowolfmon on top"
    );
    assert_eq!(r.memory(), 7, "digivolution cost is fixed 3");
    assert_eq!(r.trash_size(0), 1, "only the unpicked duplicate Lobomon stays in trash");
    assert_eq!(r.hand_size(0), 1, "digivolution draw replaced BT17-026 in hand");
}

#[test]
fn bt17_026_when_digivolving_returns_hybrid_source_and_locks_opp_digimon_or_tamer() {
    for target_id in ["OPP-LV4", "OPP-TAMER"] {
        let mut r = builder().start();
        let beo = r.place_stack(0, &["KOJI", "LOBO", CARD_ID]);
        let target = r.place_on_field(1, target_id, Some(0));
        r.set_phase(GamePhase::Main);

        r.game
            .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(beo));
        r.game.drain_effect_queue();

        // Only LOBO (Hybrid) is eligible; KOJI (non-Hybrid Tamer) is excluded.
        let candidates = r.prompt_card_candidates();
        assert!(candidates.iter().any(|(_, id)| id == "LOBO"));
        assert!(!candidates.iter().any(|(_, id)| id == "KOJI"));
        r.choose_prompt_card("LOBO", None).unwrap();

        // Pick opponent Digimon or Tamer to lock.
        r.choose_prompt_card(target_id, None).unwrap();
        r.auto_resolve().unwrap();

        assert!(
            r.game.players[0]
                .hand
                .iter()
                .any(|c| c.card_id(&r.game.card_data) == "LOBO"),
            "returned Hybrid source must be in P0's hand"
        );
        assert_eq!(stack_ids(&r, beo), vec!["KOJI", CARD_ID]);
        assert!(
            r.game.modifiers.has(target, ModifierType::CannotSuspend),
            "{target_id} must be unable to suspend"
        );

        // Lock persists into opponent's turn, then expires at the end of their turn.
        r.end_turn();
        r.auto_resolve().unwrap();
        assert_eq!(r.turn_player(), 1);
        assert!(
            r.game.modifiers.has(target, ModifierType::CannotSuspend),
            "lock persists during opponent's turn"
        );
        r.end_turn();
        r.auto_resolve().unwrap();
        assert_eq!(r.turn_player(), 0);
        assert!(
            !r.game.modifiers.has(target, ModifierType::CannotSuspend),
            "lock expires at end of opponent's turn"
        );
    }
}

#[test]
fn bt17_026_when_digivolving_decline_keeps_sources_and_no_lock() {
    let mut r = builder().start();
    let beo = r.place_stack(0, &["LOBO", CARD_ID]);
    let target = r.place_on_field(1, "OPP-LV4", Some(0));
    r.set_phase(GamePhase::Main);

    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(beo));
    r.game.drain_effect_queue();
    assert!(r.pending_is_optional());
    r.decline_prompt().unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(stack_ids(&r, beo), vec!["LOBO", CARD_ID]);
    assert_eq!(r.hand_size(0), 0);
    assert!(!r.game.modifiers.has(target, ModifierType::CannotSuspend));
}

#[test]
fn bt17_026_inherited_when_attacking_opt_bounces_opp_lv4_for_hybrid_or_ten_warriors() {
    for (carrier_id, should_trigger) in [
        ("CARRIER-HYB", true),
        ("CARRIER-TW", true),
        ("CARRIER-PLAIN", false),
    ] {
        let mut r = builder().start();
        let host = r.place_stack(0, &[CARD_ID, carrier_id]);
        r.place_on_field(1, "OPP-LV4", Some(0));
        r.place_on_field(1, "OPP-LV5", Some(0));
        r.place_on_field(1, "OPP-TAMER", Some(0));
        r.set_phase(GamePhase::Main);

        r.game
            .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host));
        r.game.drain_effect_queue();

        if !should_trigger {
            assert!(
                r.pending_selection_view().is_none(),
                "{carrier_id} has neither [Hybrid] nor [Ten Warriors]"
            );
            assert_eq!(r.battle_area_size(1), 3);
            continue;
        }

        assert!(!r.pending_is_optional());
        let candidates = r.prompt_card_candidates();
        assert_eq!(candidates.len(), 1, "only opponent Lv.4 Digimon is legal");
        assert_eq!(candidates[0].1, "OPP-LV4");
        r.choose_prompt_card("OPP-LV4", None).unwrap();
        r.auto_resolve().unwrap();

        assert!(r.game.players[1]
            .hand
            .iter()
            .any(|c| c.card_id(&r.game.card_data) == "OPP-LV4"));
        assert_eq!(r.battle_area_size(1), 2);

        // Once Per Turn: second attack trigger in the same turn does not bounce another Lv.4.
        r.place_on_field(1, "OPP-LV4", Some(0));
        r.game
            .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host));
        r.game.drain_effect_queue();
        assert!(r.pending_selection_view().is_none());
        assert_eq!(r.battle_area_size(1), 3);
    }
}
