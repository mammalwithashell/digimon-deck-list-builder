//! BT8-088 Davis Motomiya & Ken Ichijoji — Tamer, Blue/Green, Cost 4.
//!
//! Printed text (official Bandai DB — data/card_bundles/BT8-088.md):
//!   [Start of Your Main Phase] If you have a blue Digimon in play, gain 1
//!   memory. If you have a green Digimon in play, gain 1 memory.
//!   [Your Turn] When one of your Digimon digivolves into a Digimon with 2 or
//!   more colors, you may suspend this Tamer to unsuspend that Digimon.
//!   [Security] Play this card without paying its memory cost.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, PlaySource};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "BT8-088";

const DUAL_LV4_YAML: &str = r#"
card: T-DUAL4
name: Dual Four
kind: digimon
level: 4
color: [blue, green]
cost: 5
dp: 5000
traits: []
alt_paths:
  - kind: digivolve
    from: { level_eq: 3, color_is: blue }
    cost: 2
effects: []
"#;

const MONO_LV4_YAML: &str = r#"
card: T-MONO4
name: Mono Four
kind: digimon
level: 4
color: [blue]
cost: 5
dp: 5000
traits: []
alt_paths:
  - kind: digivolve
    from: { level_eq: 3, color_is: blue }
    cost: 2
effects: []
"#;

fn make_digimon(id: &str, colors: Vec<CardColor>, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = colors;
    c.level = Some(level);
    c.play_cost = 3;
    c.dp = Some(dp);
    c
}

fn setup() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT8-088 YAML compiles")
        .from_dsl_yaml(DUAL_LV4_YAML)
        .expect("T-DUAL4 compiles")
        .from_dsl_yaml(MONO_LV4_YAML)
        .expect("T-MONO4 compiles")
        .add_card(make_digimon("BLU3", vec![CardColor::Blue], 3, 2000))
        .add_card(make_digimon("GRN3", vec![CardColor::Green], 3, 2000))
        .add_card(make_digimon(
            "BG3",
            vec![CardColor::Blue, CardColor::Green],
            3,
            3000,
        ))
        .add_card(make_digimon("ATK", vec![CardColor::Red], 4, 6000))
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 8])
        .deck(1, &["PAD"; 8])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);
    r
}

fn fire_start_of_main(r: &mut DebugRunner, tamer: digimon_engine::permanent::PermanentHandle) {
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(tamer),
    );
    r.game.drain_effect_queue();
}

#[test]
fn bt8_088_start_of_main_phase_gains_memory_for_blue_green_and_dual_digimon() {
    // Only the Tamer itself (no Digimon): +0 memory.
    let mut r0 = setup();
    let t0 = r0.place_on_field(0, CARD_ID, Some(0));
    fire_start_of_main(&mut r0, t0);
    assert_eq!(r0.memory(), 5, "Tamer alone does not count as a Digimon");

    // Blue Digimon only: +1 memory.
    let mut r_blue = setup();
    let tb = r_blue.place_on_field(0, CARD_ID, Some(0));
    r_blue.place_on_field(0, "BLU3", Some(0));
    fire_start_of_main(&mut r_blue, tb);
    assert_eq!(r_blue.memory(), 6);

    // Green Digimon only: +1 memory.
    let mut r_green = setup();
    let tg = r_green.place_on_field(0, CARD_ID, Some(0));
    r_green.place_on_field(0, "GRN3", Some(0));
    fire_start_of_main(&mut r_green, tg);
    assert_eq!(r_green.memory(), 6);

    // Single Blue/Green dual-color Digimon satisfies both checks: +2 memory.
    let mut r_dual = setup();
    let td = r_dual.place_on_field(0, CARD_ID, Some(0));
    r_dual.place_on_field(0, "BG3", Some(0));
    fire_start_of_main(&mut r_dual, td);
    assert_eq!(r_dual.memory(), 7);
}

#[test]
fn bt8_088_digivolve_into_two_color_suspends_tamer_to_unsuspend_digimon() {
    let mut r = setup();
    let tamer = r.place_on_field(0, CARD_ID, Some(0));
    let base = r.place_on_field(0, "BLU3", Some(0));
    r.game.players[0].battle_area[base.index as usize].is_suspended = true;

    let hand_idx = r.add_to_hand(0, "T-DUAL4");
    assert!(r
        .game
        .digivolve_from_hand(0, hand_idx, base.index as usize, PlaySource::ByDigivolve));

    let view = r
        .pending_selection_view()
        .expect("BT8-088 optional suspend-to-unsuspend prompt must appear");
    assert!(view.is_optional);
    r.accept_optional_trigger().expect("accept BT8-088");
    let _ = r.auto_resolve();

    assert!(
        r.game.players[0].battle_area[tamer.index as usize].is_suspended,
        "BT8-088 must suspend as cost"
    );
    assert!(
        !r.game.players[0].battle_area[base.index as usize].is_suspended,
        "the 2-color digivolved Digimon must unsuspend"
    );
}

#[test]
fn bt8_088_does_not_trigger_on_mono_color_or_when_already_suspended() {
    // 1-color Digimon digivolution: must not trigger.
    let mut r_mono = setup();
    let tamer = r_mono.place_on_field(0, CARD_ID, Some(0));
    let base = r_mono.place_on_field(0, "BLU3", Some(0));
    r_mono.game.players[0].battle_area[base.index as usize].is_suspended = true;
    let hand_idx = r_mono.add_to_hand(0, "T-MONO4");
    assert!(r_mono
        .game
        .digivolve_from_hand(0, hand_idx, base.index as usize, PlaySource::ByDigivolve));
    assert!(
        r_mono.pending_selection_view().is_none(),
        "1-color digivolution must not trigger BT8-088"
    );
    assert!(!r_mono.game.players[0].battle_area[tamer.index as usize].is_suspended);
    assert!(r_mono.game.players[0].battle_area[base.index as usize].is_suspended);

    // Already-suspended Tamer: cannot pay suspend cost, must not prompt.
    let mut r_susp = setup();
    let tamer2 = r_susp.place_on_field(0, CARD_ID, Some(0));
    r_susp.game.players[0].battle_area[tamer2.index as usize].is_suspended = true;
    let base2 = r_susp.place_on_field(0, "BLU3", Some(0));
    r_susp.game.players[0].battle_area[base2.index as usize].is_suspended = true;
    let hand_idx2 = r_susp.add_to_hand(0, "T-DUAL4");
    assert!(r_susp
        .game
        .digivolve_from_hand(0, hand_idx2, base2.index as usize, PlaySource::ByDigivolve));
    assert!(
        r_susp.pending_selection_view().is_none(),
        "already-suspended BT8-088 must not prompt"
    );
    assert!(r_susp.game.players[0].battle_area[base2.index as usize].is_suspended);
}

#[test]
fn bt8_088_security_plays_itself_for_free() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT8-088 YAML compiles")
        .add_card(make_digimon("ATK", vec![CardColor::Red], 4, 6000))
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 8])
        .deck(1, &["PAD"; 8])
        .security(1, &[CARD_ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let atk = r.place_on_field(0, "ATK", Some(0));
    r.attack_player(atk, 1, false);
    let _ = r.auto_resolve();

    assert_eq!(r.memory(), 5, "security play costs 0 memory");
    assert!(
        r.game.players[1]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == CARD_ID),
        "BT8-088 must be played onto defender's battle area from security"
    );
}
