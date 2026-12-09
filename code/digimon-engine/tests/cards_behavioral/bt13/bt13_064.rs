//! BT13-064 PawnChessmon — behavioral tests.
//!
//! <Blocker>
//! [On Deletion] If it's your opponent's turn, you may play 1 level 3 or lower
//!   Digimon card with [Chessmon] in its name from your hand without paying
//!   the cost. If you have 8 or more Digimon cards with [Chessmon] in their
//!   names in your trash, add 2 to the maximum level of the card this effect
//!   can play.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const ID: &str = "BT13-064";

fn chess(id: &str, name: &str, level: u8) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![CardColor::Black];
    c.dp = Some(i32::from(level) * 1000);
    c.play_cost = level as u16;
    c
}

#[test]
fn bt13_064_has_blocker_and_on_deletion_opponents_turn_with_trash_threshold() {
    // 1. Opponent's turn, <8 Chessmon in trash: plays Lv.3, not Lv.5.
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT13-064 loads")
        .add_card(chess("PAWN", "PawnChessmon", 3))
        .add_card(chess("ROOK", "RookChessmon", 5))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["PAWN", "ROOK"])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(1); // Opponent's turn for P0

    let p = r.place_on_field(0, ID, Some(0));
    assert!(r.game.has_keyword(p, Keyword::Blocker));

    r.game.delete_permanent_with_effects(p);
    while let Some(v) = r.pending_selection_view() {
        let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
        r.execute_action(v.selecting_player, pick).unwrap();
    }
    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(
        r.game.players[0].battle_area[0].top_card().card_id(&r.game.card_data),
        "PAWN"
    );

    // 2. Q&A: 7 Chessmon in trash + BT13-064 itself going to trash (= 8) unlocks Lv.5.
    let mut r2 = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(chess("PAWN", "PawnChessmon", 3))
        .add_card(chess("ROOK", "RookChessmon", 5))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["ROOK"])
        .start();
    r2.skip_mulligan();
    r2.set_first_player(1);
    for _ in 0..7 {
        r2.inject_trash(0, "PAWN");
    }
    let p2 = r2.place_on_field(0, ID, Some(0));
    r2.game.delete_permanent_with_effects(p2);
    while let Some(v) = r2.pending_selection_view() {
        let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
        r2.execute_action(v.selecting_player, pick).unwrap();
    }
    assert_eq!(r2.battle_area_size(0), 1);
    assert_eq!(
        r2.game.players[0].battle_area[0].top_card().card_id(&r2.game.card_data),
        "ROOK"
    );
}

#[test]
fn bt13_064_does_not_trigger_on_own_turn() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(chess("PAWN", "PawnChessmon", 3))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["PAWN"])
        .start();
    r.skip_mulligan();
    r.set_first_player(0); // Own turn for P0

    let p = r.place_on_field(0, ID, Some(0));
    r.game.delete_permanent_with_effects(p);
    assert!(r.pending_selection_view().is_none(), "must not trigger on own turn");
    assert_eq!(r.battle_area_size(0), 0);
}
