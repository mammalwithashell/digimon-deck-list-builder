//! P-168 Yao Qinglan behavioral tests (synthetic boards only).
//! - [Start of Your Main Phase] If your opponent has a Digimon, gain 1 memory.
//! - [Your Turn] When effects add digivolution cards to any of your Digimon
//!   with [Aqua] or [Sea Animal] in any of their traits, by suspending this
//!   Tamer, one of those Digimon may digivolve into a Digimon card with [Aqua]
//!   or [Sea Animal] in any of its traits in the hand with the digivolution
//!   cost reduced by 1.
//! - [Security] Play this card without paying the cost.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::TriggerSource;

const ID: &str = "P-168";

const AQUA_PLACER_YAML: &str = r#"
card: TEST-AQUA-PLACER
name: AquaPlacermon
kind: digimon
level: 3
color: [blue]
cost: 3
dp: 2000
traits: [Aquatic]
effects:
  - when: on_play
    summary: "[On Play] Place 1 card from trash as bottom digivolution card"
    process:
      - select_trash:
          of: you
          bind_as: placed
          filter: {}
          prompt: "Place 1 card from your trash under this Digimon"
      - place_as_bottom_source:
          source: placed
          target: source
"#;

const NON_AQUA_PLACER_YAML: &str = r#"
card: TEST-DRAGON-PLACER
name: DragonPlacermon
kind: digimon
level: 3
color: [blue]
cost: 3
dp: 2000
traits: [Dragon]
effects:
  - when: on_play
    summary: "[On Play] Place 1 card from trash as bottom digivolution card"
    process:
      - select_trash:
          of: you
          bind_as: placed
          filter: {}
          prompt: "Place 1 card from your trash under this Digimon"
      - place_as_bottom_source:
          source: placed
          target: source
"#;

fn evo_mon(id: &str, level: u8, traits: &[&str], evo_cost: u16) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(5000);
    c.colors = vec![CardColor::Blue];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c.evo_costs.push(EvoCost {
        card_color: CardColor::Blue as u8,
        level: level - 1,
        memory_cost: evo_cost,
    });
    c
}

fn base(hand: &[&str]) -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("P-168 loads")
        .from_dsl_yaml(AQUA_PLACER_YAML)
        .expect("aqua placer loads")
        .from_dsl_yaml(NON_AQUA_PLACER_YAML)
        .expect("dragon placer loads")
        .add_card(evo_mon("SEA-4", 4, &["Sea Animal"], 2))
        .add_card(evo_mon("OPP-MON", 4, &["Dragon"], 2))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, hand)
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r
}

#[test]
fn p_168_start_of_main_gains_1_memory_only_when_opponent_has_digimon() {
    let mut r = base(&[]);
    r.place_on_field(0, ID, Some(0));
    r.place_on_field(1, "OPP-MON", Some(0));
    let mem = r.memory();
    r.game.enter_main_phase();
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), mem + 1);

    let mut r_empty = base(&[]);
    r_empty.place_on_field(0, ID, Some(0));
    let mem_e = r_empty.memory();
    r_empty.game.enter_main_phase();
    r_empty.auto_resolve().unwrap();
    assert_eq!(r_empty.memory(), mem_e);
}

#[test]
fn p_168_on_add_source_to_aqua_digimon_suspends_tamer_and_digivolves_for_cost_minus_1() {
    let mut r = base(&["SEA-4"]);
    let yao = r.place_on_field(0, ID, Some(0));
    let aqua = r.place_on_field(0, "TEST-AQUA-PLACER", Some(0));
    r.inject_trash(0, "FILLER");
    let mem_before = r.memory();

    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(aqua));
    r.game.drain_effect_queue();

    // Step 1: pick trash card to place under Aquatic Digimon.
    // Step 2: accept Yao Qinglan optional suspend-self trigger, pick the Aquatic Digimon, pick SEA-4.
    while let Some(v) = r.pending_selection_view() {
        let pick = v
            .valid_action_ids
            .iter()
            .copied()
            .find(|&a| a != PASS)
            .unwrap_or(v.valid_action_ids[0]);
        r.execute_action(v.selecting_player, pick).unwrap();
    }

    assert!(
        r.game.players[0].battle_area[yao.index as usize].is_suspended,
        "Yao Qinglan suspended as cost"
    );
    assert_eq!(
        r.game.players[0].battle_area[aqua.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "SEA-4",
        "Aquatic Digimon digivolved into Sea Animal Lv.4"
    );
    assert_eq!(
        mem_before - r.memory(),
        1,
        "evo cost 2 reduced by 1 to 1"
    );
}

#[test]
fn p_168_does_not_trigger_when_source_added_to_non_aqua_digimon() {
    let mut r = base(&["SEA-4"]);
    let yao = r.place_on_field(0, ID, Some(0));
    let dragon = r.place_on_field(0, "TEST-DRAGON-PLACER", Some(0));
    r.inject_trash(0, "FILLER");

    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(dragon));
    r.game.drain_effect_queue();
    // Pick the trash card to place under Dragon.
    let v = r.pending_selection_view().expect("trash pick");
    r.execute_action(0, v.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    assert!(
        !r.game.players[0].battle_area[yao.index as usize].is_suspended,
        "Yao Qinglan must not trigger for [Dragon] trait"
    );
}
