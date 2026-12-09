//! BT23-045 TigerVespamon — Digimon (ACE), Lv.6, Green/Black, DP 12000, Cost 8
//! (Cyborg, X Antibody, Royal Base, Zaxon, CS, Insectoid). Ace Overflow <-4>.
//!
//! Printed:
//! - Standard digivolve: Green Lv.5 / Cost 4 OR Black Lv.5 / Cost 4.
//! - Alt digivolve: [Digivolve] Lv.5 w/[Royal Base]/[CS] trait: Cost 3.
//! - {Hand} [Counter] <Blast Digivolve>
//! - [On Play] [When Digivolving] By placing 1 [Royal Base] or [Zaxon] trait
//!   Digimon card from your hand or trash face up as the bottom security card,
//!   return 1 of your opponent's Digimon with as much or less DP as this
//!   Digimon to the hand.
//! - [All Turns] When this Digimon suspends, by flipping your top face-up
//!   security card face down, 1 of your Digimon unsuspends.

use crate::alt_digivolve_support::*;
use digimon_dsl::compiled::{
    CompiledAltPathKind, CompiledClause, CompiledCost, CompiledDeclarativeClause,
};
use digimon_engine::action::space::{ATTACK_START as OWN_FIELD_START, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};
use digimon_engine::selection::SelectionKind;

const ID: &str = "BT23-045";

fn digimon(id: &str, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn bt23_045_digivolve_routes_and_ace_metadata() {
    assert_single_route(ID, base("G5", "Green Ult", 5, &[GREEN], &["Beast"]), 4);
    assert_single_route(ID, base("K5", "Black Ult", 5, &[BLACK], &["Beast"]), 4);
    assert_single_route(ID, base("RB5-B", "Blue RB", 5, &[BLUE], &["Royal Base"]), 3);
    assert_single_route(ID, base("CS5-B", "Blue CS", 5, &[BLUE], &["CS"]), 3);
    assert_cost_choice(ID, base("RB5-G", "Green RB", 5, &[GREEN], &["Royal Base"]), 3, 4);
    assert_cost_choice(ID, base("CS5-K", "Black CS", 5, &[BLACK], &["CS"]), 3, 4);
    assert_not_offered(ID, base("B5", "Blue Ult", 5, &[BLUE], &["Beast"]));

    let r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-045 YAML loads")
        .start();
    let card = r.compiled_card(ID).expect("compiled BT23-045");
    assert_eq!(card.ace_overflow, Some(-4));
    assert!(card.alt_paths.iter().any(|path| {
        path.kind == CompiledAltPathKind::BurstDigivolve
            && path.marker
            && path.cost == Some(CompiledCost::Literal(0))
    }));
    assert!(card.effects.iter().any(|clause| matches!(
        clause,
        CompiledClause::Declarative(CompiledDeclarativeClause::GrantKeyword { keyword, .. })
            if keyword == "BlastDigivolve"
    )));
}

#[test]
fn bt23_045_on_play_places_royal_base_or_zaxon_bottom_face_up_and_bounces_dp_lte_self() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-045 YAML loads")
        .add_card(digimon("RB-HAND", 4, 4000, &["Royal Base"]))
        .add_card(digimon("ZX-TRASH", 4, 4000, &["Zaxon"]))
        .add_card(digimon("PLAIN", 4, 4000, &["Beast"]))
        .add_card(digimon("OPP-12K", 6, 12000, &["Beast"]))
        .add_card(digimon("OPP-13K", 7, 13000, &["Beast"]))
        .add_card(digimon("SEC-EXIST", 3, 2000, &["Beast"]))
        .security(0, &["SEC-EXIST"])
        .hand(0, &[ID, "RB-HAND", "PLAIN"])
        .deck(0, &["PLAIN"; 8])
        .deck(1, &["PLAIN"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;
    r.inject_trash(0, "ZX-TRASH");
    r.inject_trash(0, "PLAIN");

    r.place_on_field(1, "OPP-12K", Some(0));
    r.place_on_field(1, "OPP-13K", Some(0));

    r.play(0, 0).expect("TigerVespamon plays");

    // Step 1: optional union-zone pick of [Royal Base]/[Zaxon] Digimon from hand or trash.
    let pick = r.pending_selection_view().expect("union-zone placement pick");
    assert!(pick.is_optional);
    let mut cands: Vec<String> = r.prompt_card_candidates().into_iter().map(|(_, id)| id).collect();
    cands.sort();
    assert_eq!(
        cands,
        vec!["RB-HAND".to_string(), "ZX-TRASH".to_string()],
        "only [Royal Base] and [Zaxon] Digimon from hand or trash may be offered"
    );
    r.choose_prompt_card("ZX-TRASH", None)
        .expect("place ZX-TRASH face up at bottom of security");

    // ZX-TRASH is placed face up at the bottom of security (index 0).
    assert_eq!(r.security_count(0), 2);
    let bot = &r.game.players[0].security[0];
    assert_eq!(bot.card_id(&r.game.card_data), "ZX-TRASH");
    assert!(
        r.game.players[0].face_up_security.contains(&bot.card_index),
        "placed security card must be face up"
    );

    // Step 2: mandatory bounce of 1 opponent Digimon with DP <= 12000 (OPP-12K only, NOT OPP-13K).
    let bounce = r.pending_selection_view().expect("bounce target selection");
    assert_eq!(bounce.kind, SelectionKind::OppField);
    assert!(!bounce.is_optional);
    assert_eq!(
        bounce.valid_action_ids.len(),
        1,
        "only OPP-12K (12000 <= 12000) qualifies; OPP-13K (13000) is excluded"
    );
    r.execute_action(0, bounce.valid_action_ids[0])
        .expect("bounce OPP-12K");
    r.auto_resolve().expect("finish bounce");

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-13K"
    );
    assert!(
        r.game.players[1]
            .hand
            .iter()
            .any(|c| c.card_id(&r.game.card_data) == "OPP-12K"),
        "OPP-12K must be returned to opponent's hand"
    );
}

#[test]
fn bt23_045_on_play_declining_security_placement_does_not_bounce() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-045 YAML loads")
        .add_card(digimon("RB-HAND", 4, 4000, &["Royal Base"]))
        .add_card(digimon("OPP-8K", 5, 8000, &["Beast"]))
        .add_card(digimon("FILL", 3, 2000, &["Beast"]))
        .hand(0, &[ID, "RB-HAND"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;
    r.place_on_field(1, "OPP-8K", Some(0));

    r.play(0, 0).expect("TigerVespamon plays");
    let pick = r.pending_selection_view().expect("placement pick");
    assert!(pick.is_optional);
    r.execute_action(0, PASS).expect("decline cost placement");
    r.auto_resolve().expect("resolve");

    assert_eq!(r.security_count(0), 0);
    assert_eq!(r.battle_area_size(1), 1, "declining cost must not bounce opponent Digimon");
}

#[test]
fn bt23_045_on_suspend_flips_top_face_up_security_and_unsuspends_without_opt() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-045 YAML loads")
        .add_card(digimon("ALLY", 4, 5000, &["Royal Base"]))
        .add_card(digimon("SEC-BOT", 3, 2000, &["Beast"]))
        .add_card(digimon("SEC-TOP", 3, 2000, &["Beast"]))
        .add_card(digimon("FILL", 3, 2000, &["Beast"]))
        .security(0, &["SEC-BOT", "SEC-TOP"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();

    let sec_bot = r.game.players[0].security[0].card_index;
    let sec_top = r.game.players[0].security[1].card_index;
    r.game.players[0].face_up_security.insert(sec_bot);
    r.game.players[0].face_up_security.insert(sec_top);

    let tiger = r.place_on_field(0, ID, Some(0));
    let ally = r.place_on_field(0, "ALLY", Some(0));
    r.game.players[0].battle_area[ally.index as usize].is_suspended = true;

    // First suspend -> optional trigger flips SEC-TOP face down, then unsuspend TigerVespamon itself.
    r.game.suspend(tiger);
    let gate1 = r
        .pending_selection_view()
        .expect("on_suspend optional trigger opens");
    assert_eq!(gate1.kind, SelectionKind::Replacement);
    assert!(gate1.is_optional);
    let accept1 = gate1
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("accept action");
    r.execute_action(0, accept1).expect("accept on_suspend trigger");

    let target1 = r.pending_selection_view().expect("select own Digimon to unsuspend");
    assert_eq!(target1.kind, SelectionKind::OwnField);
    assert!(!target1.is_optional);
    r.execute_action(0, OWN_FIELD_START + tiger.index as u16)
        .expect("unsuspend TigerVespamon");

    assert!(!r.game.players[0].battle_area[tiger.index as usize].is_suspended);
    assert!(!r.game.players[0].face_up_security.contains(&sec_top));
    assert!(r.game.players[0].face_up_security.contains(&sec_bot));

    // Second suspend SAME TURN -> NOT Once Per Turn; flips SEC-BOT face down and unsuspends ALLY.
    r.game.suspend(tiger);
    let gate2 = r
        .pending_selection_view()
        .expect("second on_suspend same turn still fires (not OPT)");
    assert_eq!(gate2.kind, SelectionKind::Replacement);
    let accept2 = gate2
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("accept action");
    r.execute_action(0, accept2).expect("accept second on_suspend");

    let target2 = r.pending_selection_view().expect("select own Digimon to unsuspend");
    assert_eq!(target2.kind, SelectionKind::OwnField);
    r.execute_action(0, OWN_FIELD_START + ally.index as u16)
        .expect("unsuspend ALLY");

    assert!(!r.game.players[0].battle_area[ally.index as usize].is_suspended);
    assert!(r.game.players[0].battle_area[tiger.index as usize].is_suspended);
    assert!(!r.game.players[0].face_up_security.contains(&sec_bot));

    // Third suspend with 0 face-up security -> unpayable, must not trigger.
    r.game.players[0].battle_area[tiger.index as usize].is_suspended = false;
    r.game.suspend(tiger);
    assert!(
        r.pending_selection().is_none(),
        "no face-up security remaining means on_suspend trigger must not offer"
    );
    assert!(r.game.players[0].battle_area[tiger.index as usize].is_suspended);
}
