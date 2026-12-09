//! BT19-053 QueenBeemon — Digimon, Lv.6, Green/Black, DP 12000, Cost 12.
//! Traits: Cyborg, X Antibody, Royal Base, LIBERATOR, Insectoid (Rule).
//!
//! Printed text (official Bandai DB & BT19-053 card image):
//!   [Digivolve] Lv.5 w/[Royal Base] trait: Cost 3
//!   <Alliance>
//!   [When Attacking] [Once Per Turn] You may play 1 [Royal Base] trait Digimon
//!   card from your face-up security cards with the play cost reduced by 8.
//!   [All Turns] When any of your [Royal Base] trait Digimon would leave the
//!   battle area other than in battle, you may place those Digimon face up as
//!   the bottom security cards. (Rule) Trait: Has [Insectoid] Type.

use digimon_dsl::compiled::{CompiledAltPathKind, CompiledCost};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword};
use digimon_engine::replacement::ReplacementCause;

const CARD_ID: &str = "BT19-053";

fn digimon(id: &str, name: &str, level: u8, cost: u16, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.play_cost = cost;
    c.dp = Some(dp);
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT19-053 YAML loads")
        .add_card(digimon("RB-UP", "CannonBeemon", 5, 10, 8000, &["Royal Base"]))
        .add_card(digimon("RB-DOWN", "Waspmon", 4, 4, 5000, &["Royal Base"]))
        .add_card(digimon("PLAIN", "Kabuterimon", 4, 4, 5000, &["Insectoid"]))
        .deck(0, &["PLAIN"; 8])
        .deck(1, &["PLAIN"; 8])
        .memory(5)
}

#[test]
fn bt19_053_metadata_rule_trait_alliance_and_alt_digivolve_paths() {
    let mut r = builder().start();
    r.skip_mulligan();
    let compiled = r.compiled_card(CARD_ID).expect("BT19-053 compiled");
    assert_eq!(
        (compiled.level, compiled.dp, compiled.cost),
        (Some(6), Some(12000), Some(12))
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
        .any(|p| p.cost == Some(CompiledCost::Literal(3))));

    let queen = r.place_on_field(0, CARD_ID, Some(0));
    assert!(r.game.has_keyword(queen, Keyword::Alliance));
}

#[test]
fn bt19_053_when_attacking_opt_plays_face_up_royal_base_with_cost_reduced_by_8() {
    let mut r = builder()
        .security(0, &["RB-DOWN", "RB-UP"])
        .security(1, &["PLAIN", "PLAIN"])
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    // Flip only RB-UP face up; RB-DOWN remains face down.
    let up_idx = r.game.players[0]
        .security
        .iter()
        .find(|c| c.card_id(&r.game.card_data) == "RB-UP")
        .expect("RB-UP in security")
        .card_index;
    r.game.players[0].face_up_security.insert(up_idx);

    let queen = r.place_on_field(0, CARD_ID, Some(0));
    let mem_before = r.memory();

    r.attack_player(queen, 1, false);
    assert!(
        r.pending_is_optional(),
        "[When Attacking] play-from-security must be optional"
    );
    r.accept_optional_trigger()
        .expect("accept QueenBeemon [When Attacking]");

    // Only face-up RB-UP may be offered (face-down RB-DOWN excluded).
    let offered: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(offered, vec!["RB-UP".to_string()]);

    r.choose_prompt_card("RB-UP", None)
        .expect("pick face-up RB-UP");
    r.auto_resolve().expect("finish attack");

    // RB-UP printed cost 10 reduced by 8 -> paid 2 memory.
    assert_eq!(r.memory(), mem_before - 2);
    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "RB-UP"),
        "RB-UP must enter the battle area"
    );
    assert_eq!(r.security_count(0), 1, "face-down RB-DOWN stays in security");
}

#[test]
fn bt19_053_all_turns_places_leaving_royal_base_face_up_bottom_security_outside_battle() {
    let mut r = builder().security(0, &["PLAIN"]).start();
    r.skip_mulligan();
    let _queen = r.place_on_field(0, CARD_ID, Some(0));
    let rb = r.place_on_field(0, "RB-DOWN", Some(0));

    // Effect deletion is non-battle -> QueenBeemon replacement triggers.
    r.game
        .delete_permanent_with_cause(rb, ReplacementCause::OpponentEffect);
    r.game.drain_effect_queue();
    assert!(r.pending_is_optional());
    r.accept_optional_trigger()
        .expect("accept QueenBeemon security placement");
    r.auto_resolve().expect("finish replacement");

    assert_eq!(r.security_count(0), 2);
    let bottom = &r.game.players[0].security[0];
    assert_eq!(bottom.card_id(&r.game.card_data), "RB-DOWN");
    assert!(
        r.game.players[0]
            .face_up_security
            .contains(&bottom.card_index),
        "placed Royal Base Digimon must be face up at bottom security"
    );
    assert_eq!(r.trash_size(0), 0);

    // Battle deletion must NOT trigger QueenBeemon's replacement.
    let rb2 = r.place_on_field(0, "RB-UP", Some(0));
    r.game
        .delete_permanent_with_cause(rb2, ReplacementCause::Battle);
    r.game.drain_effect_queue();
    assert!(
        r.pending_selection().is_none(),
        "QueenBeemon must not trigger on battle deletion"
    );
    assert_eq!(r.trash_size(0), 1);
}
