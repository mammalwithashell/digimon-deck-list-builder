//! BT12-107 Laplace's Demon behavioral tests (synthetic boards only).
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};

const ID: &str = "BT12-107";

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
fn bt12_107_main_forces_opponent_digimon_to_attack_at_start_of_main() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT12-107 loads")
        .add_card(mon("OWN-BLK", CardColor::Black, 6000))
        .add_card(mon("OPP-MON", CardColor::Red, 5000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(0, &["FILLER"; 3])
        .security(1, &["FILLER"; 3])
        .hand(0, &[ID])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    r.place_on_field(0, "OWN-BLK", Some(0));
    let opp = r.place_on_field(1, "OPP-MON", Some(0));

    // Play BT12-107 (cost 1 -> memory 2), pick opp Digimon.
    r.game.decode_action(0, 0);
    let v = r.pending_selection_view().expect("select opponent Digimon");
    r.execute_action(0, v.valid_action_ids[0]).unwrap();
    assert_eq!(r.game.memory, 2);

    // Pass turn to P1; P1 skips breeding -> enters StartOfYourMainPhase and MUST attack!
    r.game.decode_action(62, 0);
    if r.game.current_phase == GamePhase::Breeding {
        r.game.decode_action(62, 1);
    }
    let forced = r
        .pending_selection_view()
        .expect("forced attack prompt at start of P1 main phase");
    assert_eq!(forced.selecting_player, 1);
    assert!(!forced.valid_action_ids.contains(&62), "forced attack must not be declinable");
    r.execute_action(1, forced.valid_action_ids[0]).unwrap();
    while let Some(v) = r.pending_selection_view() {
        r.execute_action(v.selecting_player, v.valid_action_ids[0]).unwrap();
    }
    assert!(
        r.game.players[1].battle_area[opp.index as usize].is_suspended,
        "opponent Digimon must have attacked and suspended"
    );
}

#[test]
fn bt12_107_security_adds_to_owners_hand() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT12-107 loads")
        .add_card(mon("ATK", CardColor::Red, 10000))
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
        r.game.players[1]
            .hand
            .iter()
            .any(|c| c.card_id(&r.game.card_data) == ID),
        "BT12-107 [Security] should add itself to P1's hand"
    );
}
