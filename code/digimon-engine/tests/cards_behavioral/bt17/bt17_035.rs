//! Behavioral tests for BT17-035 Taomon.
//!
//! Printed text (official Bandai DB):
//!   <Barrier>
//!   [When Digivolving] You may use 1 Option card that is yellow or has [Plug-In]
//!     in its name from your hand with the use cost reduced by 2.
//!   Inherited: [When Attacking] [Once Per Turn] If this Digimon has [Sakuyamon]
//!     in its name, you may use 1 Option card that is yellow or has [Plug-In] in
//!     its name from your hand with the use cost reduced by 2.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword, PlaySource};

const CARD_ID: &str = "BT17-035";

const YELLOW_OPT_YAML: &str = r#"
card: TEST-Y-OPT
name: Test Yellow Option
kind: option
color: [yellow]
cost: 3
effects:
  - when: main_from_hand
    process:
      - draw: { of: you, count: 1 }
"#;

const PLUGIN_OPT_YAML: &str = r#"
card: TEST-PLUGIN-OPT
name: Red Plug-In
kind: option
color: [red]
cost: 2
effects:
  - when: main_from_hand
    process:
      - draw: { of: you, count: 1 }
"#;

const BLUE_OPT_YAML: &str = r#"
card: TEST-B-OPT
name: Plain Blue Option
kind: option
color: [blue]
cost: 2
effects:
  - when: main_from_hand
    process:
      - draw: { of: you, count: 1 }
"#;

fn digi(id: &str, name: &str, level: u8, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(7000);
    c.colors = vec![color];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT17-035 YAML compiles")
        .from_dsl_yaml(YELLOW_OPT_YAML)
        .expect("yellow opt")
        .from_dsl_yaml(PLUGIN_OPT_YAML)
        .expect("plugin opt")
        .from_dsl_yaml(BLUE_OPT_YAML)
        .expect("blue opt")
        .add_card(digi("FILL", "Filler", 3, CardColor::White))
        .add_card(digi("Y-LV4", "Kyubimon", 4, CardColor::Yellow))
        .add_card(digi("RED-ALLY", "Red Ally", 3, CardColor::Red))
        .add_card(digi("SAKUYAMON", "Sakuyamon", 6, CardColor::Yellow))
        .add_card(digi("OTHER-LV6", "Other Mega", 6, CardColor::Yellow))
        .deck(0, &["FILL"; 15])
        .deck(1, &["FILL"; 15])
        .security(1, &["FILL"; 5])
        .memory(10)
}

#[test]
fn bt17_035_has_barrier_keyword() {
    let mut r = builder().start();
    let h = r.place_on_field(0, CARD_ID, Some(0));
    assert!(r.game.has_keyword(h, Keyword::Barrier));
}

#[test]
fn bt17_035_when_digivolving_uses_yellow_option_with_cost_reduced_by_2() {
    let mut r = builder()
        .hand(0, &[CARD_ID, "TEST-Y-OPT", "TEST-B-OPT"])
        .start();
    let base = r.place_on_field(0, "Y-LV4", Some(0));
    r.set_phase(GamePhase::Main);

    assert!(r
        .game
        .digivolve_from_hand(0, 0, base.index as usize, PlaySource::ByHand));
    // TEST-Y-OPT is eligible; TEST-B-OPT is excluded (neither yellow nor Plug-In).
    let candidates = r.prompt_card_candidates();
    assert!(candidates.iter().any(|(_, id)| id == "TEST-Y-OPT"));
    assert!(!candidates.iter().any(|(_, id)| id == "TEST-B-OPT"));

    r.choose_prompt_card("TEST-Y-OPT", None).unwrap();
    r.auto_resolve().unwrap();

    // Paid 3 (digivolve) + max(0, 3 - 2) = 4 memory total.
    assert_eq!(r.memory(), 6);
}

#[test]
fn bt17_035_when_digivolving_enforces_color_requirement_on_plugin_option() {
    // Red Plug-In has no red permanent on board -> not offered (Q2785).
    let mut r = builder().hand(0, &[CARD_ID, "TEST-PLUGIN-OPT"]).start();
    let base = r.place_on_field(0, "Y-LV4", Some(0));
    r.set_phase(GamePhase::Main);

    assert!(r
        .game
        .digivolve_from_hand(0, 0, base.index as usize, PlaySource::ByHand));
    assert!(r.pending_selection_view().is_none());

    // With a red permanent on board, Red Plug-In IS offered and costs 2 - 2 = 0.
    let mut r2 = builder().hand(0, &[CARD_ID, "TEST-PLUGIN-OPT"]).start();
    let base2 = r2.place_on_field(0, "Y-LV4", Some(0));
    r2.place_on_field(0, "RED-ALLY", Some(0));
    r2.set_phase(GamePhase::Main);

    assert!(r2
        .game
        .digivolve_from_hand(0, 0, base2.index as usize, PlaySource::ByHand));
    r2.choose_prompt_card("TEST-PLUGIN-OPT", None).unwrap();
    r2.auto_resolve().unwrap();
    assert_eq!(r2.memory(), 7); // Only digivolve cost 3 paid; Option cost 2 - 2 = 0.
}

#[test]
fn bt17_035_inherited_requires_sakuyamon_name_and_reduces_option_cost() {
    // Negative: non-Sakuyamon carrier does not trigger.
    let mut r_neg = builder().hand(0, &["TEST-Y-OPT"]).start();
    let other = r_neg.place_stack(0, &[CARD_ID, "OTHER-LV6"]);
    r_neg.game.players[0].battle_area[other.index as usize].turn_played = 0;
    r_neg.set_phase(GamePhase::Main);
    r_neg.attack_player(other, 1, false);
    assert!(r_neg.pending_selection_view().is_none());

    // Positive: Sakuyamon carrier triggers and uses yellow Option for cost 3 - 2 = 1.
    let mut r_pos = builder().hand(0, &["TEST-Y-OPT"]).start();
    let sakuya = r_pos.place_stack(0, &[CARD_ID, "SAKUYAMON"]);
    r_pos.game.players[0].battle_area[sakuya.index as usize].turn_played = 0;
    r_pos.set_phase(GamePhase::Main);
    r_pos.attack_player(sakuya, 1, false);
    r_pos.choose_prompt_card("TEST-Y-OPT", None).unwrap();
    r_pos.auto_resolve().unwrap();
    assert_eq!(r_pos.memory(), 9);
}
