use digimon_dsl::compiled::{CompiledAltPathKind, CompiledCost};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::{SelectionKind, TriggerSource};

const CARD_ID: &str = "BT19-043";

fn digimon(id: &str, name: &str, level: u8) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.dp = Some(10000);
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card_with_level(id, name, 0);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.colors = vec![CardColor::Yellow];
    c.play_cost = 4;
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT19-043 YAML loads")
        .add_card(digimon("LUCE-CM", "Lucemon: Chaos Mode", 5))
        .add_card(digimon("NON-LUCE", "Devimon", 5))
        .add_card(digimon("SEC", "Patamon", 3))
        .add_card(tamer("OPP-TAMER", "T.K. Takaishi"))
        .deck(0, &["SEC"; 6])
        .deck(1, &["SEC"; 6])
        .memory(5)
}

#[test]
fn bt19_043_metadata_and_alt_digivolve_paths() {
    let r = builder().start();
    let compiled = r.compiled_card(CARD_ID).expect("BT19-043 compiled");
    assert_eq!(
        (compiled.level, compiled.dp, compiled.cost),
        (Some(6), Some(14000), Some(14))
    );
    let digivolve_paths: Vec<_> = compiled
        .alt_paths
        .iter()
        .filter(|p| p.kind == CompiledAltPathKind::Digivolve)
        .collect();
    assert_eq!(digivolve_paths.len(), 3);
    assert!(digivolve_paths
        .iter()
        .any(|p| p.cost == Some(CompiledCost::Literal(3))));
}

#[test]
fn bt19_043_leave_replacement_trashes_both_securities_once_per_turn() {
    let mut r = builder()
        .security(0, &["SEC", "SEC"])
        .security(1, &["SEC", "SEC"])
        .start();
    r.skip_mulligan();
    let luce = r.place_stack(0, &["LUCE-CM", CARD_ID]);

    r.game
        .delete_permanent_with_cause(luce, ReplacementCause::OpponentEffect);
    assert_eq!(r.pending_kind(), Some(SelectionKind::Replacement));
    r.accept_optional_trigger().expect("accept leave save");
    r.auto_resolve().expect("finish leave save");

    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(r.security_count(0), 1);
    assert_eq!(r.security_count(1), 1);

    // Second leave in same turn must not be prevented (Once Per Turn).
    r.game
        .delete_permanent_with_cause(luce, ReplacementCause::OpponentEffect);
    assert!(r.pending_selection_view().is_none());
    assert_eq!(r.battle_area_size(0), 0);
}

#[test]
fn bt19_043_leave_replacement_requires_lucemon_source_and_both_securities() {
    // Missing Lucemon in sources.
    let mut r1 = builder()
        .security(0, &["SEC"])
        .security(1, &["SEC"])
        .start();
    r1.skip_mulligan();
    let h1 = r1.place_stack(0, &["NON-LUCE", CARD_ID]);
    r1.game
        .delete_permanent_with_cause(h1, ReplacementCause::OpponentEffect);
    assert!(r1.pending_selection_view().is_none());
    assert_eq!(r1.battle_area_size(0), 0);

    // Opponent has 0 security.
    let mut r2 = builder().security(0, &["SEC"]).security(1, &[]).start();
    r2.skip_mulligan();
    let h2 = r2.place_stack(0, &["LUCE-CM", CARD_ID]);
    r2.game
        .delete_permanent_with_cause(h2, ReplacementCause::OpponentEffect);
    assert!(r2.pending_selection_view().is_none());
    assert_eq!(r2.battle_area_size(0), 0);
}

#[test]
fn bt19_043_end_of_turn_opponent_trashes_security_skips_recovery_and_delete() {
    let mut r = builder().security(0, &["SEC"]).security(1, &["SEC"]).start();
    r.skip_mulligan();
    let luce = r.place_on_field(0, CARD_ID, Some(0));
    let _opp_tamer = r.place_on_field(1, "OPP-TAMER", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::EndOfYourTurn, TriggerSource::Permanent(luce));
    r.game.drain_effect_queue();

    // Opponent chooses branch 0: trash top security card.
    let v = r.pending_selection_view().expect("opponent choice");
    assert_eq!(v.selecting_player, 1);
    r.execute_branch(0).expect("opponent trashes top security");
    r.auto_resolve().expect("finish EOT");

    assert_eq!(r.security_count(1), 0);
    assert_eq!(r.security_count(0), 1, "no recovery when opponent trashed");
    assert_eq!(r.battle_area_size(1), 1, "no deletion when opponent trashed");
}

#[test]
fn bt19_043_end_of_turn_opponent_declines_triggers_recovery_and_deletes_tamer() {
    let mut r = builder().security(0, &["SEC"]).security(1, &["SEC"]).start();
    r.skip_mulligan();
    let luce = r.place_on_field(0, CARD_ID, Some(0));
    let _opp_tamer = r.place_on_field(1, "OPP-TAMER", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::EndOfYourTurn, TriggerSource::Permanent(luce));
    r.game.drain_effect_queue();

    // Opponent chooses branch 1: do not trash.
    let v = r.pending_selection_view().expect("opponent choice");
    assert_eq!(v.selecting_player, 1);
    r.execute_branch(1).expect("opponent declines trash");
    r.auto_resolve().expect("controller deletes opponent tamer");

    assert_eq!(r.security_count(1), 1);
    assert_eq!(r.security_count(0), 2, "Recovery +1 should add 1 security");
    assert_eq!(r.battle_area_size(1), 0, "opponent Tamer should be deleted");
}
