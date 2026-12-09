//! BT18-101 Lucemon: Satan Mode — Digimon, Lv.7, Purple, DP 16000, Cost 16.
//! Alt-digivolve: Purple Lv.6: 6; [Lucemon: Chaos Mode]: 6.
//! [When Digivolving] By playing 1 [Lucemon: Larva] from trash to empty
//!   breeding area free, delete 1 opponent Digimon or Tamer.
//! [End of All Turns][OPT] Trash opponent's top security card. If this effect
//!   didn't trash, delete 1 opponent Digimon and 1 opponent Tamer.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

fn larva() -> CardData {
    let mut c = make_test_card_with_level("LARVA", "Lucemon: Larva", 6);
    c.colors = vec![CardColor::White];
    c.dp = Some(0);
    c
}

fn opp_tamer() -> CardData {
    let mut c = make_test_card("OPP-TAMER", "Opp Tamer");
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Yellow];
    c.level = None;
    c.dp = None;
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card("BT18-101")
        .expect("BT18-101 YAML loads")
        .add_card(larva())
        .add_card(opp_tamer())
        .add_card(make_test_card_with_level("OPP-DIGI", "OppDigi", 5))
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .memory(10)
}

#[test]
fn bt18_101_when_digivolving_plays_larva_to_empty_breeding_and_deletes_opp_tamer() {
    let mut r = builder().start();
    let satan = r.place_on_field(0, "BT18-101", Some(0));
    r.place_on_field(1, "OPP-TAMER", Some(0));
    r.inject_trash(0, "LARVA");

    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(satan));
    r.game.drain_effect_queue();

    while let Some(view) = r.pending_selection_view() {
        let pick = view
            .valid_action_ids
            .iter()
            .copied()
            .find(|&a| a != PASS)
            .expect("play Larva to breeding and delete opponent Tamer");
        r.execute_action(view.selecting_player, pick).unwrap();
    }

    assert!(
        r.game.players[0]
            .breeding_area
            .as_ref()
            .is_some_and(|p| p.top_card().card_id(&r.game.card_data) == "LARVA"),
        "Lucemon: Larva played to empty breeding area"
    );
    assert_eq!(r.battle_area_size(1), 0, "opponent Tamer deleted");
}

#[test]
fn bt18_101_when_digivolving_blocked_when_breeding_area_occupied() {
    let mut r = builder().start();
    let satan = r.place_on_field(0, "BT18-101", Some(0));
    r.place_in_breeding(0, "PAD");
    r.place_on_field(1, "OPP-DIGI", Some(0));
    r.inject_trash(0, "LARVA");

    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(satan));
    r.game.drain_effect_queue();

    assert!(r.pending_selection().is_none(), "non-empty breeding prevents Larva cost");
    assert_eq!(r.battle_area_size(1), 1, "no deletion without paying cost");
}

#[test]
fn bt18_101_end_of_all_turns_trashes_security_or_deletes_digimon_and_tamer() {
    // Case 1: opponent has security -> trashes 1 security, no deletion.
    let mut r1 = builder().security(1, &["PAD"]).start();
    let satan1 = r1.place_on_field(0, "BT18-101", Some(0));
    r1.place_on_field(1, "OPP-DIGI", Some(0));
    r1.place_on_field(1, "OPP-TAMER", Some(0));

    r1.game
        .enqueue_triggered(EffectTiming::EndOfYourTurn, TriggerSource::Permanent(satan1));
    r1.game.drain_effect_queue();
    assert_eq!(r1.security_count(1), 0, "opponent's top security trashed");
    assert_eq!(r1.battle_area_size(1), 2, "no deletion when security was trashed");

    // Case 2: opponent has 0 security -> deletes 1 opponent Digimon AND 1 opponent Tamer.
    let mut r2 = builder().start();
    let satan2 = r2.place_on_field(0, "BT18-101", Some(0));
    r2.place_on_field(1, "OPP-DIGI", Some(0));
    r2.place_on_field(1, "OPP-TAMER", Some(0));

    r2.game
        .enqueue_triggered(EffectTiming::EndOfYourTurn, TriggerSource::Permanent(satan2));
    r2.game.drain_effect_queue();
    while let Some(view) = r2.pending_selection_view() {
        r2.execute_action(view.selecting_player, view.valid_action_ids[0])
            .unwrap();
    }
    assert_eq!(r2.battle_area_size(1), 0, "both opponent Digimon and Tamer deleted");
}
