//! LM-004 Thetismon — Digimon, Blue, Lv.5, cost 7, 7000 DP. Traits: Aquabeast.
//!
//! # Card text (official Bandai DB — data/card_bundles/LM-004.md)
//! [Digivolve] Blue Lv.4: Cost 3
//! [On Play] [When Digivolving] By trashing 2 blue cards in your hand,
//!   unsuspend 1 of your Digimon and 1 of your [Kiyoshiro Higashimitarai], and
//!   this Digimon gains ＜Blocker＞ until the end of your opponent's turn.
//! Inherited Effect
//! [All Turns] [Once Per Turn] When a card with [Jellymon] in its text is
//!   trashed from your hand, you may unsuspend this Digimon.

#![allow(dead_code)]

use digimon_engine::action::space::encode_attack;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const CARD_ID: &str = "LM-004";

const HAND_TRASHER_YAML: &str = r#"
card: T-HANDTRASH
name: "Hand Trasher"
kind: digimon
level: 3
color: [blue]
cost: 3
dp: 1000
traits: [Mollusk]
effects:
  - text: "[On Play] Trash 1 card in your hand."
    when: on_play
    summary: "[On Play] Trash 1 card in your hand"
    process:
      - select_hand:
          of: you
          bind_as: discard
          optional: false
          filter: {}
          prompt: "Trash 1 card in your hand"
      - trash_from_hand_by_index: { of: you, hand_index: discard }
"#;

fn blue_digimon(id: &str, name: &str, level: u8, text: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(1000 * level as i32);
    c.play_cost = u16::from(level);
    c.colors = vec![CardColor::Blue];
    c.effect_text = text.to_string();
    c
}

fn kiyoshiro() -> CardData {
    let mut c = make_test_card("KIYOSHIRO", "Kiyoshiro Higashimitarai");
    c.card_kind = CardKind::Tamer;
    c.play_cost = 4;
    c.colors = vec![CardColor::Blue];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("LM-004 YAML loads")
        .from_dsl_yaml(HAND_TRASHER_YAML)
        .expect("hand trasher loads")
        .add_card(make_test_card("FILL", "Filler"))
        .add_card(blue_digimon("BLUE-A", "BlueA", 3, ""))
        .add_card(blue_digimon("BLUE-JELLY", "JellymonCard", 3, "Mention [Jellymon] here."))
        .add_card(blue_digimon("HOST", "Host", 6, ""))
        .add_card(kiyoshiro())
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
}

#[test]
fn lm_004_on_play_trashes_2_blue_unsuspends_digimon_and_kiyoshiro_and_gains_blocker() {
    let mut r = builder().hand(0, &["BLUE-A", "BLUE-A"]).start();
    let me = r.place_field_stack(0, &[CARD_ID], true, 0);
    let tamer = r.place_field_stack(0, &["KIYOSHIRO"], true, 0);
    r.fire_on_play(0, me.index as usize);

    // Pay 2 blue cards (optional clause collapses directly into hand selection).
    for _ in 0..2 {
        if r.pending_selection_view().is_some() {
            r.choose_prompt_card("BLUE-A", Some(0)).unwrap();
        }
    }
    // Unsuspend 1 Digimon (me) and 1 Kiyoshiro.
    if r.pending_selection_view().is_some() {
        r.execute_action(0, encode_attack(0, me.index as u16)).unwrap();
    }
    if r.pending_selection_view().is_some() {
        r.execute_action(0, encode_attack(0, tamer.index as u16)).unwrap();
    }
    let _ = r.auto_resolve();

    assert_eq!(r.trash_size(0), 2);
    assert!(!r.game.players[0].battle_area[me.index as usize].is_suspended);
    assert!(!r.game.players[0].battle_area[tamer.index as usize].is_suspended);
    assert!(r.game.has_keyword(me, Keyword::Blocker));
}

#[test]
fn lm_004_on_play_with_fewer_than_2_blue_cards_does_not_activate() {
    let mut r = builder().hand(0, &["BLUE-A"]).start();
    let me = r.place_field_stack(0, &[CARD_ID], true, 0);
    r.fire_on_play(0, me.index as usize);
    assert!(r.pending_selection_view().is_none(), "<2 blue cards in hand -> no activation");
    assert!(!r.game.has_keyword(me, Keyword::Blocker));
}

#[test]
fn lm_004_inherited_unsuspends_when_jellymon_text_card_trashed_from_hand_opt() {
    let mut r = builder().hand(0, &["BLUE-A", "BLUE-JELLY"]).start();
    let stack = r.place_field_stack(0, &[CARD_ID, "HOST"], true, 0);
    assert!(r.game.players[0].battle_area[stack.index as usize].is_suspended);

    // Trashing a card WITHOUT [Jellymon] in its text via effect does NOT trigger.
    let t1 = r.place_on_field(0, "T-HANDTRASH", Some(0));
    r.fire_on_play(0, t1.index as usize);
    r.choose_prompt_card("BLUE-A", None).unwrap();
    assert!(r.pending_selection_view().is_none());
    assert!(r.game.players[0].battle_area[stack.index as usize].is_suspended);

    // Trashing a card WITH [Jellymon] in its text via effect triggers optional unsuspend.
    let t2 = r.place_on_field(0, "T-HANDTRASH", Some(0));
    r.fire_on_play(0, t2.index as usize);
    r.choose_prompt_card("BLUE-JELLY", None).unwrap();
    assert!(r.pending_selection_view().is_some(), "Jellymon-text discard triggers inherited OPT");
    r.accept_optional_trigger().unwrap();
    let _ = r.auto_resolve();
    assert!(!r.game.players[0].battle_area[stack.index as usize].is_suspended);
}
