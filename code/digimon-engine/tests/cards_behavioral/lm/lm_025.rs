//! LM-025 Cyberdramon — Digimon, Black, Lv.5, cost 5, 8000 DP. Traits: Cyborg. ACE.
//!
//! # Card text (official Bandai DB — data/card_bundles/LM-025.md)
//! [Digivolve] Black Lv.4: Cost 3
//! [Hand] [Counter] ＜Blast Digivolve＞
//! [On Play] [When Digivolving] Reveal the top 5 cards of your deck. You may
//!   play 1 black Tamer card with a play cost of 4 or less among them without
//!   paying the cost. Return the rest to the top or bottom of the deck. Then,
//!   if you have a Tamer, ＜De-Digivolve 1＞ 1 of your opponent's Digimon.
//! Special Rule: ＜Overflow (-3)＞
//! Inherited Effect
//! [When Attacking] [Once Per Turn] ＜De-Digivolve 1＞ 1 of your opponent's Digimon.

#![allow(dead_code)]

use digimon_dsl::compiled::{CompiledClause, CompiledDeclarativeClause};
use digimon_engine::action::space::encode_attack;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "LM-025";

fn digimon(id: &str, level: u8, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(1000 * level as i32);
    c.play_cost = u16::from(level);
    c.colors = vec![color];
    c
}

fn tamer(id: &str, cost: u16, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.play_cost = cost;
    c.colors = vec![color];
    c
}

fn builder(deck: &[&str]) -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("LM-025 YAML loads")
        .add_card(make_test_card("FILL", "Filler"))
        .add_card(tamer("BLK-TAMER-4", 4, CardColor::Black))
        .add_card(tamer("BLK-TAMER-5", 5, CardColor::Black))
        .add_card(tamer("RED-TAMER-3", 3, CardColor::Red))
        .add_card(digimon("HOST", 6, CardColor::Black))
        .add_card(digimon("OPP-LV3", 3, CardColor::Blue))
        .add_card(digimon("OPP-LV4", 4, CardColor::Blue))
        .deck(0, deck)
        .deck(1, &["FILL"; 6])
        .memory(10)
}

#[test]
fn lm_025_is_ace_with_blast_digivolve_and_overflow_minus_3() {
    let r = builder(&["FILL"; 6]).start();
    let card = r.compiled_card(CARD_ID).unwrap();
    assert_eq!(card.ace_overflow, Some(-3));
    assert!(card.effects.iter().any(|c| matches!(
        c,
        CompiledClause::Declarative(CompiledDeclarativeClause::GrantKeyword { keyword, .. })
            if keyword == "BlastDigivolve"
    )));
}

#[test]
fn lm_025_on_play_reveals_5_plays_black_tamer_cost_4_or_less_and_dedigivolves() {
    // Deck top is at the end of the Vec. Put BLK-TAMER-4, BLK-TAMER-5, RED-TAMER-3 in top 5.
    let mut r = builder(&["FILL", "FILL", "RED-TAMER-3", "BLK-TAMER-5", "BLK-TAMER-4"]).start();
    let me = r.place_on_field(0, CARD_ID, Some(0));
    let opp = r.place_stack(1, &["OPP-LV3", "OPP-LV4"]);
    let mem = r.memory();

    r.fire_on_play(0, me.index as usize);
    let view = r.pending_selection_view().expect("optional reveal play prompt");
    assert!(view.is_optional);
    let candidates = r.prompt_card_candidates();
    assert_eq!(candidates.len(), 1, "only BLK-TAMER-4 qualifies: {candidates:?}");
    assert_eq!(candidates[0].1, "BLK-TAMER-4");
    r.choose_prompt_card("BLK-TAMER-4", None).unwrap();

    // Resolve remainder destination + ordering + mandatory De-Digivolve 1 (now that we have a Tamer).
    let _ = r.auto_resolve_declaring_max();

    assert_eq!(r.memory(), mem, "Tamer played free");
    assert_eq!(r.battle_area_size(0), 2, "Cyberdramon + BLK-TAMER-4");
    assert_eq!(
        r.game.players[1].battle_area[opp.index as usize].card_sources.len(),
        1,
        "De-Digivolve 1 fired because we now have a Tamer"
    );
}

#[test]
fn lm_025_on_play_without_tamer_does_not_dedigivolve() {
    let mut r = builder(&["FILL", "FILL", "FILL", "FILL", "FILL"]).start();
    let me = r.place_on_field(0, CARD_ID, Some(0));
    let opp = r.place_stack(1, &["OPP-LV3", "OPP-LV4"]);

    r.fire_on_play(0, me.index as usize);
    let _ = r.auto_resolve_declaring_max();

    assert_eq!(
        r.game.players[1].battle_area[opp.index as usize].card_sources.len(),
        2,
        "no Tamer -> no De-Digivolve 1"
    );
}

#[test]
fn lm_025_inherited_when_attacking_dedigivolves_1_once_per_turn() {
    let mut r = builder(&["FILL"; 6]).start();
    let stack = r.place_stack(0, &[CARD_ID, "HOST"]);
    let opp = r.place_stack(1, &["OPP-LV3", "OPP-LV4", "OPP-LV4"]);

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(stack));
    r.game.drain_effect_queue();
    r.execute_action(0, encode_attack(0, opp.index as u16)).unwrap();
    let _ = r.auto_resolve_declaring_max();
    assert_eq!(r.game.players[1].battle_area[opp.index as usize].card_sources.len(), 2);

    // Second attack same turn -> OPT prevents a second De-Digivolve.
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(stack));
    r.game.drain_effect_queue();
    assert!(r.pending_selection_view().is_none(), "OPT blocks second activation");
}
