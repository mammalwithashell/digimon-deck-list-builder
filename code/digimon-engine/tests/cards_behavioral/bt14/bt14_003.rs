//! BT14-003 Tokomon — Lv.2 Yellow Digi-Egg.
//!
//! Printed:
//! - Inherited: [Your Turn] [Once Per Turn] When a card is added to your
//!   security stack, <Draw 1>.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::effect::{CardEffect, Effect};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT14-003";

struct RecoverOne;
impl CardEffect for RecoverOne {
    fn effects(&self, card: digimon_engine::card_source::CardHandle) -> Vec<Effect> {
        vec![Effect::on_play(card)
            .name("recover 1")
            .process(|ctx| {
                ctx.recover_from_deck(ctx.player, 1);
            })
            .build()]
    }
}

fn mon(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(3);
    c.colors = vec![CardColor::Yellow];
    c.dp = Some(2000);
    c.play_cost = 3;
    c
}

#[test]
fn bt14_003_inherited_draws_1_opt_when_card_added_to_your_security_on_your_turn() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT14-003 loads")
        .add_card(mon("HOST", "Patamon"))
        .add_card(mon("REC", "Angemon"))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.register_effect("REC", std::sync::Arc::new(RecoverOne));

    let _host = r.place_stack(0, &[ID, "HOST"]);
    let rec = r.place_on_field(0, "REC", Some(0));

    let hand_before = r.hand_size(0);
    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(rec));
    r.game.drain_effect_queue();
    assert_eq!(
        r.hand_size(0),
        hand_before + 1,
        "first security addition on your turn draws 1"
    );

    // OPT: second security addition same turn does NOT draw again.
    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(rec));
    r.game.drain_effect_queue();
    assert_eq!(
        r.hand_size(0),
        hand_before + 1,
        "OPT blocks second draw on the same turn"
    );
}

#[test]
fn bt14_003_inherited_does_not_fire_on_opponents_turn() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT14-003 loads")
        .add_card(mon("HOST", "Patamon"))
        .add_card(mon("REC", "Angemon"))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.register_effect("REC", std::sync::Arc::new(RecoverOne));

    let _host = r.place_stack(0, &[ID, "HOST"]);
    let rec = r.place_on_field(0, "REC", Some(0));
    r.pass_turn(); // Now P1's turn.

    let hand_before = r.hand_size(0);
    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(rec));
    r.game.drain_effect_queue();
    assert_eq!(
        r.hand_size(0),
        hand_before,
        "must not fire on opponent's turn"
    );
}
