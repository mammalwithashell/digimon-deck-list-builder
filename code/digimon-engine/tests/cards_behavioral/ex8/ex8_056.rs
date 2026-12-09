//! EX8-056 Syakomon — Digimon, Purple, Lv.3, cost 3, 1000 DP. Traits: Crustacean, DS.
//!
//! # Card text (official Bandai DB — data/card_bundles/EX8-056.md)
//! [Digivolve] Purple Lv.2: Cost 0
//! [Digivolve] Lv.2 w/[DS] trait: Cost 0
//! [On Deletion] ＜Draw 1＞ and trash 1 card in your hand.
//! Inherited Effect
//! [When Attacking] [Once Per Turn] Delete 1 of your opponent's level 3 Digimon.

#![allow(dead_code)]

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::{encode_attack, encode_digivolve};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, PlaySource};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "EX8-056";

fn digimon(id: &str, level: u8, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(1000 * level as i32);
    c.play_cost = u16::from(level);
    c.colors = vec![color];
    c.traits = traits.iter().map(|t| (*t).to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX8-056 YAML loads")
        .add_card(make_test_card("FILL", "Filler"))
        .add_card(digimon("LV2-PURPLE", 2, CardColor::Purple, &["Lesser"]))
        .add_card(digimon("LV2-BLUE-DS", 2, CardColor::Blue, &["DS"]))
        .add_card(digimon("LV2-BLUE", 2, CardColor::Blue, &["Lesser"]))
        .add_card(digimon("HOST", 4, CardColor::Purple, &["DS"]))
        .add_card(digimon("OPP-LV3", 3, CardColor::Red, &["Beast"]))
        .add_card(digimon("OPP-LV4", 4, CardColor::Red, &["Beast"]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
}

#[test]
fn ex8_056_digivolves_from_purple_lv2_or_any_color_ds_lv2_for_0() {
    for (base, expected) in [
        ("LV2-PURPLE", true),
        ("LV2-BLUE-DS", true),
        ("LV2-BLUE", false),
    ] {
        let mut r = builder().hand(0, &[CARD_ID]).start();
        r.game.turn_count = 1;
        r.game.current_phase = GamePhase::Main;
        let slot = r.place_on_field(0, base, Some(0)).index as usize;
        let legal = build_action_mask(&r.game, 0)[encode_digivolve(0, slot as u16) as usize] > 0.5;
        assert_eq!(legal, expected, "{base}");
        if expected {
            let mem = r.memory();
            assert!(r.game.digivolve_from_hand(0, 0, slot, PlaySource::ByHand));
            assert_eq!(mem - r.memory(), 0, "{base} costs 0");
        }
    }
}

#[test]
fn ex8_056_on_deletion_draws_1_and_trashes_1_from_hand() {
    let mut r = builder().hand(0, &["FILL"]).start();
    let syako = r.place_on_field(0, CARD_ID, Some(0));
    let deck_before = r.deck_size(0);

    r.game
        .delete_permanent_with_cause(syako, ReplacementCause::OpponentEffect);
    let view = r.pending_selection_view().expect("mandatory discard pick");
    assert!(!view.is_optional);
    let _ = r.auto_resolve();

    assert_eq!(r.deck_size(0), deck_before - 1, "drew 1");
    assert_eq!(r.hand_size(0), 1, "started 1 + drew 1 - trashed 1 = 1");
    assert_eq!(r.trash_size(0), 2, "deleted Syakomon + 1 trashed hand card");
}

#[test]
fn ex8_056_inherited_deletes_opponent_lv3_only_once_per_turn() {
    let mut r = builder().start();
    let stack = r.place_stack(0, &[CARD_ID, "HOST"]);
    let opp3 = r.place_on_field(1, "OPP-LV3", Some(0));
    let opp4 = r.place_on_field(1, "OPP-LV4", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(stack));
    r.game.drain_effect_queue();

    let view = r.pending_selection_view().expect("mandatory opp Lv.3 delete pick");
    assert!(!view.is_optional);
    assert!(view.valid_action_ids.contains(&encode_attack(0, opp3.index as u16)));
    assert!(!view.valid_action_ids.contains(&encode_attack(0, opp4.index as u16)));

    r.execute_action(0, encode_attack(0, opp3.index as u16)).unwrap();
    let _ = r.auto_resolve();
    assert_eq!(r.battle_area_size(1), 1, "Lv.3 deleted, Lv.4 survives");

    // Second attack same turn: OPT prevents deleting another Lv.3.
    let _opp3_b = r.place_on_field(1, "OPP-LV3", Some(0));
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(stack));
    r.game.drain_effect_queue();
    assert!(r.pending_selection_view().is_none(), "OPT blocks second deletion");
}
