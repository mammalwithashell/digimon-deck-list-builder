//! Behavioral tests for BT17-028 AncientGarurumon.
//!
//! Printed text (official Bandai DB):
//!   DigiXros -3: [Lobomon] x [KendoGarurumon]
//!   [On Play] [When Digivolving] Return 1 of your opponent's Digimon with the
//!     lowest level to the hand.
//!   [Your Turn] [Once Per Turn] When an effect adds cards to your or your
//!     opponent's hand, your opponent adds the top card of their security stack
//!     to the hand.
//!   [On Deletion] You may return 1 Tamer card and 1 [Hybrid] trait Digimon card
//!     from your trash to the hand. Then, you may play 1 Tamer card from your
//!     hand without paying the cost.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, PlaySource};
use digimon_engine::replacement::ReplacementCause;

const CARD_ID: &str = "BT17-028";

const DRAW_OPTION_YAML: &str = r#"
card: TEST-DRAW-OPT
name: Test Draw Option
kind: option
color: [blue]
cost: 0
effects:
  - when: main_from_hand
    process:
      - draw: { of: you, count: 1 }
"#;

fn digi(id: &str, name: &str, level: u8, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(5000);
    c.colors = vec![color];
    c.traits = traits.iter().map(|s| (*s).to_string()).collect();
    c
}

fn tamer(id: &str, name: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c.colors = vec![color];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT17-028 YAML compiles")
        .from_dsl_yaml(DRAW_OPTION_YAML)
        .expect("draw option compiles")
        .add_card(digi("FILL", "Filler", 3, CardColor::White, &[]))
        .add_card(digi("OPP-LV3", "Opp Lv3", 3, CardColor::Red, &[]))
        .add_card(digi("OPP-LV5", "Opp Lv5", 5, CardColor::Red, &[]))
        .add_card(digi("HYBRID-DIGI", "Lobomon", 4, CardColor::Blue, &["Hybrid"]))
        .add_card(digi("NON-HYBRID", "Garurumon", 4, CardColor::Blue, &["Beast"]))
        .add_card(tamer("KOJI", "Koji Minamoto", CardColor::Blue))
        .deck(0, &["FILL"; 20])
        .deck(1, &["FILL"; 20])
        .security(1, &["FILL"; 5])
        .memory(15)
}

#[test]
fn bt17_028_on_play_bounces_only_lowest_level_opponent_digimon() {
    let mut r = builder().hand(0, &[CARD_ID]).start();
    r.place_on_field(1, "OPP-LV3", Some(0));
    r.place_on_field(1, "OPP-LV5", Some(0));
    r.set_phase(GamePhase::Main);

    // Play without DigiXros materials (only 1 candidate -> OPP-LV3 is bounced).
    r.play(0, 0).expect("AncientGarurumon plays");
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-LV5"
    );
    // Bouncing OPP-LV3 added a card to opponent's hand via effect, which also
    // triggers AncientGarurumon's [Your Turn][OPT] security-to-hand effect!
    assert_eq!(r.security_count(1), 4);
}

#[test]
fn bt17_028_your_turn_opt_adds_opp_top_security_to_hand_on_effect_add() {
    let mut r = builder()
        .hand(0, &["TEST-DRAW-OPT", "TEST-DRAW-OPT"])
        .start();
    r.place_on_field(0, CARD_ID, Some(0));
    r.set_phase(GamePhase::Main);

    let sec_before = r.security_count(1);
    let opp_hand_before = r.hand_size(1);

    // First effect draw triggers [Your Turn][OPT].
    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid, "first draw option");
    r.auto_resolve().unwrap();
    assert_eq!(r.security_count(1), sec_before - 1);
    assert_eq!(r.hand_size(1), opp_hand_before + 1);

    // Second effect draw in the same turn must not trigger again (OPT).
    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid, "second draw option");
    r.auto_resolve().unwrap();
    assert_eq!(r.security_count(1), sec_before - 1);
}

#[test]
fn bt17_028_on_deletion_returns_tamer_and_hybrid_then_plays_tamer_free() {
    let mut r = builder().start();
    let ancient = r.place_on_field(0, CARD_ID, Some(0));
    r.inject_trash(0, "KOJI");
    r.inject_trash(0, "HYBRID-DIGI");
    r.inject_trash(0, "NON-HYBRID");
    r.set_phase(GamePhase::Main);

    r.game
        .delete_permanent_with_cause(ancient, ReplacementCause::OpponentEffect);

    // Step 1: pick Tamer from trash.
    r.choose_prompt_card("KOJI", None).unwrap();
    // Step 2: pick Hybrid Digimon from trash (NON-HYBRID excluded).
    let candidates = r.prompt_card_candidates();
    assert!(candidates.iter().any(|(_, id)| id == "HYBRID-DIGI"));
    assert!(!candidates.iter().any(|(_, id)| id == "NON-HYBRID"));
    r.choose_prompt_card("HYBRID-DIGI", None).unwrap();
    // Step 3: play returned Tamer from hand free.
    r.choose_prompt_card("KOJI", None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "KOJI"
    );
    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "HYBRID-DIGI"));
}
