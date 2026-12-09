//! EX12-067 Kiyoshiro Higashimitarai — Tamer, Blue, Cost 4. Traits: DS.
//!
//! Printed text (code/digimon-engine/cards/ex12/EX12-067.json):
//!   [Start of Your Turn] If you have 2 or less memory, set it to 3.
//!   [Your Turn] When one of your Digimon with [Jellymon] in its text or the
//!     [DS] trait attacks, by suspending this Tamer, activate 1 of the effects
//!     below:
//!     · It may digivolve into a level 6 or lower card with [Jellymon] in its
//!       text or the [DS] trait in the hand with the cost reduced by 1.
//!     · You may use 1 Option card with [Jellymon] in its text or the [DS] trait
//!       from your hand with the cost reduced by 2.
//!   [Security] Play this card without paying the cost.

#![allow(dead_code, unused_imports)]

use super::support::{
    digimon, field_contains, is_suspended, plain_digimon, top_card_id, with_evo_cost, DebugRunner,
};
use digimon_engine::enums::{CardColor, EffectTiming};
use digimon_engine::selection::{SelectionKind, TriggerSource};

const CARD_ID: &str = "EX12-067";

const MENU_DIGIVOLVE: u16 = 30;
const MENU_USE_OPTION: u16 = 31;
const MENU_SUSPEND_ONLY: u16 = 32;
const MENU_DO_NOT_USE: u16 = 33;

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
fn ex12_067_start_of_turn_sets_memory_to_3_when_2_or_less() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX12-067 compiles")
        .add_card(plain_digimon("FILLER", CardColor::Blue, 3, 2000))
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
        .memory(1)
        .start();
    let k = r.place_on_field(0, CARD_ID, Some(0));
    r.game
        .enqueue_triggered(EffectTiming::StartOfYourTurn, TriggerSource::Permanent(k));
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 3);
}

#[test]
fn ex12_067_on_ds_attack_suspends_to_digivolve_attacker_at_minus_1() {
    let evo = with_evo_cost(
        digimon("DS-LV5", CardColor::Blue, 5, 7, 7000, &["DS"]),
        CardColor::Blue,
        4,
        3,
    );
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX12-067 compiles")
        .add_card(digimon("DS-LV4", CardColor::Blue, 4, 5, 5000, &["DS"]))
        .add_card(evo)
        .add_card(plain_digimon("SEC", CardColor::Purple, 3, 1000))
        .hand(0, &["DS-LV5"])
        .security(1, &["SEC"])
        .deck(0, &["SEC"; 6])
        .deck(1, &["SEC"; 6])
        .memory(5)
        .start();
    r.set_turn(1);
    let kiyo = r.place_on_field(0, CARD_ID, Some(0));
    let atk = r.place_on_field(0, "DS-LV4", Some(0));

    r.attack_player(atk, 1, false);
    assert_eq!(r.pending_kind(), Some(SelectionKind::EffectChoice));
    r.execute_action(0, MENU_DIGIVOLVE).unwrap();
    r.choose_prompt_card("DS-LV5", None).unwrap();
    let _ = r.auto_resolve();

    assert!(is_suspended(&r, 0, kiyo.index as usize));
    assert_eq!(top_card_id(&r, 0, atk.index as usize), "DS-LV5");
    assert_eq!(r.memory(), 5 - (3 - 1), "digivolve cost 3 reduced by 1 -> 2");
}

#[test]
fn ex12_067_on_ds_attack_suspends_to_use_ds_option_at_minus_2() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX12-067 compiles")
        .from_dsl_yaml(DS_OPT_YAML)
        .expect("T-DSOPT compiles")
        .add_card(digimon("DS-LV4", CardColor::Blue, 4, 5, 5000, &["DS"]))
        .add_card(plain_digimon("SEC", CardColor::Purple, 3, 1000))
        .hand(0, &["T-DSOPT"])
        .security(1, &["SEC"])
        .deck(0, &["SEC"; 6])
        .deck(1, &["SEC"; 6])
        .memory(5)
        .start();
    r.set_turn(1);
    let kiyo = r.place_on_field(0, CARD_ID, Some(0));
    let atk = r.place_on_field(0, "DS-LV4", Some(0));

    r.attack_player(atk, 1, false);
    r.execute_action(0, MENU_USE_OPTION).unwrap();
    r.choose_prompt_card("T-DSOPT", None).unwrap();
    let _ = r.auto_resolve();

    assert!(is_suspended(&r, 0, kiyo.index as usize));
    assert_eq!(r.memory(), 5 - (3 - 2), "Option use cost 3 reduced by 2 -> 1");
    assert_eq!(r.hand_size(0), 1, "Option [Main] drew 1");
}

#[test]
fn ex12_067_security_plays_self_without_paying_cost() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX12-067 compiles")
        .add_card(plain_digimon("ATK", CardColor::Red, 4, 5000))
        .security(1, &[CARD_ID])
        .memory(5)
        .start();
    let atk = r.place_on_field(0, "ATK", Some(0));
    r.attack_player(atk, 1, false);
    let _ = r.auto_resolve();

    assert!(field_contains(&r, 1, CARD_ID));
}
