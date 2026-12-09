//! BT13-071 Giromon behavioral tests (synthetic boards only).
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const ID: &str = "BT13-071";

fn mon(id: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![CardColor::Black];
    c.dp = Some(dp);
    c.play_cost = 6;
    c
}

#[test]
fn bt13_071_has_blocker_and_inherited_trashes_opp_security_opt_on_opponents_turn() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT13-071 loads")
        .add_card(mon("HOST", 6, 12000))
        .add_card(mon("ALLY", 4, 5000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(0, &["FILLER"; 3])
        .security(1, &["FILLER"; 3])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let giro = r.place_on_field(0, ID, Some(0));
    assert!(r.game.has_keyword(giro, Keyword::Blocker));

    // P0's turn -> P1's inherited BT13-071 fires when P1's Digimon suspends.
    let _host_p1 = r.place_stack(1, &[ID, "HOST"]);
    let ally_p1 = r.place_on_field(1, "ALLY", Some(0));
    let ally2_p1 = r.place_on_field(1, "ALLY", Some(0));

    let sec_before = r.game.players[0].security.len();
    r.game.suspend(ally_p1);
    while let Some(v) = r.pending_selection_view() {
        r.execute_action(v.selecting_player, v.valid_action_ids[0]).unwrap();
    }
    assert_eq!(r.game.players[0].security.len(), sec_before - 1, "trashes P0 top security");

    // OPT: second suspend on same turn does not trash another security.
    r.game.suspend(ally2_p1);
    while let Some(v) = r.pending_selection_view() {
        r.execute_action(v.selecting_player, v.valid_action_ids[0]).unwrap();
    }
    assert_eq!(r.game.players[0].security.len(), sec_before - 1, "OPT caps to once per turn");
}
