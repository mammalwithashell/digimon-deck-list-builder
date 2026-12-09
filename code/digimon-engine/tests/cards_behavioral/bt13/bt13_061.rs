//! BT13-061 Gotsumon behavioral tests (synthetic boards only).
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const ID: &str = "BT13-061";

fn mon(id: &str, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(4);
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = 4;
    c
}

#[test]
fn bt13_061_has_blocker_and_on_deletion_reveals_3_on_opponents_turn_only() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT13-061 loads")
        .add_card(mon("BLK-CARD", CardColor::Black, 5000))
        .add_card(mon("RED-CARD", CardColor::Red, 5000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER", "FILLER", "RED-CARD", "RED-CARD", "BLK-CARD"])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    // P0's turn: delete P1's BT13-061 (so it IS opponent's turn for P1).
    let gotsu_p1 = r.place_on_field(1, ID, Some(0));
    assert!(r.game.has_keyword(gotsu_p1, Keyword::Blocker));

    let p1_hand_before = r.hand_size(1);
    r.game.delete_permanent_with_effects(gotsu_p1);
    while let Some(v) = r.pending_selection_view() {
        r.execute_action(v.selecting_player, v.valid_action_ids[0]).unwrap();
    }
    assert_eq!(r.hand_size(1), p1_hand_before + 1, "P1 should add 1 black card on opp turn deletion");
    assert!(r.game.players[1].hand.iter().any(|c| c.card_id(&r.game.card_data) == "BLK-CARD"));

    // P0's own BT13-061 deleted on P0's own turn should NOT trigger reveal.
    let gotsu_p0 = r.place_on_field(0, ID, Some(0));
    let p0_hand_before = r.hand_size(0);
    r.game.delete_permanent_with_effects(gotsu_p0);
    assert!(r.pending_selection_view().is_none(), "must not trigger on own turn");
    assert_eq!(r.hand_size(0), p0_hand_before);
}
