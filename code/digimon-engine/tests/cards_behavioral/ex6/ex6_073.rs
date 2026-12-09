//! EX6-073 Ogudomon — Digimon, Lv.7, Purple, Cost 16, 16000 DP, Avatar.
//! - Digivolve: Purple Lv.6 / Cost 7;
//!   [Digivolve] Lv.5 or higher w/[Seven Great Demon Lords] trait: Cost 6.
//! - [When Digivolving] [When Attacking] You may place up to 7 [Seven Great
//!   Demon Lords] trait cards with different names from your trash as this
//!   Digimon's bottom digivolution cards. If 4 or more were placed, delete 1 of
//!   your opponent's Digimon or Tamers.
//! - [When Attacking] By returning 7 [Seven Great Demon Lords] trait cards with
//!   different names from this Digimon's digivolution cards to the bottom of
//!   the deck, delete 7 of your opponent's Digimon or Tamers. Then, trash the
//!   top 7 cards of their security stack. For each card this effect deleted,
//!   reduce the number of security cards trashed by 1.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, PlaySource};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "EX6-073";

fn digimon(
    id: &str,
    name: &str,
    color: CardColor,
    level: u8,
    dp: i32,
    traits: &[&str],
) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 10;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn tamer(id: &str, name: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![color];
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c
}

fn setup_runner() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-073 compiles")
        .add_card(digimon("SGDL-1", "Lucemon: Chaos Mode", CardColor::Yellow, 5, 13000, &["Seven Great Demon Lords"]))
        .add_card(digimon("SGDL-2", "Leviamon", CardColor::Purple, 6, 12000, &["Seven Great Demon Lords"]))
        .add_card(digimon("SGDL-3", "Demon", CardColor::Purple, 6, 12000, &["Seven Great Demon Lords"]))
        .add_card(digimon("SGDL-4", "Belphemon: Sleep Mode", CardColor::Purple, 6, 12000, &["Seven Great Demon Lords"]))
        .add_card(digimon("SGDL-5", "Barbamon", CardColor::Purple, 6, 12000, &["Seven Great Demon Lords"]))
        .add_card(digimon("SGDL-6", "Beelzemon", CardColor::Purple, 6, 11000, &["Seven Great Demon Lords"]))
        .add_card(digimon("SGDL-7", "Lilithmon", CardColor::Purple, 6, 11000, &["Seven Great Demon Lords"]))
        .add_card(digimon("SGDL-7-DUP", "Lilithmon", CardColor::Purple, 6, 11000, &["Seven Great Demon Lords"]))
        .add_card(digimon("PURP-6", "PurpleSix", CardColor::Purple, 6, 11000, &["Demon Lord"]))
        .add_card(digimon("OPP-MON", "OppMon", CardColor::Blue, 4, 5000, &[]))
        .add_card(tamer("OPP-TAMER", "OppTamer", CardColor::Blue))
        .add_card(digimon("FILLER", "Filler", CardColor::Purple, 3, 2000, &[]))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(1, &["FILLER"; 7])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r
}

fn pick_all_non_pass(r: &mut DebugRunner, player: u8, limit: usize) -> usize {
    let initial_kind = r
        .pending_selection_view()
        .map(|s| std::mem::discriminant(&s.kind));
    let mut picked = 0;
    while picked < limit {
        let Some(sel) = r.pending_selection_view() else {
            break;
        };
        if sel.selecting_player != player
            || Some(std::mem::discriminant(&sel.kind)) != initial_kind
        {
            break;
        }
        if let Some(&act) = sel.valid_action_ids.iter().find(|&&a| a != PASS) {
            r.execute_action(player, act).unwrap();
            picked += 1;
        } else {
            break;
        }
    }
    if let Some(sel) = r.pending_selection_view() {
        if sel.selecting_player == player
            && Some(std::mem::discriminant(&sel.kind)) == initial_kind
            && sel.is_optional
        {
            r.execute_action(player, PASS).unwrap();
        }
    }
    picked
}

#[test]
fn ex6_073_alt_digivolve_from_lv5_sgdl_costs_6() {
    let mut r = setup_runner();
    let base = r.place_on_field(0, "SGDL-1", Some(0));
    let hand_idx = r.add_to_hand(0, CARD_ID);
    assert!(r
        .game
        .digivolve_from_hand(0, hand_idx, base.index as usize, PlaySource::ByDigivolve));
    r.auto_resolve().unwrap();
    assert_eq!(
        r.memory(),
        4,
        "[Digivolve] Lv.5+ w/[Seven Great Demon Lords]: Cost 6 (10 - 6 = 4)"
    );
}

#[test]
fn ex6_073_when_digivolving_places_4_distinct_sgdl_and_deletes_tamer_but_3_does_not_delete() {
    // Case A: 4 distinct SGDL + 1 duplicate SGDL + 1 non-SGDL in trash -> picks 4 distinct, deletes opponent Tamer.
    let mut r = setup_runner();
    let ogu = r.place_on_field(0, CARD_ID, Some(0));
    r.place_on_field(1, "OPP-TAMER", Some(0));
    r.inject_trash(0, "SGDL-1");
    r.inject_trash(0, "SGDL-2");
    r.inject_trash(0, "SGDL-7");
    r.inject_trash(0, "SGDL-7-DUP");
    r.inject_trash(0, "SGDL-3");
    r.inject_trash(0, "FILLER");

    r.game.enqueue_triggered(
        EffectTiming::WhenDigivolving,
        TriggerSource::Permanent(ogu),
    );
    r.game.drain_effect_queue();

    // Pick as many distinct-name SGDL cards as allowed (must cap at 4, rejecting duplicate Lilithmon & Filler).
    let picked = pick_all_non_pass(&mut r, 0, 7);
    assert_eq!(picked, 4, "must select exactly the 4 distinct-name SGDL cards");

    // 4+ placed -> mandatory delete 1 opponent Digimon or Tamer.
    let del_sel = r
        .pending_selection_view()
        .expect("placing 4+ SGDL cards must prompt to delete 1 opponent Digimon or Tamer");
    assert!(!del_sel.is_optional, "deletion after 4+ placements is mandatory");
    let del_act = *del_sel.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, del_act).unwrap();

    assert_eq!(
        r.game.players[0].battle_area[ogu.index as usize]
            .card_sources
            .len(),
        5,
        "Ogudomon + 4 bottom digivolution cards"
    );
    assert_eq!(r.battle_area_size(1), 0, "opponent Tamer was deleted");

    // Case B: only 3 distinct SGDL cards placed -> does NOT delete opponent Digimon.
    let mut r2 = setup_runner();
    let ogu2 = r2.place_on_field(0, CARD_ID, Some(0));
    r2.place_on_field(1, "OPP-MON", Some(0));
    r2.inject_trash(0, "SGDL-1");
    r2.inject_trash(0, "SGDL-2");
    r2.inject_trash(0, "SGDL-3");

    r2.game.enqueue_triggered(
        EffectTiming::WhenDigivolving,
        TriggerSource::Permanent(ogu2),
    );
    r2.game.drain_effect_queue();

    let picked2 = pick_all_non_pass(&mut r2, 0, 7);
    assert_eq!(picked2, 3);
    assert!(
        r2.pending_selection_view().is_none(),
        "placing only 3 SGDL cards must NOT open a delete prompt"
    );
    assert_eq!(r2.battle_area_size(1), 1, "opponent Digimon survives");
}

#[test]
fn ex6_073_when_attacking_returns_7_sgdl_deletes_and_reduces_security_trash() {
    // Case A: 2 opponent permanents (1 Digimon + 1 Tamer) -> deletes 2, trashes 7 - 2 = 5 security.
    let mut r = setup_runner();
    let ogu = r.place_stack(
        0,
        &[
            "SGDL-1", "SGDL-2", "SGDL-3", "SGDL-4", "SGDL-5", "SGDL-6", "SGDL-7", CARD_ID,
        ],
    );
    r.place_on_field(1, "OPP-MON", Some(0));
    r.place_on_field(1, "OPP-TAMER", Some(0));
    let deck_before = r.deck_size(0);
    assert_eq!(r.security_count(1), 7);

    // Trash is empty so [When Attacking] #1 skips cleanly; [When Attacking] #2 prompts for 7 sources.
    r.game.enqueue_triggered(
        EffectTiming::WhenAttacking,
        TriggerSource::Permanent(ogu),
    );
    r.game.drain_effect_queue();

    // If trigger-order choice opens between the two [When Attacking] effects, resolve cleanly.
    while let Some(sel) = r.pending_selection_view() {
        let act = sel
            .valid_action_ids
            .iter()
            .copied()
            .find(|&a| a != PASS)
            .unwrap_or(PASS);
        r.execute_action(sel.selecting_player, act).unwrap();
    }

    assert_eq!(
        r.game.players[0].battle_area[ogu.index as usize]
            .card_sources
            .len(),
        1,
        "all 7 SGDL digivolution cards returned to deck bottom"
    );
    assert_eq!(
        r.deck_size(0),
        deck_before + 7,
        "7 SGDL cards moved to bottom of controller's deck"
    );
    assert_eq!(
        r.battle_area_size(1),
        0,
        "both opponent Digimon and Tamer were deleted"
    );
    assert_eq!(
        r.security_count(1),
        2,
        "7 - 2 deleted = 5 security cards trashed (7 -> 2 remaining)"
    );

    // Case B: 0 opponent permanents -> 0 deleted, trashes all 7 security cards.
    let mut r2 = setup_runner();
    let ogu2 = r2.place_stack(
        0,
        &[
            "SGDL-1", "SGDL-2", "SGDL-3", "SGDL-4", "SGDL-5", "SGDL-6", "SGDL-7", CARD_ID,
        ],
    );
    assert_eq!(r2.security_count(1), 7);

    r2.game.enqueue_triggered(
        EffectTiming::WhenAttacking,
        TriggerSource::Permanent(ogu2),
    );
    r2.game.drain_effect_queue();

    while let Some(sel) = r2.pending_selection_view() {
        let act = sel
            .valid_action_ids
            .iter()
            .copied()
            .find(|&a| a != PASS)
            .unwrap_or(PASS);
        r2.execute_action(sel.selecting_player, act).unwrap();
    }

    assert_eq!(
        r2.security_count(1),
        0,
        "0 opponent permanents deleted -> 7 - 0 = 7 security cards trashed"
    );
}
