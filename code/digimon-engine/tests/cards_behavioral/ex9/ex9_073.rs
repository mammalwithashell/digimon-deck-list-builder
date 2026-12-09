//! EX9-073 Machinedramon — Digimon, Lv.6, Black, Cost 12, 12000 DP, Machine/DM/Ver.5.
//! - Digivolve: Black Lv.5 / Cost 4; [Digivolve] Lv.5 w/[DM] trait: Cost 3.
//! - Assembly -6: 4 level 5 [Cyborg] trait Digimon cards w/different names.
//! - [On Play] [When Digivolving] [When Attacking] [Once Per Turn] By placing 1
//!   level 5 [Cyborg] or [Ver.5] trait card from your hand or trash as this
//!   Digimon's top digivolution card, activate 1 [On Play] effect on the placed
//!   card as an effect of this Digimon.
//! - [All Turns] When this Digimon would leave the battle area, by trashing its
//!   bottom 2 face-down or [Cyborg] trait digivolution cards, it doesn't leave.

#![allow(dead_code, unused_imports)]

use digimon_dsl::compiled::{CompiledAltPathKind, CompiledCost};
use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, PlaySource};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "EX9-073";

const HELPER_CYBORG_YAML: &str = r#"
card: TEST-CYBORG-5
name: TestCyborgFive
kind: digimon
level: 5
color: [black]
cost: 7
dp: 7000
traits: [Cyborg, DM, "Ver.5"]
effects:
  - when: on_play
    summary: "[On Play] Gain 2 memory"
    process:
      - gain_memory: 2
"#;

fn digimon(
    id: &str,
    name: &str,
    color: CardColor,
    level: u8,
    dp: i32,
    traits: &[&str],
) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 7;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn ex9_073_alt_digivolve_and_assembly_metadata() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX9-073 compiles")
        .add_card(digimon("DM-5", "MetalGreymon", CardColor::Red, 5, 7000, &["Cyborg", "DM"]))
        .add_card(digimon("FILLER", "Filler", CardColor::Black, 3, 2000, &[]))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(8)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    // Structural check on Assembly -6 alt-path.
    let compiled = r.compiled_card(CARD_ID).expect("EX9-073 compiled");
    let has_assembly = compiled.alt_paths.iter().any(|p| {
        p.kind == CompiledAltPathKind::Assembly
            && matches!(p.cost, Some(CompiledCost::Literal(6)))
            && p.materials.len() == 1
    });
    assert!(has_assembly, "EX9-073 must register Assembly -6 alt-path");

    // Alt-digivolve over Red Lv.5 [DM] costs 3 memory.
    let base = r.place_on_field(0, "DM-5", Some(0));
    let hand_idx = r.add_to_hand(0, CARD_ID);
    assert!(r
        .game
        .digivolve_from_hand(0, hand_idx, base.index as usize, PlaySource::ByDigivolve));
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), 5, "[Digivolve] Lv.5 w/[DM]: Cost 3 (8 - 3 = 5)");
}

#[test]
fn ex9_073_on_play_places_top_source_and_activates_its_on_play_once_per_turn() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX9-073 compiles")
        .from_dsl_yaml(HELPER_CYBORG_YAML)
        .expect("helper cyborg compiles")
        .add_card(digimon("BOTTOM-SRC", "BottomSrc", CardColor::Black, 4, 4000, &[]))
        .add_card(digimon("FILLER", "Filler", CardColor::Black, 3, 2000, &[]))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let md = r.place_stack(0, &["BOTTOM-SRC", CARD_ID]);
    r.inject_trash(0, "TEST-CYBORG-5");
    r.add_to_hand(0, "TEST-CYBORG-5");

    // Fire [On Play]: pick TEST-CYBORG-5 -> placed as TOP digivolution card + fires its [On Play] (+2 memory).
    r.fire_on_play(0, md.index as usize);
    let sel = r
        .pending_selection_view()
        .expect("must prompt to select Lv.5 [Cyborg]/[Ver.5] from hand or trash");
    assert!(sel.is_optional);
    let pick = *sel.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick).unwrap();
    r.auto_resolve().unwrap();

    let stack = &r.game.players[0].battle_area[md.index as usize].card_sources;
    assert_eq!(stack.len(), 3, "stack has BOTTOM-SRC, TEST-CYBORG-5 (top source), EX9-073");
    assert_eq!(
        r.game.card_data[stack[1].data_index].card_id,
        "TEST-CYBORG-5",
        "placed card must sit as the TOP digivolution card (directly beneath top card)"
    );
    assert_eq!(
        r.memory(),
        5,
        "placed card's [On Play] (+2 memory) activated as an effect of EX9-073 (3 + 2 = 5)"
    );

    // Shared [Once Per Turn]: firing [When Attacking] on the same turn must NOT re-trigger.
    r.game.enqueue_triggered(
        EffectTiming::WhenAttacking,
        TriggerSource::Permanent(md),
    );
    r.game.drain_effect_queue();
    assert!(
        r.pending_selection_view().is_none(),
        "shared [Once Per Turn] prevents firing again on [When Attacking] the same turn"
    );
}

#[test]
fn ex9_073_all_turns_leave_prevention_trashes_bottom_2_cyborg_sources() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX9-073 compiles")
        .add_card(digimon("NON-CYB", "NonCyb", CardColor::Black, 4, 4000, &["Machine"]))
        .add_card(digimon("CYB-1", "CybOne", CardColor::Black, 5, 7000, &["Cyborg"]))
        .add_card(digimon("CYB-2", "CybTwo", CardColor::Black, 5, 7000, &["Cyborg"]))
        .add_card(digimon("CYB-3", "CybThree", CardColor::Black, 5, 7000, &["Cyborg"]))
        .add_card(digimon("FILLER", "Filler", CardColor::Black, 3, 2000, &[]))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    // Bottom-to-top: [NON-CYB, CYB-1, CYB-2, CYB-3, EX9-073].
    let md = r.place_stack(0, &["NON-CYB", "CYB-1", "CYB-2", "CYB-3", CARD_ID]);
    r.game
        .delete_permanent_with_cause(md, ReplacementCause::OpponentEffect);
    assert!(r.pending_is_optional(), "leave prevention must be optional");
    r.accept_optional_trigger().unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(0), 1, "Machinedramon stayed in battle area");
    let remaining_ids: Vec<&str> = r.game.players[0].battle_area[0]
        .card_sources
        .iter()
        .map(|cs| r.game.card_data[cs.data_index].card_id.as_str())
        .collect();
    assert_eq!(
        remaining_ids,
        vec!["NON-CYB", "CYB-3", CARD_ID],
        "must trash the bottom 2 [Cyborg] sources (CYB-1, CYB-2), keeping NON-CYB and CYB-3"
    );

    // Now only 1 [Cyborg] source remains -> cannot prevent another leave.
    let md_after = r.perm_handle(0, 0);
    r.game
        .delete_permanent_with_cause(md_after, ReplacementCause::OpponentEffect);
    assert!(
        r.pending_selection_view().is_none(),
        "with fewer than 2 matching sources, prevention must not be offered"
    );
    assert_eq!(r.battle_area_size(0), 0, "Machinedramon deleted");
}

#[test]
fn ex9_073_all_turns_leave_prevention_trashes_bottom_2_face_down_or_cyborg_sources() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX9-073 compiles")
        .add_card(digimon("FD-CARD", "FaceDownMon", CardColor::Red, 4, 4000, &["Dragon"]))
        .add_card(digimon("CYB-1", "CybOne", CardColor::Black, 5, 7000, &["Cyborg"]))
        .add_card(digimon("KEEP", "KeepMon", CardColor::Black, 4, 4000, &["Machine"]))
        .add_card(digimon("FILLER", "Filler", CardColor::Black, 3, 2000, &[]))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    // Bottom-to-top: [FD-CARD (face_down=true), CYB-1, KEEP, EX9-073].
    let md = r.place_stack(0, &["FD-CARD", "CYB-1", "KEEP", CARD_ID]);
    r.game.players[0].battle_area[md.index as usize].card_sources[0].face_down = true;

    let bounced = r.game.return_to_hand_from_effect(md, 1);
    assert!(!bounced, "replacement pauses before completing bounce");
    assert!(r.pending_is_optional(), "leave prevention offered for 1 face-down + 1 Cyborg");
    r.accept_optional_trigger().unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(0), 1, "Machinedramon stayed in battle area");
    let remaining_ids: Vec<&str> = r.game.players[0].battle_area[0]
        .card_sources
        .iter()
        .map(|cs| r.game.card_data[cs.data_index].card_id.as_str())
        .collect();
    assert_eq!(
        remaining_ids,
        vec!["KEEP", CARD_ID],
        "must trash both the face-down source and CYB-1"
    );
}
