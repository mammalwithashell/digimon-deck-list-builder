//! EX7-055 Punkmon — Digimon, Lv.4, Purple/Red, Cost 6, DP 6000, Dark Dragon/LIBERATOR.
//!
//! Printed text (data/card_bundles/EX7-055.md):
//!   [Digivolve] Lv.3 w/[Evil] trait: Cost 2
//!   [When Digivolving] If you have 1 or fewer Tamers, you may play 1 [Yuuki]
//!   from your hand without paying the cost.
//!   Inherited Effect:
//!   [Your Turn] This Digimon gets +2000 DP.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::selection::SelectionKind;

fn mon(id: &str, name: &str, color: CardColor, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Purple];
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c
}

#[test]
fn ex7_055_alt_digivolve_from_evil_lv3_costs_two_and_plays_yuuki_free() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX7-055")
        .expect("EX7-055 YAML loads")
        .add_card(mon("IMP", "Impmon", CardColor::Blue, 3, 2000, &["Evil"]))
        .add_card(tamer("YUUKI", "Yuuki"))
        .hand(0, &["EX7-055", "YUUKI"])
        .deck(0, &["IMP"; 5])
        .deck(1, &["IMP"; 5])
        .memory(6)
        .start();
    r.game.enter_main_phase();

    let base = r.place_on_field(0, "IMP", Some(0));
    r.game
        .decode_action(encode_digivolve(0, base.index as u16), 0);
    assert_eq!(r.memory(), 4, "alt digivolve from Lv.3 [Evil] costs 2");

    r.assert_prompt(SelectionKind::Hand, true, 0);
    r.choose_prompt_card("YUUKI", None).unwrap();
    assert!(r.pending_selection().is_none());
    assert_eq!(r.memory(), 4, "Yuuki played without paying cost");
    assert_eq!(r.battle_area_size(0), 2);
}

#[test]
fn ex7_055_when_digivolving_blocked_with_two_tamers_and_inherited_dp_your_turn_only() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX7-055")
        .expect("EX7-055 YAML loads")
        .add_card(mon("LV3", "Lv3", CardColor::Purple, 3, 2000, &["Beast"]))
        .add_card(mon("LV5", "Loudmon", CardColor::Purple, 5, 7000, &["Dark Dragon"]))
        .add_card(tamer("YUUKI", "Yuuki"))
        .hand(0, &["EX7-055", "YUUKI"])
        .deck(0, &["LV3"; 5])
        .deck(1, &["LV3"; 5])
        .memory(6)
        .start();
    r.game.enter_main_phase();

    let base = r.place_on_field(0, "LV3", Some(0));
    r.place_on_field(0, "YUUKI", Some(0));
    r.place_on_field(0, "YUUKI", Some(0));

    r.game
        .decode_action(encode_digivolve(0, base.index as u16), 0);
    assert_eq!(r.memory(), 3, "standard purple Lv.3 digivolve costs 3");
    assert!(r.pending_selection().is_none(), "2 Tamers blocks Yuuki play");

    // Inherited +2000 DP on your turn only.
    let stack = r.place_stack(0, &["EX7-055", "LV5"]);
    r.game.tick_declarative_effects();
    assert_eq!(r.effective_dp(stack), Some(9000));
    r.end_turn(); // P0 -> P1
    r.game.tick_declarative_effects();
    assert_eq!(r.effective_dp(stack), Some(7000));
}
