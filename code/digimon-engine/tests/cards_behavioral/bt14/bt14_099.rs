//! BT14-099 Dark Wings Delusion — Purple Option, Cost 1.
//!
//! Printed:
//! - [Main] Trash the top 3 cards of your deck. Then, 1 of your Digimon with
//!   [Devimon] in its name gains <Security A. +1> for the turn.
//! - [Security] Activate this card's [Main] effect.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT14-099";

fn mon(id: &str, name: &str, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(4);
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = 4;
    c
}

#[test]
fn bt14_099_main_mills_3_and_grants_security_attack_plus_1_to_devimon_for_turn() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT14-099 loads")
        .add_card(mon("DEVI", "NeoDevimon", CardColor::Purple, 7000))
        .add_card(mon("OTHER", "Impmon", CardColor::Purple, 2000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .hand(0, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let devi = r.place_on_field(0, "DEVI", Some(0));
    let other = r.place_on_field(0, "OTHER", Some(0));
    let deck_before = r.deck_size(0);

    r.game.decode_action(0, 0);
    let v = r
        .pending_selection_view()
        .expect("must prompt to pick a [Devimon]-name Digimon");
    assert_eq!(v.valid_action_ids.len(), 1, "only NeoDevimon qualifies");
    assert!(!v.is_optional);
    r.execute_action(0, v.valid_action_ids[0]).unwrap();

    assert_eq!(r.memory(), 4, "costs 1 memory");
    assert_eq!(r.deck_size(0), deck_before - 3, "trashes top 3 cards");
    assert_eq!(r.game.effective_security_strike(devi), 2);
    assert_eq!(r.game.effective_security_strike(other), 1);

    // Modifier expires at end of turn.
    r.pass_turn();
    assert_eq!(r.game.effective_security_strike(devi), 1);
}

#[test]
fn bt14_099_security_activates_main_effect() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT14-099 loads")
        .add_card(mon("DEVI", "Devimon", CardColor::Purple, 5000))
        .add_card(mon("ATK", "Attacker", CardColor::Red, 6000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .security(1, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let atk = r.place_on_field(0, "ATK", Some(0));
    let devi = r.place_on_field(1, "DEVI", Some(0));
    let p1_deck_before = r.deck_size(1);

    r.attack_player(atk, 1, false);
    r.auto_resolve().unwrap();

    assert_eq!(r.security_count(1), 0);
    assert_eq!(r.deck_size(1), p1_deck_before - 3, "P1 mills top 3");
    assert_eq!(r.game.effective_security_strike(devi), 2);
}
