//! EX2-039 Impmon — Digimon, Lv.3, Purple, DP 1000, Cost 3. Traits: Evil.
//!
//! Printed text (official Bandai DB — data/card_bundles/EX2-039.md):
//!   When this card is trashed from your deck, except by [EX2-039 Impmon]'s
//!   effect, you may trash up to 3 cards from the top of your deck.
//!   [On Play] Reveal the top 4 cards of your deck. Add 1 Digimon card with
//!   [Beelzemon] in its name and 1 [Ai & Mako] among them to your hand. Place
//!   the rest at the bottom of your deck in any order.
//!   Inherited Effect:
//!   [Your Turn] While this Digimon has [Beelzemon] in its name, it gets +3000 DP.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::space::{PLAY_HAND_START, SEL_REVEAL_START};
use digimon_engine::card_data::CardData;
use digimon_engine::card_source::CardSource;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::{SelectionKind, TriggerSource};

const CARD_ID: &str = "EX2-039";

const MILLER_YAML: &str = r#"
card: T-MILL1
name: Test Miller
kind: digimon
level: 3
color: [purple]
cost: 3
dp: 2000
traits: []
effects:
  - when: on_play
    summary: "[On Play] Trash top 1 card of your deck"
    process:
      - trash_from_top: { of: you, count: 1 }
"#;

fn purple_digimon(id: &str, name: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(level);
    c.play_cost = 5;
    c.dp = Some(dp);
    c
}

fn named_option(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Option;
    c.colors = vec![CardColor::Purple];
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Purple];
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
fn ex2_039_trashed_from_deck_by_other_effect_mills_chosen_count_up_to_3() {
    // Deck bottom-first: 4 PAD cards underneath EX2-039 on top.
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX2-039 YAML compiles")
        .from_dsl_yaml(MILLER_YAML)
        .expect("T-MILL1 compiles")
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD", "PAD", "PAD", "PAD", CARD_ID])
        .deck(1, &["PAD"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let miller = r.place_on_field(0, "T-MILL1", Some(0));
    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(miller));
    r.game.drain_effect_queue();

    // T-MILL1 milled EX2-039 => EX2-039 prompts optional activation.
    let opt = r
        .pending_selection_view()
        .expect("EX2-039 must trigger when milled by another effect");
    assert!(opt.is_optional);
    r.accept_optional_trigger().expect("accept EX2-039");

    // EffectChoice offers Trash 1 / Trash 2 / Trash 3. Choose index 1 (Trash 2).
    let choice = r
        .pending_selection_view()
        .expect("count choice prompt must appear");
    assert_eq!(choice.kind, SelectionKind::EffectChoice);
    assert_eq!(choice.valid_action_ids.len(), 3);
    r.execute_branch(1).expect("choose Trash 2 cards");

    assert_eq!(r.trash_size(0), 3, "1 EX2-039 + 2 milled PADs");
    assert_eq!(r.deck_size(0), 2);
}

#[test]
fn ex2_039_trashed_from_deck_by_another_ex2_039_does_not_trigger() {
    // Top of deck is EX2-039 (milled by T-MILL1); below it are PAD, EX2-039, PAD.
    // When the first EX2-039 mills 3, the second EX2-039 must NOT trigger!
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX2-039 YAML compiles")
        .from_dsl_yaml(MILLER_YAML)
        .expect("T-MILL1 compiles")
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD", "PAD", "PAD", CARD_ID, "PAD", CARD_ID])
        .deck(1, &["PAD"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let miller = r.place_on_field(0, "T-MILL1", Some(0));
    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(miller));
    r.game.drain_effect_queue();

    // Accept first EX2-039 and choose Trash 3 (branch 2).
    r.accept_optional_trigger().expect("accept first EX2-039");
    r.execute_branch(2).expect("choose Trash 3 cards");

    // Second EX2-039 was trashed by EX2-039's effect => must NOT prompt!
    assert!(
        r.pending_selection_view().is_none(),
        "EX2-039 trashed by [EX2-039 Impmon]'s effect must not trigger"
    );
    assert_eq!(r.trash_size(0), 4, "1 initial EX2-039 + 3 milled cards");
    assert_eq!(r.deck_size(0), 2);
}

#[test]
fn ex2_039_on_play_reveals_4_adds_beelzemon_digimon_and_ai_mako() {
    // Top 4: BEELZE-DIGI, BEELZE-OPT (non-Digimon, must be excluded!), AI-MAKO, FILLER.
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX2-039 YAML compiles")
        .add_card(purple_digimon("BEELZE-DIGI", "Beelzemon", 6, 11000))
        .add_card(named_option("BEELZE-OPT", "Beelzemon's Blast"))
        .add_card(tamer("AI-MAKO", "Ai & Mako"))
        .add_card(make_test_card("FILLER", "Filler"))
        .add_card(make_test_card("TAIL", "Tail"))
        .hand(0, &[CARD_ID])
        .deck(0, &["TAIL", "FILLER", "AI-MAKO", "BEELZE-OPT", "BEELZE-DIGI"])
        .deck(1, &["TAIL"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    r.game.decode_action(PLAY_HAND_START, 0);
    assert_eq!(r.game.revealed_cards.len(), 4);

    // Bucket 0: only BEELZE-DIGI (BEELZE-OPT is an Option, not a Digimon card).
    let b0 = r.pending_selection_view().expect("bucket 0 prompt");
    assert!(!b0.is_optional);
    assert_eq!(b0.valid_action_ids.len(), 1);
    let pick_b = reveal_action(&r, "BEELZE-DIGI");
    r.execute_action(0, pick_b).expect("pick BEELZE-DIGI");

    // Bucket 1: Ai & Mako.
    let b1 = r.pending_selection_view().expect("bucket 1 prompt");
    assert!(!b1.is_optional);
    assert_eq!(b1.valid_action_ids.len(), 1);
    let pick_am = reveal_action(&r, "AI-MAKO");
    r.execute_action(0, pick_am).expect("pick AI-MAKO");

    while let Some(view) = r.pending_selection_view() {
        assert!(matches!(view.kind, SelectionKind::OrderedPermutation { .. }));
        r.execute_action(0, view.valid_action_ids[0])
            .expect("order remainder");
    }

    assert_eq!(
        zone_ids(&r.game.players[0].hand, &r),
        vec!["BEELZE-DIGI".to_string(), "AI-MAKO".to_string()]
    );
    assert_eq!(r.deck_size(0), 3);
}

#[test]
fn ex2_039_inherited_gives_plus_3000_dp_to_beelzemon_on_your_turn_only() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX2-039 YAML compiles")
        .add_card(purple_digimon("BEELZE", "Beelzemon: Blast Mode", 7, 14000))
        .add_card(purple_digimon("OTHER", "Wizardmon", 4, 5000))
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();

    let beelze = r.place_stack(0, &[CARD_ID, "BEELZE"]);
    let other = r.place_stack(0, &[CARD_ID, "OTHER"]);

    r.set_first_player(0);
    assert_eq!(r.effective_dp(beelze), Some(17000));
    assert_eq!(r.effective_dp(other), Some(5000));

    r.set_first_player(1);
    assert_eq!(r.effective_dp(beelze), Some(14000));
    assert_eq!(r.effective_dp(other), Some(5000));
}
