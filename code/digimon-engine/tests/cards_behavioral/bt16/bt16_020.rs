//! BT16-020 Gaogamon — behavioral tests.
//!
//! [Digivolve] Lv.3 w/[Night Claw]/[Light Fang] trait: Cost 2.
//! [When Digivolving] Both players draw 1 card from their decks. Then, if your
//!   opponent has 8 or more cards in their hand or this Digimon has 3 or more
//!   digivolution cards, gain 1 memory.
//! Inherited: <Jamming>

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, Keyword};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT16-020";

fn mon(id: &str, level: u8) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![CardColor::Blue];
    c.dp = Some(i32::from(level) * 1000);
    c.play_cost = level as u16;
    c
}

#[test]
fn bt16_020_when_digivolving_draws_both_and_gains_memory_with_opp_8_hand_or_3_sources() {
    // 1. Neither condition met (opp hand < 8 after draw, < 3 sources): both draw 1, no memory.
    let mut r1 = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT16-020 loads")
        .add_card(mon("LV3", 3))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(1, &["FILLER"; 5])
        .memory(3)
        .start();
    r1.skip_mulligan();
    r1.set_first_player(0);
    let g1 = r1.place_stack(0, &["LV3", ID]);
    let p0_before = r1.hand_size(0);
    let p1_before = r1.hand_size(1);
    r1.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(g1));
    r1.game.drain_effect_queue();
    assert_eq!(r1.hand_size(0), p0_before + 1);
    assert_eq!(r1.hand_size(1), p1_before + 1);
    assert_eq!(r1.memory(), 3, "no bonus memory");

    // 2. Opponent starts at 7 hand -> draws to 8 -> gains 1 memory.
    let mut r2 = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("LV3", 3))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(1, &["FILLER"; 7])
        .memory(3)
        .start();
    r2.skip_mulligan();
    r2.set_first_player(0);
    let g2 = r2.place_stack(0, &["LV3", ID]);
    r2.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(g2));
    r2.game.drain_effect_queue();
    assert_eq!(r2.hand_size(1), 8);
    assert_eq!(r2.memory(), 4, "opp reached 8 hand cards -> +1 memory");

    // 3. 3 digivolution cards under Gaogamon -> gains 1 memory even with small opp hand.
    let mut r3 = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("LV2", 2))
        .add_card(mon("LV3", 3))
        .add_card(mon("HOST", 5))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r3.skip_mulligan();
    r3.set_first_player(0);
    let g3 = r3.place_stack(0, &["LV2", "LV3", "LV3", ID]);
    r3.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(g3));
    r3.game.drain_effect_queue();
    assert_eq!(r3.memory(), 4, "3 digivolution cards -> +1 memory");

    // Inherited <Jamming>.
    let host = r3.place_stack(0, &[ID, "HOST"]);
    assert!(r3.game.has_keyword(host, Keyword::Jamming));
}
