//! EX6-054 Lucemon: Chaos Mode — Digimon, Lv.5, Purple/Yellow, Cost 13, 13000 DP.
//! - [Digivolve] [Lucemon]: Cost 6 (standard: Purple/Yellow Lv.4 / Cost 8).
//! - [On Play] [When Digivolving] Your opponent may delete 1 of their Digimon or Tamers.
//!   If this effect didn't delete, trash the top card of their security stack and
//!   <Recovery +1 (Deck)>.
//! - [All Turns] When this Digimon would leave the battle area, by returning 1 [Lucemon]
//!   from its digivolution cards or your trash to the bottom of the deck, you may play 1
//!   [Lucemon: Satan Mode] or 1 level 6 [Seven Great Demon Lords] trait Digimon card from
//!   your trash without paying the cost.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Expiry, GamePhase, ModifierType, PlaySource};
use digimon_engine::modifiers::ModifierEntry;
use digimon_engine::replacement::ReplacementCause;

const CARD_ID: &str = "EX6-054";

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
    c.play_cost = 6;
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

fn setup() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-054 compiles")
        .add_card(digimon("LUCEMON", "Lucemon", CardColor::Yellow, 3, 10000, &["Angel"]))
        .add_card(digimon(
            "SGDL-6",
            "Lilithmon",
            CardColor::Purple,
            6,
            11000,
            &["Demon Lord", "Seven Great Demon Lords"],
        ))
        .add_card(digimon("SATAN", "Lucemon: Satan Mode", CardColor::Purple, 7, 16000, &["Demon God"]))
        .add_card(digimon("OPP-MON", "OppMon", CardColor::Blue, 4, 5000, &[]))
        .add_card(tamer("OPP-TAMER", "OppTamer", CardColor::Blue))
        .add_card(digimon("FILLER", "Filler", CardColor::Purple, 3, 2000, &[]))
        .deck(0, &["FILLER"; 12])
        .deck(1, &["FILLER"; 12])
        .security(0, &["FILLER"; 2])
        .security(1, &["FILLER"; 3])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);
    r
}

#[test]
fn ex6_054_alt_digivolve_from_lucemon_costs_6() {
    let mut r = setup();
    let base = r.place_on_field(0, "LUCEMON", Some(0));
    let idx = r.add_to_hand(0, CARD_ID);
    assert!(r
        .game
        .digivolve_from_hand(0, idx, base.index as usize, PlaySource::ByDigivolve));
    assert_eq!(r.memory(), 4, "[Digivolve] [Lucemon]: Cost 6");
    // No opponent permanents -> automatically trashes opponent top security + recovers 1.
    r.auto_resolve().unwrap();
    assert_eq!(r.security_count(1), 2, "trashed opponent top security");
    assert_eq!(r.security_count(0), 3, "triggered <Recovery +1>");
}

#[test]
fn ex6_054_on_play_opponent_deletes_tamer_prevents_sec_trash_and_recovery() {
    let mut r = setup();
    r.place_on_field(1, "OPP-TAMER", Some(0));
    let me = r.place_on_field(0, CARD_ID, Some(0));
    r.fire_on_play(0, me.index as usize);

    let v = r
        .pending_selection_view()
        .expect("opponent permanent delete prompt");
    assert_eq!(v.selecting_player, 1, "opponent chooses");
    assert!(v.is_optional, "opponent may decline");
    let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(1, pick).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 0, "opponent Tamer was deleted");
    assert_eq!(
        r.security_count(1),
        3,
        "effect deleted a Tamer, so opponent security is NOT trashed"
    );
    assert_eq!(
        r.security_count(0),
        2,
        "effect deleted a Tamer, so controller does NOT recover"
    );
}

#[test]
fn ex6_054_on_play_opponent_declines_trashes_sec_and_recovers() {
    let mut r = setup();
    r.place_on_field(1, "OPP-MON", Some(0));
    let me = r.place_on_field(0, CARD_ID, Some(0));
    r.fire_on_play(0, me.index as usize);

    let v = r
        .pending_selection_view()
        .expect("opponent permanent delete prompt");
    assert_eq!(v.selecting_player, 1);
    assert!(v.is_optional);
    r.execute_action(1, PASS).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1, "opponent Digimon survives");
    assert_eq!(r.security_count(1), 2, "opponent top security trashed");
    assert_eq!(r.security_count(0), 3, "controller recovered +1");
}

#[test]
fn ex6_054_on_play_prevented_deletion_still_trashes_sec_and_recovers() {
    let mut r = setup();
    let opp = r.place_on_field(1, "OPP-MON", Some(0));
    r.game.modifiers.add(
        opp,
        ModifierEntry::simple(ModifierType::CannotBeDestroyedByEffect, 0, Expiry::Permanent, 1),
    );
    let me = r.place_on_field(0, CARD_ID, Some(0));
    r.fire_on_play(0, me.index as usize);

    let v = r
        .pending_selection_view()
        .expect("opponent permanent delete prompt");
    assert_eq!(v.selecting_player, 1);
    let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(1, pick).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1, "protected Digimon survived");
    assert_eq!(
        r.security_count(1),
        2,
        "deletion did not succeed, so opponent top security is trashed"
    );
    assert_eq!(
        r.security_count(0),
        3,
        "deletion did not succeed, so controller recovers +1"
    );
}

#[test]
fn ex6_054_would_leave_returns_lucemon_source_to_deck_bottom_and_plays_lv6_sgdl_free() {
    let mut r = setup();
    let me = r.place_stack(0, &["LUCEMON", CARD_ID]);
    r.inject_trash(0, "SGDL-6");
    let deck_before = r.deck_size(0);

    r.game
        .delete_permanent_with_cause(me, ReplacementCause::OpponentEffect);

    // Accept replacement / pick LUCEMON from sources to return to bottom of deck,
    // then pick SGDL-6 from trash to play free.
    while let Some(v) = r.pending_selection_view() {
        let act = *v
            .valid_action_ids
            .iter()
            .find(|&&a| a != PASS)
            .unwrap_or(&v.valid_action_ids[0]);
        r.execute_action(v.selecting_player, act).unwrap();
    }

    assert_eq!(
        r.deck_size(0),
        deck_before + 1,
        "LUCEMON returned to bottom of deck"
    );
    assert!(
        r.game.players[0]
            .deck
            .iter()
            .any(|c| c.card_id(&r.game.card_data) == "LUCEMON"),
        "LUCEMON is now in deck"
    );
    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "SGDL-6"),
        "Lv.6 [Seven Great Demon Lords] Digimon was played free from trash"
    );
    assert!(
        !r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == CARD_ID),
        "EX6-054 does NOT prevent leaving; it still leaves the battle area"
    );
    assert_eq!(r.memory(), 10, "played without paying the cost");
}
