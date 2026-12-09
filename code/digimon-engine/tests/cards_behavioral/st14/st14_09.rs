//! Behavioral tests for ST14-09 BeelStarmon.
//!
//! Printed text (data/cards.json & data/card_official.json):
//!   When you would play this card from your hand, reduce the play cost by 4
//!     for every 10 cards in your trash.
//!   [All Turns] [Once Per Turn] When a card is trashed from your deck, you may
//!     play 1 [Impmon] from your trash without paying the cost. The Digimon
//!     played by this effect gains ＜Rush＞ for the turn.
//!   [Opponent's Turn] When an opponent's Digimon attacks, trash the top card of
//!     your deck.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword};
use digimon_engine::selection::{SelectionKind, TriggerSource};

const CARD_ID: &str = "ST14-09";

const MILLER_YAML: &str = r#"
card: TEST-MILLER
name: "Test Miller"
kind: digimon
level: 3
color: [purple]
cost: 3
dp: 2000
effects:
  - when: on_play
    summary: "[On Play] Trash top card of deck"
    process:
      - trash_from_top: { of: you, count: 1 }
"#;

fn digi(id: &str, name: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = level as u16;
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("ST14-09 YAML compiles")
        .from_dsl_yaml(MILLER_YAML)
        .expect("helper miller compiles")
        .add_card(digi("IMPMON", "Impmon", CardColor::Purple, 3, 1000))
        .add_card(digi("IMPMON-X", "Impmon (X Antibody)", CardColor::Purple, 3, 2000))
        .add_card(digi("OPP-ATK", "Opp Attacker", CardColor::Red, 4, 5000))
        .add_card(digi("PAD", "Pad", CardColor::Purple, 3, 2000))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .security(0, &["PAD"; 3])
        .memory(15)
}

#[test]
fn st14_09_play_cost_reduces_by_4_per_10_cards_in_trash() {
    for (trash_count, expected_cost) in [
        (0usize, 13i16),
        (9, 13),
        (10, 9),
        (20, 5),
        (30, 1),
        (40, 0),
    ] {
        let mut r = builder().hand(0, &[CARD_ID]).memory(10).start();
        r.skip_mulligan();
        r.set_first_player(0);
        for _ in 0..trash_count {
            r.inject_trash(0, "PAD");
        }
        r.set_phase(GamePhase::Main);

        r.play(0, 0).expect("BeelStarmon plays");
        r.auto_resolve().unwrap();
        assert_eq!(r.memory(), 10 - expected_cost, "trash={trash_count}");
    }
}

#[test]
fn st14_09_on_discard_deck_plays_exact_impmon_free_with_rush_once_per_turn() {
    let mut r = builder().memory(5).start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    r.place_on_field(0, CARD_ID, Some(0));
    r.inject_trash(0, "IMPMON");
    r.inject_trash(0, "IMPMON-X");
    let miller = r.place_on_field(0, "TEST-MILLER", Some(0));

    let mem_before = r.memory();
    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(miller));
    r.game.drain_effect_queue();

    if r.pending_selection()
        .is_some_and(|s| s.kind == SelectionKind::EffectChoice)
    {
        assert!(r.pending_is_optional());
        r.accept_optional_trigger().expect("accept BeelStarmon trigger");
    }

    assert!(r.pending_is_optional());
    let candidates = r.prompt_card_candidates();
    assert_eq!(
        candidates.len(),
        1,
        "only exact [Impmon] (not [Impmon (X Antibody)]) may be played"
    );
    assert_eq!(candidates[0].1, "IMPMON");

    r.choose_prompt_card("IMPMON", None)
        .expect("play Impmon from trash");
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), mem_before, "Impmon is played without paying the cost");
    let played_idx = r.game.players[0]
        .battle_area
        .iter()
        .position(|p| p.top_card().card_id(&r.game.card_data) == "IMPMON")
        .expect("Impmon must be on P0's battle area");
    let played_handle = digimon_engine::permanent::PermanentHandle {
        player: 0,
        index: played_idx as u8,
    };
    assert!(
        r.game.has_keyword(played_handle, Keyword::Rush),
        "played Impmon must gain <Rush> for the turn"
    );

    // Put another Impmon in trash and mill again on the same turn -> OPT blocks re-trigger.
    r.inject_trash(0, "IMPMON");
    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(miller));
    r.game.drain_effect_queue();
    assert!(
        r.pending_selection().is_none(),
        "[Once Per Turn] must not fire a second time in the same turn"
    );
}

#[test]
fn st14_09_opponents_turn_attack_trashes_deck_top_and_triggers_all_turns_impmon_play() {
    let mut r = builder().memory(5).start();
    r.skip_mulligan();
    r.set_first_player(1);
    r.set_phase(GamePhase::Main);

    r.place_on_field(0, CARD_ID, Some(0));
    r.inject_trash(0, "IMPMON");
    let opp_atk = r.place_on_field(1, "OPP-ATK", Some(0));
    let deck_before = r.deck_size(0);

    r.attack_player(opp_atk, 0, false);

    // [Opponent's Turn] trashed top of P0's deck -> fired [All Turns] on_discard_deck for P0!
    assert_eq!(
        r.deck_size(0),
        deck_before - 1,
        "BeelStarmon must trash top card of deck when opponent attacks"
    );

    if r.pending_selection()
        .is_some_and(|s| s.kind == SelectionKind::EffectChoice)
    {
        r.accept_optional_trigger().expect("accept BeelStarmon All Turns trigger");
    }
    r.choose_prompt_card("IMPMON", None)
        .expect("play Impmon from trash on opponent's turn");
    r.auto_resolve().unwrap();

    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "IMPMON"),
        "Impmon must enter P0's battle area from opponent-turn mill"
    );
}
