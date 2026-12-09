//! EX10-004 Cupimon — Digi-Egg, Lv.2, Purple, Mini Angel.
//!
//! Inherited: [Your Turn] [Once Per Turn] When any of your Digimon with
//! [Lucemon] in their names move from the breeding area to the battle area,
//! by trashing 1 card in your hand, <Draw 1> and gain 1 memory.

use digimon_dsl::compiled::{CompiledClause, CompiledScope, CompiledTiming};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};

fn make_mon(id: &str, name: &str, level: u8, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(5000);
    c.play_cost = 5;
    c.colors = vec![color];
    c
}

fn setup() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-004")
        .expect("EX10-004 YAML compiles")
        .add_card(make_mon("LUCEMON-TEST", "Lucemon", 3, CardColor::Yellow))
        .add_card(make_mon("OTHER-MON", "Agumon", 3, CardColor::Red))
        .add_card(make_mon("CARRIER", "Carrier", 4, CardColor::Purple))
        .add_card(make_mon("PAD", "Pad", 3, CardColor::Purple))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Breeding);
    r.set_turn(2);
    r
}

#[test]
fn ex10_004_metadata_and_inherited_on_move_opt_shape() {
    let r = setup();
    let card = r.compiled_card("EX10-004").expect("EX10-004 compiled");
    assert_eq!(card.name, "Cupimon");
    assert_eq!(card.level, Some(2));
    let has_clause = card.effects.iter().any(|c| {
        matches!(
            c,
            CompiledClause::Triggered(t)
                if t.scope == CompiledScope::Inherited
                    && t.when.contains(&CompiledTiming::OnMove)
                    && t.once_per_turn
                    && t.optional
        )
    });
    assert!(has_clause, "EX10-004 must have inherited [OPT] on_move clause");
}

#[test]
fn ex10_004_lucemon_moving_from_breeding_triggers_trash_draw_and_memory() {
    let mut r = setup();
    r.add_to_hand(0, "PAD");
    r.place_in_breeding(0, "LUCEMON-TEST");
    // Place EX10-004 under the moving Lucemon in breeding.
    let egg_idx = r
        .game
        .card_data
        .iter()
        .position(|c| c.card_id == "EX10-004")
        .expect("EX10-004 registered");
    let egg = digimon_engine::card_source::CardSource::new(
        egg_idx,
        0,
        r.game.next_card_index(),
    );
    r.game.players[0]
        .breeding_area
        .as_mut()
        .expect("breeding present")
        .card_sources
        .insert(0, egg);

    let hand_before = r.hand_size(0);
    let mem_before = r.memory();
    let trash_before = r.trash_size(0);

    assert!(r.move_from_breeding(0));
    assert!(
        r.pending_selection().is_some(),
        "moving Lucemon with EX10-004 source must prompt optional trigger"
    );
    r.accept_optional_trigger().expect("accept outer prompt");
    let v = r.pending_selection_view().expect("hand trash prompt");
    r.execute_action(v.selecting_player, v.valid_action_ids[0])
        .expect("trash 1 card from hand");

    assert!(r.pending_selection().is_none());
    assert_eq!(r.trash_size(0), trash_before + 1, "1 hand card trashed");
    assert_eq!(r.hand_size(0), hand_before, "trashed 1 then drew 1");
    assert_eq!(r.memory(), mem_before + 1, "gained 1 memory");
}

#[test]
fn ex10_004_declining_cost_does_not_trash_draw_or_gain_memory() {
    let mut r = setup();
    r.add_to_hand(0, "PAD");
    r.place_stack(0, &["EX10-004", "CARRIER"]);
    r.place_in_breeding(0, "LUCEMON-TEST");

    let hand_before = r.hand_size(0);
    let mem_before = r.memory();
    let trash_before = r.trash_size(0);

    assert!(r.move_from_breeding(0));
    r.decline_optional_trigger().expect("decline trigger");

    assert!(r.pending_selection().is_none());
    assert_eq!(r.trash_size(0), trash_before);
    assert_eq!(r.hand_size(0), hand_before);
    assert_eq!(r.memory(), mem_before);
}

#[test]
fn ex10_004_non_lucemon_moving_does_not_trigger() {
    let mut r = setup();
    r.add_to_hand(0, "PAD");
    r.place_stack(0, &["EX10-004", "CARRIER"]);
    r.place_in_breeding(0, "OTHER-MON");

    let mem_before = r.memory();
    assert!(r.move_from_breeding(0));
    assert!(
        r.pending_selection().is_none(),
        "non-Lucemon moving must not trigger EX10-004"
    );
    assert_eq!(r.memory(), mem_before);
}
