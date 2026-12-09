//! RB1-013 TeslaJellymon — Digimon, Lv.4, Blue, DP 5000, Cost 5.
//!
//! Printed:
//!   [When Digivolving] If you don't have [Kiyoshiro Higashimitarai], you may
//!   play 1 [Kiyoshiro Higashimitarai] from your hand without paying the cost.
//!   Inherited: [Your Turn] [Once Per Turn] When one of your effects trashes a
//!   card in your hand, gain 1 memory.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "RB1-013";

fn blue_lv3(id: &str) -> CardData {
    let mut c = make_test_card_with_level(id, "Jellymon", 3);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.dp = Some(2000);
    c
}

fn kiyoshiro(id: &str) -> CardData {
    let mut c = make_test_card_with_level(id, "Kiyoshiro Higashimitarai", 0);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Blue];
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("RB1-013 compiles")
        .add_card(blue_lv3("LV3"))
        .add_card(kiyoshiro("KIYO"))
        .deck(0, &["LV3"; 6])
        .deck(1, &["LV3"; 6])
        .memory(10)
}

#[test]
fn rb1_013_wd_plays_kiyoshiro_free_when_none_in_play() {
    let mut r = base().hand(0, &[ID, "KIYO"]).start();
    r.skip_mulligan();
    let host = r.place_on_field(0, "LV3", Some(0));
    let before = r.memory();

    r.game.decode_action(encode_digivolve(0, host.index as u16), 0);
    assert!(r.pending_is_optional());
    r.choose_prompt_card("KIYO", None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(before - r.memory(), 2, "only paid evo cost 2, Tamer free");
    assert_eq!(r.battle_area_size(0), 2, "Kiyoshiro entered play");
}

#[test]
fn rb1_013_wd_does_not_prompt_when_kiyoshiro_already_in_play() {
    let mut r = base().hand(0, &[ID, "KIYO"]).start();
    r.skip_mulligan();
    let host = r.place_on_field(0, "LV3", Some(0));
    r.place_on_field(0, "KIYO", Some(0));

    r.game.decode_action(encode_digivolve(0, host.index as u16), 0);
    assert!(
        r.pending_selection().is_none(),
        "already have Kiyoshiro in play"
    );
    assert_eq!(r.hand_size(0), 2, "drew 1 for digivolve, kept KIYO");
}

#[test]
fn rb1_013_wd_decline_keeps_kiyoshiro_in_hand() {
    let mut r = base().hand(0, &[ID, "KIYO"]).start();
    r.skip_mulligan();
    let host = r.place_on_field(0, "LV3", Some(0));

    r.game.decode_action(encode_digivolve(0, host.index as u16), 0);
    r.decline_prompt().unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(r.hand_size(0), 2);
}
