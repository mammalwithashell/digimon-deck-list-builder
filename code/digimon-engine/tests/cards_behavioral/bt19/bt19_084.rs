//! BT19-084 Winr — Tamer, Green, Cost 3.
//! Traits: LIBERATOR.
//!
//! Printed text (official Bandai DB & BT19-084 card image):
//!   [Start of Your Main Phase] If you have face-up security cards, gain 1 memory.
//!   [Main] By suspending this Tamer, 1 of your Digimon may digivolve into a
//!   Digimon card in your face-up security cards. If this effect digivolved, you
//!   may place 1 Digimon card with the [Royal Base] trait from your hand face up
//!   as the bottom security card.
//!   [Security] Play this card without paying the cost.

use digimon_dsl::compiled::{CompiledClause, CompiledTiming};
use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::{
    EFFECTS_PER_PERMANENT, FIELD_EFFECT_SLOT_FOR_MAIN, FIELD_EFFECT_START,
};
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "BT19-084";

fn digimon(id: &str, name: &str, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.dp = Some(dp);
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    let mut lv4_up = digimon("RB-LV4-UP", "Waspmon", 4, 5000, &["Royal Base"]);
    lv4_up.evo_costs = vec![EvoCost {
        card_color: CardColor::Green as u8,
        level: 3,
        memory_cost: 2,
    }];
    let mut lv4_down = digimon("RB-LV4-DOWN", "ForgeBeemon", 4, 4000, &["Royal Base"]);
    lv4_down.evo_costs = vec![EvoCost {
        card_color: CardColor::Green as u8,
        level: 3,
        memory_cost: 2,
    }];

    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT19-084 YAML loads")
        .add_card(digimon("RB-LV3", "FunBeemon", 3, 2000, &["Royal Base"]))
        .add_card(lv4_up)
        .add_card(lv4_down)
        .add_card(digimon("RB-HAND", "TigerVespamon", 6, 12000, &["Royal Base"]))
        .add_card(digimon("PLAIN-HAND", "Kabuterimon", 4, 5000, &["Insectoid"]))
        .deck(0, &["PLAIN-HAND"; 8])
        .deck(1, &["PLAIN-HAND"; 8])
        .memory(5)
}

#[test]
fn bt19_084_start_of_your_main_phase_gains_1_memory_only_with_face_up_security() {
    let mut r = builder().security(0, &["RB-LV4-UP"]).start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);
    let winr = r.place_on_field(0, CARD_ID, Some(0));

    // Only face-down security -> no memory gain.
    let mem_before = r.memory();
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(winr),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), mem_before);

    // Flip security face up -> +1 memory.
    let sec_idx = r.game.players[0].security[0].card_index;
    r.game.players[0].face_up_security.insert(sec_idx);
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(winr),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), mem_before + 1);
}

#[test]
fn bt19_084_main_suspends_digivolves_from_face_up_security_and_places_royal_base_from_hand() {
    let mut r = builder()
        .security(0, &["RB-LV4-DOWN", "RB-LV4-UP"])
        .hand(0, &["RB-HAND", "PLAIN-HAND"])
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    // Flip only RB-LV4-UP face up.
    let up_idx = r.game.players[0]
        .security
        .iter()
        .find(|c| c.card_id(&r.game.card_data) == "RB-LV4-UP")
        .expect("RB-LV4-UP in security")
        .card_index;
    r.game.players[0].face_up_security.insert(up_idx);

    let winr = r.place_on_field(0, CARD_ID, Some(0));
    let base = r.place_on_field(0, "RB-LV3", Some(0));
    let mem_before = r.memory();

    let main_act = FIELD_EFFECT_START
        + (winr.index as u16) * EFFECTS_PER_PERMANENT
        + FIELD_EFFECT_SLOT_FOR_MAIN;
    assert_eq!(build_action_mask(&r.game, 0)[main_act as usize], 1.0);
    r.game.decode_action(main_act, 0);

    // Winr suspended as activation cost.
    assert!(r.game.players[0].battle_area[winr.index as usize].is_suspended);

    // Pick own Digimon to digivolve.
    r.choose_prompt_card("RB-LV3", None).expect("pick RB-LV3");

    // Only face-up RB-LV4-UP may be offered (face-down RB-LV4-DOWN excluded).
    let sec_offered: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(sec_offered, vec!["RB-LV4-UP".to_string()]);
    r.choose_prompt_card("RB-LV4-UP", None)
        .expect("digivolve into face-up RB-LV4-UP");

    // Digivolve succeeded -> optional hand placement offers only [Royal Base] Digimon.
    let hand_offered: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(hand_offered, vec!["RB-HAND".to_string()]);
    r.choose_prompt_card("RB-HAND", None)
        .expect("place RB-HAND face up as bottom security");
    r.auto_resolve().expect("finish Winr [Main]");

    // Paid printed digivolve cost 2; base digivolved into RB-LV4-UP.
    assert_eq!(r.memory(), mem_before - 2);
    assert_eq!(
        r.game.players[0].battle_area[base.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "RB-LV4-UP"
    );

    // RB-HAND is face up at bottom of security (index 0); RB-LV4-DOWN stays above it.
    assert_eq!(r.security_count(0), 2);
    let bottom = &r.game.players[0].security[0];
    assert_eq!(bottom.card_id(&r.game.card_data), "RB-HAND");
    assert!(
        r.game.players[0]
            .face_up_security
            .contains(&bottom.card_index),
        "hand card placed by Winr must be face up"
    );
}

#[test]
fn bt19_084_has_security_play_clause() {
    let r = builder().start();
    let compiled = r.compiled_card(CARD_ID).expect("BT19-084 compiled");
    assert!(compiled.effects.iter().any(|clause| matches!(
        clause,
        CompiledClause::Triggered(t) if t.when.contains(&CompiledTiming::OnSecurity)
    )));
}
