//! RB1-011 Jellymon — Digimon, Lv.3, Blue, DP 1000, Cost 3.
//!
//! Printed:
//!   [On Play] Reveal the top 3 cards of your deck. Add 1 card with [Jellymon]
//!   in its text and 1 [Kiyoshiro Higashimitarai] among them to your hand.
//!   Place the remaining cards at the bottom of your deck in any order.
//!   Inherited: [Your Turn] [Once Per Turn] When one of your effects trashes a
//!   card in your hand, gain 1 memory.

use digimon_engine::action::space::{PLAY_HAND_START, SEL_REVEAL_START};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::selection::SelectionKind;

const ID: &str = "RB1-011";

const DISCARD_HOST_YAML: &str = r#"
card: T-DISCARDER
name: Blue Host
kind: digimon
level: 4
color: [blue]
cost: 5
dp: 5000
traits: []
effects:
  - when: main_on_field
    summary: "Trash 1 card in hand"
    process:
      - select_hand:
          of: you
          bind_as: card
          optional: false
          filter: {}
          prompt: "Trash 1 card"
      - trash_from_hand_by_index: { of: you, hand_index: card }
"#;

fn digimon(id: &str, name: &str, text: &str) -> CardData {
    let mut c = make_test_card_with_level(id, name, 3);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.dp = Some(2000);
    c.effect_text = text.to_string();
    c
}

fn tamer(id: &str, name: &str, text: &str) -> CardData {
    let mut c = make_test_card_with_level(id, name, 0);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Blue];
    c.level = None;
    c.dp = None;
    c.effect_text = text.to_string();
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("RB1-011 compiles")
        .from_dsl_yaml(DISCARD_HOST_YAML)
        .expect("T-DISCARDER compiles")
        .add_card(digimon("JEL-TEXT", "Some Mon", "Mentions [Jellymon] in text."))
        .add_card(tamer("KIYO", "Kiyoshiro Higashimitarai", ""))
        .add_card(digimon("FILL", "Filler", ""))
        .add_card(digimon("TAIL", "Tail", ""))
        .deck(1, &["TAIL"; 8])
        .memory(10)
}

#[test]
fn rb1_011_on_play_reveals_3_adds_jellymon_text_and_kiyoshiro() {
    let mut r = base()
        .hand(0, &[ID])
        .deck(0, &["TAIL", "FILL", "JEL-TEXT", "KIYO"])
        .start();
    r.skip_mulligan();
    r.game.decode_action(PLAY_HAND_START, 0);

    assert_eq!(r.game.revealed_cards.len(), 3);
    assert!(matches!(
        r.pending_kind(),
        Some(SelectionKind::RevealBucket { bucket_index: 0, .. })
    ));
    r.choose_prompt_card("JEL-TEXT", None).unwrap();
    assert!(matches!(
        r.pending_kind(),
        Some(SelectionKind::RevealBucket { bucket_index: 1, .. })
    ));
    r.choose_prompt_card("KIYO", None).unwrap();
    while let Some(view) = r.pending_selection_view() {
        if matches!(view.kind, SelectionKind::OrderedPermutation { .. }) {
            r.execute_action(0, SEL_REVEAL_START).unwrap();
        } else {
            break;
        }
    }
    r.auto_resolve().unwrap();

    let hand_ids: Vec<String> = r.game.players[0]
        .hand
        .iter()
        .map(|c| c.card_id(&r.game.card_data).to_string())
        .collect();
    assert!(hand_ids.contains(&"JEL-TEXT".to_string()));
    assert!(hand_ids.contains(&"KIYO".to_string()));
    assert_eq!(hand_ids.len(), 2);
}

#[test]
fn rb1_011_inherited_gains_1_memory_once_per_turn_on_own_hand_trash() {
    let mut r = base()
        .hand(0, &["FILL", "FILL"])
        .deck(0, &["TAIL"; 6])
        .start();
    r.skip_mulligan();
    let host = r.place_stack(0, &[ID, "T-DISCARDER"]);
    r.game.memory = 5;
    let before = r.memory();
    let act = digimon_engine::action::space::FIELD_EFFECT_START
        + (host.index as u16) * digimon_engine::action::space::EFFECTS_PER_PERMANENT
        + digimon_engine::action::space::FIELD_EFFECT_SLOT_FOR_MAIN;

    r.game.decode_action(act, 0);
    r.choose_prompt_card("FILL", Some(0)).unwrap();
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), before + 1, "gained 1 memory on first hand trash");

    // Second trash same turn does not gain memory again ([Once Per Turn]).
    r.game.decode_action(act, 0);
    r.choose_prompt_card("FILL", Some(0)).unwrap();
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), before + 1, "OPT prevents second memory gain");
}
