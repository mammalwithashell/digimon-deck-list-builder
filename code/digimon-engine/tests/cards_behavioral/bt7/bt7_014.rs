//! Behavioral tests for BT7-014 Aldamon.
//!
//! Printed text (official Bandai DB):
//!   When one of your Digimon with a Tamer card in its digivolution cards
//!     digivolves into this card in your hand, reduce the memory cost of the
//!     digivolution by 2.
//!   [When Digivolving] If a card with [Hybrid] in its traits is in this
//!     Digimon's digivolution cards, this Digimon gets +4000 DP for the turn.
//!   Inherited: [Your Turn] While this Digimon has [Hybrid] or [Ten Warriors]
//!     in its traits, it doesn't activate [Security] effects on Option cards it
//!     checks.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, ModifierType, PlaySource};

const CARD_ID: &str = "BT7-014";

fn digi(id: &str, level: u8, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(6000);
    c.colors = vec![color];
    c.traits = traits.iter().map(|s| (*s).to_string()).collect();
    c
}

fn tamer(id: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.colors = vec![color];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT7-014 YAML compiles")
        .add_card(digi("FILL", 3, CardColor::White, &[]))
        .add_card(tamer("R-TAMER", CardColor::Red))
        .add_card(digi("HYBRID-LV4", 4, CardColor::Red, &["Hybrid"]))
        .add_card(digi("PLAIN-LV4", 4, CardColor::Red, &["Dinosaur"]))
        .add_card(digi("HYBRID-LV6", 6, CardColor::Red, &["Hybrid"]))
        .add_card(digi("TENW-LV6", 6, CardColor::Red, &["Ten Warriors"]))
        .add_card(digi("PLAIN-LV6", 6, CardColor::Red, &["Dragonkin"]))
        .deck(0, &["FILL"; 15])
        .deck(1, &["FILL"; 15])
        .memory(10)
}

#[test]
fn bt7_014_cost_reduction_of_2_requires_tamer_in_digivolution_cards() {
    for (with_tamer, expected_memory) in [(true, 9), (false, 7)] {
        let mut r = builder().hand(0, &[CARD_ID]).start();
        let base = if with_tamer {
            r.place_stack(0, &["R-TAMER", "PLAIN-LV4"])
        } else {
            r.place_stack(0, &["PLAIN-LV4"])
        };
        r.set_phase(GamePhase::Main);

        assert!(r
            .game
            .digivolve_from_hand(0, 0, base.index as usize, PlaySource::ByHand));
        r.auto_resolve().unwrap();
        assert_eq!(r.memory(), expected_memory);
    }
}

#[test]
fn bt7_014_when_digivolving_plus_4000_dp_requires_hybrid_source() {
    for (base_id, expected_dp) in [("HYBRID-LV4", 12000), ("PLAIN-LV4", 8000)] {
        let mut r = builder().hand(0, &[CARD_ID]).start();
        let base = r.place_on_field(0, base_id, Some(0));
        r.set_phase(GamePhase::Main);

        assert!(r
            .game
            .digivolve_from_hand(0, 0, base.index as usize, PlaySource::ByHand));
        r.auto_resolve().unwrap();
        assert_eq!(r.effective_dp(base), Some(expected_dp));
    }
}

#[test]
fn bt7_014_inherited_option_security_suppression_applies_only_to_hybrid_or_ten_warriors() {
    for (carrier_id, expected) in [
        ("HYBRID-LV6", true),
        ("TENW-LV6", true),
        ("PLAIN-LV6", false),
    ] {
        let mut r = builder().start();
        let h = r.place_stack(0, &[CARD_ID, carrier_id]);
        r.game.tick_declarative_effects();
        assert_eq!(
            r.game
                .modifiers
                .has(h, ModifierType::DoesNotActivateOptionSecurityEffects),
            expected,
            "{carrier_id}"
        );
    }
}
