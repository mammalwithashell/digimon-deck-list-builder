//! BT19-096 Hornet Eraser — Option, Green/Black, Cost 8.
//!
//! Printed text (official Bandai DB — data/card_bundles/BT19-096.md):
//!   [Main] You may place 1 Digimon card with the [Royal Base] trait from your
//!   trash face up as the bottom security card. Then, delete up to 8 play cost's
//!   total worth of your opponent's Digimon. For each of your face-up security
//!   cards, add 2 to this effect's play cost maximum.
//!   [Security] Activate this card's [Main] effects.

use digimon_dsl::compiled::{CompiledClause, CompiledStep, CompiledTiming};
use digimon_engine::action::space::{encode_attack, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};
use digimon_engine::selection::OptionPlayResult;

const CARD_ID: &str = "BT19-096";

fn digimon(id: &str, name: &str, colors: Vec<CardColor>, play_cost: u16, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = colors;
    c.level = Some(4);
    c.play_cost = play_cost;
    c.dp = Some(5000);
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn base_builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT19-096 YAML loads")
        .add_card(digimon(
            "GB-COLOR",
            "FunBeemon",
            vec![CardColor::Green, CardColor::Black],
            3,
            &["Royal Base"],
        ))
        .add_card(digimon(
            "RB-TRASH",
            "TigerVespamon",
            vec![CardColor::Green, CardColor::Black],
            11,
            &["Royal Base"],
        ))
        .add_card(digimon(
            "PLAIN-TRASH",
            "Agumon",
            vec![CardColor::Red],
            3,
            &["Reptile"],
        ))
        .add_card(digimon("OPP-8", "OppEight", vec![CardColor::Red], 8, &[]))
        .add_card(digimon("OPP-9", "OppNine", vec![CardColor::Red], 9, &[]))
        .add_card(digimon("OPP-10", "OppTen", vec![CardColor::Red], 10, &[]))
        .add_card(digimon("OPP-11", "OppEleven", vec![CardColor::Red], 11, &[]))
        .add_card(digimon("SEC-0", "SecZero", vec![CardColor::Green], 3, &[]))
        .deck(0, &["SEC-0"; 8])
        .deck(1, &["SEC-0"; 8])
        .memory(10)
}

#[test]
fn bt19_096_main_places_royal_base_face_up_bottom_security_and_scales_budget() {
    let mut r = base_builder()
        .hand(0, &[CARD_ID])
        .security(0, &["SEC-0"])
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    // Satisfy Green + Black color requirement.
    r.place_on_field(0, "GB-COLOR", Some(0));
    r.inject_trash(0, "RB-TRASH");
    r.inject_trash(0, "PLAIN-TRASH");

    r.place_on_field(1, "OPP-10", Some(0));
    r.place_on_field(1, "OPP-11", Some(0));

    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Pending);

    // Step 1: optional trash select offers only [Royal Base] Digimon.
    assert!(r.pending_is_optional());
    let trash_cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(trash_cands, vec!["RB-TRASH".to_string()]);
    r.choose_prompt_card("RB-TRASH", None)
        .expect("place RB-TRASH face up as bottom security");

    // Verify RB-TRASH is at security[0] (bottom) and marked face-up.
    assert_eq!(r.security_count(0), 2);
    let bottom = &r.game.players[0].security[0];
    assert_eq!(bottom.card_id(&r.game.card_data), "RB-TRASH");
    assert!(
        r.game.players[0].face_up_security.contains(&bottom.card_index),
        "placed Royal Base Digimon must be face up in security"
    );

    // Step 2: 1 face-up security card -> budget = 8 + 2 * 1 = 10.
    // OPP-10 (index 0) fits; OPP-11 (index 1) exceeds 10.
    let view = r
        .pending_selection_view()
        .expect("budget deletion prompt must open");
    let opp10 = encode_attack(0, 0);
    let opp11 = encode_attack(0, 1);
    assert!(view.valid_action_ids.contains(&opp10));
    assert!(!view.valid_action_ids.contains(&opp11));

    r.execute_action(0, opp10).expect("select OPP-10");
    while let Some(v) = r.pending_selection_view() {
        let a = if v.valid_action_ids.contains(&PASS) {
            PASS
        } else {
            v.valid_action_ids[0]
        };
        r.execute_action(v.selecting_player, a).expect("finish budget delete");
    }

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-11",
        "OPP-10 deleted, OPP-11 remains"
    );
}

#[test]
fn bt19_096_main_declining_trash_keeps_base_budget_8() {
    let mut r = base_builder()
        .hand(0, &[CARD_ID])
        .security(0, &["SEC-0"])
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    r.place_on_field(0, "GB-COLOR", Some(0));
    r.inject_trash(0, "RB-TRASH");
    r.place_on_field(1, "OPP-8", Some(0));
    r.place_on_field(1, "OPP-9", Some(0));

    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Pending);
    r.decline_prompt().expect("decline placing Royal Base in security");

    // 0 face-up security -> budget remains 8 (OPP-8 fits, OPP-9 does not).
    let view = r
        .pending_selection_view()
        .expect("budget deletion prompt must open after declining trash placement");
    assert!(view.valid_action_ids.contains(&encode_attack(0, 0)));
    assert!(!view.valid_action_ids.contains(&encode_attack(0, 1)));
}

#[test]
fn bt19_096_has_security_activate_main_clause() {
    let r = base_builder().start();
    let compiled = r.compiled_card(CARD_ID).expect("BT19-096 compiles");
    let sec_clause = compiled
        .effects
        .iter()
        .find_map(|c| match c {
            CompiledClause::Triggered(t) if t.when.contains(&CompiledTiming::OnSecurity) => Some(t),
            _ => None,
        })
        .expect("BT19-096 must have an OnSecurity clause");
    assert!(sec_clause
        .process
        .iter()
        .any(|s| matches!(s, CompiledStep::SelectOpponentPlayCostBudget { .. })));
}
