//! P-008 WereGarurumon behavioral tests (synthetic boards only).
//! - [When Attacking] [Once Per Turn] If [Garurumon] is in this Digimon's
//!   digivolution cards, unsuspend this Digimon. (Exact name only per Q&A.)
//! - Inherited: [Your Turn] While you have 8 or more cards in your hand, this
//!   Digimon gains <Security A. +1>.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const ID: &str = "P-008";

fn mon(id: &str, name: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.colors = vec![CardColor::Blue];
    c
}

fn base(hand: &[&str]) -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("P-008 loads")
        .add_card(mon("GARU", "Garurumon", 4, 4000))
        .add_card(mon("GARU-X", "Garurumon (X Antibody)", 4, 5000))
        .add_card(mon("METAL", "MetalGarurumon", 6, 11000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, hand)
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r
}

#[test]
fn p_008_when_attacking_unsuspends_with_exact_garurumon_source_and_respects_opt() {
    let mut r = base(&[]);
    let h = r.place_stack(0, &["GARU", ID]);
    r.game.players[0].battle_area[h.index as usize].is_suspended = true;

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(h));
    r.game.drain_effect_queue();
    assert!(
        !r.game.players[0].battle_area[h.index as usize].is_suspended,
        "P-008 must unsuspend when [Garurumon] is a digivolution card"
    );

    // Second attack same turn: OPT must block a second unsuspend.
    r.game.players[0].battle_area[h.index as usize].is_suspended = true;
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(h));
    r.game.drain_effect_queue();
    assert!(
        r.game.players[0].battle_area[h.index as usize].is_suspended,
        "OPT must prevent a second unsuspend in the same turn"
    );
}

#[test]
fn p_008_when_attacking_does_not_trigger_with_garurumon_x_antibody() {
    let mut r = base(&[]);
    let h = r.place_stack(0, &["GARU-X", ID]);
    r.game.players[0].battle_area[h.index as usize].is_suspended = true;

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(h));
    r.game.drain_effect_queue();
    assert!(
        r.game.players[0].battle_area[h.index as usize].is_suspended,
        "Official Q&A: [Garurumon (X Antibody)] does not satisfy exact [Garurumon] check"
    );
}

#[test]
fn p_008_inherited_grants_security_attack_plus_1_at_8_plus_hand_on_your_turn() {
    let mut r = base(&["FILLER"; 8]);
    let h = r.place_stack(0, &[ID, "METAL"]);
    r.game.tick_declarative_effects();
    assert_eq!(
        r.game.effective_security_strike(h),
        2,
        "8 cards in hand on your turn must grant <Security A. +1> (base 1 + 1 = 2)"
    );

    let mut r7 = base(&["FILLER"; 7]);
    let h7 = r7.place_stack(0, &[ID, "METAL"]);
    r7.game.tick_declarative_effects();
    assert_eq!(
        r7.game.effective_security_strike(h7),
        1,
        "7 cards in hand must not grant <Security A. +1>"
    );
}
