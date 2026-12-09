//! BT20-096 Black Sabbath — Option, Purple, Cost 2 (LIBERATOR).
//!
//! - [Trash] [Main] If you have 4 or fewer cards in your hand, by paying 6 cost,
//!   return this card to the bottom of the deck and delete 1 of your opponent's
//!   unsuspended Digimon.
//! - [Main] Trash 1 card in your hand. Then, delete 1 of your opponent's level 4
//!   or lower Digimon.
//! - [Security] Delete 1 of your opponent's level 6 or lower Digimon.

use digimon_engine::action::space::ATTACK_START;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};

const ID: &str = "BT20-096";

fn digi(id: &str, name: &str, lv: u8) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(lv);
    c.dp = Some(5000);
    c.colors = vec![CardColor::Purple];
    c
}

#[test]
fn bt20_096_main_trashes_1_and_deletes_opponent_lv4_or_lower() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-096 production YAML")
        .add_card(digi("ANCHOR", "Purple Anchor", 3))
        .add_card(digi("DISCARD", "Discard", 3))
        .add_card(digi("OPP4", "Opp Lv4", 4))
        .add_card(digi("OPP5", "Opp Lv5", 5))
        .add_card(digi("FILL", "Filler", 3))
        .hand(0, &[ID, "DISCARD"])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    r.place_on_field(0, "ANCHOR", Some(0));
    let opp4 = r.place_on_field(1, "OPP4", Some(0));
    r.place_on_field(1, "OPP5", Some(0));

    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid, "use BT20-096");
    r.choose_prompt_card("DISCARD", None).expect("trash 1");
    let view = r.pending_selection_view().expect("delete lv4 or lower");
    assert_eq!(view.valid_action_ids, vec![ATTACK_START + opp4.index as u16]);
    r.execute_action(0, ATTACK_START + opp4.index as u16)
        .expect("delete OPP4");
    r.auto_resolve().expect("finish");

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP5"
    );
}

#[test]
fn bt20_096_trash_main_pays_6_returns_self_to_deck_bottom_and_deletes_unsuspended_opp() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-096 production YAML")
        .add_card(digi("OPP-UNSUSP", "Opp Unsuspended", 6))
        .add_card(digi("OPP-SUSP", "Opp Suspended", 6))
        .add_card(digi("FILL", "Filler", 3))
        .hand(0, &["FILL", "FILL"])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(8)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    r.inject_trash(0, ID);
    let unsusp = r.place_on_field(1, "OPP-UNSUSP", Some(0));
    let susp = r.place_on_field(1, "OPP-SUSP", Some(0));
    r.game.players[1].battle_area[susp.index as usize].is_suspended = true;

    let idx = r.game.players[0]
        .trash
        .iter()
        .position(|c| c.card_id(&r.game.card_data) == ID)
        .expect("BT20-096 in trash");
    assert!(r.game.activate_trash_main(0, idx));

    let view = r.pending_selection_view().expect("delete unsuspended opp");
    assert_eq!(view.valid_action_ids, vec![ATTACK_START + unsusp.index as u16]);
    r.execute_action(0, ATTACK_START + unsusp.index as u16)
        .expect("delete unsuspended");
    r.auto_resolve().expect("finish");

    assert_eq!(r.memory(), 2, "8 - 6 = 2");
    assert_eq!(
        r.game.players[0]
            .deck
            .first()
            .unwrap()
            .card_id(&r.game.card_data),
        ID
    );
    assert_eq!(r.battle_area_size(1), 1);
}

#[test]
fn bt20_096_trash_main_blocked_with_5_cards_in_hand() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-096 production YAML")
        .add_card(digi("FILL", "Filler", 3))
        .hand(0, &["FILL"; 5])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(8)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    r.inject_trash(0, ID);
    assert!(!r.game.activate_trash_main(0, 0));
}

#[test]
fn bt20_096_security_deletes_opponent_lv6_or_lower() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-096 production YAML")
        .add_card(digi("ATK6", "Attacker Lv6", 6))
        .add_card(digi("ATK7", "Attacker Lv7", 7))
        .add_card(digi("FILL", "Filler", 3))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .security(1, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 2;
    r.game.current_phase = GamePhase::Main;

    let atk6 = r.place_on_field(0, "ATK6", Some(1));
    r.place_on_field(0, "ATK7", Some(1));
    let _ = r.attack_player(atk6, 1, false);

    let view = r.pending_selection_view().expect("security delete pick");
    assert_eq!(view.selecting_player, 1);
    assert_eq!(view.valid_action_ids, vec![ATTACK_START + atk6.index as u16]);
    r.execute_action(1, ATTACK_START + atk6.index as u16)
        .expect("delete Lv6");
    r.auto_resolve().expect("finish");
    assert_eq!(r.battle_area_size(0), 1);
}
