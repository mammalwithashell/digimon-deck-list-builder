//! EX12-023 Jellymon — Digimon, Lv.3, Blue/Yellow, DP 2000, Cost 3.
//! Traits: Mollusk, DS. Form: Rookie. Attribute: Data.
//!
//! Printed text (code/digimon-engine/cards/ex12/EX12-023.json):
//!   [Digivolve] [Puyoyomon]/Lv.2 w/[DS] trait: Cost 0.
//!   [On Play] Reveal the top 3 cards of your deck. Add 1 card with [Jellymon]
//!     in its text and 1 card with the [DS] trait among them to the hand. Return
//!     the rest to the bottom of the deck.
//!   Inherited: [When Attacking] [Once Per Turn] ＜Draw 1＞. Then, if your hand
//!     has 7 or more cards, trash 1 card in your hand.

#![allow(dead_code, unused_imports)]

use super::support::{
    digimon, hand_contains, plain_digimon, select_first_non_pass, DebugRunner,
};
use digimon_engine::card_data::CardData;
use digimon_engine::enums::{CardColor, EffectTiming, PlaySource};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "EX12-023";

fn jelly_text_card(id: &str) -> CardData {
    let mut c = plain_digimon(id, CardColor::Blue, 4, 5000);
    c.effect_text = "Has [Jellymon] in its text.".to_string();
    c
}

#[test]
fn ex12_023_alt_digivolve_on_puyoyomon_and_ds_lv2_costs_0() {
    let mut puyo = plain_digimon("PUYO", CardColor::Red, 2, 0);
    puyo.card_name = "Puyoyomon".to_string();
    let ds_egg = digimon("DS-EGG", CardColor::Red, 2, 0, 0, &["DS"]);

    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX12-023 compiles")
        .add_card(puyo)
        .add_card(ds_egg)
        .add_card(plain_digimon("FILLER", CardColor::Blue, 3, 2000))
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
        .memory(3)
        .start();

    let p = r.place_on_field(0, "PUYO", Some(0));
    let h1 = r.add_to_hand(0, CARD_ID);
    assert!(r
        .game
        .digivolve_from_hand(0, h1, p.index as usize, PlaySource::ByHand));
    assert_eq!(r.memory(), 3);

    let d = r.place_on_field(0, "DS-EGG", Some(0));
    let h2 = r.add_to_hand(0, CARD_ID);
    assert!(r
        .game
        .digivolve_from_hand(0, h2, d.index as usize, PlaySource::ByHand));
    assert_eq!(r.memory(), 3);
}

#[test]
fn ex12_023_on_play_reveals_3_adds_jellymon_text_and_ds_trait() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX12-023 compiles")
        .add_card(jelly_text_card("JELLY-TXT"))
        .add_card(digimon("DS-MON", CardColor::Blue, 4, 4, 4000, &["DS"]))
        .add_card(plain_digimon("FILLER", CardColor::Blue, 3, 2000))
        .deck(0, &["FILLER", "FILLER", "FILLER", "DS-MON", "JELLY-TXT"])
        .deck(1, &["FILLER"; 6])
        .memory(5)
        .start();

    let j = r.place_on_field(0, CARD_ID, Some(0));
    r.fire_on_play(0, j.index as usize);
    r.choose_prompt_card("JELLY-TXT", None).unwrap();
    r.choose_prompt_card("DS-MON", None).unwrap();
    let _ = r.auto_resolve();

    assert!(hand_contains(&r, 0, "JELLY-TXT"));
    assert!(hand_contains(&r, 0, "DS-MON"));
}

#[test]
fn ex12_023_inherited_when_attacking_draws_and_trashes_only_at_7_or_more_in_hand() {
    // Starting with 5 cards -> draw makes 6 (< 7): no discard.
    let mut r1 = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX12-023 compiles")
        .add_card(plain_digimon("HOST", CardColor::Blue, 4, 5000))
        .add_card(plain_digimon("FILLER", CardColor::Blue, 3, 2000))
        .hand(0, &["FILLER"; 5])
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
        .memory(5)
        .start();
    let s1 = r1.place_stack(0, &[CARD_ID, "HOST"]);
    r1.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(s1));
    r1.game.drain_effect_queue();
    assert!(r1.pending_selection().is_none());
    assert_eq!(r1.hand_size(0), 6);

    // Starting with 6 cards -> draw makes 7 (>= 7): must trash 1 -> 6 left.
    let mut r2 = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX12-023 compiles")
        .add_card(plain_digimon("HOST", CardColor::Blue, 4, 5000))
        .add_card(plain_digimon("FILLER", CardColor::Blue, 3, 2000))
        .hand(0, &["FILLER"; 6])
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
        .memory(5)
        .start();
    let s2 = r2.place_stack(0, &[CARD_ID, "HOST"]);
    r2.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(s2));
    r2.game.drain_effect_queue();
    assert!(r2.pending_selection().is_some(), "7 cards in hand forces discard");
    select_first_non_pass(&mut r2);
    let _ = r2.auto_resolve();
    assert_eq!(r2.hand_size(0), 6);
    assert_eq!(r2.trash_size(0), 1);
}
