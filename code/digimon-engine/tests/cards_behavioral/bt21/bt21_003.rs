//! BT21-003 Yokomon — Digi-Egg, Lv.2, Blue, Cost 0.
//! Traits: Bulb, WG.
//!
//! Inherited Effect:
//! [Your Turn] [Once Per Turn] When any of your [WG] trait Digimon are played,
//! <Draw 1>.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::CardColor;

fn make_wg_digimon(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.colors = vec![CardColor::Blue];
    c.level = Some(3);
    c.play_cost = 2;
    c.traits = vec!["WG".to_string()];
    c
}

fn make_plain_digimon(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.colors = vec![CardColor::Blue];
    c.level = Some(3);
    c.play_cost = 2;
    c
}

#[test]
fn bt21_003_inherited_draws_1_on_own_wg_play_and_enforces_opt() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-003")
        .expect("BT21-003 registered")
        .add_card(make_wg_digimon("WG-1"))
        .add_card(make_plain_digimon("CARRIER"))
        .add_card(make_plain_digimon("FILLER"))
        .hand(0, &["WG-1", "WG-1"])
        .deck(0, &["FILLER", "FILLER", "FILLER"])
        .deck(1, &["FILLER"])
        .memory(10)
        .start();

    let _carrier = r.place_stack(0, &["BT21-003", "CARRIER"]);

    // First [WG] play: -1 from playing, +1 from Yokomon draw = net 0.
    let before = r.hand_size(0);
    r.play(0, 0).expect("play first WG");
    let _ = r.auto_resolve();
    assert_eq!(r.hand_size(0), before, "drew 1 after playing first [WG] Digimon");

    // Second [WG] play same turn: OPT prevents second draw (-1 net).
    let before2 = r.hand_size(0);
    r.play(0, 0).expect("play second WG");
    let _ = r.auto_resolve();
    assert_eq!(r.hand_size(0), before2 - 1, "OPT prevents second draw same turn");
}

#[test]
fn bt21_003_inherited_ignores_non_wg_and_opponent_turn_plays() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-003")
        .expect("BT21-003 registered")
        .add_card(make_wg_digimon("WG-1"))
        .add_card(make_plain_digimon("PLAIN"))
        .add_card(make_plain_digimon("FILLER"))
        .hand(0, &["PLAIN"])
        .hand(1, &["WG-1"])
        .deck(0, &["FILLER", "FILLER"])
        .deck(1, &["FILLER", "FILLER"])
        .memory(10)
        .start();

    let _carrier = r.place_stack(0, &["BT21-003", "PLAIN"]);

    // Non-WG play on own turn: no draw.
    let before = r.hand_size(0);
    r.play(0, 0).expect("play non-WG");
    let _ = r.auto_resolve();
    assert_eq!(r.hand_size(0), before - 1, "non-[WG] play must not draw");

    // Opponent plays a [WG] Digimon on opponent's turn: must not draw for P0.
    r.end_turn();
    let p0_hand = r.hand_size(0);
    r.play(1, 0).expect("opponent plays WG");
    let _ = r.auto_resolve();
    assert_eq!(r.hand_size(0), p0_hand, "opponent's play on opponent's turn must not draw");
}
