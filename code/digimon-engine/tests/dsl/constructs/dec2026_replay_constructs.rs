//! Behavioral mechanics tests for DSL constructs exercised by Dec 2026
//! DCGO replay decks:
//! - `predicate:has_security_attack_change` (BT10-042)
//! - `predicate:has_alt_path` (EX4-062, BT10-087, BT11-095, BT19-079)
//! - `predicate:effect_trashed_any_source` (EX7-067)
//! - `predicate:event_target_has_keyword` (BT16-005)
//! - `predicate:digixros_count_gte` (BT10-066)
//! - `predicate:event_card_name_is` (P-232)
//! - `verb:pay_source_prefix` (EX2-055)

use digimon_engine::action::space::PASS;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::effect_context::EffectContext;
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, Expiry, GamePhase, Keyword, ModifierType};
use digimon_engine::selection::TriggerSource;

// ---------------------------------------------------------------------------
// 1. predicate:has_security_attack_change
// ---------------------------------------------------------------------------

const SA_CHANGE_AURA_YAML: &str = r#"
card: DRC-SA-LOCK
name: SecurityAttackLock
kind: digimon
color: [yellow]
level: 6
cost: 12
dp: 12000
effects:
  - kind: aura
    active_when: { all_turns: true }
    target:
      owner: opponent
      zone: [battle_area]
      kind: digimon
      has_security_attack_change: true
    modifier: CannotAttack
"#;

#[test]
fn has_security_attack_change_matches_modified_digimon_only() {
    let mut d1 = make_test_card_with_level("DRC-OPP-A", "OppA", 4);
    d1.dp = Some(5000);
    let mut d2 = make_test_card_with_level("DRC-OPP-B", "OppB", 4);
    d2.dp = Some(5000);

    let mut r = DebugRunner::builder()
        .from_dsl_yaml(SA_CHANGE_AURA_YAML)
        .unwrap()
        .add_card(d1)
        .add_card(d2)
        .memory(5)
        .start();
    r.skip_mulligan();
    let locker = r.place_on_field(0, "DRC-SA-LOCK", Some(0));
    let opp_a = r.place_on_field(1, "DRC-OPP-A", Some(0));
    let opp_b = r.place_on_field(1, "DRC-OPP-B", Some(0));

    // Give opp_a a SecurityAttackChange modifier; leave opp_b unmodified.
    {
        let src = r.game.players[0].battle_area[locker.index as usize].top_card().handle();
        let mut ctx = EffectContext::new(&mut r.game, src, Some(locker), 0);
        ctx.add_modifier(opp_a, ModifierType::SecurityAttackChange, -1, Expiry::EndOfOpponentsTurn);
    }
    r.game.tick_declarative_effects();

    assert!(
        r.game.modifiers.has(opp_a, ModifierType::CannotAttack),
        "Digimon with SecurityAttackChange must match has_security_attack_change: true"
    );
    assert!(
        !r.game.modifiers.has(opp_b, ModifierType::CannotAttack),
        "Digimon without SecurityAttackChange must not match has_security_attack_change: true"
    );
}

// ---------------------------------------------------------------------------
// 2. predicate:has_alt_path
// ---------------------------------------------------------------------------

const HAS_ALT_PATH_REDUCER_YAML: &str = r#"
card: DRC-ALT-REDUCER
name: AltPathReducer
kind: tamer
color: [blue]
cost: 3
effects:
  - kind: cost_reduction
    when_any_ally_played:
      all_of:
        - kind: digimon
        - has_alt_path: digixros
    amount: 2
"#;

const HAS_ALT_PATH_DIGIXROS_YAML: &str = r#"
card: DRC-DX-UNIT
name: DigiXrosUnit
kind: digimon
color: [blue]
level: 4
cost: 6
dp: 5000
alt_paths:
  - kind: digixros
    cost: 6
    materials:
      - filter: { kind: digimon, level_eq: 3 }
        zones: [hand]
        cost_delta: -2
effects: []
"#;

#[test]
fn has_alt_path_digixros_gates_cost_reduction() {
    let mut plain = make_test_card_with_level("DRC-PLAIN", "PlainMon", 4);
    plain.play_cost = 6;
    plain.dp = Some(5000);
    plain.colors = vec![CardColor::Blue];

    let mut r = DebugRunner::builder()
        .from_dsl_yaml(HAS_ALT_PATH_REDUCER_YAML)
        .unwrap()
        .from_dsl_yaml(HAS_ALT_PATH_DIGIXROS_YAML)
        .unwrap()
        .add_card(plain)
        .hand(0, &["DRC-DX-UNIT", "DRC-PLAIN"])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.place_on_field(0, "DRC-ALT-REDUCER", Some(0));
    r.game.current_phase = GamePhase::Main;

    let dx_idx = r.game.players[0]
        .hand
        .iter()
        .position(|c| c.card_id(&r.game.card_data) == "DRC-DX-UNIT")
        .unwrap();
    let plain_idx = r.game.players[0]
        .hand
        .iter()
        .position(|c| c.card_id(&r.game.card_data) == "DRC-PLAIN")
        .unwrap();

    // Playing the DigiXros card gets -2 reduction (cost 6 -> 4).
    let mem_before = r.game.memory;
    r.game.play_from_hand(0, dx_idx);
    while let Some(p) = r.pending_selection() {
        let act = if p.is_optional { PASS } else { p.valid_action_ids[0] };
        r.game.decode_action(act, 0);
        r.game.drain_effect_queue();
    }
    assert_eq!(mem_before - r.game.memory, 4, "has_alt_path: digixros card must receive -2 cost reduction");

    // Playing the plain card pays full cost 6.
    let mem_before2 = r.game.memory;
    let plain_idx2 = r.game.players[0]
        .hand
        .iter()
        .position(|c| c.card_id(&r.game.card_data) == "DRC-PLAIN")
        .unwrap();
    let _ = plain_idx;
    r.game.play_from_hand(0, plain_idx2);
    r.game.drain_effect_queue();
    assert_eq!(mem_before2 - r.game.memory, 6, "plain card without digixros alt_path must pay full cost");
}

// ---------------------------------------------------------------------------
// 3. predicate:effect_trashed_any_source
// ---------------------------------------------------------------------------

const TRASH_SOURCE_FALLBACK_YAML: &str = r#"
card: DRC-SRC-FALLBACK
name: SourceFallback
kind: digimon
color: [blue]
level: 4
cost: 5
dp: 5000
effects:
  - when: on_play
    process:
      - select_opponent_permanent:
          optional: false
          bind_as: victim
          filter: { kind: digimon }
          prompt: "Pick opponent Digimon"
      - trash_bottom_sources: { target: victim, count: 1 }
      - if:
          condition: { effect_trashed_any_source: false }
          then:
            - gain_memory: 2
"#;

#[test]
fn effect_trashed_any_source_distinguishes_stripped_vs_sourceless() {
    let mut base = make_test_card_with_level("DRC-BASE", "Base", 3);
    base.dp = Some(2000);
    let mut top = make_test_card_with_level("DRC-TOP", "Top", 4);
    top.dp = Some(5000);

    // Case 1: opponent Digimon has NO sources -> effect_trashed_any_source: false -> gain 2 memory
    let mut r1 = DebugRunner::builder()
        .from_dsl_yaml(TRASH_SOURCE_FALLBACK_YAML)
        .unwrap()
        .add_card(top.clone())
        .memory(0)
        .start();
    r1.skip_mulligan();
    let src1 = r1.place_on_field(0, "DRC-SRC-FALLBACK", Some(0));
    r1.place_on_field(1, "DRC-TOP", Some(0));
    r1.game.enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(src1));
    r1.game.drain_effect_queue();
    if let Some(p) = r1.pending_selection() {
        r1.game.decode_action(p.valid_action_ids[0], 0);
        r1.game.drain_effect_queue();
    }
    assert_eq!(r1.game.memory, 2, "no source trashed -> fallback branch must gain 2 memory");

    // Case 2: opponent Digimon HAS a source -> source trashed -> fallback skipped
    let mut r2 = DebugRunner::builder()
        .from_dsl_yaml(TRASH_SOURCE_FALLBACK_YAML)
        .unwrap()
        .add_card(base)
        .add_card(top)
        .memory(0)
        .start();
    r2.skip_mulligan();
    let src2 = r2.place_on_field(0, "DRC-SRC-FALLBACK", Some(0));
    r2.place_stack(1, &["DRC-BASE", "DRC-TOP"]);
    r2.game.enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(src2));
    r2.game.drain_effect_queue();
    if let Some(p) = r2.pending_selection() {
        r2.game.decode_action(p.valid_action_ids[0], 0);
        r2.game.drain_effect_queue();
    }
    assert_eq!(r2.game.memory, 0, "source was trashed -> effect_trashed_any_source: false must NOT fire");
}

// ---------------------------------------------------------------------------
// 4. predicate:event_target_has_keyword
// ---------------------------------------------------------------------------

const BLOCKER_DEATH_OBSERVER_YAML: &str = r#"
card: DRC-BLK-OBS
name: BlockerObserver
kind: digimon
color: [black]
level: 3
cost: 3
dp: 2000
effects:
  - when: on_any_deletion
    active_when: { all_turns: true }
    trigger_if:
      all_of:
        - event_target_kind: digimon
        - event_permanent_is_source: false
        - event_target_has_keyword: "Blocker"
    process:
      - gain_memory: 1
"#;

#[test]
fn event_target_has_keyword_filters_deleted_digimon() {
    let mut blocker = make_test_card_with_level("DRC-BLK", "BlockerMon", 4);
    blocker.dp = Some(5000);
    blocker.keywords = vec![Keyword::Blocker];
    let mut vanilla = make_test_card_with_level("DRC-VAN", "VanillaMon", 4);
    vanilla.dp = Some(5000);

    let mut r = DebugRunner::builder()
        .from_dsl_yaml(BLOCKER_DEATH_OBSERVER_YAML)
        .unwrap()
        .add_card(blocker)
        .add_card(vanilla)
        .memory(0)
        .start();
    r.skip_mulligan();
    r.place_on_field(0, "DRC-BLK-OBS", Some(0));
    let v = r.place_on_field(1, "DRC-VAN", Some(0));
    let b = r.place_on_field(1, "DRC-BLK", Some(0));

    r.game.delete_permanent_with_effects(v);
    r.game.drain_effect_queue();
    assert_eq!(r.game.memory, 0, "deleting non-Blocker must not trigger observer");

    let b_cur = digimon_engine::permanent::PermanentHandle { player: 1, index: 0 };
    let _ = b;
    r.game.delete_permanent_with_effects(b_cur);
    r.game.drain_effect_queue();
    assert_eq!(r.game.memory, 1, "deleting Blocker must trigger event_target_has_keyword observer");
}

// ---------------------------------------------------------------------------
// 5. predicate:digixros_count_gte
// ---------------------------------------------------------------------------

const DIGIXROS_COUNT_CARD_YAML: &str = r#"
card: DRC-DX-COUNT
name: DigiXrosCounter
kind: digimon
color: [black]
level: 5
cost: 7
dp: 7000
alt_paths:
  - kind: digixros
    cost: 7
    materials:
      - filter: { name_is: "MatA" }
        zones: [hand]
        cost_delta: -2
      - filter: { name_is: "MatB" }
        zones: [hand]
        cost_delta: -2
effects:
  - when: on_play
    process:
      - if:
          condition: { digixros_count_gte: 2 }
          then:
            - gain_memory: 2
"#;

#[test]
fn digixros_count_gte_reflects_placed_materials() {
    let mut mat_a = make_test_card_with_level("DRC-MATA", "MatA", 3);
    mat_a.dp = Some(2000);
    let mut mat_b = make_test_card_with_level("DRC-MATB", "MatB", 3);
    mat_b.dp = Some(2000);

    let mut r = DebugRunner::builder()
        .from_dsl_yaml(DIGIXROS_COUNT_CARD_YAML)
        .unwrap()
        .add_card(mat_a)
        .add_card(mat_b)
        .hand(0, &["DRC-DX-COUNT", "DRC-MATA", "DRC-MATB"])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.current_phase = GamePhase::Main;
    let idx = r.game.players[0]
        .hand
        .iter()
        .position(|c| c.card_id(&r.game.card_data) == "DRC-DX-COUNT")
        .unwrap();
    r.game.play_from_hand(0, idx);
    // Pick both DigiXros materials when prompted.
    while let Some(p) = r.pending_selection() {
        let act = p.valid_action_ids[0];
        r.game.decode_action(act, 0);
        r.game.drain_effect_queue();
    }
    // Paid 7 - 4 = 3, then gained +2 from digixros_count_gte: 2 -> net 9.
    assert_eq!(r.game.memory, 9, "digixros_count_gte: 2 must fire when 2 materials are placed");
}

// ---------------------------------------------------------------------------
// 6. predicate:event_card_name_is
// ---------------------------------------------------------------------------

const EVENT_CARD_NAME_OBS_YAML: &str = r#"
card: DRC-NAME-OBS
name: NameObserver
kind: digimon
color: [purple]
level: 3
cost: 3
dp: 2000
effects:
  - when: on_ally_played
    active_when:
      all_of:
        - your_turn: true
        - event_target_owner: you
        - event_card_name_is: "TargetTamer"
    process:
      - gain_memory: 1
"#;

#[test]
fn event_card_name_is_matches_exact_played_card_name() {
    let mut right = make_test_card("DRC-RIGHT", "TargetTamer");
    right.card_kind = CardKind::Tamer;
    right.play_cost = 3;
    let mut wrong = make_test_card("DRC-WRONG", "OtherTamer");
    wrong.card_kind = CardKind::Tamer;
    wrong.play_cost = 3;

    let mut r = DebugRunner::builder()
        .from_dsl_yaml(EVENT_CARD_NAME_OBS_YAML)
        .unwrap()
        .add_card(right)
        .add_card(wrong)
        .hand(0, &["DRC-WRONG", "DRC-RIGHT"])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.place_on_field(0, "DRC-NAME-OBS", Some(0));
    r.game.current_phase = GamePhase::Main;

    let w_idx = r.game.players[0].hand.iter().position(|c| c.card_id(&r.game.card_data) == "DRC-WRONG").unwrap();
    r.game.play_from_hand(0, w_idx);
    r.game.drain_effect_queue();
    assert_eq!(r.game.memory, 7, "wrong name must not trigger event_card_name_is");

    let r_idx = r.game.players[0].hand.iter().position(|c| c.card_id(&r.game.card_data) == "DRC-RIGHT").unwrap();
    r.game.play_from_hand(0, r_idx);
    r.game.drain_effect_queue();
    assert_eq!(r.game.memory, 5, "exact name must trigger event_card_name_is (+1 memory after cost 3)");
}

// ---------------------------------------------------------------------------
// 7. verb:pay_source_prefix
// ---------------------------------------------------------------------------

const PAY_SOURCE_PREFIX_YAML: &str = r#"
card: DRC-PREFIX-PLAY
name: PrefixPlay
kind: digimon
color: [white]
level: 6
cost: 12
dp: 12000
effects:
  - kind: cost_reduction
    when_playing_this: true
    set_cost: 0
    pay_cost:
      - pay_source_prefix:
          host_filter: { name_is: "HostMother" }
          minimum: 2
          optional: true
"#;

#[test]
fn pay_source_prefix_trashes_bottom_sources_to_set_play_cost_zero() {
    let mut host = make_test_card("DRC-HOST", "HostMother");
    host.card_kind = CardKind::Digimon;
    host.dp = Some(15000);
    let mut mat = make_test_card("DRC-MAT", "Searcher");
    mat.card_kind = CardKind::Digimon;
    mat.dp = Some(1000);

    let mut r = DebugRunner::builder()
        .from_dsl_yaml(PAY_SOURCE_PREFIX_YAML)
        .unwrap()
        .add_card(host)
        .add_card(mat)
        .hand(0, &["DRC-PREFIX-PLAY"])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.place_stack(0, &["DRC-MAT", "DRC-MAT", "DRC-HOST"]);
    r.game.current_phase = GamePhase::Main;

    let idx = r.game.players[0]
        .hand
        .iter()
        .position(|c| c.card_id(&r.game.card_data) == "DRC-PREFIX-PLAY")
        .unwrap();
    r.game.play_from_hand(0, idx);
    while let Some(p) = r.pending_selection() {
        let act = p.valid_action_ids[0];
        r.game.decode_action(act, 0);
        r.game.drain_effect_queue();
    }
    assert_eq!(r.game.memory, 3, "paying 2 bottom sources must set play cost to 0");
    assert_eq!(r.game.players[0].trash.len(), 2, "2 bottom sources must be trashed");
}
