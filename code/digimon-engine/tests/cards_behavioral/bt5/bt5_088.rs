//! BT5-088 Sora Takenouchi & Joe Kido — Tamer, Blue, Cost 4.
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, EffectTiming};
use digimon_engine::selection::TriggerSource;

#[test]
fn bt5_088_start_of_turn_gains_2_memory_when_opponent_has_sourceless_digimon() {
    let mut opp = make_test_card_with_level("OPP", "OppMon", 4);
    opp.dp = Some(4000);
    opp.colors = vec![CardColor::Red];

    let mut r = DebugRunner::builder()
        .dsl_card("BT5-088")
        .expect("BT5-088 in DSL pack")
        .add_card(opp)
        .memory(0)
        .start();
    r.skip_mulligan();
    let tamer = r.place_on_field(0, "BT5-088", Some(0));
    r.place_on_field(1, "OPP", Some(0));

    r.game.enqueue_triggered(EffectTiming::StartOfYourTurn, TriggerSource::Permanent(tamer));
    r.game.drain_effect_queue();
    assert_eq!(
        r.game.memory, 2,
        "BT5-088 must gain 2 memory at Start of Your Turn when opponent has a sourceless Digimon"
    );
}
