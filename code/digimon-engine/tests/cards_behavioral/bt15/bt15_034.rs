//! BT15-034 Salamon — Digimon, Lv.3, Yellow, DP 1000, Cost 3.
//! [Start of Your Main Phase] If you have 3 or more security cards, you may add
//! the top card of your security stack to the hand. If you have 2 or fewer, you
//! may place 1 yellow Digimon card with the [Vaccine] trait from your hand at
//! the top or bottom of your security stack.
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, EffectTiming};
use digimon_engine::selection::TriggerSource;

fn filler(id: &str) -> CardData {
    let mut c = make_test_card_with_level(id, id, 3);
    c.colors = vec![CardColor::Yellow];
    c.dp = Some(2000);
    c
}

#[test]
fn bt15_034_start_of_main_adds_top_security_to_hand_when_three_or_more() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT15-034")
        .expect("BT15-034 in DSL pack")
        .add_card(filler("SEC"))
        .add_card(filler("DECK"))
        .security(0, &["SEC", "SEC", "SEC"])
        .deck(0, &["DECK", "DECK"])
        .memory(0)
        .start();
    r.skip_mulligan();
    let sal = r.place_on_field(0, "BT15-034", Some(0));
    let hand_before = r.game.players[0].hand.len();
    r.game
        .enqueue_triggered(EffectTiming::StartOfYourMainPhase, TriggerSource::Permanent(sal));
    r.game.drain_effect_queue();
    let pending = r
        .pending_selection()
        .expect("Start of Your Main Phase must offer adding top security to hand");
    let accept = pending.valid_action_ids[0];
    r.game.decode_action(accept, 0);
    r.game.drain_effect_queue();
    assert_eq!(
        r.game.players[0].security.len(),
        2,
        "top security card must be added to hand"
    );
    assert_eq!(
        r.game.players[0].hand.len(),
        hand_before + 1,
        "hand must gain the top security card"
    );
}
