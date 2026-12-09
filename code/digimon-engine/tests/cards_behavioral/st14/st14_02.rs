//! Behavioral tests for ST14-02 Impmon.
//!
//! Printed text (data/cards.json & data/card_official.json):
//!   [When Attacking] If you have 20 or more cards in your trash, this Digimon
//!     may digivolve into [Beelzemon] from your trash for a digivolution cost
//!     of 3, ignoring its digivolution requirements.
//!   Inherited Effect:
//!   [Your Turn] [Once Per Turn] When a card is trashed from your deck, delete
//!     1 of your opponent's level 3 Digimon.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::{SelectionKind, TriggerSource};

const CARD_ID: &str = "ST14-02";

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
        .expect("ST14-02 YAML compiles")
        .from_dsl_yaml(MILLER_YAML)
        .expect("helper miller compiles")
        .add_card(digi("BEELZE", "Beelzemon", CardColor::Purple, 6, 11000))
        .add_card(digi("BEELZE-BM", "Beelzemon: Blast Mode", CardColor::Purple, 7, 14000))
        .add_card(digi("HOST-LV4", "Wizardmon", CardColor::Purple, 4, 5000))
        .add_card(digi("OPP-LV3-A", "Opp Lv3 A", CardColor::Red, 3, 2000))
        .add_card(digi("OPP-LV3-B", "Opp Lv3 B", CardColor::Red, 3, 2000))
        .add_card(digi("OPP-LV4", "Opp Lv4", CardColor::Red, 4, 5000))
        .add_card(digi("PAD", "Pad", CardColor::Purple, 3, 500))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .security(1, &["PAD"; 3])
        .memory(5)
}

#[test]
fn st14_02_when_attacking_with_20_trash_digivolves_into_exact_beelzemon_for_cost_3() {
    let mut r = builder().memory(5).start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let impmon = r.place_on_field(0, CARD_ID, Some(0));
    for _ in 0..18 {
        r.inject_trash(0, "PAD");
    }
    r.inject_trash(0, "BEELZE");
    r.inject_trash(0, "BEELZE-BM");
    assert_eq!(r.trash_size(0), 20);

    r.attack_player(impmon, 1, false);

    if r.pending_selection()
        .is_some_and(|s| s.kind == SelectionKind::EffectChoice)
    {
        assert!(r.pending_is_optional());
        r.accept_optional_trigger().expect("accept ST14-02 digivolve trigger");
    }

    assert!(r.pending_is_optional());
    let candidates = r.prompt_card_candidates();
    assert_eq!(
        candidates.len(),
        1,
        "only exact [Beelzemon] (not [Beelzemon: Blast Mode]) may be selected"
    );
    assert_eq!(candidates[0].1, "BEELZE");

    r.choose_prompt_card("BEELZE", None)
        .expect("digivolve into Beelzemon from trash");
    r.auto_resolve().unwrap();

    assert_eq!(
        r.game.players[0].battle_area[impmon.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "BEELZE"
    );
    assert_eq!(r.memory(), 2, "5 - 3 fixed digivolution cost");
}

#[test]
fn st14_02_when_attacking_with_19_trash_does_not_trigger() {
    let mut r = builder().memory(5).start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let impmon = r.place_on_field(0, CARD_ID, Some(0));
    for _ in 0..18 {
        r.inject_trash(0, "PAD");
    }
    r.inject_trash(0, "BEELZE");
    assert_eq!(r.trash_size(0), 19);

    r.attack_player(impmon, 1, false);
    // No digivolve prompt at 19 trash; attack resolves directly.
    assert!(
        r.pending_selection().is_none(),
        "19 trash must not trigger ST14-02 [When Attacking]"
    );
    assert_eq!(
        r.game.players[0].battle_area[impmon.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        CARD_ID
    );
}

#[test]
fn st14_02_inherited_on_discard_deck_deletes_opp_lv3_once_per_turn_your_turn_only() {
    let mut r = builder().memory(5).start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let _host = r.place_stack(0, &[CARD_ID, "HOST-LV4"]);
    r.place_on_field(1, "OPP-LV3-A", Some(0));
    r.place_on_field(1, "OPP-LV3-B", Some(0));
    r.place_on_field(1, "OPP-LV4", Some(0));
    let miller = r.place_on_field(0, "TEST-MILLER", Some(0));

    // First mill on P0's turn -> inherited effect triggers and offers only Lv.3 opponent Digimon.
    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(miller));
    r.game.drain_effect_queue();

    let candidates = r.prompt_card_candidates();
    assert!(candidates.iter().any(|(_, id)| id == "OPP-LV3-A"));
    assert!(candidates.iter().any(|(_, id)| id == "OPP-LV3-B"));
    assert!(!candidates.iter().any(|(_, id)| id == "OPP-LV4"));
    r.choose_prompt_card("OPP-LV3-A", None)
        .expect("delete OPP-LV3-A");
    r.auto_resolve().unwrap();
    assert_eq!(r.battle_area_size(1), 2, "OPP-LV3-B and OPP-LV4 remain");

    // Second mill on the same turn -> Once Per Turn prevents a second trigger.
    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(miller));
    r.game.drain_effect_queue();
    assert!(
        r.pending_selection().is_none(),
        "[Once Per Turn] must not fire a second time in the same turn"
    );
    assert_eq!(r.battle_area_size(1), 2);
}

#[test]
fn st14_02_inherited_does_not_trigger_on_opponents_turn() {
    let mut r = builder().memory(5).start();
    r.skip_mulligan();
    r.set_first_player(1);
    r.set_phase(GamePhase::Main);

    let _host = r.place_stack(0, &[CARD_ID, "HOST-LV4"]);
    r.place_on_field(1, "OPP-LV3-A", Some(0));
    let miller = r.place_on_field(0, "TEST-MILLER", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(miller));
    r.game.drain_effect_queue();

    assert!(
        r.pending_selection().is_none(),
        "[Your Turn] inherited effect must not fire on opponent's turn"
    );
    assert_eq!(r.battle_area_size(1), 1);
}
