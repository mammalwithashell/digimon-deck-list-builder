//! BT18-086 Lucemon: Larva — Digimon, Lv.6, White, DP 0, Cost 6 (Demon God, Mega, Virus).
//!
//! Printed text (official Bandai DB):
//! - [Security] You may play 1 [Lucemon] from your trash without paying the cost.
//! - [Breeding] [All Turns] When any of your [Lucemon: Satan Mode] would leave
//!   the battle area, by moving this Digimon to the battle area, they don't leave.
//! - [All Turns] While you have a non-white Digimon with [Lucemon] in its name,
//!   none of your 0 DP Digimon can be deleted.

use digimon_engine::action::space::{BREEDING_TARGET, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Expiry, GamePhase, ModifierType};
use digimon_engine::modifiers::ModifierEntry;
use digimon_engine::permanent::PermanentHandle;
use digimon_engine::replacement::ReplacementCause;

const ID: &str = "BT18-086";

fn digimon(id: &str, name: &str, level: u8, colors: &[CardColor], dp: i32) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.card_kind = CardKind::Digimon;
    c.colors = colors.to_vec();
    c.dp = Some(dp);
    c.play_cost = 5;
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT18-086 YAML loads")
        .add_card(digimon("LUCE-EXACT", "Lucemon", 3, &[CardColor::Yellow], 10000))
        .add_card(digimon(
            "LUCE-CHAOS",
            "Lucemon: Chaos Mode",
            5,
            &[CardColor::Purple],
            13000,
        ))
        .add_card(digimon(
            "LUCE-SATAN",
            "Lucemon: Satan Mode",
            7,
            &[CardColor::Purple],
            16000,
        ))
        .add_card(digimon(
            "LUCE-WHITE-DUAL",
            "Lucemon: Dual",
            5,
            &[CardColor::White, CardColor::Purple],
            10000,
        ))
        .add_card(digimon("AGUMON", "Agumon", 3, &[CardColor::Red], 2000))
        .add_card(digimon("ATTACKER", "Attacker", 5, &[CardColor::Red], 8000))
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .memory(5)
}

#[test]
fn bt18_086_security_plays_exact_lucemon_from_trash_free() {
    let mut r = builder().security(1, &[ID]).start();
    r.skip_mulligan();
    r.game.turn_count = 2;
    r.game.current_phase = GamePhase::Main;

    let attacker = r.place_on_field(0, "ATTACKER", Some(0));
    r.inject_trash(1, "LUCE-CHAOS");
    r.inject_trash(1, "LUCE-EXACT");

    let mem_before = r.memory();
    r.attack_player(attacker, 1, false);

    let sel = r
        .pending_selection_view()
        .expect("BT18-086 [Security] should offer optional trash selection to defender");
    assert_eq!(sel.selecting_player, 1);
    assert!(sel.is_optional);
    let non_pass: Vec<u16> = sel
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&a| a != PASS)
        .collect();
    assert_eq!(
        non_pass.len(),
        1,
        "only exact [Lucemon] should be selectable, not [Lucemon: Chaos Mode]"
    );

    r.execute_action(1, non_pass[0])
        .expect("defender picks [Lucemon] from trash");
    r.auto_resolve().expect("finish security resolution");

    assert_eq!(r.memory(), mem_before, "played without paying the cost");
    assert!(
        r.game.players[1]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "LUCE-EXACT"),
        "[Lucemon] entered defender's battle area"
    );
    assert!(
        r.game.players[1]
            .trash
            .iter()
            .any(|c| c.card_id(&r.game.card_data) == "LUCE-CHAOS"),
        "[Lucemon: Chaos Mode] remained in trash"
    );
}

#[test]
fn bt18_086_security_can_decline_or_skips_when_no_exact_lucemon_in_trash() {
    // Subcase A: exact [Lucemon] in trash, defender declines.
    let mut r1 = builder().security(1, &[ID]).start();
    r1.skip_mulligan();
    r1.game.turn_count = 2;
    r1.game.current_phase = GamePhase::Main;

    let attacker1 = r1.place_on_field(0, "ATTACKER", Some(0));
    r1.inject_trash(1, "LUCE-EXACT");
    r1.attack_player(attacker1, 1, false);

    let sel = r1
        .pending_selection_view()
        .expect("optional trash selection offered");
    assert_eq!(sel.selecting_player, 1);
    assert!(sel.is_optional);
    r1.execute_action(1, PASS).expect("defender declines");
    r1.auto_resolve().expect("finish security resolution");

    assert_eq!(r1.battle_area_size(1), 0, "declining plays nothing");
    assert!(
        r1.game.players[1]
            .trash
            .iter()
            .any(|c| c.card_id(&r1.game.card_data) == "LUCE-EXACT"),
        "[Lucemon] stays in trash after declining"
    );

    // Subcase B: only [Lucemon: Chaos Mode] in trash -> no selection opened.
    let mut r2 = builder().security(1, &[ID]).start();
    r2.skip_mulligan();
    r2.game.turn_count = 2;
    r2.game.current_phase = GamePhase::Main;

    let attacker2 = r2.place_on_field(0, "ATTACKER", Some(0));
    r2.inject_trash(1, "LUCE-CHAOS");
    r2.attack_player(attacker2, 1, false);

    assert!(
        r2.pending_selection().is_none(),
        "no exact [Lucemon] in trash -> no selection prompt"
    );
    assert_eq!(r2.battle_area_size(1), 0);
}

#[test]
fn bt18_086_breeding_moves_self_to_save_satan_mode_and_survives_zero_dp() {
    let mut r = builder().start();
    r.skip_mulligan();
    r.game.turn_count = 2;
    r.game.current_phase = GamePhase::Main;

    r.place_in_breeding(0, ID);
    let satan = r.place_on_field(0, "LUCE-SATAN", Some(0));

    r.game
        .delete_permanent_with_cause(satan, ReplacementCause::OpponentEffect);

    let sel = r
        .pending_selection_view()
        .expect("breeding replacement should be offered when Satan Mode would leave");
    assert_eq!(sel.selecting_player, 0);
    assert!(sel.is_optional);
    let accept = sel
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("accept action present");
    r.execute_action(0, accept)
        .expect("move BT18-086 from breeding to save Satan Mode");
    r.auto_resolve().expect("drain post-replacement checks");

    assert!(
        r.game.players[0].breeding_area.is_none(),
        "BT18-086 moved out of breeding area"
    );
    assert_eq!(
        r.battle_area_size(0),
        2,
        "Satan Mode stayed AND moved BT18-086 (0 DP) survived via its own aura"
    );
    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "LUCE-SATAN"),
        "[Lucemon: Satan Mode] did not leave"
    );
    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == ID),
        "BT18-086 is now in the battle area"
    );
}

#[test]
fn bt18_086_breeding_saves_multiple_satan_modes_simultaneously_but_not_others() {
    let mut r = builder().start();
    r.skip_mulligan();
    r.game.turn_count = 2;
    r.game.current_phase = GamePhase::Main;

    r.place_in_breeding(0, ID);
    let satan1 = r.place_on_field(0, "LUCE-SATAN", Some(0));
    let agu = r.place_on_field(0, "AGUMON", Some(0));
    let satan2 = r.place_on_field(0, "LUCE-SATAN", Some(0));

    r.game.delete_permanents_batch(
        vec![satan1, agu, satan2],
        ReplacementCause::OpponentEffect,
    );

    let sel = r
        .pending_selection_view()
        .expect("breeding replacement should be offered on simultaneous mass deletion");
    assert_eq!(sel.selecting_player, 0);
    let accept = sel
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("accept action present");
    r.execute_action(0, accept)
        .expect("accept breeding replacement");
    r.auto_resolve().expect("drain batch deletion");

    assert!(r.game.players[0].breeding_area.is_none());
    let satan_count = r.game.players[0]
        .battle_area
        .iter()
        .filter(|p| p.top_card().card_id(&r.game.card_data) == "LUCE-SATAN")
        .count();
    assert_eq!(satan_count, 2, "both [Lucemon: Satan Mode] were saved");
    assert!(
        !r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "AGUMON"),
        "non-matching Agumon was still deleted"
    );
    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == ID),
        "BT18-086 moved to battle area and survived"
    );
}

#[test]
fn bt18_086_breeding_saves_satan_mode_from_bounce_on_opponents_turn() {
    let mut r = builder().start();
    r.skip_mulligan();
    r.game.turn_count = 2;
    r.game.turn_player_idx = 1; // Opponent's turn ([All Turns])
    r.game.current_phase = GamePhase::Main;

    r.place_in_breeding(0, ID);
    let satan = r.place_on_field(0, "LUCE-SATAN", Some(0));

    r.game.return_to_hand(satan);

    let sel = r
        .pending_selection_view()
        .expect("breeding replacement should fire on hand bounce during opponent's turn");
    assert_eq!(sel.selecting_player, 0);
    let accept = sel
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("accept action present");
    r.execute_action(0, accept).expect("accept replacement");
    r.auto_resolve().expect("drain");

    assert!(r.game.players[0].breeding_area.is_none());
    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "LUCE-SATAN"),
        "Satan Mode was saved from hand bounce"
    );
    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == ID),
        "BT18-086 moved to battle area"
    );
}

#[test]
fn bt18_086_breeding_negative_gates_battle_area_non_satan_cannot_move_and_decline() {
    // Subcase A: BT18-086 in battle area (NOT breeding) -> does NOT trigger.
    let mut r1 = builder().start();
    r1.skip_mulligan();
    r1.place_on_field(0, ID, Some(0));
    let satan1 = r1.place_on_field(0, "LUCE-SATAN", Some(0));
    r1.game
        .delete_permanent_with_cause(satan1, ReplacementCause::OpponentEffect);
    assert!(
        r1.pending_selection().is_none(),
        "[Breeding] replacement must not fire when BT18-086 is in battle area"
    );

    // Subcase B: [Lucemon: Chaos Mode] leaving -> does NOT trigger.
    let mut r2 = builder().start();
    r2.skip_mulligan();
    r2.place_in_breeding(0, ID);
    let chaos = r2.place_on_field(0, "LUCE-CHAOS", Some(0));
    r2.game
        .delete_permanent_with_cause(chaos, ReplacementCause::OpponentEffect);
    assert!(
        r2.pending_selection().is_none(),
        "only [Lucemon: Satan Mode] triggers the replacement"
    );
    assert_eq!(r2.battle_area_size(0), 0);
    assert!(r2.game.players[0].breeding_area.is_some());

    // Subcase C: BT18-086 in breeding with CannotMove -> preflight blocks offer.
    let mut r3 = builder().start();
    r3.skip_mulligan();
    r3.place_in_breeding(0, ID);
    let breeding_handle = PermanentHandle {
        player: 0,
        index: BREEDING_TARGET as u8,
    };
    r3.game.modifiers.add(
        breeding_handle,
        ModifierEntry::simple(ModifierType::CannotMove, 1, Expiry::EndOfTurn, 1),
    );
    let satan3 = r3.place_on_field(0, "LUCE-SATAN", Some(0));
    r3.game
        .delete_permanent_with_cause(satan3, ReplacementCause::OpponentEffect);
    assert!(
        r3.pending_selection().is_none(),
        "CannotMove on breeding permanent must prevent offering the replacement"
    );
    assert_eq!(r3.battle_area_size(0), 0);
    assert!(r3.game.players[0].breeding_area.is_some());

    // Subcase D: Player declines -> Satan Mode leaves, BT18-086 stays in breeding.
    let mut r4 = builder().start();
    r4.skip_mulligan();
    r4.place_in_breeding(0, ID);
    let satan4 = r4.place_on_field(0, "LUCE-SATAN", Some(0));
    r4.game
        .delete_permanent_with_cause(satan4, ReplacementCause::OpponentEffect);
    let _sel = r4
        .pending_selection_view()
        .expect("replacement offered before decline");
    r4.execute_action(0, PASS).expect("decline replacement");
    r4.auto_resolve().expect("drain");
    assert_eq!(r4.battle_area_size(0), 0, "Satan Mode left after declining");
    assert!(
        r4.game.players[0].breeding_area.is_some(),
        "BT18-086 stayed in breeding after declining"
    );
}

#[test]
fn bt18_086_all_turns_protects_zero_dp_digimon_from_rule_check_effect_and_battle() {
    let mut r = builder().start();
    r.skip_mulligan();
    r.game.turn_count = 2;
    r.game.turn_player_idx = 1; // Opponent's turn ([All Turns])
    r.game.current_phase = GamePhase::Main;

    let larva = r.place_on_field(0, ID, Some(0));
    let _lucemon = r.place_on_field(0, "LUCE-CHAOS", Some(0));
    let zeroed_ally = r.place_on_field(0, "AGUMON", Some(0));
    let normal_ally = r.place_on_field(0, "ATTACKER", Some(0));

    // Reduce Agumon's DP to 0.
    r.game.modifiers.add(
        zeroed_ally,
        ModifierEntry::simple(ModifierType::ChangeDp, -10_000, Expiry::EndOfTurn, 1),
    );
    // 1. Rule check must leave both 0 DP Digimon alive and not declare a loop/draw.
    r.game.drain_effect_queue();
    assert!(!r.game_over(), "0 DP immunity must not trigger infinite-loop draw");
    assert_eq!(r.effective_dp(larva), Some(0));
    assert_eq!(r.effective_dp(zeroed_ally), Some(0));
    assert_eq!(r.battle_area_size(0), 4);

    // 2. Effect deletion on 0 DP Digimon is prevented.
    r.game
        .delete_permanent_with_cause(zeroed_ally, ReplacementCause::OpponentEffect);
    r.game
        .delete_permanent_with_cause(larva, ReplacementCause::OpponentEffect);
    assert_eq!(r.battle_area_size(0), 4, "effect deletion prevented for 0 DP Digimon");

    // 3. Battle deletion on 0 DP Digimon is prevented (official Q&A).
    r.game
        .delete_permanent_with_cause(zeroed_ally, ReplacementCause::Battle);
    r.game
        .delete_permanent_with_cause(larva, ReplacementCause::Battle);
    assert_eq!(r.battle_area_size(0), 4, "battle deletion prevented for 0 DP Digimon");

    // 4. Non-0 DP Digimon is NOT protected.
    r.game
        .delete_permanent_with_cause(normal_ally, ReplacementCause::OpponentEffect);
    assert_eq!(r.battle_area_size(0), 3, "non-0 DP Digimon can still be deleted");
    assert!(
        !r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "ATTACKER")
    );
}

#[test]
fn bt18_086_all_turns_requires_non_white_lucemon_and_battle_area() {
    // Subcase A: Only White BT18-086 (no non-white Lucemon) -> deleted by 0 DP rule check.
    let mut r1 = builder().start();
    r1.skip_mulligan();
    r1.place_on_field(0, ID, Some(0));
    r1.game.drain_effect_queue();
    assert_eq!(
        r1.battle_area_size(0),
        0,
        "without a non-white [Lucemon], 0 DP BT18-086 is deleted by rule check"
    );

    // Subcase B: White/Purple dual-color Lucemon IS white, so NOT non-white -> deleted.
    let mut r2 = builder().start();
    r2.skip_mulligan();
    r2.place_on_field(0, ID, Some(0));
    r2.place_on_field(0, "LUCE-WHITE-DUAL", Some(0));
    r2.game.drain_effect_queue();
    assert_eq!(
        r2.battle_area_size(0),
        1,
        "dual-color White/Purple [Lucemon] does not satisfy 'non-white'"
    );
    assert!(
        !r2.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r2.game.card_data) == ID)
    );

    // Subcase C: BT18-086 in breeding area does NOT grant 0 DP deletion immunity in battle area.
    let mut r3 = builder().start();
    r3.skip_mulligan();
    r3.place_in_breeding(0, ID);
    r3.place_on_field(0, "LUCE-CHAOS", Some(0));
    let zeroed = r3.place_on_field(0, "AGUMON", Some(0));
    r3.game.modifiers.add(
        zeroed,
        ModifierEntry::simple(ModifierType::ChangeDp, -10_000, Expiry::EndOfTurn, 1),
    );
    r3.game.drain_effect_queue();
    assert_eq!(
        r3.battle_area_size(0),
        1,
        "BT18-086's [All Turns] aura is inactive while in breeding area"
    );
    assert!(
        !r3.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r3.game.card_data) == "AGUMON")
    );
}
