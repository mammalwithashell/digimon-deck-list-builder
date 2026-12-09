//! ST8-06 Coredramon — Digimon, Lv.4, Blue, DP 5000, Cost 6.
//!
//! Printed:
//!   [Security] At the end of the battle, play this card without paying the cost.
//!   [On Play] <Draw 2>.

use digimon_engine::action::space::PLAY_HAND_START;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "ST8-06";

fn digimon(id: &str, name: &str, dp: i32) -> CardData {
    let mut c = make_test_card_with_level(id, name, 5);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Red];
    c.dp = Some(dp);
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST8-06 compiles")
        .add_card(digimon("ATK", "Attacker", 8000))
        .add_card(digimon("FILL", "Filler", 2000))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
}

#[test]
fn st8_06_on_play_draws_2() {
    let mut r = base().hand(0, &[ID]).start();
    r.skip_mulligan();
    let deck_before = r.deck_size(0);

    r.game.decode_action(PLAY_HAND_START, 0);
    r.auto_resolve().unwrap();

    assert_eq!(r.deck_size(0), deck_before - 2);
    assert_eq!(r.hand_size(0), 2);
}

#[test]
fn st8_06_security_plays_self_free_after_battle_and_triggers_on_play_draw_2() {
    let mut r = base().security(1, &[ID]).start();
    r.skip_mulligan();
    let atk = r.place_on_field(0, "ATK", Some(0));
    let deck_before = r.deck_size(1);

    r.attack_player(atk, 1, false);
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1, "Coredramon entered play after security battle");
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        ID
    );
    assert_eq!(r.deck_size(1), deck_before - 2, "On Play <Draw 2> fired");
    assert_eq!(r.hand_size(1), 2);
}
