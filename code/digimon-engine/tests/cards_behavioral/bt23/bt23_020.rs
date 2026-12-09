//! BT23-020 Seadramon — Digimon, Lv.4, Blue/Purple, DP 5000, Cost 5.
//! Traits: Aquatic, Hudie, CS.
//! <Alliance>
//! [All Turns][OPT] When this Digimon suspends, <Draw 1>.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const ID: &str = "BT23-020";

fn filler() -> CardData {
    let mut c = make_test_card("FILL", "Filler");
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.level = Some(3);
    c.dp = Some(2000);
    c
}

#[test]
fn bt23_020_has_alliance_and_draws_once_per_turn_when_this_suspends() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-020 loads")
        .add_card(filler())
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(5)
        .start();

    let seadra = r.place_on_field(0, ID, Some(0));
    let other = r.place_on_field(0, "FILL", Some(0));
    assert!(r.game.has_keyword(seadra, Keyword::Alliance));

    // Suspending another Digimon must not trigger Seadramon's draw.
    let hand0 = r.hand_size(0);
    r.game.suspend(other);
    r.game.drain_effect_queue();
    assert_eq!(r.hand_size(0), hand0, "other Digimon suspending does not draw");

    // Suspending Seadramon draws 1.
    r.game.suspend(seadra);
    r.game.drain_effect_queue();
    assert_eq!(r.hand_size(0), hand0 + 1, "Seadramon suspending draws 1");

    // Second suspend on same turn is blocked by OPT.
    r.game.players[0].battle_area[seadra.index as usize].is_suspended = false;
    r.game.suspend(seadra);
    r.game.drain_effect_queue();
    assert_eq!(r.hand_size(0), hand0 + 1, "OPT blocks second draw on same turn");

    // Opponent's turn: [All Turns] resets and draws 1 again.
    r.end_turn();
    r.game.players[0].battle_area[seadra.index as usize].is_suspended = false;
    r.game.suspend(seadra);
    r.game.drain_effect_queue();
    assert_eq!(r.hand_size(0), hand0 + 2, "[All Turns] fires on opponent's turn");
}
