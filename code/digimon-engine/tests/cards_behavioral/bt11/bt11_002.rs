//! BT11-002 Wanyamon — Digi-Egg, Lv.2, Blue.
//! Inherited: [When Attacking][Once Per Turn] If you have a blue Tamer in play, <Draw 1>.

use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

fn blue_tamer() -> digimon_engine::card_data::CardData {
    let mut c = make_test_card("BLUE-TAMER", "Blue Tamer");
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Blue];
    c.level = None;
    c.dp = None;
    c
}

fn red_tamer() -> digimon_engine::card_data::CardData {
    let mut c = make_test_card("RED-TAMER", "Red Tamer");
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Red];
    c.level = None;
    c.dp = None;
    c
}

fn runner() -> DebugRunner {
    DebugRunner::builder()
        .dsl_card("BT11-002")
        .expect("BT11-002 YAML loads")
        .add_card(make_test_card_with_level("LV3", "Rookie", 3))
        .add_card(blue_tamer())
        .add_card(red_tamer())
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .start()
}

#[test]
fn bt11_002_inherited_draws_once_per_turn_with_blue_tamer() {
    let mut r = runner();
    r.place_on_field(0, "BLUE-TAMER", Some(0));
    let attacker = r.place_stack(0, &["BT11-002", "LV3"]);
    let before = r.hand_size(0);

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(attacker));
    r.game.drain_effect_queue();
    assert_eq!(r.hand_size(0), before + 1, "draws 1 with a blue Tamer in play");

    // Second attack same turn: Once Per Turn lockout prevents another draw.
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(attacker));
    r.game.drain_effect_queue();
    assert_eq!(r.hand_size(0), before + 1, "OPT prevents second draw on same turn");
}

#[test]
fn bt11_002_inherited_does_not_draw_without_blue_tamer() {
    let mut r = runner();
    r.place_on_field(0, "RED-TAMER", Some(0));
    let attacker = r.place_stack(0, &["BT11-002", "LV3"]);
    let before = r.hand_size(0);

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(attacker));
    r.game.drain_effect_queue();
    assert_eq!(r.hand_size(0), before, "non-blue Tamer does not trigger draw");
}
