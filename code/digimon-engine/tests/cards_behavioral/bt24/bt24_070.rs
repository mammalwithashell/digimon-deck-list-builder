//! BT24-070 Growlmon — Digimon, Lv.4, Purple, DP 5000, Cost 5.
//! Traits: Dark Dragon. Form: Champion. Attribute: Virus.
//!
//! Printed text (data/card_bundles/BT24-070.md):
//!   [On Play] [When Digivolving] If you have 4 or fewer cards in your hand, you
//!     may play 1 purple Tamer card with a play cost of 4 or less from your
//!     trash without paying the cost.
//!   Inherited: [When Attacking] [Once Per Turn] Delete 1 of your opponent's
//!     level 3 Digimon.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::space::encode_attack;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "BT24-070";

fn digimon(id: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card_with_level(id, id, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = level as u16;
    c
}

fn tamer(id: &str, color: CardColor, cost: u16) -> CardData {
    let mut c = make_test_card_with_level(id, id, 0);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.colors = vec![color];
    c.play_cost = cost;
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT24-070 compiles")
        .add_card(tamer("P-TAMER-4", CardColor::Purple, 4))
        .add_card(tamer("P-TAMER-5", CardColor::Purple, 5))
        .add_card(tamer("R-TAMER-3", CardColor::Red, 3))
        .add_card(digimon("HOST-LV5", CardColor::Purple, 5, 7000))
        .add_card(digimon("OPP-LV3", CardColor::Red, 3, 2000))
        .add_card(digimon("OPP-LV4", CardColor::Red, 4, 5000))
        .add_card(digimon("FILLER", CardColor::Purple, 3, 2000))
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
}

#[test]
fn bt24_070_on_play_with_4_or_fewer_hand_plays_purple_cost4_tamer_from_trash() {
    let mut r = base().hand(0, &["FILLER"; 4]).memory(2).start();
    r.inject_trash(0, "P-TAMER-4");
    r.inject_trash(0, "P-TAMER-5");
    r.inject_trash(0, "R-TAMER-3");
    let growl = r.place_on_field(0, CARD_ID, Some(0));

    r.fire_on_play(0, growl.index as usize);
    let candidates: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(candidates, vec!["P-TAMER-4".to_string()]);
    r.choose_prompt_card("P-TAMER-4", None).unwrap();
    let _ = r.auto_resolve();

    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "P-TAMER-4"));
    assert_eq!(r.memory(), 2, "played without paying the cost");
}

#[test]
fn bt24_070_on_play_does_not_trigger_with_5_cards_in_hand() {
    let mut r = base().hand(0, &["FILLER"; 5]).memory(2).start();
    r.inject_trash(0, "P-TAMER-4");
    let growl = r.place_on_field(0, CARD_ID, Some(0));

    r.fire_on_play(0, growl.index as usize);
    assert!(
        r.pending_selection().is_none(),
        "5 cards in hand violates 4-or-fewer condition"
    );
}

#[test]
fn bt24_070_inherited_when_attacking_deletes_opponent_level_3() {
    let mut r = base().memory(5).start();
    let stack = r.place_stack(0, &[CARD_ID, "HOST-LV5"]);
    let lv3 = r.place_on_field(1, "OPP-LV3", Some(0));
    r.place_on_field(1, "OPP-LV4", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(stack));
    r.game.drain_effect_queue();

    r.execute_action(0, encode_attack(0, lv3.index as u16))
        .unwrap();
    let _ = r.auto_resolve();
    assert_eq!(r.battle_area_size(1), 1);
}
