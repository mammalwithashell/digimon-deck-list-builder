//! BT19-048 ForgeBeemon — Digimon, Lv.4, Green/Black, DP 4000, Cost 4.
//! Traits: Cyborg, X Antibody, Royal Base, LIBERATOR, Insectoid (Rule).
//!
//! Printed text (official Bandai DB bundle data/card_bundles/BT19-048.md):
//!   [Digivolve] Lv.3 w/[Royal Base] trait: Cost 2
//!   {Security} [All Turns] All of your [Royal Base] trait Digimon get +1000 DP.
//!   [All Turns] When any of your other Digimon with the [Royal Base] trait
//!   would leave the battle area by effects, by placing this Digimon face up
//!   as the bottom security card, they don't leave. (Rule) Trait: Has
//!   [Insectoid] Type.
//! Inherited Effect:
//!   [All Turns] This Digimon gets +1000 DP.

use digimon_dsl::compiled::{CompiledAltPathKind, CompiledCost};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::replacement::ReplacementCause;

const CARD_ID: &str = "BT19-048";

fn digimon(id: &str, name: &str, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.dp = Some(dp);
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT19-048 YAML loads")
        .add_card(digimon("RB-A", "FunBeemon", 3, 2000, &["Royal Base"]))
        .add_card(digimon("RB-B", "Waspmon", 4, 5000, &["Royal Base"]))
        .add_card(digimon("PLAIN", "Kabuterimon", 4, 5000, &["Insectoid"]))
        .deck(0, &["PLAIN"; 8])
        .deck(1, &["PLAIN"; 8])
        .memory(5)
}

#[test]
fn bt19_048_metadata_rule_trait_and_alt_digivolve_paths() {
    let r = builder().start();
    let compiled = r.compiled_card(CARD_ID).expect("BT19-048 compiled");
    assert_eq!(
        (compiled.level, compiled.dp, compiled.cost),
        (Some(4), Some(4000), Some(4))
    );
    assert!(
        compiled.traits.iter().any(|t| t == "Insectoid"),
        "Rule trait [Insectoid] must be present"
    );
    let paths: Vec<_> = compiled
        .alt_paths
        .iter()
        .filter(|p| p.kind == CompiledAltPathKind::Digivolve)
        .collect();
    assert_eq!(paths.len(), 3);
    assert!(paths
        .iter()
        .any(|p| p.cost == Some(CompiledCost::Literal(2))));
}

#[test]
fn bt19_048_security_aura_buffs_royal_base_only_when_face_up_all_turns() {
    let mut r = builder().security(0, &[CARD_ID]).start();
    r.skip_mulligan();
    let rb = r.place_on_field(0, "RB-B", Some(0));
    let plain = r.place_on_field(0, "PLAIN", Some(0));

    // Face-down security must NOT apply the aura.
    assert_eq!(r.effective_dp(rb), Some(5000));
    assert_eq!(r.effective_dp(plain), Some(5000));

    // Face-up security buffs Royal Base on both turns.
    let sec_idx = r.game.players[0].security[0].card_index;
    r.game.players[0].face_up_security.insert(sec_idx);
    r.game.tick_declarative_effects();
    assert_eq!(r.effective_dp(rb), Some(6000));
    assert_eq!(r.effective_dp(plain), Some(5000));

    r.end_turn();
    assert_eq!(r.effective_dp(rb), Some(6000));
    assert_eq!(r.effective_dp(plain), Some(5000));
}

#[test]
fn bt19_048_all_turns_places_self_face_up_bottom_security_to_save_all_other_royal_base() {
    let mut r = builder().security(0, &["PLAIN"]).start();
    r.skip_mulligan();
    let _forge = r.place_on_field(0, CARD_ID, Some(0));
    let rb_a = r.place_on_field(0, "RB-A", Some(0));
    let rb_b = r.place_on_field(0, "RB-B", Some(0));
    let plain = r.place_on_field(0, "PLAIN", Some(0));

    // Opponent effect attempts to delete RB-A, RB-B, and PLAIN simultaneously.
    r.game
        .delete_permanents_batch(vec![rb_a, rb_b, plain], ReplacementCause::OpponentEffect);
    r.game.drain_effect_queue();

    assert!(
        r.pending_is_optional(),
        "ForgeBeemon leave-replacement must be optional"
    );
    r.accept_optional_trigger()
        .expect("accept ForgeBeemon replacement");
    r.auto_resolve().expect("finish batch deletion");

    // ForgeBeemon moved face-up to bottom of security (index 0).
    assert_eq!(r.security_count(0), 2);
    let bottom = &r.game.players[0].security[0];
    assert_eq!(bottom.card_id(&r.game.card_data), CARD_ID);
    assert!(
        r.game.players[0]
            .face_up_security
            .contains(&bottom.card_index),
        "ForgeBeemon must be placed face up at bottom security"
    );

    // Both other [Royal Base] Digimon survived; non-[Royal Base] Digimon was deleted.
    let field_ids: Vec<String> = r.game.players[0]
        .battle_area
        .iter()
        .map(|p| p.top_card().card_id(&r.game.card_data).to_string())
        .collect();
    assert!(field_ids.contains(&"RB-A".to_string()));
    assert!(field_ids.contains(&"RB-B".to_string()));
    assert!(!field_ids.contains(&"PLAIN".to_string()));
    assert!(!field_ids.contains(&CARD_ID.to_string()));
}

#[test]
fn bt19_048_does_not_trigger_on_self_or_battle() {
    // Self leaving alone must NOT trigger ("other Digimon").
    let mut r = builder().start();
    r.skip_mulligan();
    let forge = r.place_on_field(0, CARD_ID, Some(0));
    r.game
        .delete_permanent_with_cause(forge, ReplacementCause::OpponentEffect);
    r.game.drain_effect_queue();
    assert!(
        r.pending_selection().is_none(),
        "ForgeBeemon must not protect itself"
    );
    assert_eq!(r.battle_area_size(0), 0);

    // Other Royal Base leaving in battle must NOT trigger ("by effects").
    let mut r2 = builder().start();
    r2.skip_mulligan();
    let _forge2 = r2.place_on_field(0, CARD_ID, Some(0));
    let rb = r2.place_on_field(0, "RB-A", Some(0));
    r2.game
        .delete_permanent_with_cause(rb, ReplacementCause::Battle);
    r2.game.drain_effect_queue();
    assert!(
        r2.pending_selection().is_none(),
        "ForgeBeemon must not trigger on battle deletion"
    );
    assert_eq!(r2.battle_area_size(0), 1);
}

#[test]
fn bt19_048_inherited_grants_plus_1000_dp_all_turns() {
    let mut r = builder().start();
    r.skip_mulligan();
    let stack = r.place_stack(0, &[CARD_ID, "PLAIN"]);
    assert_eq!(r.effective_dp(stack), Some(6000));
    r.end_turn();
    assert_eq!(r.effective_dp(stack), Some(6000));
}
