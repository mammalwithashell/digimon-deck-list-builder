//! BT11-077 Chikurimon — Digimon, Lv.3, Purple, DP 1000, Cost 4.
//! [On Play] By deleting this Digimon, reveal top 5, add 1 [Bagra Army] card
//!   to hand, rest to deck bottom.
//! [On Deletion] <Save>.
//! Inherited: [Opponent's Turn] When an effect trashes this card from
//!   digivolution cards, gain 1 memory.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

fn bagra_card() -> CardData {
    let mut c = make_test_card_with_level("BAGRA", "Damemon", 4);
    c.colors = vec![CardColor::Purple];
    c.traits = vec!["Bagra Army".into()];
    c
}

fn tamer() -> CardData {
    let mut c = make_test_card("YUU", "Yuu Amano");
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Black];
    c.level = None;
    c.dp = None;
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card("BT11-077")
        .expect("BT11-077 YAML loads")
        .add_card(bagra_card())
        .add_card(tamer())
        .add_card(make_test_card_with_level("HOST", "Tuwarmon", 4))
        .add_card(make_test_card("PAD", "Pad"))
        .memory(10)
}

#[test]
fn bt11_077_on_play_deletes_self_reveals_5_adds_bagra_army_and_has_save() {
    let mut r = builder()
        .hand(0, &["BT11-077"])
        .deck(0, &["PAD", "PAD", "PAD", "PAD", "PAD", "BAGRA"])
        .deck(1, &["PAD"; 10])
        .start();
    r.place_on_field(0, "YUU", Some(0));

    r.play(0, 0).expect("play Chikurimon");
    assert!(r.game.has_keyword(r.perm_handle(0, 1), Keyword::Save));

    while let Some(view) = r.pending_selection_view() {
        let pick = view
            .valid_action_ids
            .iter()
            .copied()
            .find(|&a| a != PASS)
            .expect("accept delete self / pick Bagra Army / Save");
        r.execute_action(view.selecting_player, pick).unwrap();
    }

    assert!(
        r.game.players[0]
            .hand
            .iter()
            .any(|c| c.card_id(&r.game.card_data) == "BAGRA"),
        "Bagra Army card added to hand"
    );
}

#[test]
fn bt11_077_on_play_decline_keeps_chikurimon_on_field() {
    let mut r = builder()
        .hand(0, &["BT11-077"])
        .deck(0, &["BAGRA", "PAD", "PAD", "PAD", "PAD"])
        .deck(1, &["PAD"; 10])
        .start();

    r.play(0, 0).expect("play Chikurimon");
    let view = r.pending_selection_view().expect("optional On Play delete self");
    assert!(view.is_optional);
    r.execute_action(0, PASS).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(0), 1, "declining keeps Chikurimon in play");
    assert_eq!(r.hand_size(0), 0, "no reveal when declined");
}

#[test]
fn bt11_077_inherited_gains_memory_when_trashed_from_sources_on_opp_turn() {
    let mut r = builder()
        .deck(0, &["PAD"; 5])
        .deck(1, &["PAD"; 5])
        .memory(0)
        .start();
    r.set_first_player(1);
    let host = r.place_stack(0, &["BT11-077", "HOST"]);
    let before = r.memory();

    r.trash_one_source(host);
    // Player 1 is turn player, so Player 0 gaining 1 memory moves memory by -1.
    assert_eq!(r.memory(), before - 1, "owner gains 1 memory on opponent's turn");
}
