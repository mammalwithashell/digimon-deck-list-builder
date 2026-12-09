//! BT16-005 Dorimon — Digi-Egg, Lv.2, Black, Cost 0.
//!
//! Printed text (data/card_bundles/BT16-005.md):
//!   Inherited Effect: [All Turns] [Once Per Turn] When another Digimon with
//!     <Blocker> is deleted, gain 1 memory.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, Keyword};
use digimon_engine::events::GameEvent;

const CARD_ID: &str = "BT16-005";

fn mon(id: &str, name: &str, keywords: Vec<Keyword>) -> CardData {
    let mut c = make_test_card_with_level(id, name, 3);
    c.colors = vec![CardColor::Black];
    c.dp = Some(3000);
    c.play_cost = 3;
    c.keywords = keywords;
    c
}

fn setup() -> DebugRunner {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT16-005 YAML loads")
        .add_card(mon("HOST", "PlainHost", vec![]))
        .add_card(mon("HOST-BLK", "BlockerHost", vec![Keyword::Blocker]))
        .add_card(mon("BLK-A", "BlockerA", vec![Keyword::Blocker]))
        .add_card(mon("BLK-B", "BlockerB", vec![Keyword::Blocker]))
        .add_card(mon("PLAIN", "PlainDigimon", vec![]))
        .deck(0, &["PLAIN"; 6])
        .deck(1, &["PLAIN"; 6])
        .memory(3)
        .start()
}

#[test]
fn bt16_005_gains_1_memory_when_another_blocker_is_deleted_own_or_opponent() {
    // Own other <Blocker> deleted.
    let mut r = setup();
    let _carrier = r.place_stack(0, &[CARD_ID, "HOST"]);
    let ally_blk = r.place_on_field(0, "BLK-A", Some(0));
    let mem_before = r.memory();

    r.game.delete_permanent_with_effects(ally_blk);
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), mem_before + 1, "deleting own other <Blocker> gains 1 memory");

    // Opponent's <Blocker> deleted.
    let mut r2 = setup();
    let _carrier2 = r2.place_stack(0, &[CARD_ID, "HOST"]);
    let opp_blk = r2.place_on_field(1, "BLK-A", Some(0));
    let mem_before2 = r2.memory();

    r2.game.delete_permanent_with_effects(opp_blk);
    r2.game.drain_effect_queue();
    assert_eq!(
        r2.memory(),
        mem_before2 + 1,
        "deleting opponent's <Blocker> also gains 1 memory"
    );
}

#[test]
fn bt16_005_does_not_trigger_for_non_blocker_or_self_deletion() {
    // Non-blocker deleted -> no gain.
    let mut r = setup();
    let _carrier = r.place_stack(0, &[CARD_ID, "HOST"]);
    let plain = r.place_on_field(1, "PLAIN", Some(0));
    let mem_before = r.memory();

    r.game.delete_permanent_with_effects(plain);
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), mem_before, "non-Blocker deletion must not gain memory");

    // Carrier itself has <Blocker> and is deleted -> "another Digimon" excludes self.
    let mut r2 = setup();
    let carrier_blk = r2.place_stack(0, &[CARD_ID, "HOST-BLK"]);
    let mem_before2 = r2.memory();

    r2.game.delete_permanent_with_effects(carrier_blk);
    r2.game.drain_effect_queue();
    assert_eq!(r2.memory(), mem_before2, "deleting the carrier itself must not trigger");
}

#[test]
fn bt16_005_opt_enforced_and_all_turns_fires_on_opponents_turn() {
    // OPT: second <Blocker> deleted same turn does not gain a second memory.
    let mut r = setup();
    let _carrier = r.place_stack(0, &[CARD_ID, "HOST"]);
    let blk1 = r.place_on_field(1, "BLK-A", Some(0));
    let _blk2 = r.place_on_field(1, "BLK-B", Some(0));
    let mem_before = r.memory();

    r.game.delete_permanent_with_effects(blk1);
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), mem_before + 1);

    let blk2 = r.perm_handle(1, 0);
    r.game.delete_permanent_with_effects(blk2);
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), mem_before + 1, "[Once Per Turn] blocks second gain same turn");

    // [All Turns]: fires on opponent's turn too.
    let mut r2 = setup();
    let _carrier2 = r2.place_stack(0, &[CARD_ID, "HOST"]);
    let opp_blk = r2.place_on_field(1, "BLK-A", Some(0));
    r2.end_turn();

    let cp = r2.event_checkpoint();
    r2.game.delete_permanent_with_effects(opp_blk);
    r2.game.drain_effect_queue();

    let attributed = r2.events_since(cp).iter().any(|e| {
        matches!(
            e,
            GameEvent::MemoryChange { source_card_id, delta, .. }
                if source_card_id.as_deref() == Some(CARD_ID) && *delta != 0
        )
    });
    assert!(attributed, "[All Turns] must fire during opponent's turn");
}
