//! BT7-105 Pride Memory Boost! behavioral tests (synthetic boards only).
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT7-105";

fn mon(id: &str, color: CardColor, cost: u16, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(3);
    c.colors = vec![color];
    c.play_cost = cost;
    c.dp = Some(dp);
    c
}

#[test]
fn bt7_105_main_reveals_3_plays_black_cost_lte_4_trashes_rest_and_places_delay() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT7-105 loads")
        .add_card(mon("BLK-3", CardColor::Black, 3, 2000))
        .add_card(mon("BLK-6", CardColor::Black, 6, 5000))
        .add_card(mon("RED-3", CardColor::Red, 3, 2000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER", "FILLER", "RED-3", "BLK-6", "BLK-3"])
        .deck(1, &["FILLER"; 10])
        .hand(0, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    // Need a Black source on field for Option color requirement.
    r.place_on_field(0, "BLK-6", Some(0));

    // Play BT7-105 from hand[0] (cost 4 -> memory 1).
    r.game.decode_action(0, 0);
    let v = r.pending_selection_view().expect("reveal selection");
    // Pick BLK-3 (not decline 62).
    let play_act = v.valid_action_ids.iter().copied().find(|&a| a != 62).expect("play BLK-3");
    r.execute_action(0, play_act).unwrap();
    while let Some(v) = r.pending_selection_view() {
        r.execute_action(v.selecting_player, v.valid_action_ids[0]).unwrap();
    }

    assert_eq!(r.game.memory, 1, "cost 4 from 5 -> 1");
    assert!(
        r.game.players[0].battle_area.iter().any(|p| p.top_card().card_id(&r.game.card_data) == "BLK-3"),
        "BLK-3 played free from reveal"
    );
    assert!(
        r.game.players[0].battle_area.iter().any(|p| p.top_card().card_id(&r.game.card_data) == ID),
        "BT7-105 placed in battle area as Delay"
    );
    assert_eq!(r.game.players[0].trash.len(), 2, "remaining 2 revealed cards trashed");
}

#[test]
fn bt7_105_security_places_in_battle_area() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT7-105 loads")
        .add_card(mon("ATK", CardColor::Red, 6, 10000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(1, &[ID])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let atk = r.place_on_field(0, "ATK", Some(0));
    r.attack_player(atk, 1, false);
    while let Some(v) = r.pending_selection_view() {
        r.execute_action(v.selecting_player, v.valid_action_ids[0]).unwrap();
    }
    assert!(
        r.game.players[1].battle_area.iter().any(|p| p.top_card().card_id(&r.game.card_data) == ID),
        "BT7-105 [Security] places itself in P1's battle area"
    );
}
