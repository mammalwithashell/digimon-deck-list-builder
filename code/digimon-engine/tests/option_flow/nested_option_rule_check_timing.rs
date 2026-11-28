//! Regression test (CR 4.3 §14-2 / §17-1-2-2 / §9-1-5):
//! When an effect reduces an opponent's Digimon to <= 0 DP and then uses an
//! Option card from hand (e.g. ST24-06 -> ST24-07), state-based 0-DP deletion
//! must NOT run mid-effect inside the nested `drain_effect_queue()` while
//! `draining_deferred > 0`. The 0-DP Digimon must remain on the battle area
//! during the nested Option's `[Main]` effect, and be deleted by the rule
//! check only once the outer effect finishes.

use digimon_engine::action::space::PASS;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

const OUTER_YAML: &str = r#"
card: T-OUTER-DP
name: Outer Debuff Option User
kind: digimon
level: 5
color: [yellow]
cost: 0
dp: 8000
traits: []
effects:
  - text: "[On Play] 1 of your opponent's Digimon gets -5000 DP for the turn. Then, you may play or use 1 Option card from your hand without paying the cost."
    when: on_play
    process:
      - select_opponent_permanent:
          optional: false
          bind_as: dp_target
          filter: { kind: digimon }
          prompt: "OUTER-DP"
      - add_dp_modifier:
          target: dp_target
          value: -5000
          expiry: end_of_turn
      - select_hand:
          of: you
          bind_as: opt_pick
          optional: true
          filter: { kind: option }
          prompt: "OUTER-USE-OPT"
      - if:
          condition: { binding_present: opt_pick }
          then:
            - play_or_use_from_hand:
                of: you
                hand_index: opt_pick
                cost_delta: free
"#;

const NESTED_OPT_YAML: &str = r#"
card: T-NESTED-OPT
name: Nested Debuff And Delete Option
kind: option
color: [yellow]
cost: 5
effects:
  - text: "[Main] 1 of your opponent's Digimon gets -6000 DP for the turn. Then, delete 1 of your opponent's Digimon with 7000 DP or less."
    when: main
    process:
      - select_opponent_permanent:
          optional: false
          bind_as: dp_target
          filter: { kind: digimon }
          prompt: "NESTED-DP"
      - add_dp_modifier:
          target: dp_target
          value: -6000
          expiry: end_of_turn
      - select_opponent_permanent:
          optional: true
          bind_as: del_target
          filter:
            all_of:
              - kind: digimon
              - dp_lte: 7000
          prompt: "NESTED-DELETE"
      - if:
          condition: { binding_present: del_target }
          then:
            - delete_permanent: { target: del_target }
"#;

const NESTED_DRAW_OPT_YAML: &str = r#"
card: T-NESTED-DRAW
name: Nested Draw Option
kind: option
color: [yellow]
cost: 5
effects:
  - text: "[Main] <Draw 1>."
    when: main
    process:
      - draw: { of: you, count: 1 }
"#;

fn opp_4000() -> digimon_engine::card_data::CardData {
    let mut c = make_test_card("OPP-4K", "Opp 4000");
    c.card_kind = CardKind::Digimon;
    c.level = Some(4);
    c.dp = Some(4000);
    c.play_cost = 4;
    c.colors = vec![CardColor::Green];
    c
}

fn pick_first_non_pass(runner: &mut DebugRunner) -> String {
    let view = runner.pending_selection_view().expect("expected prompt");
    let prompt = view.prompt.clone();
    let act = view
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("non-pass action");
    runner.execute_action(view.selecting_player, act).expect("execute");
    prompt
}

#[test]
fn zero_dp_digimon_survives_until_nested_option_main_resolves() {
    let mut r = DebugRunner::builder()
        .from_dsl_yaml(OUTER_YAML)
        .expect("outer")
        .from_dsl_yaml(NESTED_OPT_YAML)
        .expect("nested opt")
        .add_card(opp_4000())
        .add_card(make_test_card("FILL", "Fill"))
        .hand(0, &["T-OUTER-DP", "T-NESTED-OPT"])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start();
    r.place_on_field(1, "OPP-4K", Some(0));
    r.game.enter_main_phase();

    let _ = r.play(0, 0);
    let mut seen_prompts = Vec::new();
    for _ in 0..8 {
        if r.pending_selection_view().is_none() {
            break;
        }
        seen_prompts.push(pick_first_non_pass(&mut r));
    }

    assert!(
        seen_prompts.iter().any(|p| p == "OUTER-DP"),
        "outer DP step must prompt; saw {seen_prompts:?}"
    );
    assert!(
        seen_prompts.iter().any(|p| p == "OUTER-USE-OPT"),
        "outer option pick must prompt; saw {seen_prompts:?}"
    );
    assert!(
        seen_prompts.iter().any(|p| p == "NESTED-DP"),
        "0-DP Digimon must still be on field when nested Option [Main] runs (CR 4.3 §14-2 / §17-1-2-2); saw {seen_prompts:?}"
    );
    assert!(
        seen_prompts.iter().any(|p| p == "NESTED-DELETE"),
        "0-DP Digimon must still be selectable for nested Option's delete step; saw {seen_prompts:?}"
    );
    assert_eq!(r.battle_area_size(1), 0, "OPP-4K deleted by nested Option");
}

#[test]
fn zero_dp_digimon_is_deleted_by_rule_check_after_outer_effect_finishes() {
    let mut r = DebugRunner::builder()
        .from_dsl_yaml(OUTER_YAML)
        .expect("outer")
        .from_dsl_yaml(NESTED_DRAW_OPT_YAML)
        .expect("nested draw opt")
        .add_card(opp_4000())
        .add_card(make_test_card("FILL", "Fill"))
        .hand(0, &["T-OUTER-DP", "T-NESTED-DRAW"])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start();
    r.place_on_field(1, "OPP-4K", Some(0));
    r.game.enter_main_phase();

    let _ = r.play(0, 0);
    // Step 1: apply -5000 DP -> OPP-4K is now 0 DP, still alive while outer effect is parked.
    let p1 = pick_first_non_pass(&mut r);
    assert_eq!(p1, "OUTER-DP");
    assert_eq!(r.battle_area_size(1), 1, "OPP-4K stays alive mid-effect");

    // Step 2: use T-NESTED-DRAW (draws 1, does not delete OPP-4K).
    let p2 = pick_first_non_pass(&mut r);
    assert_eq!(p2, "OUTER-USE-OPT");

    // Once the outer effect completes, state-based rules check must delete 0-DP OPP-4K.
    assert!(r.pending_selection_view().is_none());
    assert_eq!(
        r.battle_area_size(1),
        0,
        "0-DP OPP-4K must be deleted by rule check once the outer effect finishes"
    );
}
