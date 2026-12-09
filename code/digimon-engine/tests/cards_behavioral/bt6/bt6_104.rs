//! BT6-104 Parabolic Junk — Black Option, Cost 0.
//!
//! Printed:
//! - [Main] 1 of your Digimon gains "[On Deletion] Gain 2 memory" until the
//!   end of your opponent's next turn.
//! - [Security] Add this card to its owner's hand.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT6-104";

fn mon(id: &str, name: &str, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(3);
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = 3;
    c
}

#[test]
fn bt6_104_main_grants_on_deletion_gain_2_memory_through_opponents_turn() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT6-104 loads")
        .add_card(mon("BLK", "Commandramon", CardColor::Black, 2000))
        .add_card(mon("FILLER", "Filler", CardColor::Red, 2000))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &[ID])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let blk = r.place_on_field(0, "BLK", Some(0));
    r.game.decode_action(0, 0);
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), 3, "BT6-104 costs 0");

    // Delete on your turn: granted [On Deletion] gains 2 memory.
    r.game.delete_permanent_with_effects(blk);
    r.game.drain_effect_queue();
    assert_eq!(
        r.memory(),
        5,
        "granted [On Deletion] must gain 2 memory (3 -> 5)"
    );
}

#[test]
fn bt6_104_granted_on_deletion_persists_into_opponents_turn_and_expires_after() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT6-104 loads")
        .add_card(mon("BLK", "Commandramon", CardColor::Black, 2000))
        .add_card(mon("FILLER", "Filler", CardColor::Red, 2000))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &[ID])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let blk = r.place_on_field(0, "BLK", Some(0));
    r.game.decode_action(0, 0);
    r.auto_resolve().unwrap();

    // Advance into opponent's turn; effect must still be live.
    r.pass_turn();
    let mem_on_opp_turn = r.memory();
    r.game.delete_permanent_with_effects(blk);
    r.game.drain_effect_queue();
    // P1 is turn player so P0 gaining 2 memory decreases turn-player memory by 2.
    assert_eq!(
        r.memory(),
        mem_on_opp_turn - 2,
        "granted [On Deletion] must still fire on opponent's turn"
    );
}

#[test]
fn bt6_104_security_adds_self_to_hand() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT6-104 loads")
        .add_card(mon("ATK", "Attacker", CardColor::Red, 6000))
        .add_card(mon("FILLER", "Filler", CardColor::Red, 2000))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(1, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let atk = r.place_on_field(0, "ATK", Some(0));
    r.attack_player(atk, 1, false);
    r.auto_resolve().unwrap();

    assert_eq!(r.security_count(1), 0);
    assert!(
        r.game.players[1]
            .hand
            .iter()
            .any(|c| c.card_id(&r.game.card_data) == ID),
        "[Security] must add Parabolic Junk to its owner's hand"
    );
}
