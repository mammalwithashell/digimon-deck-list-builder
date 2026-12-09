//! BT20-006 DemiMeramon — Digi-Egg, Lv.2, Purple (Flame, LIBERATOR).
//!
//! Inherited: [On Deletion] You may return 1 Digimon card with the [Ghost]
//! trait from your trash to the hand.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};
use digimon_engine::replacement::ReplacementCause;

const ID: &str = "BT20-006";

fn digimon(id: &str, name: &str, level: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(3000);
    c.colors = vec![CardColor::Purple];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn ghost_option() -> CardData {
    let mut c = make_test_card("GHOST-OPT", "Ghost Option");
    c.card_kind = CardKind::Option;
    c.level = None;
    c.dp = None;
    c.colors = vec![CardColor::Purple];
    c.traits = vec!["Ghost".into()];
    c
}

fn runner() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-006 production YAML")
        .add_card(digimon("HOST", "Host Digimon", 3, &["Ghost"]))
        .add_card(digimon("GHOST-TRASH", "Ghost Target", 4, &["Ghost"]))
        .add_card(digimon("PLAIN-TRASH", "Plain Target", 4, &["Evil"]))
        .add_card(ghost_option())
        .add_card(digimon("FILL", "Filler", 3, &[]))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;
    r
}

#[test]
fn bt20_006_inherited_on_deletion_returns_only_ghost_digimon_from_trash() {
    let mut r = runner();
    r.inject_trash(0, "GHOST-TRASH");
    r.inject_trash(0, "PLAIN-TRASH");
    r.inject_trash(0, "GHOST-OPT");
    let host = r.place_stack(0, &[ID, "HOST"]);

    r.game
        .delete_permanent_with_cause(host, ReplacementCause::OpponentEffect);
    r.game.drain_effect_queue();

    r.accept_optional_trigger().expect("accept optional On Deletion");
    let candidates: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert!(candidates.contains(&"GHOST-TRASH".to_string()));
    assert!(candidates.contains(&"HOST".to_string()));
    assert!(!candidates.contains(&"PLAIN-TRASH".to_string()));
    assert!(!candidates.contains(&"GHOST-OPT".to_string()));

    r.choose_prompt_card("GHOST-TRASH", None)
        .expect("pick Ghost Digimon");
    r.auto_resolve().expect("finish");

    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "GHOST-TRASH"));
}

#[test]
fn bt20_006_inherited_on_deletion_can_be_declined() {
    let mut r = runner();
    r.inject_trash(0, "GHOST-TRASH");
    let host = r.place_stack(0, &[ID, "HOST"]);

    r.game
        .delete_permanent_with_cause(host, ReplacementCause::OpponentEffect);
    r.game.drain_effect_queue();

    r.decline_optional_trigger().expect("decline optional On Deletion");
    r.auto_resolve().expect("finish");
    assert_eq!(r.hand_size(0), 0);
}

#[test]
fn bt20_006_inherited_on_deletion_does_not_prompt_without_ghost_digimon_in_trash() {
    let mut r = runner();
    r.inject_trash(0, "PLAIN-TRASH");
    r.inject_trash(0, "GHOST-OPT");
    let host = r.place_stack(0, &[ID, "PLAIN-TRASH"]);

    r.game
        .delete_permanent_with_cause(host, ReplacementCause::OpponentEffect);
    r.game.drain_effect_queue();

    assert!(r.pending_selection().is_none());
}
