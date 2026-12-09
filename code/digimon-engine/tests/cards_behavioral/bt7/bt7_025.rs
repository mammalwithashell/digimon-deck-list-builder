//! Behavioral tests for BT7-025 Beowolfmon.
//!
//! Printed text (official Bandai DB):
//!   When one of your Digimon with a Tamer card in its digivolution cards
//!     digivolves into this card in your hand, reduce the memory cost of the
//!     digivolution by 2.
//!   [When Attacking] You may return 1 card with [Hybrid] in its traits from
//!     this Digimon's digivolution cards to your hand to return 1 of your
//!     opponent's level 4 or lower Digimon to its owner's hand. Trash all of the
//!     digivolution cards of that Digimon.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, PlaySource};

const CARD_ID: &str = "BT7-025";

fn digi(id: &str, level: u8, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(5000);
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
        .expect("BT7-025 YAML compiles")
        .add_card(digi("FILL", 3, CardColor::White, &[]))
        .add_card(tamer("B-TAMER", CardColor::Blue))
        .add_card(digi("HYBRID-LV4", 4, CardColor::Blue, &["Hybrid"]))
        .add_card(digi("PLAIN-LV4", 4, CardColor::Blue, &["Beast"]))
        .add_card(digi("OPP-LV4", 4, CardColor::Red, &[]))
        .add_card(digi("OPP-LV5", 5, CardColor::Red, &[]))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .security(1, &["FILL"; 5])
        .memory(10)
}

#[test]
fn bt7_025_cost_reduction_of_2_requires_tamer_in_digivolution_cards() {
    for (with_tamer, expected_memory) in [(true, 9), (false, 7)] {
        let mut r = builder().hand(0, &[CARD_ID]).start();
        let base = if with_tamer {
            r.place_stack(0, &["B-TAMER", "PLAIN-LV4"])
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
fn bt7_025_when_attacking_returns_hybrid_source_to_bounce_opp_lv4_and_trash_its_sources() {
    let mut r = builder().start();
    let beo = r.place_stack(0, &["B-TAMER", "HYBRID-LV4", CARD_ID]);
    r.game.players[0].battle_area[beo.index as usize].turn_played = 0;
    r.place_stack(1, &["FILL", "OPP-LV4"]);
    r.place_on_field(1, "OPP-LV5", Some(0));
    r.set_phase(GamePhase::Main);

    r.attack_player(beo, 1, false);
    // Choose HYBRID-LV4 source to return to hand.
    r.choose_prompt_card("HYBRID-LV4", None).unwrap();
    // Only OPP-LV4 is eligible (OPP-LV5 excluded).
    let candidates = r.prompt_card_candidates();
    assert!(candidates.iter().any(|(_, id)| id == "OPP-LV4"));
    assert!(!candidates.iter().any(|(_, id)| id == "OPP-LV5"));
    r.choose_prompt_card("OPP-LV4", None).unwrap();
    r.auto_resolve().unwrap();

    // HYBRID-LV4 returned to P0's hand; OPP-LV4 bounced to P1's hand; its source trashed.
    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "HYBRID-LV4"));
    assert!(r.game.players[1]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "OPP-LV4"));
    // 1 trashed digivolution card from bounced OPP-LV4 + 1 security card trashed by the attack.
    assert_eq!(r.trash_size(1), 2);
    assert_eq!(r.battle_area_size(1), 1);
}

#[test]
fn bt7_025_when_attacking_decline_leaves_sources_and_opponent_intact() {
    let mut r = builder().start();
    let beo = r.place_stack(0, &["HYBRID-LV4", CARD_ID]);
    r.game.players[0].battle_area[beo.index as usize].turn_played = 0;
    r.place_on_field(1, "OPP-LV4", Some(0));
    r.set_phase(GamePhase::Main);

    r.attack_player(beo, 1, false);
    r.decline_prompt().unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(r.hand_size(0), 0);
}
