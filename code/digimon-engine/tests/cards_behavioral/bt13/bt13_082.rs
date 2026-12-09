//! BT13-082 Peckmon — behavioral tests.
//!
//! <Blocker>
//! Inherited: [On Deletion] If deleted outside of a battle, your opponent
//!   trashes 1 card in their hand.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const ID: &str = "BT13-082";

fn mon(id: &str, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(5);
    c.colors = vec![CardColor::Purple];
    c.dp = Some(dp);
    c.play_cost = 6;
    c
}

#[test]
fn bt13_082_has_blocker_and_inherited_discards_opp_hand_outside_battle_only() {
    // 1. Deleted by effect (outside of battle) -> opponent chooses 1 card to trash.
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT13-082 loads")
        .add_card(mon("HOST", 6000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(1, &["FILLER", "FILLER"])
        .start();
    r.skip_mulligan();

    let peck = r.place_on_field(0, ID, Some(0));
    assert!(r.game.has_keyword(peck, Keyword::Blocker));

    let host = r.place_stack(0, &[ID, "HOST"]);
    r.game.delete_permanent_with_effects(host);

    let view = r
        .pending_selection_view()
        .expect("opponent must choose 1 hand card to trash");
    assert_eq!(view.selecting_player, 1, "Q&A: opponent chooses");
    r.execute_action(1, view.valid_action_ids[0]).unwrap();
    assert_eq!(r.hand_size(1), 1, "opponent trashed 1 card");

    // 2. Deleted in battle -> does NOT trigger.
    let mut r2 = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("HOST", 5000))
        .add_card(mon("BIG-OPP", 10000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(1, &["FILLER", "FILLER"])
        .start();
    r2.skip_mulligan();
    r2.set_first_player(0);

    let host2 = r2.place_stack(0, &[ID, "HOST"]);
    let big = r2.place_on_field(1, "BIG-OPP", Some(0));
    r2.game.players[1].battle_area[0].is_suspended = true;
    r2.battle_digimon(host2, big);

    assert!(
        r2.pending_selection_view().is_none(),
        "must not trigger when deleted in battle"
    );
    assert_eq!(r2.hand_size(1), 2);
}
