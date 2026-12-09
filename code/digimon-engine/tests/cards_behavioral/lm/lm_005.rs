//! LM-005 Amphimon — Digimon, Blue, Lv.6, cost 6, 11000 DP. Traits: Cyborg. ACE.
//!
//! # Card text (official Bandai DB — data/card_bundles/LM-005.md)
//! [Digivolve] Blue Lv.5: Cost 3
//! {Hand} [Counter] ＜Blast Digivolve＞
//! [On Play] [When Digivolving] You may trash up to 4 blue cards in your hand.
//!   For each one, trash any 1 card under your opponent's Digimon or Tamers.
//!   Then, return 1 of their Digimon or Tamers without cards under it to the hand.
//! [When Attacking] By returning 3 cards with [Jellymon] in their texts from
//!   your trash to the bottom of the deck, this Digimon gains ＜Security A. +1＞
//!   for the turn.
//! Special Rule: ＜Overflow (-4)＞

#![allow(dead_code)]

use digimon_dsl::compiled::{CompiledClause, CompiledDeclarativeClause};
use digimon_engine::action::space::{encode_attack, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, ModifierType};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "LM-005";

fn blue_card(id: &str, level: u8, text: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(1000 * level as i32);
    c.play_cost = u16::from(level);
    c.colors = vec![CardColor::Blue];
    c.effect_text = text.to_string();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("LM-005 YAML loads")
        .add_card(make_test_card("FILL", "Filler"))
        .add_card(blue_card("BLUE-1", 3, "Mention [Jellymon] text"))
        .add_card(blue_card("OPP-BOT", 3, ""))
        .add_card(blue_card("OPP-TOP", 4, ""))
        .add_card(blue_card("OPP-BARE", 4, ""))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
}

#[test]
fn lm_005_is_ace_with_blast_digivolve_and_overflow_minus_4() {
    let r = builder().start();
    let card = r.compiled_card(CARD_ID).unwrap();
    assert_eq!(card.ace_overflow, Some(-4));
    assert!(card.effects.iter().any(|c| matches!(
        c,
        CompiledClause::Declarative(CompiledDeclarativeClause::GrantKeyword { keyword, .. })
            if keyword == "BlastDigivolve"
    )));
}

#[test]
fn lm_005_on_play_trashes_blue_cards_strips_opp_sources_and_bounces_sourceless() {
    let mut r = builder().hand(0, &["BLUE-1", "BLUE-1"]).start();
    let me = r.place_on_field(0, CARD_ID, Some(0));
    let opp_stack = r.place_stack(1, &["OPP-BOT", "OPP-TOP"]);
    r.fire_on_play(0, me.index as usize);

    // Trash 1 blue card, then decline 2nd.
    r.choose_prompt_card("BLUE-1", Some(0)).unwrap();
    r.execute_action(0, PASS).unwrap();

    // Pick the 1 source under opp_stack to trash (auto_resolve picks the only source),
    // then opp_stack now has 0 cards under it and gets returned to opponent's hand.
    let _ = r.auto_resolve();

    assert_eq!(r.trash_size(0), 1, "trashed 1 blue hand card");
    assert_eq!(r.battle_area_size(1), 0, "stripped opponent Digimon returned to hand");
    assert_eq!(r.hand_size(1), 1, "OPP-TOP returned to opponent hand");
    assert_eq!(r.trash_size(1), 1, "OPP-BOT trashed");
    let _ = opp_stack;
}

#[test]
fn lm_005_on_play_bounces_bare_opponent_even_when_0_hand_cards_trashed() {
    let mut r = builder().hand(0, &["BLUE-1"]).start();
    let me = r.place_on_field(0, CARD_ID, Some(0));
    let bare = r.place_on_field(1, "OPP-BARE", Some(0));
    r.fire_on_play(0, me.index as usize);

    // Decline trashing any hand cards -> still bounces bare opponent Digimon.
    r.execute_action(0, PASS).unwrap();
    let view = r.pending_selection_view().expect("mandatory bounce pick");
    assert!(!view.is_optional);
    r.execute_action(0, encode_attack(0, bare.index as u16)).unwrap();
    let _ = r.auto_resolve();

    assert_eq!(r.trash_size(0), 0);
    assert_eq!(r.battle_area_size(1), 0);
    assert_eq!(r.hand_size(1), 1);
}

#[test]
fn lm_005_when_attacking_returns_3_jellymon_text_cards_from_trash_for_sa_plus_1() {
    let mut r = builder().start();
    let me = r.place_on_field(0, CARD_ID, Some(0));
    for _ in 0..3 {
        r.inject_trash(0, "BLUE-1");
    }
    let deck_before = r.deck_size(0);

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(me));
    r.game.drain_effect_queue();
    if r.pending_selection_view().is_some() {
        let _ = r.accept_optional_trigger();
    }
    let _ = r.auto_resolve();

    assert_eq!(r.trash_size(0), 0, "3 cards returned from trash");
    assert_eq!(r.deck_size(0), deck_before + 3, "placed on deck bottom");
    assert_eq!(r.modifiers().sum(me, ModifierType::SecurityAttackChange), 1);
}
