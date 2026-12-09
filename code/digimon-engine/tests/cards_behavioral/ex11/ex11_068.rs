//! EX11-068 Violet Inboots — Tamer, Purple, Cost 4 (LIBERATOR).
//!
//! Printed:
//! - [Start of Your Turn] If you have 2 or less memory, set it to 3.
//! - [Your Turn] When one of your [Ghost] trait Digimon attacks, by suspending
//!   this Tamer, <Draw 1> and trash 1 card in your hand. If attacking by
//!   <Execute>, it may digivolve into a [Ghost] trait Digimon card in the hand
//!   with the digivolution cost reduced by 2.
//! - [Security] Play this card without paying the cost.

use digimon_dsl::compiled::{CompiledClause, CompiledTiming};
use digimon_engine::action::space::{encode_attack, PASS, PLAY_HAND_START};
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword};
use digimon_engine::selection::{SelectionKind, TriggerSource};

const ID: &str = "EX11-068";

fn ghost_lv4(id: &str, with_execute: bool) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(4);
    c.dp = Some(5000);
    c.play_cost = 5;
    c.traits = vec!["Ghost".to_string()];
    if with_execute {
        c.keywords = vec![Keyword::Execute];
    }
    c
}

fn ghost_lv5(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(5);
    c.dp = Some(8000);
    c.play_cost = 7;
    c.traits = vec!["Ghost".to_string()];
    c.evo_costs = vec![EvoCost {
        card_color: CardColor::Purple as u8,
        level: 4,
        memory_cost: 4,
    }];
    c
}

fn plain_digimon(id: &str, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Red];
    c.level = Some(4);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.traits = vec!["Beast".to_string()];
    c
}

#[test]
fn ex11_068_start_of_turn_sets_memory_to_3_and_has_security_play() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-068 YAML loads")
        .add_card(plain_digimon("FILL", 3000))
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(1)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.place_on_field(0, ID, Some(0));

    let card = r.compiled_card(ID).expect("compiled");
    assert!(card.effects.iter().any(|c| matches!(
        c,
        CompiledClause::Triggered(t) if t.when.contains(&CompiledTiming::OnSecurity)
    )));

    r.game.enqueue_triggered(
        EffectTiming::StartOfYourTurn,
        TriggerSource::PlayerBattleArea(0),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 3, "memory <= 2 must be set to 3");

    r.game.memory = 4;
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourTurn,
        TriggerSource::PlayerBattleArea(0),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 4, "memory > 2 must remain unchanged");
}

#[test]
fn ex11_068_normal_ghost_attack_draws_and_trashes_without_digivolve() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-068 YAML loads")
        .add_card(ghost_lv4("GHOST4", false))
        .add_card(ghost_lv5("GHOST5"))
        .add_card(plain_digimon("DEF", 2000))
        .add_card(plain_digimon("FILL", 3000))
        .hand(0, &["GHOST5", "FILL"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let violet = r.place_on_field(0, ID, Some(0));
    let attacker = r.place_on_field(0, "GHOST4", Some(0));
    let defender = r.place_on_field(1, "DEF", Some(0));
    r.game.players[1].battle_area[defender.index as usize].is_suspended = true;

    let _ = r.attack_digimon(attacker, defender, false);

    let trig = r.pending_selection_view().expect("Violet triggers on Ghost attack");
    assert_eq!(trig.kind, SelectionKind::TriggerOrder);
    let accept = trig
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("accept Violet");
    r.execute_action(0, accept).expect("activate Violet");
    assert!(r.game.players[0].battle_area[violet.index as usize].is_suspended);

    // Mandatory trash 1 card in hand after drawing 1.
    let discard = r.pending_selection_view().expect("discard 1 prompt");
    assert_eq!(discard.kind, SelectionKind::Hand);
    assert!(!discard.is_optional);
    let fill_idx = r.game.players[0]
        .hand
        .iter()
        .position(|c| c.card_id(&r.game.card_data) == "FILL")
        .expect("FILL in hand");
    r.execute_action(0, PLAY_HAND_START + fill_idx as u16)
        .expect("discard FILL");

    // Normal attack (not <Execute>) -> NO digivolve selection offered.
    assert!(
        r.pending_selection_view().is_none(),
        "normal attack must NOT offer the <Execute> digivolve"
    );
    assert_eq!(
        r.game.players[0].battle_area[attacker.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "GHOST4"
    );
    assert_eq!(r.game.players[0].trash.len(), 1);
}

#[test]
fn ex11_068_execute_ghost_attack_draws_trashes_and_may_digivolve_cost_minus_2() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-068 YAML loads")
        .add_card(ghost_lv4("GHOST4-EXEC", true))
        .add_card(ghost_lv5("GHOST5"))
        .add_card(plain_digimon("DEF", 6000))
        .add_card(plain_digimon("FILL", 3000))
        .hand(0, &["GHOST5", "FILL"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(-1)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let violet = r.place_on_field(0, ID, Some(0));
    let attacker = r.place_on_field(0, "GHOST4-EXEC", Some(0));
    let defender = r.place_on_field(1, "DEF", Some(0));

    // End turn -> <Execute> offers an end-of-turn attack on unsuspended DEF (6000 DP).
    r.game.end_turn();
    let exec_attack = encode_attack(attacker.index as u16, defender.index as u16);
    let exec_sel = r.pending_selection_view().expect("<Execute> attack prompt");
    assert!(exec_sel.valid_action_ids.contains(&exec_attack));
    r.execute_action(0, exec_attack)
        .expect("attack DEF via <Execute>");

    // Accept Violet Inboots from TriggerOrder.
    let trig = r.pending_selection_view().expect("Violet triggers on Execute attack");
    assert_eq!(trig.kind, SelectionKind::TriggerOrder);
    let accept = trig
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("accept Violet");
    r.execute_action(0, accept).expect("activate Violet");
    assert!(r.game.players[0].battle_area[violet.index as usize].is_suspended);

    // Mandatory discard: trash FILL so GHOST5 stays in hand.
    let discard = r.pending_selection_view().expect("discard 1 prompt");
    assert_eq!(discard.kind, SelectionKind::Hand);
    assert!(!discard.is_optional);
    let fill_idx = r.game.players[0]
        .hand
        .iter()
        .position(|c| c.card_id(&r.game.card_data) == "FILL")
        .expect("FILL in hand");
    r.execute_action(0, PLAY_HAND_START + fill_idx as u16)
        .expect("discard FILL");

    // Attacking by <Execute> -> optional digivolve into GHOST5 with cost reduced by 2.
    let evo_pick = r
        .pending_selection_view()
        .expect("<Execute> attack must offer Ghost digivolve from hand");
    assert_eq!(evo_pick.kind, SelectionKind::Hand);
    assert!(evo_pick.is_optional);
    let non_pass: Vec<u16> = evo_pick
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&a| a != PASS)
        .collect();
    assert_eq!(non_pass.len(), 1, "only GHOST5 is offered for digivolve");
    r.execute_action(0, non_pass[0])
        .expect("digivolve attacker into GHOST5");
    r.auto_resolve().expect("finish attack and turn pass");

    // GHOST5 (8000 DP) beat DEF (6000 DP) — GHOST4-EXEC (5000 DP) would have lost.
    assert!(
        r.game.players[1].battle_area.is_empty(),
        "DEF (6000 DP) must be deleted in battle by digivolved GHOST5 (8000 DP)"
    );
    // GHOST5 was digivolved onto the attacker and then self-deleted by <Execute> into P0's trash.
    assert!(r.game.players[0]
        .trash
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "GHOST5"));
    // Memory: -1 - (4 - 2) = -3 -> turn passes to P1 with memory = +3 (not +5).
    assert_eq!(r.game.turn_player(), 1);
    assert_eq!(r.memory(), 3);
}
