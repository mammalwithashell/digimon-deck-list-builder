//! BT14-038 Etemon — Lv.5 Yellow Digimon, Cost 7, DP 7000.
//!
//! Printed:
//! - [Digivolve] Lv.4 w/[Sukamon] in name: Cost 3
//! - [Security] If you have 3 or more cards with [Sukamon] in their names in
//!   your trash, you may play 1 level 6 Digimon card with [Etemon] in its name
//!   from your hand without paying the cost.
//! - [On Deletion] Place this card at the bottom of your security stack.
//! - Inherited: [On Deletion] Place 1 [Etemon] from your trash at the bottom of
//!   your security stack.

use digimon_engine::action::space::{encode_digivolve, PASS};
use digimon_engine::build_action_mask;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT14-038";

fn mon(id: &str, name: &str, level: u8, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = 6;
    c
}

#[test]
fn bt14_038_alt_digivolves_over_black_lv4_sukamon_for_cost_3() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT14-038 loads")
        .add_card(mon("SUKA", "Sukamon", 4, CardColor::Black, 4000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let suka = r.place_on_field(0, "SUKA", Some(0));
    let act = encode_digivolve(0, suka.index as u16);
    assert!(build_action_mask(&r.game, 0)[act as usize] > 0.5);
    r.game.decode_action(act, 0);
    assert_eq!(r.memory(), 2, "alt-digivolve costs 3 (5 -> 2)");
}

#[test]
fn bt14_038_security_plays_lv6_etemon_from_hand_when_3_sukamon_in_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT14-038 loads")
        .add_card(mon("SUKA", "Sukamon", 4, CardColor::Yellow, 3000))
        .add_card(mon("MET-ETE", "MetalEtemon", 6, CardColor::Yellow, 11000))
        .add_card(mon("ATK", "Attacker", 6, CardColor::Red, 12000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(1, &[ID])
        .hand(1, &["MET-ETE"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    for _ in 0..3 {
        r.inject_trash(1, "SUKA");
    }
    let atk = r.place_on_field(0, "ATK", Some(0));
    r.attack_player(atk, 1, false);

    let v = r
        .pending_selection_view()
        .expect("security effect offers MetalEtemon from hand");
    assert_eq!(v.selecting_player, 1);
    assert!(v.is_optional);
    let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(1, pick).unwrap();
    let _ = r.auto_resolve();

    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "MET-ETE"));
}

#[test]
fn bt14_038_on_deletion_places_self_at_bottom_of_security() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT14-038 loads")
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(0, &["FILLER"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let ete = r.place_on_field(0, ID, Some(0));
    r.game.delete_permanent_with_effects(ete);
    r.game.drain_effect_queue();
    let _ = r.auto_resolve();

    assert_eq!(r.security_count(0), 2, "Etemon placed at bottom of security");
    assert_eq!(
        r.game.players[0].security[0].card_id(&r.game.card_data),
        ID,
        "bottom of security (index 0) is BT14-038"
    );
}

#[test]
fn bt14_038_inherited_on_deletion_places_etemon_from_trash_at_bottom_of_security() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT14-038 loads")
        .add_card(mon("HOST", "MetalEtemon", 6, CardColor::Yellow, 11000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(0, &["FILLER"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let host = r.place_stack(0, &[ID, "HOST"]);
    r.game.delete_permanent_with_effects(host);
    r.game.drain_effect_queue();
    let v = r
        .pending_selection_view()
        .expect("inherited [On Deletion] prompts to place 1 [Etemon] from trash");
    assert!(!v.is_optional);
    r.execute_action(0, v.valid_action_ids[0]).unwrap();

    assert_eq!(r.security_count(0), 2);
    assert_eq!(r.game.players[0].security[0].card_id(&r.game.card_data), ID);
}
