//! BT13-035 PawnChessmon — behavioral tests.
//!
//! [On Deletion] If it's your turn, you may play 1 level 3 or lower Digimon
//!   card with [Chessmon] in its name from your hand without paying the cost.
//!   If you have 8 or more Digimon cards with [Chessmon] in their names in your
//!   trash, add 2 to the maximum level of the card this effect can play.
//! Inherited: <Reboot>

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const ID: &str = "BT13-035";

fn chess(id: &str, name: &str, level: u8) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![CardColor::Yellow];
    c.dp = Some(i32::from(level) * 1000);
    c.play_cost = level as u16;
    c
}

#[test]
fn bt13_035_on_deletion_your_turn_plays_lv3_below_8_trash_and_lv5_at_8_trash() {
    // 1. With < 8 Chessmon in trash: only Lv.3 Chessmon is legal (not Lv.5).
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT13-035 loads")
        .add_card(chess("PAWN", "PawnChessmon", 3))
        .add_card(chess("BISHOP", "BishopChessmon", 5))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["PAWN", "BISHOP"])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let p = r.place_on_field(0, ID, Some(0));
    r.game.delete_permanent_with_effects(p);
    // Optional trigger -> select hand: only PAWN (Lv.3) is selectable.
    while let Some(v) = r.pending_selection_view() {
        let non_pass: Vec<u16> = v.valid_action_ids.iter().copied().filter(|&a| a != PASS).collect();
        if non_pass.len() == 1 {
            r.execute_action(v.selecting_player, non_pass[0]).unwrap();
        } else {
            r.execute_action(v.selecting_player, non_pass[0]).unwrap();
        }
    }
    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(
        r.game.players[0].battle_area[0].top_card().card_id(&r.game.card_data),
        "PAWN"
    );
    assert_eq!(r.memory(), 3, "played free");

    // 2. With 7 Chessmon already in trash + BT13-035 itself going to trash (= 8): Lv.5 BishopChessmon is legal!
    let mut r2 = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(chess("PAWN", "PawnChessmon", 3))
        .add_card(chess("BISHOP", "BishopChessmon", 5))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["BISHOP"])
        .memory(3)
        .start();
    r2.skip_mulligan();
    r2.set_first_player(0);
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
        "BISHOP"
    );
}

#[test]
fn bt13_035_does_not_trigger_on_opponents_turn_and_grants_inherited_reboot() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(chess("PAWN", "PawnChessmon", 3))
        .add_card(chess("HOST", "KnightChessmon", 4))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["PAWN"])
        .start();
    r.skip_mulligan();
    r.set_first_player(1); // Opponent's turn for P0

    let p = r.place_on_field(0, ID, Some(0));
    r.game.delete_permanent_with_effects(p);
    assert!(r.pending_selection_view().is_none(), "must not trigger on opponent's turn");

    let host = r.place_stack(0, &[ID, "HOST"]);
    assert!(r.game.has_keyword(host, Keyword::Reboot), "inherited <Reboot>");
}
