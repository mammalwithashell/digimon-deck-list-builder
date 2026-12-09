//! EX2-019 Renamon — Digimon, Lv.3, Yellow, DP 1000, Cost 3. Traits: Beastkin.
//!
//! Printed text (official Bandai DB — data/card_bundles/EX2-019.md):
//!   [On Play] Reveal the top 4 cards of your deck. Add 1 card with [Kyubimon],
//!   [Taomon], or [Sakuyamon] in its name and 1 [Rika Nonaka] among them to
//!   your hand. Place the remaining cards at the bottom of your deck in any
//!   order.
//!   Inherited Effect:
//!   [Your Turn] [Once Per Turn] When you use an Option card with a cost of 2
//!   or more, gain 1 memory.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::space::{PLAY_HAND_START, SEL_REVEAL_START};
use digimon_engine::card_data::CardData;
use digimon_engine::card_source::CardSource;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};
use digimon_engine::selection::{OptionPlayResult, SelectionKind};

const CARD_ID: &str = "EX2-019";

const OPT_COST_1_YAML: &str = r#"
card: T-OPT1
name: Cheap Yellow Option
kind: option
color: [yellow]
cost: 1
effects:
  - when: main_from_hand
    summary: "[Main] Draw 1"
    process:
      - draw: { of: you, count: 1 }
"#;

const OPT_COST_2_YAML: &str = r#"
card: T-OPT2
name: Cost Two Yellow Option
kind: option
color: [yellow]
cost: 2
effects:
  - when: main_from_hand
    summary: "[Main] Draw 1"
    process:
      - draw: { of: you, count: 1 }
"#;

fn yellow_digimon(id: &str, name: &str, level: u8) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Yellow];
    c.level = Some(level);
    c.play_cost = 4;
    c.dp = Some(4000);
    c
}

fn named_option(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Option;
    c.colors = vec![CardColor::Yellow];
    c.level = None;
    c.dp = None;
    c.play_cost = 2;
    c
}

fn rika_tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Yellow];
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c
}

fn zone_ids(cards: &[CardSource], r: &DebugRunner) -> Vec<String> {
    cards
        .iter()
        .map(|c| c.card_id(&r.game.card_data).to_string())
        .collect()
}

fn reveal_action(r: &DebugRunner, id: &str) -> u16 {
    SEL_REVEAL_START
        + r.game
            .revealed_cards
            .iter()
            .position(|c| c.card_id(&r.game.card_data) == id)
            .expect("revealed card") as u16
}

#[test]
fn ex2_019_on_play_reveals_4_adds_kyubimon_family_card_and_rika_nonaka() {
    // Deck is bottom-first: TAIL stays unrevealed; top 4 are KYUBI, TAOMON-OPT, RIKA, FILLER.
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX2-019 YAML compiles")
        .add_card(yellow_digimon("KYUBI", "Kyubimon", 4))
        .add_card(named_option("TAOMON-OPT", "Taomon's Talisman"))
        .add_card(rika_tamer("RIKA", "Rika Nonaka"))
        .add_card(make_test_card("FILLER", "Filler"))
        .add_card(make_test_card("TAIL", "Tail"))
        .hand(0, &[CARD_ID])
        .deck(0, &["TAIL", "FILLER", "RIKA", "TAOMON-OPT", "KYUBI"])
        .deck(1, &["TAIL"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    r.game.decode_action(PLAY_HAND_START, 0);
    assert_eq!(r.game.revealed_cards.len(), 4);

    // Bucket 0: "1 card with [Kyubimon], [Taomon], or [Sakuyamon] in its name"
    // accepts BOTH Digimon (KYUBI) and non-Digimon Option (TAOMON-OPT).
    let b0 = r.pending_selection_view().expect("bucket 0 prompt");
    assert!(!b0.is_optional);
    assert_eq!(b0.valid_action_ids.len(), 2);
    let pick_opt = reveal_action(&r, "TAOMON-OPT");
    r.execute_action(0, pick_opt).expect("pick TAOMON-OPT");

    // Bucket 1: 1 [Rika Nonaka].
    let b1 = r.pending_selection_view().expect("bucket 1 prompt");
    assert!(!b1.is_optional);
    assert_eq!(b1.valid_action_ids.len(), 1);
    let pick_rika = reveal_action(&r, "RIKA");
    r.execute_action(0, pick_rika).expect("pick RIKA");

    // Order the 2 remaining cards (KYUBI, FILLER) onto deck bottom.
    while let Some(view) = r.pending_selection_view() {
        assert!(matches!(view.kind, SelectionKind::OrderedPermutation { .. }));
        r.execute_action(0, view.valid_action_ids[0])
            .expect("order remainder");
    }

    assert_eq!(
        zone_ids(&r.game.players[0].hand, &r),
        vec!["TAOMON-OPT".to_string(), "RIKA".to_string()]
    );
    assert_eq!(r.deck_size(0), 3, "TAIL + 2 remaining cards on bottom");
    assert_eq!(
        r.game.players[0].deck.last().unwrap().card_id(&r.game.card_data),
        "TAIL",
        "unrevealed TAIL stays on top of deck"
    );
}

#[test]
fn ex2_019_inherited_gains_1_memory_on_option_cost_2_or_more_once_per_turn() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX2-019 YAML compiles")
        .from_dsl_yaml(OPT_COST_1_YAML)
        .expect("T-OPT1 compiles")
        .from_dsl_yaml(OPT_COST_2_YAML)
        .expect("T-OPT2 compiles")
        .add_card(yellow_digimon("KYUBI", "Kyubimon", 4))
        .add_card(make_test_card("PAD", "Pad"))
        .hand(0, &["T-OPT1", "T-OPT2", "T-OPT2"])
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    // Place EX2-019 as inherited source under a Yellow Digimon (also satisfies color req).
    r.place_stack(0, &[CARD_ID, "KYUBI"]);

    // 1) Cost-1 Option: must NOT trigger EX2-019 inherited. Memory 10 - 1 = 9.
    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Trashed);
    assert_eq!(r.memory(), 9, "cost-1 Option must not trigger EX2-019 inherited");

    // 2) First Cost-2 Option: triggers EX2-019 inherited => -2 + 1 = 8.
    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Trashed);
    assert_eq!(
        r.memory(),
        8,
        "cost-2 Option must trigger EX2-019 inherited for +1 memory"
    );

    // 3) Second Cost-2 Option on same turn: [Once Per Turn] already spent => 8 - 2 = 6.
    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Trashed);
    assert_eq!(
        r.memory(),
        6,
        "[Once Per Turn] must prevent gaining memory a second time this turn"
    );
}
