//! BT21-034 Kiwimon — Digimon, Lv.4, Blue, Cost 4, DP 4000.
//! Traits: Ancient Bird, WG.
//!
//! [Digivolve] Lv.3 w/[WG] trait: Cost 2
//! [All Turns] When this Digimon suspends, <Draw 1>.
//! Inherited: <Jamming>

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, Keyword};

fn make_wg_lv3(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.colors = vec![CardColor::Green];
    c.level = Some(3);
    c.traits = vec!["WG".to_string()];
    c
}

fn make_plain(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.level = Some(5);
    c
}

#[test]
fn bt21_034_alt_digivolves_onto_any_color_lv3_wg_for_cost_2() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-034")
        .expect("BT21-034 registered")
        .add_card(make_wg_lv3("GREEN-WG-LV3"))
        .add_card(make_plain("FILLER"))
        .hand(0, &["BT21-034"])
        .deck(0, &["FILLER", "FILLER"])
        .memory(5)
        .start();

    let base = r.place_on_field(0, "GREEN-WG-LV3", Some(0));
    let act = encode_digivolve(0, base.index as u16);
    assert_eq!(build_action_mask(&r.game, 0)[act as usize], 1.0);
    r.game.decode_action(act, 0);
    assert_eq!(r.memory(), 3, "alt digivolve costs 2");
}

#[test]
fn bt21_034_draws_1_on_self_suspend_all_turns_without_opt_and_ignores_other_suspends() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-034")
        .expect("BT21-034 registered")
        .add_card(make_plain("OTHER"))
        .deck(0, &["OTHER", "OTHER", "OTHER", "OTHER"])
        .deck(1, &["OTHER", "OTHER"])
        .memory(5)
        .start();

    let kiwi = r.place_on_field(0, "BT21-034", Some(0));
    let other = r.place_on_field(0, "OTHER", Some(0));

    // Suspending another permanent must not draw.
    let before = r.hand_size(0);
    r.game.suspend(other);
    r.game.drain_effect_queue();
    assert_eq!(r.hand_size(0), before, "suspending another permanent does not trigger Kiwimon");

    // Suspending Kiwimon twice on same turn draws twice (no OPT printed).
    r.game.suspend(kiwi);
    r.game.drain_effect_queue();
    assert_eq!(r.hand_size(0), before + 1);

    r.game.unsuspend(kiwi);
    r.game.suspend(kiwi);
    r.game.drain_effect_queue();
    assert_eq!(r.hand_size(0), before + 2, "no OPT: triggers again on second suspend");

    // Opponent's turn: [All Turns] still draws on self suspend.
    r.game.unsuspend(kiwi);
    r.end_turn();
    let before_opp = r.hand_size(0);
    r.game.suspend(kiwi);
    r.game.drain_effect_queue();
    assert_eq!(r.hand_size(0), before_opp + 1, "[All Turns] triggers on opponent's turn");
}

#[test]
fn bt21_034_inherited_grants_jamming() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-034")
        .expect("BT21-034 registered")
        .add_card(make_plain("HOST"))
        .memory(5)
        .start();

    let host = r.place_stack(0, &["BT21-034", "HOST"]);
    assert!(r.game.has_keyword(host, Keyword::Jamming));
}
