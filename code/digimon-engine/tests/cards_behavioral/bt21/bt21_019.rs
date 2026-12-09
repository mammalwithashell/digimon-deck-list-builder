//! BT21-019 BetelGammamon — Digimon, Lv.4, Red, Cost 5, DP 6000.
//! Traits: Dragonkin.
//!
//! [Digivolve] [Gammamon]: Cost 2
//! [When Digivolving] If you have 1 or fewer Tamers, you may play 1
//! [Hiro Amanokawa] from your hand without paying the cost.
//! Inherited: [Your Turn] This Digimon gets +2000 DP.

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::selection::SelectionKind;

fn make_gammamon(id: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, "Gammamon");
    c.colors = vec![color];
    c.level = Some(3);
    c
}

fn make_tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c
}

fn make_lv5(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.level = Some(5);
    c.dp = Some(7000);
    c
}

#[test]
fn bt21_019_alt_digivolves_onto_any_color_gammamon_and_plays_hiro_when_1_or_fewer_tamers() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-019")
        .expect("BT21-019 registered")
        .add_card(make_gammamon("PURPLE-GAMMA", CardColor::Purple))
        .add_card(make_tamer("HIRO", "Hiro Amanokawa"))
        .add_card(make_tamer("OTHER", "Other Tamer"))
        .hand(0, &["BT21-019", "HIRO", "OTHER"])
        .deck(0, &["OTHER", "OTHER"])
        .memory(5)
        .start();

    let gamma = r.place_on_field(0, "PURPLE-GAMMA", Some(0));
    r.place_on_field(0, "OTHER", Some(0)); // 1 Tamer -> still <= 1

    let act = encode_digivolve(0, gamma.index as u16);
    assert_eq!(build_action_mask(&r.game, 0)[act as usize], 1.0);
    r.game.decode_action(act, 0);

    r.assert_prompt(SelectionKind::Hand, true, 0);
    let offered: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(offered, vec!["HIRO".to_string()]);

    r.choose_prompt_card("HIRO", None).unwrap();
    let _ = r.auto_resolve();

    assert_eq!(r.memory(), 3, "paid 2 for digivolve, 0 for Hiro");
    assert_eq!(r.battle_area_size(0), 3, "BetelGammamon + OTHER + HIRO");
}

#[test]
fn bt21_019_when_digivolving_blocked_with_2_tamers() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-019")
        .expect("BT21-019 registered")
        .add_card(make_gammamon("RED-GAMMA", CardColor::Red))
        .add_card(make_tamer("HIRO", "Hiro Amanokawa"))
        .hand(0, &["BT21-019", "HIRO"])
        .deck(0, &["HIRO", "HIRO"])
        .memory(5)
        .start();

    let gamma = r.place_on_field(0, "RED-GAMMA", Some(0));
    r.place_on_field(0, "HIRO", Some(0));
    r.place_on_field(0, "HIRO", Some(0)); // 2 Tamers -> fails <= 1

    let act = encode_digivolve(0, gamma.index as u16);
    r.game.decode_action(act, 0);
    assert!(
        r.pending_selection().is_none(),
        "must not prompt when controller already has 2 Tamers"
    );
}

#[test]
fn bt21_019_inherited_grants_2000_dp_on_your_turn_only() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-019")
        .expect("BT21-019 registered")
        .add_card(make_lv5("HOST"))
        .deck(0, &["HOST", "HOST"])
        .deck(1, &["HOST", "HOST"])
        .memory(5)
        .start();

    let host = r.place_stack(0, &["BT21-019", "HOST"]);
    assert_eq!(r.effective_dp(host), Some(9000));
    r.end_turn();
    assert_eq!(r.effective_dp(host), Some(7000));
}
