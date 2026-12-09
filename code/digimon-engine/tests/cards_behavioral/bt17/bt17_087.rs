//! Behavioral tests for BT17-087 Marcus Damon.
//!
//! Printed text (official Bandai DB):
//!   [On Play] Until the end of your opponent's turn, 1 of your [Marcus Damon]s
//!     is also treated as a 3000 DP Digimon, can't digivolve and gains <Blocker>.
//!   [All Turns] When this Tamer becomes suspended, 1 of your Digimon gets
//!     +3000 DP for the turn. If you have a Digimon with [Agumon] or [Greymon]
//!     in its name, gain 1 memory.
//!   Security Effect: [Security] Play this card without paying the cost.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword, ModifierType};

const CARD_ID: &str = "BT17-087";

const SUSPEND_TAMER_OPT_YAML: &str = r#"
card: TEST-SUSPEND-OPT
name: Test Suspend Tamer Option
kind: option
color: [yellow]
cost: 0
effects:
  - when: main_from_hand
    process:
      - select_own_permanent:
          optional: false
          bind_as: t
          filter: { kind: tamer, is_unsuspended: true }
          prompt: "Suspend 1 of your Tamers"
      - suspend: { target: t }
"#;

fn digi(id: &str, name: &str, dp: i32, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(4);
    c.dp = Some(dp);
    c.colors = vec![color];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT17-087 YAML compiles")
        .from_dsl_yaml(SUSPEND_TAMER_OPT_YAML)
        .expect("suspend opt compiles")
        .add_card(digi("FILL", "Filler", 2000, CardColor::White))
        .add_card(digi("AGUMON", "Agumon", 2000, CardColor::Yellow))
        .add_card(digi("PLAIN", "Patamon", 2000, CardColor::Yellow))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .security(1, &["FILL"; 3])
        .memory(10)
}

#[test]
fn bt17_087_on_play_treats_marcus_as_3000_dp_digimon_with_blocker_and_cant_digivolve() {
    let mut r = builder().hand(0, &[CARD_ID]).start();
    r.set_phase(GamePhase::Main);

    r.play(0, 0).expect("Marcus plays");
    r.auto_resolve().unwrap();

    let marcus = r.perm_handle(0, 0);
    assert!(r.game.modifiers.has(marcus, ModifierType::TreatAsDigimon));
    assert!(r.game.modifiers.has(marcus, ModifierType::CannotDigivolve));
    assert!(r.game.has_keyword(marcus, Keyword::Blocker));
    assert_eq!(r.effective_dp(marcus), Some(3000));
}

#[test]
fn bt17_087_on_suspend_buffs_digimon_and_gains_memory_with_agumon_or_greymon() {
    let mut r = builder()
        .hand(0, &["TEST-SUSPEND-OPT"])
        .memory(5)
        .start();
    r.place_on_field(0, CARD_ID, Some(0));
    let agu = r.place_on_field(0, "AGUMON", Some(0));
    r.set_phase(GamePhase::Main);

    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid, "suspend option plays");
    r.auto_resolve().unwrap();

    assert_eq!(r.effective_dp(agu), Some(5000)); // 2000 + 3000
    assert_eq!(r.memory(), 6); // +1 memory because Agumon is in play.
}

#[test]
fn bt17_087_on_suspend_without_agumon_or_greymon_does_not_gain_memory() {
    let mut r = builder()
        .hand(0, &["TEST-SUSPEND-OPT"])
        .memory(5)
        .start();
    r.place_on_field(0, CARD_ID, Some(0));
    let plain = r.place_on_field(0, "PLAIN", Some(0));
    r.set_phase(GamePhase::Main);

    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid, "suspend option plays");
    r.auto_resolve().unwrap();

    assert_eq!(r.effective_dp(plain), Some(5000));
    assert_eq!(r.memory(), 5);
}

#[test]
fn bt17_087_security_plays_self_without_paying_cost() {
    let mut r = builder().security(1, &[CARD_ID]).start();
    let atk = r.place_on_field(0, "AGUMON", Some(0));
    r.set_phase(GamePhase::Main);

    r.attack_player(atk, 1, false);
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        CARD_ID
    );
}
