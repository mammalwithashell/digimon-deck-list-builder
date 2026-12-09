//! EX11-034 QueenBeemon — Digimon, Lv.6, Green/Black, DP 12000, Cost 12
//! (Cyborg, X Antibody, Royal Base, LIBERATOR, Insectoid).
//!
//! Printed:
//! - Standard digivolve: Green Lv.5 / Cost 4 OR Black Lv.5 / Cost 4.
//! - Alt digivolve: [Digivolve] Lv.5 w/[Royal Base] trait: Cost 3.
//! - [On Play] [When Digivolving] [When Attacking] [Once Per Turn] You may
//!   place 1 [Royal Base] trait card from your hand or trash face up as the
//!   top or bottom security card. Then, delete up to 8 play cost's total worth
//!   of your opponent's Digimon. For each of your face-up security cards, add
//!   2 to this effect's play cost maximum.
//! - [When Digivolving] [When Attacking] [Once Per Turn] You may play 1 card
//!   with [Royal Base] in its text from your hand. For each of your face-up
//!   security cards, reduce this effect's paid play cost by 1.

use crate::alt_digivolve_support::*;
use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, PlaySource};
use digimon_engine::selection::SelectionKind;

const ID: &str = "EX11-034";

fn digimon_with_cost(id: &str, level: u8, play_cost: u16, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.level = Some(level);
    c.dp = Some(4000);
    c.play_cost = play_cost;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn ex11_034_digivolve_routes_and_cost_choice() {
    assert_single_route(ID, base("G5", "Green Ult", 5, &[GREEN], &["Beast"]), 4);
    assert_single_route(ID, base("K5", "Black Ult", 5, &[BLACK], &["Beast"]), 4);
    assert_single_route(ID, base("RB5-B", "Blue RB", 5, &[BLUE], &["Royal Base"]), 3);
    assert_cost_choice(ID, base("RB5-G", "Green RB", 5, &[GREEN], &["Royal Base"]), 3, 4);
    assert_not_offered(ID, base("B5", "Blue Ult", 5, &[BLUE], &["Beast"]));
}

#[test]
fn ex11_034_on_play_places_royal_base_face_up_and_scales_delete_budget() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-034 YAML loads")
        .add_card(digimon_with_cost("RB-HAND", 4, 4, &["Royal Base"]))
        .add_card(digimon_with_cost("OPP-6A", 4, 6, &["Beast"]))
        .add_card(digimon_with_cost("OPP-6B", 4, 6, &["Beast"]))
        .add_card(digimon_with_cost("SEC-UP", 3, 3, &["Beast"]))
        .add_card(digimon_with_cost("FILL", 3, 3, &["Beast"]))
        .security(0, &["SEC-UP"])
        .hand(0, &[ID, "RB-HAND"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(15)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    // 1 face-up security card already present (base 8 + 2 = 10; not enough for 6 + 6 = 12).
    let existing_sec = r.game.players[0].security[0].card_index;
    r.game.players[0].face_up_security.insert(existing_sec);

    r.place_on_field(1, "OPP-6A", Some(0));
    r.place_on_field(1, "OPP-6B", Some(0));

    r.play(0, 0).expect("QueenBeemon plays");

    // Step 1: optional union-zone pick of [Royal Base] card from hand/trash.
    let pick_rb = r.pending_selection_view().expect("Royal Base placement pick");
    assert!(pick_rb.is_optional);
    let rb_action = pick_rb
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("RB-HAND offered");
    r.execute_action(0, rb_action).expect("pick RB-HAND");

    // Step 2: Top or Bottom of security choice.
    let pos_choice = r.pending_selection_view().expect("Top/Bottom choice");
    assert_eq!(pos_choice.kind, SelectionKind::EffectChoice);
    r.execute_action(0, pos_choice.valid_action_ids[0])
        .expect("place on top of security");

    // RB-HAND is now face up in security, raising face-up security count to 2 (budget 8 + 4 = 12).
    assert_eq!(r.security_count(0), 2);
    let top_sec = r.game.players[0].security.last().expect("top security");
    assert_eq!(top_sec.card_id(&r.game.card_data), "RB-HAND");
    assert!(r.game.players[0]
        .face_up_security
        .contains(&top_sec.card_index));

    // Step 3: play-cost budget delete (budget = 12 -> can delete both cost-6 Digimon).
    let del1 = r.pending_selection_view().expect("first budget delete pick");
    let first_victim = del1
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("first cost-6 Digimon");
    r.execute_action(0, first_victim)
        .expect("pick first cost-6 Digimon");

    let del2 = r.pending_selection_view().expect("second budget delete pick");
    let second_victim = del2
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("second cost-6 Digimon fits remaining budget 6");
    r.execute_action(0, second_victim)
        .expect("pick second cost-6 Digimon");
    r.auto_resolve().expect("finish deletion");

    assert!(
        r.game.players[1].battle_area.is_empty(),
        "both cost-6 opponent Digimon must be deleted with 2 face-up security (budget 12)"
    );
}

#[test]
fn ex11_034_declining_placement_still_deletes_within_base_budget() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-034 YAML loads")
        .add_card(digimon_with_cost("RB-HAND", 4, 4, &["Royal Base"]))
        .add_card(digimon_with_cost("OPP-8", 5, 8, &["Beast"]))
        .add_card(digimon_with_cost("OPP-9", 6, 9, &["Beast"]))
        .add_card(digimon_with_cost("FILL", 3, 3, &["Beast"]))
        .hand(0, &[ID, "RB-HAND"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(15)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    r.place_on_field(1, "OPP-8", Some(0));
    r.place_on_field(1, "OPP-9", Some(0));

    r.play(0, 0).expect("QueenBeemon plays");

    // Decline placement (PASS); mandatory budget delete still runs with base budget 8.
    let pick_rb = r.pending_selection_view().expect("Royal Base placement pick");
    assert!(pick_rb.is_optional);
    r.execute_action(0, PASS).expect("decline placement");

    let del = r.pending_selection_view().expect("budget delete runs after decline");
    let non_pass: Vec<u16> = del
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&a| a != PASS)
        .collect();
    assert_eq!(non_pass.len(), 1, "only OPP-8 (cost 8 <= 8) fits base budget");
    r.execute_action(0, non_pass[0]).expect("delete OPP-8");
    r.auto_resolve().expect("finish deletion");

    assert_eq!(r.game.players[1].battle_area.len(), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-9"
    );
}

#[test]
fn ex11_034_when_digivolving_plays_royal_base_text_card_with_cost_reduced_per_face_up_security() {
    let mut rb_text = digimon_with_cost("RB-TEXT", 4, 5, &["Beast"]);
    rb_text.effect_text = "When this Digimon references [Royal Base] in its text.".to_string();

    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-034 YAML loads")
        .add_card(digimon_with_cost("G5", 5, 7, &["Beast"]))
        .add_card(rb_text)
        .add_card(digimon_with_cost("PLAIN", 4, 5, &["Beast"]))
        .add_card(digimon_with_cost("SEC-1", 3, 3, &["Beast"]))
        .add_card(digimon_with_cost("SEC-2", 3, 3, &["Beast"]))
        .add_card(digimon_with_cost("FILL", 3, 3, &["Beast"]))
        .security(0, &["SEC-1", "SEC-2"])
        .hand(0, &[ID, "RB-TEXT", "PLAIN"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    // Mark both security cards face up -> cost reduction of 2.
    let sec_indices: Vec<_> = r.game.players[0]
        .security
        .iter()
        .map(|s| s.card_index)
        .collect();
    for idx in sec_indices {
        r.game.players[0].face_up_security.insert(idx);
    }

    let g5 = r.place_on_field(0, "G5", Some(0));
    r.game
        .digivolve_from_hand(0, 0, g5.index as usize, PlaySource::ByHand);

    let mut saw_hand_pick = false;
    for _ in 0..8 {
        let Some(v) = r.pending_selection_view() else {
            break;
        };
        if v.kind == SelectionKind::Hand {
            saw_hand_pick = true;
            let non_pass: Vec<u16> = v
                .valid_action_ids
                .iter()
                .copied()
                .filter(|&a| a != PASS)
                .collect();
            assert_eq!(non_pass.len(), 1, "only RB-TEXT matches [Royal Base] in text");
            r.execute_action(v.selecting_player, non_pass[0])
                .expect("pick RB-TEXT");
        } else {
            let a = v
                .valid_action_ids
                .iter()
                .copied()
                .find(|&a| a != PASS)
                .unwrap_or(PASS);
            r.execute_action(v.selecting_player, a)
                .expect("advance trigger/selection");
        }
    }

    assert!(saw_hand_pick, "When Digivolving play clause must offer RB-TEXT");
    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "RB-TEXT"),
        "RB-TEXT must be played to the battle area"
    );
    // 10 - 4 (digivolve) - (5 - 2) (cost 5 reduced by 2 face-up security) = 3.
    assert_eq!(r.memory(), 3);
}
