//! BT23-043 CannonBeemon — Digimon, Lv.5, Green/Black, DP 8000, Cost 8
//! (Cyborg, X Antibody, Royal Base, CS, Insectoid).
//!
//! Printed:
//! - Standard digivolve: Green Lv.4 / Cost 4 OR Black Lv.4 / Cost 4.
//! - Alt digivolve: [Digivolve] Lv.4 w/[Royal Base]/[CS] trait: Cost 3.
//! - {Security} [Opponent's Turn] All of your Digimon with the [Royal Base]
//!   trait gain <Blocker>.
//! - [All Turns] [Once Per Turn] When this Digimon would leave the battle area
//!   other than by your effects, by flipping your top face-up security card
//!   face down, it doesn't leave.
//! - Inherited: [All Turns] [Once Per Turn] When any of your [Royal Base]
//!   trait Digimon would leave the battle area other than by your effects, by
//!   flipping your top face-up security card face down, 1 of those Digimon
//!   doesn't leave.

use crate::alt_digivolve_support::*;
use digimon_engine::action::space::{PASS, REPLACEMENT_ACCEPT};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::SelectionKind;

const ID: &str = "BT23-043";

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
fn bt23_043_digivolve_routes_and_cost_choice() {
    assert_single_route(ID, base("G4", "Green Champ", 4, &[GREEN], &["Beast"]), 4);
    assert_single_route(ID, base("K4", "Black Champ", 4, &[BLACK], &["Beast"]), 4);
    assert_single_route(ID, base("RB4-B", "Blue RB", 4, &[BLUE], &["Royal Base"]), 3);
    assert_single_route(ID, base("CS4-B", "Blue CS", 4, &[BLUE], &["CS"]), 3);
    assert_cost_choice(ID, base("RB4-G", "Green RB", 4, &[GREEN], &["Royal Base"]), 3, 4);
    assert_cost_choice(ID, base("CS4-K", "Black CS", 4, &[BLACK], &["CS"]), 3, 4);
    assert_not_offered(ID, base("B4", "Blue Champ", 4, &[BLUE], &["Beast"]));
}

#[test]
fn bt23_043_security_face_up_grants_blocker_on_opponents_turn_only() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-043 YAML loads")
        .add_card(digimon("RB", 4, 4000, &["Royal Base"]))
        .add_card(digimon("PLAIN", 4, 4000, &["Beast"]))
        .security(0, &[ID])
        .deck(0, &["PLAIN"; 8])
        .start();
    r.skip_mulligan();

    let rb = r.place_on_field(0, "RB", Some(0));
    let plain = r.place_on_field(0, "PLAIN", Some(0));

    // Face-down in security -> no Blocker even on opponent's turn.
    r.game.turn_player_idx = 1;
    r.game.tick_declarative_effects();
    assert!(!r.game.has_keyword(rb, Keyword::Blocker));

    // Face-up in security on opponent's turn -> Royal Base gains Blocker, plain does not.
    let idx = r.game.players[0].security[0].card_index;
    r.game.players[0].face_up_security.insert(idx);
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(rb, Keyword::Blocker));
    assert!(!r.game.has_keyword(plain, Keyword::Blocker));

    // On your own turn -> Blocker turns off.
    r.game.turn_player_idx = 0;
    r.game.tick_declarative_effects();
    assert!(!r.game.has_keyword(rb, Keyword::Blocker));
}

#[test]
fn bt23_043_self_leave_prevention_flips_top_face_up_security_face_down_opt() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-043 YAML loads")
        .add_card(digimon("SEC-BOT", 3, 2000, &["Beast"]))
        .add_card(digimon("SEC-TOP", 3, 2000, &["Beast"]))
        .add_card(digimon("FILL", 3, 2000, &["Beast"]))
        .security(0, &["SEC-BOT", "SEC-TOP"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .start();
    r.skip_mulligan();

    let sec_bot = r.game.players[0].security[0].card_index;
    let sec_top = r.game.players[0].security[1].card_index;
    r.game.players[0].face_up_security.insert(sec_bot);
    r.game.players[0].face_up_security.insert(sec_top);

    let cannon = r.place_on_field(0, ID, Some(0));

    // First opponent-effect deletion -> replacement offered; accept flips top face-up security face down.
    r.game
        .delete_permanent_with_cause(cannon, ReplacementCause::OpponentEffect);
    let view = r
        .pending_selection_view()
        .expect("leave replacement must be offered");
    assert_eq!(view.kind, SelectionKind::Replacement);
    assert!(view.is_optional);
    r.execute_action(0, REPLACEMENT_ACCEPT)
        .expect("accept leave prevention");
    r.auto_resolve().expect("finish prevented deletion");

    assert_eq!(r.battle_area_size(0), 1, "CannonBeemon must remain on field");
    assert!(
        !r.game.players[0].face_up_security.contains(&sec_top),
        "top face-up security card must flip face down"
    );
    assert!(
        r.game.players[0].face_up_security.contains(&sec_bot),
        "lower face-up security card must stay face up"
    );

    // Second opponent-effect deletion same turn -> OPT prevents a second offer.
    r.game
        .delete_permanent_with_cause(cannon, ReplacementCause::OpponentEffect);
    assert!(
        r.pending_selection().is_none(),
        "OPT prevents a second leave prevention offer in the same turn"
    );
    assert_eq!(r.battle_area_size(0), 0, "CannonBeemon is deleted on second attempt");
    assert!(
        r.game.players[0].face_up_security.contains(&sec_bot),
        "second face-up security card is untouched"
    );
}

#[test]
fn bt23_043_self_leave_prevention_ignores_own_effect_and_requires_face_up_security() {
    // Own-effect removal must not offer prevention even with face-up security.
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-043 YAML loads")
        .add_card(digimon("SEC", 3, 2000, &["Beast"]))
        .security(0, &["SEC"])
        .deck(0, &["SEC"; 8])
        .start();
    r.skip_mulligan();
    let sec_idx = r.game.players[0].security[0].card_index;
    r.game.players[0].face_up_security.insert(sec_idx);

    let cannon = r.place_on_field(0, ID, Some(0));
    r.game
        .delete_permanent_with_cause(cannon, ReplacementCause::OwnEffect);
    assert!(
        r.pending_selection().is_none(),
        "own-effect deletion must not trigger other-than-by-your-effects prevention"
    );
    assert_eq!(r.battle_area_size(0), 0);
    assert!(r.game.players[0].face_up_security.contains(&sec_idx));

    // Face-down-only security must not offer prevention on opponent-effect removal.
    let mut r2 = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-043 YAML loads")
        .add_card(digimon("SEC", 3, 2000, &["Beast"]))
        .security(0, &["SEC"])
        .deck(0, &["SEC"; 8])
        .start();
    r2.skip_mulligan();
    let cannon2 = r2.place_on_field(0, ID, Some(0));
    r2.game
        .delete_permanent_with_cause(cannon2, ReplacementCause::OpponentEffect);
    assert!(
        r2.pending_selection().is_none(),
        "no face-up security means replacement is unpayable and must not be offered"
    );
    assert_eq!(r2.battle_area_size(0), 0);
}

#[test]
fn bt23_043_inherited_protects_royal_base_digimon_only_opt_and_can_decline() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-043 YAML loads")
        .add_card(digimon("HOST", 6, 12000, &["Royal Base"]))
        .add_card(digimon("RB-ALLY", 4, 4000, &["Royal Base"]))
        .add_card(digimon("PLAIN", 4, 4000, &["Beast"]))
        .add_card(digimon("SEC-1", 3, 2000, &["Beast"]))
        .add_card(digimon("SEC-2", 3, 2000, &["Beast"]))
        .security(0, &["SEC-1", "SEC-2"])
        .deck(0, &["SEC-1"; 8])
        .deck(1, &["SEC-1"; 8])
        .start();
    r.skip_mulligan();

    let s1 = r.game.players[0].security[0].card_index;
    let s2 = r.game.players[0].security[1].card_index;
    r.game.players[0].face_up_security.insert(s1);
    r.game.players[0].face_up_security.insert(s2);

    let _host = r.place_stack(0, &[ID, "HOST"]);
    let rb_ally = r.place_on_field(0, "RB-ALLY", Some(0));
    let plain = r.place_on_field(0, "PLAIN", Some(0));

    // Non-[Royal Base] ally is not protected.
    r.game
        .delete_permanent_with_cause(plain, ReplacementCause::OpponentEffect);
    assert!(r.pending_selection().is_none(), "non-Royal Base Digimon must not trigger ESS");
    assert_eq!(r.battle_area_size(0), 2);

    // Own-effect deletion of [Royal Base] ally is not protected.
    let rb_ally_handle = digimon_engine::permanent::PermanentHandle {
        player: 0,
        index: rb_ally.index,
    };
    r.game
        .delete_permanent_with_cause(rb_ally_handle, ReplacementCause::OwnEffect);
    assert!(r.pending_selection().is_none(), "own effect must not trigger ESS");
    assert_eq!(r.battle_area_size(0), 1);

    // Place a fresh [Royal Base] ally and verify opponent-effect protection + OPT.
    let rb_ally2 = r.place_on_field(0, "RB-ALLY", Some(0));
    r.game
        .delete_permanent_with_cause(rb_ally2, ReplacementCause::OpponentEffect);
    let view = r
        .pending_selection_view()
        .expect("inherited leave prevention must offer for [Royal Base] ally");
    assert_eq!(view.kind, SelectionKind::Replacement);
    assert!(view.is_optional);
    r.execute_action(0, REPLACEMENT_ACCEPT)
        .expect("accept inherited leave prevention");
    r.auto_resolve().expect("finish prevented deletion");

    assert_eq!(r.battle_area_size(0), 2, "RB-ALLY survives");
    assert!(!r.game.players[0].face_up_security.contains(&s2));
    assert!(r.game.players[0].face_up_security.contains(&s1));

    // Second opponent-effect deletion same turn -> OPT blocks re-use.
    r.game
        .delete_permanent_with_cause(rb_ally2, ReplacementCause::OpponentEffect);
    assert!(r.pending_selection().is_none(), "ESS OPT prevents second save");
    assert_eq!(r.battle_area_size(0), 1);
    assert!(r.game.players[0].face_up_security.contains(&s1));

    // Verify declining with PASS lets the leave proceed without flipping security.
    r.end_turn();
    let rb_ally3 = r.place_on_field(0, "RB-ALLY", Some(0));
    r.game
        .delete_permanent_with_cause(rb_ally3, ReplacementCause::OpponentEffect);
    let decline_view = r
        .pending_selection_view()
        .expect("ESS resets on next turn");
    assert_eq!(decline_view.kind, SelectionKind::Replacement);
    r.execute_action(0, PASS).expect("decline ESS");
    r.auto_resolve().expect("finish unprevented deletion");
    assert_eq!(r.battle_area_size(0), 1, "declined ally leaves battle area");
    assert!(r.game.players[0].face_up_security.contains(&s1), "security not flipped on decline");
}
