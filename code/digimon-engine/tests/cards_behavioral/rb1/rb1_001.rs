//! RB1-001 Gurimon — Digi-Egg, Lv.2, Red, Lesser, In-Training.
//!
//! Printed:
//!   Inherited: [Your Turn] [Once Per Turn] When one of your effects places a
//!   digivolution card under this Digimon, <Draw 1>.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "RB1-001";

const PLACE_SELF_SOURCE_YAML: &str = r#"
card: T-PLACER
name: Gammamon
kind: digimon
level: 3
color: [red]
cost: 3
dp: 3000
traits: []
effects:
  - when: main_on_field
    summary: "Place 1 card from hand as this Digimon's bottom digivolution card"
    process:
      - select_hand:
          of: you
          bind_as: card
          optional: false
          filter: {}
          prompt: "Choose 1 card from hand to place under this Digimon"
      - place_as_bottom_source:
          source: card
          target: source
"#;

fn digimon(id: &str, name: &str, lv: u8) -> CardData {
    let mut c = make_test_card_with_level(id, name, lv);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Red];
    c.dp = Some(3000);
    c
}

fn base(hand: &[&str]) -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("RB1-001 compiles")
        .from_dsl_yaml(PLACE_SELF_SOURCE_YAML)
        .expect("T-PLACER compiles")
        .add_card(digimon("FILL", "Filler", 3))
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .hand(0, hand)
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r
}

#[test]
fn rb1_001_metadata_and_single_inherited_clause() {
    let r = base(&[]);
    let card = r.compiled_card(ID).expect("RB1-001 compiled");
    assert_eq!(card.effects.len(), 1);
    let data = r.game.card_data.iter().find(|d| d.card_id == ID).unwrap();
    assert_eq!(data.card_name, "Gurimon");
    assert_eq!(data.card_kind, CardKind::DigiEgg);
    assert_eq!(data.level, Some(2));
}

#[test]
fn rb1_001_draws_once_per_turn_when_own_effect_places_source_under_carrier() {
    let mut r = base(&["FILL", "FILL"]);
    let host = r.place_stack(0, &[ID, "T-PLACER"]);
    let deck_before = r.deck_size(0);

    let main_action = digimon_engine::action::space::FIELD_EFFECT_START
        + (host.index as u16) * digimon_engine::action::space::EFFECTS_PER_PERMANENT
        + digimon_engine::action::space::FIELD_EFFECT_SLOT_FOR_MAIN;
    r.game.decode_action(main_action, 0);
    r.choose_prompt_card("FILL", Some(0)).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.deck_size(0), deck_before - 1, "drew 1 card");
    assert_eq!(r.hand_size(0), 2, "1 placed, 1 drawn");

    // Second placement on the same turn does not draw again ([Once Per Turn]).
    r.game.decode_action(main_action, 0);
    r.choose_prompt_card("FILL", Some(0)).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.deck_size(0), deck_before - 1, "OPT prevents second draw");
    assert_eq!(r.hand_size(0), 1);
}
