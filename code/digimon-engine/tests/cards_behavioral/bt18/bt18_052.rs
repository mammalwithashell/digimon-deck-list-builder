//! BT18-052 CannonBeemon — Digimon, Lv.5, Green/Black, DP 8000, Cost 8
//! (Cyborg, X Antibody, Royal Base, Insectoid).
//!
//! Printed:
//! - Standard digivolve: Green Lv.4 / Cost 4 OR Black Lv.4 / Cost 4.
//! - Alt digivolve: [Digivolve] Lv.4 w/[Royal Base] trait: Cost 3.
//! - {Security} [Opponent's Turn] All of your [Royal Base] trait Digimon gain
//!   <Blocker>.
//! - [On Play] [When Digivolving] For each of your face-up security cards,
//!   <De-Digivolve 1> 1 of your opponent's Digimon.
//! - Inherited: [All Turns] [Once Per Turn] When this Digimon deletes your
//!   opponent's Digimon in battle, trash their top security card.

use crate::alt_digivolve_support::*;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword};
use digimon_engine::selection::SelectionKind;

const ID: &str = "BT18-052";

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
fn bt18_052_digivolve_routes_and_cost_choice() {
    assert_single_route(ID, base("G4", "Green Champ", 4, &[GREEN], &["Beast"]), 4);
    assert_single_route(ID, base("K4", "Black Champ", 4, &[BLACK], &["Beast"]), 4);
    assert_single_route(ID, base("RB4-B", "Blue RB", 4, &[BLUE], &["Royal Base"]), 3);
    assert_cost_choice(ID, base("RB4-G", "Green RB", 4, &[GREEN], &["Royal Base"]), 3, 4);
    assert_not_offered(ID, base("B4", "Blue Champ", 4, &[BLUE], &["Beast"]));
}

#[test]
fn bt18_052_security_face_up_grants_blocker_on_opponents_turn_only() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT18-052 YAML loads")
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
fn bt18_052_on_play_de_digivolves_once_per_face_up_security_card() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT18-052 YAML loads")
        .add_card(digimon("LV3", 3, 2000, &["Beast"]))
        .add_card(digimon("LV4", 4, 4000, &["Beast"]))
        .add_card(digimon("LV5", 5, 7000, &["Beast"]))
        .add_card(digimon("SEC-1", 3, 2000, &["Beast"]))
        .add_card(digimon("SEC-2", 3, 2000, &["Beast"]))
        .add_card(digimon("SEC-3", 3, 2000, &["Beast"]))
        .security(0, &["SEC-1", "SEC-2", "SEC-3"])
        .hand(0, &[ID])
        .deck(0, &["LV3"; 8])
        .deck(1, &["LV3"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    // 2 of 3 security cards face up -> 2 separate <De-Digivolve 1> instances.
    let s0 = r.game.players[0].security[0].card_index;
    let s1 = r.game.players[0].security[1].card_index;
    r.game.players[0].face_up_security.insert(s0);
    r.game.players[0].face_up_security.insert(s1);

    let opp = r.place_stack(1, &["LV3", "LV4", "LV5"]);

    r.play(0, 0).expect("CannonBeemon plays");
    let pick = r.pending_selection_view().expect("select opponent Digimon");
    assert_eq!(pick.kind, SelectionKind::OppField);
    assert!(!pick.is_optional);
    r.execute_action(0, pick.valid_action_ids[0])
        .expect("de-digivolve opponent stack");

    // Per-instance <De-Digivolve 1> runs without a count-declaration prompt.
    assert!(
        r.pending_selection_view().is_none(),
        "for-each <De-Digivolve 1> must not install a count declaration prompt"
    );
    let stack = &r.game.players[1].battle_area[opp.index as usize].card_sources;
    assert_eq!(stack.len(), 1);
    assert_eq!(stack[0].card_id(&r.game.card_data), "LV3");
    assert_eq!(r.game.players[1].trash.len(), 2);
}

#[test]
fn bt18_052_inherited_all_turns_opt_trashes_opp_top_security_when_deleting_in_battle() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT18-052 YAML loads")
        .add_card(digimon("BIG", 6, 10000, &["Royal Base"]))
        .add_card(digimon("DEF1", 4, 3000, &["Beast"]))
        .add_card(digimon("DEF2", 4, 3000, &["Beast"]))
        .add_card(digimon("SEC-1", 3, 2000, &["Beast"]))
        .add_card(digimon("SEC-2", 3, 2000, &["Beast"]))
        .add_card(digimon("SEC-3", 3, 2000, &["Beast"]))
        .security(1, &["SEC-1", "SEC-2", "SEC-3"])
        .deck(0, &["SEC-1"; 8])
        .deck(1, &["SEC-1"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let attacker = r.place_stack(0, &[ID, "BIG"]);
    let def1 = r.place_on_field(1, "DEF1", Some(0));
    let def2 = r.place_on_field(1, "DEF2", Some(0));
    r.game.players[1].battle_area[def1.index as usize].is_suspended = true;
    r.game.players[1].battle_area[def2.index as usize].is_suspended = true;

    let _ = r.attack_digimon(attacker, def1, false);
    r.auto_resolve().expect("finish first battle");
    assert_eq!(
        r.security_count(1),
        2,
        "first battle deletion must trash opponent's top security card"
    );
    assert_eq!(
        r.game.players[1].trash.last().unwrap().card_id(&r.game.card_data),
        "SEC-3"
    );

    // Second battle deletion same turn -> OPT prevents a second security trash.
    r.game.players[0].battle_area[attacker.index as usize].is_suspended = false;
    let remaining_def = digimon_engine::permanent::PermanentHandle {
        player: 1,
        index: 0,
    };
    let _ = r.attack_digimon(attacker, remaining_def, false);
    r.auto_resolve().expect("finish second battle");
    assert_eq!(
        r.security_count(1),
        2,
        "Once Per Turn must prevent a second security trash in the same turn"
    );
}
