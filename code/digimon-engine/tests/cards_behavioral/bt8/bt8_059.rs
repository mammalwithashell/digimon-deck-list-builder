//! BT8-059 Kokuwamon — Digimon, Lv.3, Black, DP 3000, Cost 3. Traits: Machine.
//!
//! Printed text (official Bandai DB — data/card_bundles/BT8-059.md):
//!   [All Turns] Players can't ignore digivolution requirements.
//!   Official Q&A: This effect prevents players from ignoring digivolution
//!   requirements. This effect affects both players.
//!   Digivolve: Black Lv.2 / cost 0.

#![allow(dead_code, unused_imports)]

use digimon_dsl::compiled::{
    CompiledAltPathKind, CompiledClause, CompiledColor, CompiledCost, CompiledDeclarativeClause,
    CompiledPlayerRef,
};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, ModifierType};
use digimon_engine::replacement::ReplacementCause;

const CARD_ID: &str = "BT8-059";

/// Test-only Digimon whose [On Play] tries to digivolve itself into a Lv.6
/// Yellow Digimon from hand ignoring digivolution requirements.
const IGNORE_EVO_ACTOR_YAML: &str = r#"
card: T-IGNEVO
name: Ignore Evo Actor
kind: digimon
level: 3
color: [red]
cost: 3
dp: 2000
traits: []
effects:
  - when: on_play
    summary: "[On Play] Digivolve this Digimon into [T-LV6YEL] from hand ignoring digivolution requirements and free"
    process:
      - select_hand:
          of: you
          bind_as: evo_pick
          optional: false
          filter:
            all_of:
              - card_number_is: T-LV6YEL
              - can_digivolve_onto_with_cost:
                  target: source
                  cost: free
                  ignore_requirements: true
          prompt: "Digivolve ignoring requirements"
      - if:
          condition: { binding_present: evo_pick }
          then:
            - effect_initiated_digivolve:
                target: source
                source: evo_pick
                cost: free
                ignore_requirements: true
"#;

fn lv6_yellow() -> CardData {
    let mut c = make_test_card("T-LV6YEL", "Yellow Six");
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Yellow];
    c.level = Some(6);
    c.play_cost = 12;
    c.dp = Some(12000);
    c
}

fn runner() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT8-059 YAML compiles")
        .from_dsl_yaml(IGNORE_EVO_ACTOR_YAML)
        .expect("ignore-evo test actor compiles")
        .add_card(lv6_yellow())
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 8])
        .deck(1, &["PAD"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);
    r
}

#[test]
fn bt8_059_metadata_and_flood_gate_shape() {
    let r = runner();
    let card = r.compiled_card(CARD_ID).expect("compiled BT8-059");
    assert_eq!(card.name, "Kokuwamon");
    assert_eq!(card.level, Some(3));
    assert_eq!(card.cost, Some(3));
    assert_eq!(card.dp, Some(3000));
    assert_eq!(card.color, vec![CompiledColor::Black]);
    assert!(card.traits.iter().any(|t| t == "Machine"));

    assert_eq!(card.alt_paths.len(), 1);
    assert_eq!(card.alt_paths[0].kind, CompiledAltPathKind::Digivolve);
    assert_eq!(card.alt_paths[0].cost, Some(CompiledCost::Literal(0)));
    assert_eq!(card.alt_paths[0].from.as_ref().unwrap().level_eq, Some(2));

    let gates: Vec<(&str, Option<CompiledPlayerRef>)> = card
        .effects
        .iter()
        .filter_map(|c| match c {
            CompiledClause::Declarative(CompiledDeclarativeClause::FloodGate {
                modifier,
                target_player,
                ..
            }) => Some((modifier.as_str(), *target_player)),
            _ => None,
        })
        .collect();
    assert_eq!(gates.len(), 1);
    assert_eq!(gates[0].0, "CannotIgnoreDigivolutionRequirements");
    assert_eq!(gates[0].1, Some(CompiledPlayerRef::Any));
}

#[test]
fn bt8_059_installs_lock_on_both_players_all_turns_and_lifts_on_leave() {
    let mut r = runner();
    r.game.tick_declarative_effects();
    assert!(!r
        .game
        .modifiers
        .player_has(0, ModifierType::CannotIgnoreDigivolutionRequirements));
    assert!(!r
        .game
        .modifiers
        .player_has(1, ModifierType::CannotIgnoreDigivolutionRequirements));

    let kokuwa = r.place_on_field(0, CARD_ID, Some(0));
    r.game.tick_declarative_effects();
    assert!(r
        .game
        .modifiers
        .player_has(0, ModifierType::CannotIgnoreDigivolutionRequirements));
    assert!(r
        .game
        .modifiers
        .player_has(1, ModifierType::CannotIgnoreDigivolutionRequirements));

    // Persists on opponent's turn ([All Turns]).
    r.end_turn();
    assert_eq!(r.turn_player(), 1);
    r.game.tick_declarative_effects();
    assert!(r
        .game
        .modifiers
        .player_has(0, ModifierType::CannotIgnoreDigivolutionRequirements));
    assert!(r
        .game
        .modifiers
        .player_has(1, ModifierType::CannotIgnoreDigivolutionRequirements));

    // Lifts once Kokuwamon leaves the battle area.
    r.game
        .delete_permanent_with_cause(kokuwa, ReplacementCause::OpponentEffect);
    let _ = r.auto_resolve();
    r.game.tick_declarative_effects();
    assert!(!r
        .game
        .modifiers
        .player_has(0, ModifierType::CannotIgnoreDigivolutionRequirements));
    assert!(!r
        .game
        .modifiers
        .player_has(1, ModifierType::CannotIgnoreDigivolutionRequirements));
}

#[test]
fn bt8_059_blocks_ignore_requirements_digivolution_effect() {
    // Baseline: without Kokuwamon, ignore_requirements digivolve succeeds.
    let mut r_open = runner();
    r_open.add_to_hand(0, "T-LV6YEL");
    let play_idx = r_open.add_to_hand(0, "T-IGNEVO");
    r_open.play(0, play_idx).expect("play test actor");
    let _ = r_open.auto_resolve();
    assert_eq!(
        r_open.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r_open.game.card_data),
        "T-LV6YEL",
        "without Kokuwamon, ignore-requirements digivolution must succeed"
    );

    // With Kokuwamon on opponent's field, ignore-requirements digivolve is blocked.
    let mut r_locked = runner();
    r_locked.place_on_field(1, CARD_ID, Some(0));
    r_locked.game.tick_declarative_effects();
    r_locked.add_to_hand(0, "T-LV6YEL");
    let play_idx = r_locked.add_to_hand(0, "T-IGNEVO");
    r_locked.play(0, play_idx).expect("play test actor");
    let _ = r_locked.auto_resolve();
    assert_eq!(
        r_locked.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r_locked.game.card_data),
        "T-IGNEVO",
        "with Kokuwamon in play, player cannot ignore digivolution requirements"
    );
}
