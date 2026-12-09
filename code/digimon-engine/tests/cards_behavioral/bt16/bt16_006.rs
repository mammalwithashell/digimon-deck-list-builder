//! BT16-006 Cupimon — behavioral tests.
//!
//! Inherited: [On Deletion] By trashing 1 card in your hand, gain 1 memory.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT16-006";

fn mon(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(3);
    c.colors = vec![CardColor::Purple];
    c.dp = Some(2000);
    c.play_cost = 3;
    c
}

#[test]
fn bt16_006_inherited_trashes_1_hand_card_to_gain_1_memory_or_declines() {
    // 1. Accept: trash 1 hand card -> +1 memory.
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT16-006 loads")
        .add_card(mon("HOST"))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["FILLER"])
        .memory(2)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let host = r.place_stack(0, &[ID, "HOST"]);
    r.game.delete_permanent_with_effects(host);
    while let Some(v) = r.pending_selection_view() {
        let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
        r.execute_action(v.selecting_player, pick).unwrap();
    }
    assert_eq!(r.hand_size(0), 0);
    assert_eq!(r.memory(), 3);

    // 2. Decline: keeps hand card and gains no memory.
    let mut r2 = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("HOST"))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["FILLER"])
        .memory(2)
        .start();
    r2.skip_mulligan();
    let host2 = r2.place_stack(0, &[ID, "HOST"]);
    r2.game.delete_permanent_with_effects(host2);
    r2.execute_action(0, PASS).unwrap();
    assert_eq!(r2.hand_size(0), 1);
    assert_eq!(r2.memory(), 2);

    // 3. Empty hand: does not prompt.
    let mut r3 = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("HOST"))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(2)
        .start();
    r3.skip_mulligan();
    let host3 = r3.place_stack(0, &[ID, "HOST"]);
    r3.game.delete_permanent_with_effects(host3);
    assert!(r3.pending_selection_view().is_none());
    assert_eq!(r3.memory(), 2);
}
