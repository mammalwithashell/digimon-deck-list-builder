//! ST22-13 GrandGalemon — Digimon, Lv.5, Green, DP 7000, Cost 7.
//!
//! Printed text (official Bandai DB — data/card_bundles/ST22-13.md):
//!   ＜Fortitude＞ ＜Vortex＞
//!   [On Play] [When Digivolving] [When Attacking] You may suspend 1 Digimon.
//!   Then, this Digimon gets +3000 DP for the turn.
//!   Inherited Effect:
//!   [When Attacking] [Once Per Turn] If your opponent has no unsuspended
//!   Digimon, this Digimon with the [Vortex Warriors] trait may unsuspend.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword};
use digimon_engine::selection::TriggerSource;

fn digimon(id: &str, traits: &[&str], dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.level = Some(6);
    c.play_cost = 10;
    c.dp = Some(dp);
    c.traits = traits.iter().map(|t| (*t).to_string()).collect();
    c
}

#[test]
fn st22_13_has_fortitude_and_vortex_and_grants_3000_dp_even_if_suspend_declined() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST22-13")
        .expect("ST22-13 YAML compiles")
        .add_card(digimon("OPP", &["Dragon"], 6000))
        .add_card(digimon("PAD", &["Dragon"], 2000))
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let gg = r.place_on_field(0, "ST22-13", Some(0));
    let opp = r.place_on_field(1, "OPP", Some(0));
    assert!(r.game.has_keyword(gg, Keyword::Fortitude));
    assert!(r.game.has_keyword(gg, Keyword::Vortex));

    // On Play: decline optional suspend -> still gains +3000 DP.
    r.fire_on_play(0, gg.index as usize);
    r.decline_prompt().expect("decline suspending a Digimon");
    assert!(!r.game.players[1].battle_area[opp.index as usize].is_suspended);
    assert_eq!(r.effective_dp(gg), Some(10000));
}

#[test]
fn st22_13_inherited_unsuspends_vortex_warriors_when_opp_has_no_unsuspended_digimon() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST22-13")
        .expect("ST22-13 YAML compiles")
        .add_card(digimon("ZEPHAGA", &["Vortex Warriors"], 12000))
        .add_card(digimon("OPP", &["Dragon"], 6000))
        .add_card(digimon("PAD", &["Dragon"], 2000))
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let zephaga = r.place_field_stack(0, &["ST22-13", "ZEPHAGA"], true, 0);
    // Opponent only has a suspended Digimon.
    r.place_field_stack(1, &["OPP"], true, 0);

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(zephaga));
    r.game.drain_effect_queue();

    r.accept_optional_trigger()
        .expect("accept ST22-13 inherited unsuspend");
    assert!(!r.game.players[0].battle_area[zephaga.index as usize].is_suspended);
}
