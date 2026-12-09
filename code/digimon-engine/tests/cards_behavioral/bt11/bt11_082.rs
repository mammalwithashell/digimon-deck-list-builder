//! BT11-082 Tuwarmon — Digimon, Lv.4, Purple/Black, DP 6000, Cost 7.
//! <Decoy ([Bagra Army])>
//! [All Turns] All of your [Yuu Amano] can't be deleted.
//! [On Deletion] You may play 1 [Damemon] from your trash suspended free.
//! Inherited: [Opponent's Turn] When an effect trashes this card from
//!   digivolution cards, gain 1 memory.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::replacement::ReplacementCause;

fn bagra_ally() -> CardData {
    let mut c = make_test_card_with_level("BAGRA-ALLY", "Soundbirdmon", 3);
    c.colors = vec![CardColor::Purple];
    c.traits = vec!["Bagra Army".into()];
    c
}

fn damemon() -> CardData {
    let mut c = make_test_card_with_level("DAMEMON", "Damemon", 4);
    c.colors = vec![CardColor::Black];
    c.traits = vec!["Bagra Army".into()];
    c
}

fn yuu_amano() -> CardData {
    let mut c = make_test_card("YUU", "Yuu Amano");
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Black];
    c.level = None;
    c.dp = None;
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card("BT11-082")
        .expect("BT11-082 YAML loads")
        .add_card(bagra_ally())
        .add_card(damemon())
        .add_card(yuu_amano())
        .add_card(make_test_card_with_level("HOST", "Bagramon", 6))
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .memory(10)
}

#[test]
fn bt11_082_decoy_protects_other_bagra_army_digimon_from_opponent_effect() {
    let mut r = builder().start();
    r.place_on_field(0, "BT11-082", Some(0));
    let ally = r.place_on_field(0, "BAGRA-ALLY", Some(0));

    r.game
        .delete_permanent_with_cause(ally, ReplacementCause::OpponentEffect);
    let view = r.pending_selection_view().expect("Decoy replacement offered");
    let accept = view
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("accept Decoy");
    r.execute_action(0, accept).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "BAGRA-ALLY",
        "Bagra Army ally survived via Decoy while Tuwarmon was deleted"
    );
}

#[test]
fn bt11_082_all_turns_protects_yuu_amano_from_deletion() {
    let mut r = builder().start();
    r.place_on_field(0, "BT11-082", Some(0));
    let yuu = r.place_on_field(0, "YUU", Some(0));

    r.game
        .delete_permanent_with_cause(yuu, ReplacementCause::OpponentEffect);
    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "YUU"),
        "Yuu Amano cannot be deleted while Tuwarmon is in play"
    );
}

#[test]
fn bt11_082_on_deletion_plays_damemon_from_trash_suspended_free() {
    let mut r = builder().start();
    let tuwarmon = r.place_on_field(0, "BT11-082", Some(0));
    r.inject_trash(0, "DAMEMON");

    r.game
        .delete_permanent_with_cause(tuwarmon, ReplacementCause::OpponentEffect);
    let view = r.pending_selection_view().expect("optional Damemon play from trash");
    let pick = view
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("choose Damemon");
    r.execute_action(0, pick).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "DAMEMON"
    );
    assert!(r.game.players[0].battle_area[0].is_suspended);
    assert_eq!(r.memory(), 10);
}

#[test]
fn bt11_082_inherited_gains_memory_when_trashed_from_sources_on_opp_turn() {
    let mut r = builder().memory(0).start();
    r.set_first_player(1);
    let host = r.place_stack(0, &["BT11-082", "HOST"]);
    let before = r.memory();

    r.trash_one_source(host);
    assert_eq!(r.memory(), before - 1);
}
