//! EX8-054 Justimon (X Antibody) — Digimon, Black, Lv.6, cost 12, 12000 DP.
//! Traits: Cyborg, X Antibody. Attribute: Vaccine.
//!
//! # Card text (official Bandai DB — data/card_bundles/EX8-054.md)
//! [Digivolve] Black Lv.5: Cost 4
//! [Digivolve] Lv.6 w/[Justimon] in name w/o [X Antibody] trait: Cost 1
//! ＜Rush＞ ＜Piercing＞ ＜Security A. +1＞
//! [When Attacking] [Once Per Turn] Activate 1 [When Digivolving] effect of 1
//!   Digimon card with [Justimon] in its name in this Digimon's digivolution
//!   cards as an effect of this Digimon.
//! [End of Your Turn] [Once Per Turn] If your opponent has an unsuspended
//!   Digimon, this Digimon may attack a player.

#![allow(dead_code)]

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{
    CardColor, CardKind, EffectTiming, GamePhase, Keyword, ModifierType, PlaySource,
};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "EX8-054";

const SYNTH_JUSTIMON_YAML: &str = r#"
card: TEST-JUSTIMON
name: "Justimon: Test Arm"
kind: digimon
level: 6
color: [black]
cost: 11
dp: 11000
traits: [Cyborg]
effects:
  - text: "[When Digivolving] Gain 2 memory."
    when: when_digivolving
    summary: "[When Digivolving] Gain 2 memory"
    process:
      - gain_memory: 2
"#;

fn digimon(id: &str, name: &str, level: u8, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(1000 * level as i32);
    c.play_cost = u16::from(level);
    c.colors = vec![color];
    c.traits = traits.iter().map(|t| (*t).to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX8-054 YAML loads")
        .from_dsl_yaml(SYNTH_JUSTIMON_YAML)
        .expect("synthetic Justimon loads")
        .add_card(make_test_card("FILL", "Filler"))
        .add_card(digimon("LV5-BLACK", "Lv5Black", 5, CardColor::Black, &["Cyborg"]))
        .add_card(digimon("LV5-RED", "Lv5Red", 5, CardColor::Red, &["Cyborg"]))
        .add_card(digimon(
            "JUSTIMON-X-OTHER",
            "Justimon (X Antibody)",
            6,
            CardColor::Black,
            &["Cyborg", "X Antibody"],
        ))
        .add_card(digimon("OPP", "OppDigimon", 4, CardColor::Blue, &["Beast"]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .security(1, &["FILL"; 3])
        .memory(10)
}

#[test]
fn ex8_054_digivolution_routes_and_static_keywords() {
    for (base, expected_cost) in [
        ("LV5-BLACK", Some(4)),
        ("TEST-JUSTIMON", Some(1)),
        ("JUSTIMON-X-OTHER", None),
        ("LV5-RED", None),
    ] {
        let mut r = builder().hand(0, &[CARD_ID]).start();
        r.game.turn_count = 1;
        r.game.current_phase = GamePhase::Main;
        let slot = r.place_on_field(0, base, Some(0)).index as usize;
        let legal = build_action_mask(&r.game, 0)[encode_digivolve(0, slot as u16) as usize] > 0.5;
        assert_eq!(legal, expected_cost.is_some(), "{base}");
        if let Some(cost) = expected_cost {
            let mem = r.memory();
            assert!(r.game.digivolve_from_hand(0, 0, slot, PlaySource::ByHand));
            assert_eq!(mem - r.memory(), cost, "{base} costs {cost}");
        }
    }

    let mut r = builder().start();
    let me = r.place_on_field(0, CARD_ID, Some(0));
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(me, Keyword::Rush));
    assert!(r.game.has_keyword(me, Keyword::Piercing));
    assert_eq!(r.modifiers().sum(me, ModifierType::SecurityAttackChange), 1);
}

#[test]
fn ex8_054_when_attacking_refires_justimon_source_when_digivolving_effect_opt() {
    let mut r = builder().memory(2).start();
    let stack = r.place_stack(0, &["TEST-JUSTIMON", CARD_ID]);
    assert_eq!(r.memory(), 2);

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(stack));
    r.game.drain_effect_queue();
    let _ = r.auto_resolve();
    assert_eq!(r.memory(), 4, "activated TEST-JUSTIMON's [When Digivolving] Gain 2 memory");

    // Second attack same turn: OPT suppresses second refire.
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(stack));
    r.game.drain_effect_queue();
    let _ = r.auto_resolve();
    assert_eq!(r.memory(), 4, "OPT prevents second activation in same turn");
}

#[test]
fn ex8_054_end_of_your_turn_may_attack_player_only_when_opponent_has_unsuspended_digimon() {
    // With opponent unsuspended Digimon: offers End of Turn attack.
    let mut r = builder().memory(-1).start();
    let me = r.place_on_field(0, CARD_ID, Some(0));
    let _opp = r.place_on_field(1, "OPP", Some(0));
    r.game
        .enqueue_triggered(EffectTiming::EndOfYourTurn, TriggerSource::Permanent(me));
    r.game.drain_effect_queue();
    assert!(
        r.pending_selection_view().is_some(),
        "offers optional EOT player attack when opponent has an unsuspended Digimon"
    );

    // When opponent's only Digimon is suspended: does NOT trigger.
    let mut r2 = builder().memory(-1).start();
    let me2 = r2.place_on_field(0, CARD_ID, Some(0));
    let _opp_susp = r2.place_field_stack(1, &["OPP"], true, 0);
    r2.game
        .enqueue_triggered(EffectTiming::EndOfYourTurn, TriggerSource::Permanent(me2));
    r2.game.drain_effect_queue();
    assert!(
        r2.pending_selection_view().is_none(),
        "no unsuspended opponent Digimon -> no EOT attack offer"
    );
}
