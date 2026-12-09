//! EX3-001 Bebydomon — Digi-Egg, Lv.2, Blue.
//! Traits: Baby Dragon. Form: In-Training.
//!
//! Printed text (official Bandai DB):
//!   Inherited Effect:
//!   [All Turns][Once Per Turn] When this Digimon with [Dramon] or [Examon] in
//!     its name becomes unsuspended, this Digimon gets +1000 DP for the turn.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};

const ID: &str = "EX3-001";

fn named_digi(id: &str, name: &str, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(5);
    c.dp = Some(dp);
    c.colors = vec![CardColor::Blue];
    c
}

#[test]
fn ex3_001_inherited_grants_1000_dp_once_per_turn_when_dramon_or_examon_unsuspends() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX3-001 YAML loads")
        .add_card(named_digi("DRAMON", "Coredramon", 6000))
        .add_card(named_digi("EXAMON", "Examon", 15000))
        .add_card(named_digi("OTHER", "Gabumon", 4000))
        .deck(0, &["OTHER"; 8])
        .deck(1, &["OTHER"; 8])
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let dramon = r.place_field_stack(0, &[ID, "DRAMON"], true, 0);
    let examon = r.place_field_stack(0, &[ID, "EXAMON"], true, 0);
    let other = r.place_field_stack(0, &[ID, "OTHER"], true, 0);

    r.game.unsuspend(dramon);
    r.game.drain_effect_queue();
    assert_eq!(r.effective_dp(dramon), Some(7000), "Dramon gets +1000 DP");

    // Once Per Turn: suspending and unsuspending again in the same turn does not stack.
    r.game.players[0].battle_area[dramon.index as usize].is_suspended = true;
    r.game.unsuspend(dramon);
    r.game.drain_effect_queue();
    assert_eq!(r.effective_dp(dramon), Some(7000), "OPT prevents second +1000 DP");

    r.game.unsuspend(examon);
    r.game.drain_effect_queue();
    assert_eq!(r.effective_dp(examon), Some(16000), "Examon gets +1000 DP");

    r.game.unsuspend(other);
    r.game.drain_effect_queue();
    assert_eq!(r.effective_dp(other), Some(4000), "non-Dramon/Examon gets no boost");

    // Expires at end of turn.
    r.end_turn();
    assert_eq!(r.effective_dp(dramon), Some(6000));
    assert_eq!(r.effective_dp(examon), Some(15000));
}
