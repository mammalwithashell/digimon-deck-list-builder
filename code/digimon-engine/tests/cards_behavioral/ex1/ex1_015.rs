//! EX1-015 Garurumon — Digimon, Lv.4, Blue, DP 5000, Cost 5.
//!
//! Printed:
//!   Inherited: [When Attacking] [Once Per Turn] You may play 1 [Matt Ishida]
//!   with a play cost of 3 or less from your hand without paying its memory cost.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const ID: &str = "EX1-015";

fn digimon(id: &str, name: &str, lv: u8) -> CardData {
    let mut c = make_test_card_with_level(id, name, lv);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.dp = Some(7000);
    c
}

fn matt(id: &str, cost: u16) -> CardData {
    let mut c = make_test_card_with_level(id, "Matt Ishida", 0);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Blue];
    c.level = None;
    c.dp = None;
    c.play_cost = cost;
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX1-015 compiles")
        .add_card(digimon("HOST", "WereGarurumon", 5))
        .add_card(matt("MATT3", 3))
        .add_card(matt("MATT4", 4))
        .add_card(digimon("FILL", "Filler", 3))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
}

#[test]
fn ex1_015_inherited_plays_cost_3_matt_ishida_free_and_excludes_cost_4() {
    let mut r = base().hand(0, &["MATT3", "MATT4"]).start();
    r.skip_mulligan();
    let host = r.place_stack(0, &[ID, "HOST"]);
    let before = r.memory();

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();
    assert!(r.pending_is_optional());
    let cands: Vec<String> = r.prompt_card_candidates().into_iter().map(|(_, id)| id).collect();
    assert!(cands.contains(&"MATT3".to_string()));
    assert!(!cands.contains(&"MATT4".to_string()));
    r.choose_prompt_card("MATT3", None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), before, "played free");
    assert_eq!(r.battle_area_size(0), 2);
}

#[test]
fn ex1_015_inherited_decline_refunds_opt_for_later_attack() {
    let mut r = base().hand(0, &["MATT3"]).start();
    r.skip_mulligan();
    let host = r.place_stack(0, &[ID, "HOST"]);

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();
    r.decline_prompt().unwrap();
    r.auto_resolve().unwrap();
    assert_eq!(r.battle_area_size(0), 1);

    // Second attack same turn can still play MATT3 (OPT was refunded on decline).
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();
    r.choose_prompt_card("MATT3", None).unwrap();
    r.auto_resolve().unwrap();
    assert_eq!(r.battle_area_size(0), 2);
}
