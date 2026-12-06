//! Behavioral tests for BT16-020 Gaogamon (official Bandai DB bundle `data/card_bundles/BT16-020.md`).
//!
//! Digivolve: Blue Lv.3 / cost 2; OR Lv.3 w/[Night Claw]/[Light Fang] trait / cost 2.
//! [When Digivolving] Both players draw 1 card from their decks. Then, if your opponent
//! has 8 or more cards in their hand or this Digimon has 3 or more digivolution cards,
//! gain 1 memory.
//! Inherited: <Jamming>

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::build_action_mask;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};
use digimon_engine::permanent::PermanentHandle;

const ID: &str = "BT16-020";

fn try_digivolve(r: &mut DebugRunner, target: PermanentHandle) -> bool {
    let a = encode_digivolve(0, target.index as u16);
    if build_action_mask(&r.game, 0)[a as usize] <= 0.5 {
        return false;
    }
    r.game.decode_action(a, 0);
    true
}

fn runner(hand: &[&str], opp_hand_count: usize, memory: i16) -> DebugRunner {
    let mut blue3 = make_test_card("BLUE3", "BlueMon");
    blue3.level = Some(3);
    blue3.colors = vec![CardColor::Blue];

    let mut red_nc3 = make_test_card("RED_NC3", "NightMon");
    red_nc3.level = Some(3);
    red_nc3.colors = vec![CardColor::Red];
    red_nc3.traits = vec!["Night Claw".into()];

    let mut red_lf3 = make_test_card("RED_LF3", "LightMon");
    red_lf3.level = Some(3);
    red_lf3.colors = vec![CardColor::Red];
    red_lf3.traits = vec!["Light Fang".into()];

    let mut red_plain3 = make_test_card("RED3", "PlainRed");
    red_plain3.level = Some(3);
    red_plain3.colors = vec![CardColor::Red];

    let mut egg = make_test_card("EGG", "Egg");
    egg.level = Some(2);
    egg.card_kind = CardKind::DigiEgg;
    egg.colors = vec![CardColor::Blue];

    let mut lv5 = make_test_card("LV5", "MachGaogamon");
    lv5.level = Some(5);
    lv5.colors = vec![CardColor::Blue];

    let fill = make_test_card("FILL", "Fill");

    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(blue3)
        .add_card(red_nc3)
        .add_card(red_lf3)
        .add_card(red_plain3)
        .add_card(egg)
        .add_card(lv5)
        .add_card(fill)
        .deck(0, &["FILL"; 20])
        .deck(1, &["FILL"; 20])
        .hand(0, hand)
        .hand(1, &vec!["FILL"; opp_hand_count])
        .memory(memory)
        .start();
    r.skip_mulligan();
    r
}

#[test]
fn digivolves_from_blue_or_night_claw_or_light_fang_lv3_for_cost_2() {
    for base in ["BLUE3", "RED_NC3", "RED_LF3"] {
        let mut r = runner(&[ID], 0, 5);
        let h = r.place_on_field(0, base, Some(0));
        assert!(try_digivolve(&mut r, h), "base={base} should be legal");
        assert_eq!(r.game.players[0].battle_area[h.index as usize].top_card().card_id(&r.game.card_data), ID);
        // Paid 2 memory, both drew 1, opponent has 1 card (<8) and stack has 1 source (<3) -> no refund.
        assert_eq!(r.memory(), 3, "base={base}");
    }

    // Plain Red Lv.3 without Night Claw / Light Fang cannot digivolve into BT16-020.
    let mut r = runner(&[ID], 0, 5);
    let h = r.place_on_field(0, "RED3", Some(0));
    assert!(!try_digivolve(&mut r, h), "plain red Lv.3 must not digivolve into BT16-020");
}

#[test]
fn when_digivolving_draws_both_then_gains_memory_if_opp_hand_reaches_8() {
    // Opponent starts with 6 -> draws to 7 (<8), 1 digivolution source (<3) -> no memory gain.
    // Player 0 started with [BT16-020], digivolved (-1), rule digivolution bonus (+1), effect draw (+1) = 2.
    let mut r = runner(&[ID], 6, 5);
    let h = r.place_on_field(0, "BLUE3", Some(0));
    assert!(try_digivolve(&mut r, h));
    assert_eq!(r.hand_size(0), 2);
    assert_eq!(r.hand_size(1), 7);
    assert_eq!(r.memory(), 3);

    // Opponent starts with 7 -> draws to 8 (>=8) BEFORE the "Then, if..." check -> gains 1 memory!
    let mut r = runner(&[ID], 7, 5);
    let h = r.place_on_field(0, "BLUE3", Some(0));
    assert!(try_digivolve(&mut r, h));
    assert_eq!(r.hand_size(0), 2);
    assert_eq!(r.hand_size(1), 8);
    assert_eq!(r.memory(), 4, "opponent reached 8 cards after both drew -> +1 memory");
}

#[test]
fn when_digivolving_gains_memory_with_3_or_more_digivolution_cards() {
    // 2 digivolution cards under BT16-020 (<3) and opp hand = 1 (<8) -> no memory gain.
    let mut r = runner(&[ID], 0, 5);
    let h = r.place_stack(0, &["EGG", "BLUE3"]);
    assert!(try_digivolve(&mut r, h));
    assert_eq!(r.memory(), 3, "only 2 digivolution cards under BT16-020");

    // 3 digivolution cards under BT16-020 (>=3) and opp hand = 1 (<8) -> +1 memory!
    let mut r = runner(&[ID], 0, 5);
    let h = r.place_stack(0, &["EGG", "FILL", "BLUE3"]);
    assert!(try_digivolve(&mut r, h));
    assert_eq!(r.memory(), 4, "3 digivolution cards under BT16-020 -> +1 memory");
}

#[test]
fn inherited_grants_jamming_only_when_under_stack() {
    let mut r = runner(&[], 0, 5);
    let top_only = r.place_on_field(0, ID, Some(0));
    assert!(!r.game.has_keyword(top_only, Keyword::Jamming), "Jamming is inherited only");

    let stacked = r.place_stack(0, &["BLUE3", ID, "LV5"]);
    assert!(r.game.has_keyword(stacked, Keyword::Jamming), "host inherits Jamming from BT16-020");
}
