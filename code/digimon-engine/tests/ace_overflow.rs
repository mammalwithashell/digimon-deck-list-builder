use digimon_engine::card_source::CardSource;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::StackPosition;
use digimon_engine::permanent::PermanentHandle;
use digimon_engine::selection::SourceSelectionRef;

fn ace_card(card_id: &str, card_name: &str) -> digimon_engine::CardData {
    let mut ace = make_test_card(card_id, card_name);
    ace.ace_overflow = Some(-4);
    ace
}

#[test]
fn ace_overflow_loses_memory_when_top_card_leaves_battle_area() {
    let ace = ace_card("ACE-RUNTIME", "Ace Runtime");

    let mut runner = DebugRunner::builder().add_card(ace).memory(3).start();

    let handle = runner.place_on_field(0, "ACE-RUNTIME", Some(0));
    runner.game.delete_permanent_with_effects(handle);

    assert_eq!(runner.game.memory, -1);
}

#[test]
fn ace_overflow_loses_memory_when_source_leaves_under_stack() {
    let ace = ace_card("ACE-SOURCE", "Ace Source");
    let top = make_test_card("TOP", "Top");

    let mut runner = DebugRunner::builder()
        .add_card(ace)
        .add_card(top)
        .memory(3)
        .start();

    let perm = runner.place_on_field(0, "ACE-SOURCE", Some(0));
    let top_data = runner
        .game
        .card_data
        .iter()
        .position(|c| c.card_id == "TOP")
        .expect("TOP card data");
    let top_card = CardSource::new(top_data, 0, runner.game.next_card_index());
    runner.game.players[0].battle_area[perm.index as usize]
        .card_sources
        .push(top_card);

    let source_card =
        runner.game.players[0].battle_area[perm.index as usize].card_sources[0].handle();
    let source_ref = SourceSelectionRef {
        permanent: PermanentHandle {
            player: 0,
            index: perm.index,
        },
        field_index: perm.index,
        source_index: 0,
        card: source_card,
    };

    assert!(runner.game.trash_source_ref(source_ref));
    assert_eq!(runner.game.memory, -1);
}

#[test]
fn ace_overflow_loses_memory_when_top_card_returns_to_hand() {
    let mut runner = DebugRunner::builder()
        .add_card(ace_card("ACE-HAND", "Ace Hand"))
        .memory(3)
        .start();

    let handle = runner.place_on_field(0, "ACE-HAND", Some(0));

    assert!(
        runner.game.return_to_hand(handle).is_some(),
        "ACE top card should return to hand"
    );
    assert_eq!(runner.game.memory, -1);
}

#[test]
fn ace_overflow_loses_memory_when_top_card_returns_to_deck() {
    let mut runner = DebugRunner::builder()
        .add_card(ace_card("ACE-DECK", "Ace Deck"))
        .memory(3)
        .start();

    let handle = runner.place_on_field(0, "ACE-DECK", Some(0));

    assert!(
        runner.game.return_to_deck(handle, StackPosition::Bottom),
        "ACE top card should return to deck"
    );
    assert_eq!(runner.game.memory, -1);
}

#[test]
fn ace_overflow_loses_memory_when_source_leaves_via_return_to_hand_stack_cleanup() {
    let mut runner = DebugRunner::builder()
        .add_card(ace_card("ACE-SOURCE-HAND", "Ace Source Hand"))
        .add_card(make_test_card("TOP-HAND", "Top Hand"))
        .memory(3)
        .start();

    let stack = runner.place_stack(0, &["ACE-SOURCE-HAND", "TOP-HAND"]);

    assert!(
        runner.game.return_to_hand(stack).is_some(),
        "top card should return to hand and sources should leave the stack"
    );
    assert_eq!(runner.game.memory, -1);
}

#[test]
fn ace_overflow_loses_memory_when_source_leaves_via_return_to_deck_stack_cleanup() {
    let mut runner = DebugRunner::builder()
        .add_card(ace_card("ACE-SOURCE-DECK", "Ace Source Deck"))
        .add_card(make_test_card("TOP-DECK", "Top Deck"))
        .memory(3)
        .start();

    let stack = runner.place_stack(0, &["ACE-SOURCE-DECK", "TOP-DECK"]);

    assert!(
        runner.game.return_to_deck(stack, StackPosition::Bottom),
        "top card should return to deck and sources should leave the stack"
    );
    assert_eq!(runner.game.memory, -1);
}

/// §4-19-5: <Overflow> instances processed simultaneously go turn player
/// first, then the non-turn player — also when ONE rule check (§17-1-3) both
/// deletes and trashes ACE stacks. The turn player's ACE is at 0 DP (deleted,
/// §17-1-3-1-1); the non-turn player's ACE has no DP (trashed, §17-1-3-2-1).
/// Memory 9: turn player first gives 9 -> 6 (P0 loses 3) -> 9 (P1 loses 3).
/// Non-turn player first would clamp at 10 (9 -> 10 -> 7).
#[test]
fn rule_check_deleted_and_trashed_aces_overflow_turn_player_first() {
    let mut deleted = ace_card("ACE-ZERO-DP", "Ace Zero DP");
    deleted.ace_overflow = Some(-3);
    deleted.dp = Some(0);
    let mut trashed = ace_card("ACE-NO-DP", "Ace No DP");
    trashed.ace_overflow = Some(-3);
    trashed.dp = None;
    let mut runner = DebugRunner::builder()
        .add_card(deleted)
        .add_card(trashed)
        .memory(9)
        .start();
    assert_eq!(runner.game.turn_player(), 0);
    runner.place_on_field(0, "ACE-ZERO-DP", Some(0));
    runner.place_on_field(1, "ACE-NO-DP", Some(0));

    runner.game.drain_effect_queue();

    assert!(runner.game.players[0].battle_area.is_empty(), "0 DP ACE deleted");
    assert!(runner.game.players[1].battle_area.is_empty(), "DP-less ACE trashed");
    assert_eq!(
        runner.game.memory, 9,
        "turn player's <Overflow> first (9 -> 6 -> 9), not clamped at 10"
    );
}

/// CR 4.3 §4-19-1 & §16-12-5: trashing a top card via <De-Digivolve> moves an
/// ACE card from the battle area to the trash, triggering <Overflow (-N)>
/// owner-relatively (non-turn-player owner losing N memory adds +N to turn
/// player's memory gauge). Mirrors 9808df47 (BT25-025 De-Digivolve 1 on
/// BT17-078 Omnimon ACE <Overflow (-5)>: memory -1 -> +4).
#[test]
fn ace_overflow_loses_memory_when_opponent_top_card_trashed_by_de_digivolve() {
    let mut base = make_test_card("LV6-BASE", "Lv6 Base");
    base.level = Some(6);
    let mut ace_top = ace_card("ACE-LV7", "Ace Lv7");
    ace_top.level = Some(7);
    ace_top.ace_overflow = Some(-5);

    let mut runner = DebugRunner::builder()
        .add_card(base)
        .add_card(ace_top)
        .memory(-1)
        .start();
    assert_eq!(runner.game.turn_player(), 0);

    let opp_stack = runner.place_stack(1, &["LV6-BASE", "ACE-LV7"]);
    assert!(runner.game.de_digivolve_from_effect(opp_stack, 0, 1));
    assert_eq!(
        runner.game.memory, 4,
        "opponent's ACE <Overflow (-5)> trashed by <De-Digivolve 1> shifts memory -1 -> +4"
    );
}

/// Own-turn owner-relative check: turn player's ACE trashed by <De-Digivolve 1>
/// subtracts memory from the turn player.
#[test]
fn ace_overflow_loses_memory_when_own_top_card_trashed_by_de_digivolve() {
    let mut base = make_test_card("LV5-BASE", "Lv5 Base");
    base.level = Some(5);
    let mut ace_top = ace_card("ACE-LV6", "Ace Lv6");
    ace_top.level = Some(6);
    ace_top.ace_overflow = Some(-4);

    let mut runner = DebugRunner::builder()
        .add_card(base)
        .add_card(ace_top)
        .memory(3)
        .start();
    assert_eq!(runner.game.turn_player(), 0);

    let own_stack = runner.place_stack(0, &["LV5-BASE", "ACE-LV6"]);
    assert!(runner.game.de_digivolve_from_effect(own_stack, 1, 1));
    assert_eq!(
        runner.game.memory, -1,
        "turn player's ACE <Overflow (-4)> trashed by <De-Digivolve 1> shifts memory 3 -> -1"
    );
}

/// CR 4.3 §16-12-5: <De-Digivolve 2> trashes top cards one at a time, applying
/// <Overflow (-N)> for every ACE card moved to trash.
#[test]
fn ace_overflow_loses_memory_for_each_ace_trashed_by_de_digivolve_2() {
    let mut base = make_test_card("LV4-BASE", "Lv4 Base");
    base.level = Some(4);
    let mut ace_mid = ace_card("ACE-LV5", "Ace Lv5");
    ace_mid.level = Some(5);
    ace_mid.ace_overflow = Some(-3);
    let mut ace_top = ace_card("ACE-LV6", "Ace Lv6");
    ace_top.level = Some(6);
    ace_top.ace_overflow = Some(-4);

    let mut runner = DebugRunner::builder()
        .add_card(base)
        .add_card(ace_mid)
        .add_card(ace_top)
        .memory(0)
        .start();
    assert_eq!(runner.game.turn_player(), 0);

    let opp_stack = runner.place_stack(1, &["LV4-BASE", "ACE-LV5", "ACE-LV6"]);
    let _ = runner.game.de_digivolve_from_effect(opp_stack, 0, 2);
    // CR 4.3 §16-12-1: <De-Digivolve 2> prompts the controller to choose 1 or 2.
    if let Some(view) = runner.pending_selection_view() {
        let pick_max = *view
            .valid_action_ids
            .iter()
            .max()
            .expect("count selection offers trashing 2");
        runner
            .execute_action(view.selecting_player, pick_max)
            .expect("choose to trash 2 cards");
    }
    assert_eq!(
        runner.game.players[1].battle_area[opp_stack.index as usize].stack_size(),
        1,
        "both ACE cards trashed leaving only LV4-BASE"
    );
    assert_eq!(
        runner.game.memory, 7,
        "<De-Digivolve 2> trashing both -4 and -3 ACEs shifts memory 0 -> +7"
    );
}
