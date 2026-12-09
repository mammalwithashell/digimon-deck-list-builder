//! EX12-027 TeslaJellymon — Digimon, Lv.4, Blue/Yellow, DP 6000, Cost 5.
//! Traits: Mollusk, DS. Form: Champion. Attribute: Data.
//!
//! Printed text (code/digimon-engine/cards/ex12/EX12-027.json):
//!   [Digivolve] [Jellymon]/Lv.3 w/[DS] trait: Cost 2.
//!   [Main] [Once Per Turn] You may play or use 1 card with [Jellymon] in its
//!     text or the [DS] trait from your hand with the cost reduced by 2.
//!   Inherited: [When Attacking] [Once Per Turn] ＜Draw 1＞. Then, if your hand
//!     has 7 or more cards, trash 1 card in your hand.

#![allow(dead_code, unused_imports)]

use super::support::{
    digimon, field_contains, plain_digimon, select_first_non_pass, DebugRunner,
};
use digimon_engine::enums::{CardColor, EffectTiming, PlaySource};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "EX12-027";

const DS_OPT_YAML: &str = r#"
card: T-DSOPT
name: DsOpt
kind: option
color: [blue]
cost: 3
traits: [DS]
effects:
  - when: main_from_hand
    summary: "[Main] <Draw 1>"
    process:
      - draw: { of: you, count: 1 }
"#;

#[test]
fn ex12_027_alt_digivolve_on_jellymon_costs_2() {
    let mut jelly = plain_digimon("JELLY", CardColor::Red, 3, 2000);
    jelly.card_name = "Jellymon".to_string();

    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX12-027 compiles")
        .add_card(jelly)
        .add_card(plain_digimon("FILLER", CardColor::Blue, 3, 2000))
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
        .memory(5)
        .start();

    let j = r.place_on_field(0, "JELLY", Some(0));
    let h = r.add_to_hand(0, CARD_ID);
    assert!(r
        .game
        .digivolve_from_hand(0, h, j.index as usize, PlaySource::ByHand));
    assert_eq!(r.memory(), 3, "alt-digivolve onto [Jellymon] costs 2");
}

#[test]
fn ex12_027_main_opt_plays_ds_digimon_with_cost_reduced_by_2() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX12-027 compiles")
        .add_card(digimon("DS-PLAY", CardColor::Blue, 3, 4, 2000, &["DS"]))
        .add_card(plain_digimon("PLAIN", CardColor::Blue, 3, 2000))
        .add_card(plain_digimon("FILLER", CardColor::Blue, 3, 2000))
        .hand(0, &["DS-PLAY", "PLAIN"])
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
        .memory(5)
        .start();
    r.game.enter_main_phase();
    let tesla = r.place_on_field(0, CARD_ID, Some(0));

    assert!(r.game.activate_field_main(0, tesla.index as usize));
    let candidates: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(candidates, vec!["DS-PLAY".to_string()]);
    r.choose_prompt_card("DS-PLAY", None).unwrap();
    let _ = r.auto_resolve();

    assert!(field_contains(&r, 0, "DS-PLAY"));
    assert_eq!(r.memory(), 5 - (4 - 2), "cost 4 reduced by 2 -> 2");
    assert!(
        !r.game.activate_field_main(0, tesla.index as usize),
        "[Once Per Turn] prevents second activation"
    );
}

#[test]
fn ex12_027_main_opt_can_use_ds_option_with_cost_reduced_by_2() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX12-027 compiles")
        .from_dsl_yaml(DS_OPT_YAML)
        .expect("T-DSOPT compiles")
        .add_card(plain_digimon("FILLER", CardColor::Blue, 3, 2000))
        .hand(0, &["T-DSOPT"])
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
        .memory(5)
        .start();
    r.game.enter_main_phase();
    let tesla = r.place_on_field(0, CARD_ID, Some(0));

    assert!(r.game.activate_field_main(0, tesla.index as usize));
    r.choose_prompt_card("T-DSOPT", None).unwrap();
    let _ = r.auto_resolve();

    assert_eq!(r.memory(), 5 - (3 - 2), "Option use cost 3 reduced by 2 -> 1");
    assert_eq!(r.hand_size(0), 1, "Option [Main] drew 1");
}

#[test]
fn ex12_027_inherited_draws_and_trashes_at_7_in_hand() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX12-027 compiles")
        .add_card(plain_digimon("HOST", CardColor::Blue, 5, 7000))
        .add_card(plain_digimon("FILLER", CardColor::Blue, 3, 2000))
        .hand(0, &["FILLER"; 6])
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
        .memory(5)
        .start();
    let s = r.place_stack(0, &[CARD_ID, "HOST"]);
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(s));
    r.game.drain_effect_queue();
    select_first_non_pass(&mut r);
    let _ = r.auto_resolve();
    assert_eq!(r.hand_size(0), 6);
    assert_eq!(r.trash_size(0), 1);
}
