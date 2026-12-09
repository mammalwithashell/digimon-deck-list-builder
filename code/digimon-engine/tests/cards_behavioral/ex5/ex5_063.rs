//! EX5-063 Leviamon — Digimon, Lv.6, Purple, DP 13000, Cost 13.
//! Traits: Demon Lord, Seven Great Demon Lords.
//!
//! Printed text (official Bandai DB — data/card_bundles/EX5-063.md):
//!   <Security A. +1>
//!   [On Play] [When Digivolving] If your opponent has as many or more total
//!   Digimon and Tamers as you, delete 1 of your opponent's highest level
//!   Digimon. Then, delete 1 of your opponent's lowest level Digimon.
//!   [All Turns] When an opponent's Digimon is deleted, gain 1 memory for each
//!   Digimon deleted.

#![allow(dead_code, unused_imports)]

use digimon_dsl::compiled::{CompiledClause, CompiledDeclarativeClause};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "EX5-063";

fn digimon(id: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(level);
    c.play_cost = 4;
    c.dp = Some(dp);
    c
}

fn tamer(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Purple];
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c
}

fn setup() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX5-063 YAML compiles")
        .add_card(digimon("LV3", 3, 2000))
        .add_card(digimon("LV5", 5, 7000))
        .add_card(digimon("LV6", 6, 12000))
        .add_card(tamer("TAMER"))
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 8])
        .deck(1, &["PAD"; 8])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);
    r
}

#[test]
fn ex5_063_has_security_attack_plus_1() {
    let r = setup();
    let card = r.compiled_card(CARD_ID).expect("compiled EX5-063");
    assert!(card.effects.iter().any(|c| matches!(
        c,
        CompiledClause::Declarative(CompiledDeclarativeClause::GrantKeyword {
            keyword,
            value,
            ..
        }) if keyword == "SecurityAttackPlus" && *value == Some(1)
    )));
}

#[test]
fn ex5_063_on_play_opp_gte_permanents_deletes_highest_then_lowest_and_gains_memory() {
    let mut r = setup();
    // P0 has 2 permanents (Tamer + Leviamon); P1 has 3 permanents (LV6, LV5, LV3).
    r.place_on_field(0, "TAMER", Some(0));
    let levia = r.place_on_field(0, CARD_ID, Some(0));
    r.place_on_field(1, "LV6", Some(0));
    r.place_on_field(1, "LV5", Some(0));
    r.place_on_field(1, "LV3", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(levia));
    r.game.drain_effect_queue();

    // First prompt: delete 1 opponent highest-level Digimon (LV6 only).
    let sel_hi = r
        .pending_selection_view()
        .expect("must prompt for highest-level deletion");
    assert!(!sel_hi.is_optional);
    assert_eq!(sel_hi.valid_action_ids.len(), 1);
    r.execute_action(0, sel_hi.valid_action_ids[0])
        .expect("delete LV6");

    // Second prompt: delete 1 opponent lowest-level Digimon (LV3 only).
    let sel_lo = r
        .pending_selection_view()
        .expect("must prompt for lowest-level deletion");
    assert!(!sel_lo.is_optional);
    assert_eq!(sel_lo.valid_action_ids.len(), 1);
    r.execute_action(0, sel_lo.valid_action_ids[0])
        .expect("delete LV3");

    let _ = r.auto_resolve();

    assert_eq!(r.battle_area_size(1), 1, "only LV5 must remain");
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "LV5"
    );
    // [All Turns] triggered twice (once for LV6, once for LV3) => +2 memory.
    assert_eq!(r.memory(), 7, "Leviamon must gain +1 memory per deleted opp Digimon");
}

#[test]
fn ex5_063_on_play_fewer_opp_permanents_skips_highest_still_deletes_lowest() {
    // Official Q&A: even when opp has fewer total Digimon+Tamers, lowest-level delete still runs.
    let mut r = setup();
    // P0 has 3 permanents (2 Tamers + Leviamon); P1 has 2 permanents (LV6, LV3).
    r.place_on_field(0, "TAMER", Some(0));
    r.place_on_field(0, "TAMER", Some(0));
    let levia = r.place_on_field(0, CARD_ID, Some(0));
    r.place_on_field(1, "LV6", Some(0));
    r.place_on_field(1, "LV3", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(levia));
    r.game.drain_effect_queue();

    // Highest-level branch skipped; directly prompts for lowest-level (LV3).
    let sel_lo = r
        .pending_selection_view()
        .expect("must still prompt for lowest-level deletion");
    assert!(!sel_lo.is_optional);
    assert_eq!(sel_lo.valid_action_ids.len(), 1);
    r.execute_action(0, sel_lo.valid_action_ids[0])
        .expect("delete LV3");
    let _ = r.auto_resolve();

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "LV6",
        "LV6 must survive when opponent had fewer permanents"
    );
    assert_eq!(r.memory(), 6, "gained +1 memory from deleting LV3");
}

#[test]
fn ex5_063_all_turns_gains_1_memory_per_simultaneously_deleted_opponent_digimon() {
    let mut r = setup();
    r.place_on_field(0, CARD_ID, Some(0));
    let own_d = r.place_on_field(0, "LV3", Some(0));
    let opp_a = r.place_on_field(1, "LV3", Some(0));
    let opp_b = r.place_on_field(1, "LV5", Some(0));
    let opp_t = r.place_on_field(1, "TAMER", Some(0));

    // Delete 2 opponent Digimon + 1 opponent Tamer + 1 own Digimon in one batch.
    // Only the 2 opponent Digimon count => +2 memory.
    r.game.delete_permanents_batch(
        vec![own_d, opp_a, opp_b, opp_t],
        ReplacementCause::OwnEffect,
    );
    r.game.drain_effect_queue();
    let _ = r.auto_resolve();

    assert_eq!(
        r.memory(),
        7,
        "must gain exactly +2 memory for the 2 simultaneously deleted opponent Digimon"
    );
}
