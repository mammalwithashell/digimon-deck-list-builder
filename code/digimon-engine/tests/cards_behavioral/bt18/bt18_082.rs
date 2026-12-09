//! BT18-082 Lucemon: Chaos Mode — Digimon, Lv.5, Purple/Yellow, DP 13000, Cost 13
//! (Demon Lord, Seven Great Demon Lords).
//!
//! Printed:
//! - Standard digivolve: Purple Lv.4 / Cost 8 OR Yellow Lv.4 / Cost 8.
//! - Alt digivolve: [Digivolve] [Lucemon]: Cost 6.
//! - [On Play] [When Digivolving] Your opponent may delete 1 of their Digimon
//!   or Tamers. If this effect didn't delete, <Recovery +1 <<Deck>>> and trash
//!   your opponent's top security card.
//! - [All Turns] [Once Per Turn] When this Digimon would leave the battle area,
//!   by trashing your bottom security card, it doesn't leave.

use crate::alt_digivolve_support::*;
use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Expiry, GamePhase, ModifierType};
use digimon_engine::modifiers::ModifierEntry;
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::SelectionKind;

const ID: &str = "BT18-082";

fn digimon(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(4);
    c.dp = Some(5000);
    c.play_cost = 5;
    c
}

fn tamer(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Purple];
    c.play_cost = 3;
    c
}

#[test]
fn bt18_082_digivolve_routes_and_cost_choice() {
    assert_single_route(ID, base("P4", "Purple Champ", 4, &[PURPLE], &["Demon"]), 8);
    assert_single_route(ID, base("Y4", "Yellow Champ", 4, &[YELLOW], &["Angel"]), 8);
    assert_single_route(ID, base("LUCE-B", "Lucemon", 3, &[BLUE], &["Angel"]), 6);
    assert_cost_choice(ID, base("LUCE-P4", "Lucemon", 4, &[PURPLE], &["Angel"]), 6, 8);
    assert_not_offered(ID, base("R4", "Red Champ", 4, &[RED], &["Dragon"]));
}

#[test]
fn bt18_082_on_play_opponent_declines_triggers_recovery_and_opp_security_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT18-082 YAML loads")
        .add_card(digimon("OPP-MON"))
        .add_card(digimon("FILL"))
        .add_card(digimon("OPP-SEC-1"))
        .add_card(digimon("OPP-SEC-2"))
        .security(0, &["FILL"])
        .security(1, &["OPP-SEC-1", "OPP-SEC-2"])
        .hand(0, &[ID])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(15)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    r.place_on_field(1, "OPP-MON", Some(0));

    r.play(0, 0).expect("Lucemon: Chaos Mode plays");

    let sel = r.pending_selection_view().expect("opponent choice installed");
    assert_eq!(sel.selecting_player, 1, "opponent must make the delete choice");
    assert!(sel.is_optional);
    r.execute_action(1, PASS).expect("opponent declines to delete");
    r.auto_resolve().expect("finish On Play");

    assert_eq!(r.game.players[1].battle_area.len(), 1);
    assert_eq!(r.security_count(0), 2, "P0 recovers +1 from deck");
    assert_eq!(r.security_count(1), 1, "P1's top security card is trashed");
    assert_eq!(
        r.game.players[1].trash.last().unwrap().card_id(&r.game.card_data),
        "OPP-SEC-2"
    );
}

#[test]
fn bt18_082_on_play_opponent_deletes_tamer_prevents_recovery_and_security_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT18-082 YAML loads")
        .add_card(tamer("OPP-TAMER"))
        .add_card(digimon("FILL"))
        .security(0, &["FILL"])
        .security(1, &["FILL", "FILL"])
        .hand(0, &[ID])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(15)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    r.place_on_field(1, "OPP-TAMER", Some(0));

    r.play(0, 0).expect("Lucemon: Chaos Mode plays");

    let sel = r.pending_selection_view().expect("opponent Tamer choice");
    assert_eq!(sel.selecting_player, 1);
    let pick = sel
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("OPP-TAMER offered");
    r.execute_action(1, pick)
        .expect("opponent deletes their own Tamer");
    r.auto_resolve().expect("finish On Play");

    assert!(r.game.players[1].battle_area.is_empty(), "OPP-TAMER deleted");
    assert_eq!(
        r.security_count(0),
        1,
        "deleting a Tamer satisfies effect_deleted_any_opponent_permanent -> no Recovery"
    );
    assert_eq!(
        r.security_count(1),
        2,
        "deleting a Tamer prevents trashing opponent's security"
    );
}

#[test]
fn bt18_082_on_play_effect_immune_target_still_triggers_recovery_and_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT18-082 YAML loads")
        .add_card(digimon("IMMUNE"))
        .add_card(digimon("FILL"))
        .security(0, &["FILL"])
        .security(1, &["FILL", "FILL"])
        .hand(0, &[ID])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(15)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let immune = r.place_on_field(1, "IMMUNE", Some(0));
    r.game.modifiers.add(
        immune,
        ModifierEntry::simple(ModifierType::CannotBeAffected, 0, Expiry::Permanent, 1),
    );

    r.play(0, 0).expect("Lucemon: Chaos Mode plays");

    // Even if opponent picks the effect-immune Digimon, nothing is deleted -> Recovery + trash.
    if let Some(sel) = r.pending_selection_view() {
        let pick = sel
            .valid_action_ids
            .iter()
            .copied()
            .find(|&a| a != PASS)
            .unwrap_or(PASS);
        r.execute_action(sel.selecting_player, pick)
            .expect("resolve opponent pick");
    }
    r.auto_resolve().expect("finish On Play");

    assert_eq!(r.game.players[1].battle_area.len(), 1, "immune Digimon survives");
    assert_eq!(r.security_count(0), 2, "P0 recovers +1 because effect didn't delete");
    assert_eq!(r.security_count(1), 1, "P1's top security card is trashed");
}

#[test]
fn bt18_082_all_turns_opt_leave_replacement_trashes_bottom_security() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT18-082 YAML loads")
        .add_card(digimon("SEC-BOT"))
        .add_card(digimon("SEC-TOP"))
        .add_card(digimon("FILL"))
        .security(0, &["SEC-BOT", "SEC-TOP"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .start();
    r.skip_mulligan();

    let h = r.place_on_field(0, ID, Some(0));

    // First leave attempt -> replacement offered; accept trashes SEC-BOT and saves Lucemon.
    r.game
        .delete_permanent_with_cause(h, ReplacementCause::OpponentEffect);
    let rep = r.pending_selection_view().expect("leave replacement offered");
    assert_eq!(rep.kind, SelectionKind::Replacement);
    assert!(rep.is_optional);
    r.accept_optional_trigger().expect("accept leave replacement");
    r.auto_resolve().expect("finish replacement");

    assert_eq!(r.game.players[0].battle_area.len(), 1, "Lucemon stays on field");
    assert_eq!(r.security_count(0), 1);
    assert_eq!(
        r.game.players[0].security[0].card_id(&r.game.card_data),
        "SEC-TOP",
        "SEC-TOP must remain; SEC-BOT was trashed"
    );
    assert_eq!(
        r.game.players[0].trash.last().unwrap().card_id(&r.game.card_data),
        "SEC-BOT"
    );

    // Second leave attempt same turn -> OPT already used; Lucemon leaves.
    r.game
        .delete_permanent_with_cause(h, ReplacementCause::OpponentEffect);
    assert!(r.pending_selection_view().is_none());
    assert!(r.game.players[0].battle_area.is_empty());
}
