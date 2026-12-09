//! BT11-062 Agumon (X Antibody) — Digimon, Lv.3, Black, DP 3000, Cost 4.
//! Alt-digivolve: Black Lv.2 cost 0; [Agumon] cost 0.
//! [On Play][When Digivolving] Reveal top 3; add 1 [Greymon]/[X Antibody] in
//!   name and 1 black Tamer to hand; rest to deck bottom.
//! Inherited: [All Turns] When this Greymon/Omnimon would be deleted or
//!   returned to hand/deck by an effect, place 1 [X Antibody] source on deck
//!   bottom to prevent leaving.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::replacement::ReplacementCause;

fn black_tamer() -> CardData {
    let mut c = make_test_card("BLK-TAMER", "Yuuya Kuga");
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Black];
    c.level = None;
    c.dp = None;
    c
}

fn x_antibody() -> CardData {
    let mut c = make_test_card("X-AB", "X Antibody");
    c.card_kind = CardKind::Option;
    c.colors = vec![CardColor::White];
    c.level = None;
    c.dp = None;
    c
}

fn greymon() -> CardData {
    let mut c = make_test_card_with_level("GREYMON", "Greymon", 4);
    c.colors = vec![CardColor::Black];
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card("BT11-062")
        .expect("BT11-062 YAML loads")
        .add_card(black_tamer())
        .add_card(x_antibody())
        .add_card(greymon())
        .add_card(make_test_card_with_level("OTHER", "Patamon", 3))
        .add_card(make_test_card("PAD", "Pad"))
}

#[test]
fn bt11_062_on_play_reveals_3_and_adds_greymon_and_black_tamer() {
    let mut r = builder()
        .hand(0, &["BT11-062"])
        .deck(0, &["PAD", "PAD", "OTHER", "BLK-TAMER", "GREYMON"])
        .deck(1, &["PAD"; 10])
        .memory(10)
        .start();

    r.play(0, 0).expect("play Agumon (X Antibody)");
    while let Some(view) = r.pending_selection_view() {
        let pick = view
            .valid_action_ids
            .iter()
            .copied()
            .find(|&a| a != PASS)
            .expect("legal pick");
        r.execute_action(view.selecting_player, pick).unwrap();
    }

    let hand_ids: Vec<String> = r.game.players[0]
        .hand
        .iter()
        .map(|c| c.card_id(&r.game.card_data).to_string())
        .collect();
    assert!(hand_ids.contains(&"GREYMON".to_string()));
    assert!(hand_ids.contains(&"BLK-TAMER".to_string()));
    assert!(!hand_ids.contains(&"OTHER".to_string()));
}

#[test]
fn bt11_062_inherited_prevents_effect_deletion_by_returning_x_antibody() {
    let mut r = builder()
        .deck(0, &["PAD"; 5])
        .deck(1, &["PAD"; 5])
        .start();
    let host = r.place_stack(0, &["X-AB", "BT11-062", "GREYMON"]);
    let deck_before = r.deck_size(0);

    r.game
        .delete_permanent_with_cause(host, ReplacementCause::OpponentEffect);

    while let Some(view) = r.pending_selection_view() {
        let pick = view
            .valid_action_ids
            .iter()
            .copied()
            .find(|&a| a != PASS)
            .expect("accept and pick X Antibody");
        r.execute_action(view.selecting_player, pick).unwrap();
    }

    assert_eq!(r.battle_area_size(0), 1, "Greymon prevented from leaving");
    assert_eq!(r.deck_size(0), deck_before + 1, "X Antibody placed on deck bottom");
}

#[test]
fn bt11_062_inherited_does_not_prevent_battle_deletion() {
    let mut r = builder()
        .deck(0, &["PAD"; 5])
        .deck(1, &["PAD"; 5])
        .start();
    let host = r.place_stack(0, &["X-AB", "BT11-062", "GREYMON"]);

    r.game
        .delete_permanent_with_cause(host, ReplacementCause::Battle);
    assert!(r.pending_selection().is_none(), "battle deletion cannot be prevented");
    assert_eq!(r.battle_area_size(0), 0);
}
