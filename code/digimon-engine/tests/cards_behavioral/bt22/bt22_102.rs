//! BT22-102 Sayo — Tamer, Purple/Blue, Cost 4 (Traits: Night Claw, CS).
//!
//! Printed text (data/card_bundles/BT22-102.md):
//!   [Start of Your Main Phase] If your opponent has a Digimon, gain 1 memory.
//!   [Your Turn] When one of your Digimon with 2 or more same-level cards in
//!     its stack attacks, by suspending this Tamer, digivolve it into a
//!     Digimon card with the [Night Claw], [Light Fang], [Galaxy] or [CS]
//!     trait in the trash with the digivolution cost reduced by 2.
//!   [Security] Play this card without paying the cost.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, EffectTiming};
use digimon_engine::selection::{SelectionKind, TriggerSource};

const CARD_ID: &str = "BT22-102";

fn purple_mon(
    id: &str,
    name: &str,
    level: u8,
    traits: &[&str],
    evo_from_lv: Option<(u8, u16)>,
) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.colors = vec![CardColor::Purple];
    c.dp = Some(6000);
    c.play_cost = 6;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    if let Some((from_lv, cost)) = evo_from_lv {
        c.evo_costs = vec![EvoCost {
            card_color: CardColor::Purple as u8,
            level: from_lv,
            memory_cost: cost,
        }];
    }
    c
}

fn setup() -> DebugRunner {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT22-102 YAML loads")
        .add_card(purple_mon("LV3-A", "PurpleThree", 3, &["Night Claw"], None))
        .add_card(purple_mon("LV4-A", "PurpleFourA", 4, &["Night Claw"], None))
        .add_card(purple_mon("LV4-B", "PurpleFourB", 4, &["Night Claw"], None))
        .add_card(purple_mon("NC-LV5", "NightClawFive", 5, &["Night Claw"], Some((4, 3))))
        .add_card(purple_mon("PLAIN-LV5", "PlainFive", 5, &["Beast"], Some((4, 3))))
        .add_card(purple_mon("OPP-D", "OppDigimon", 4, &[], None))
        .add_card({
            let mut s = purple_mon("WEAK-SEC", "WeakSec", 3, &[], None);
            s.dp = Some(500);
            s
        })
        .deck(0, &["LV3-A"; 6])
        .deck(1, &["OPP-D"; 6])
        .security(1, &["WEAK-SEC"; 3])
        .memory(5)
        .start()
}

#[test]
fn bt22_102_start_of_main_memory_and_security_play() {
    // Start of Main Phase with opponent Digimon -> +1 memory.
    let mut r = setup();
    let sayo = r.place_on_field(0, CARD_ID, Some(0));
    r.place_on_field(1, "OPP-D", Some(0));
    let mem_before = r.memory();
    r.game
        .enqueue_triggered(EffectTiming::StartOfYourMainPhase, TriggerSource::Permanent(sayo));
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), mem_before + 1);

    // Start of Main Phase without opponent Digimon -> +0 memory.
    let mut r2 = setup();
    let sayo2 = r2.place_on_field(0, CARD_ID, Some(0));
    let mem_before2 = r2.memory();
    r2.game
        .enqueue_triggered(EffectTiming::StartOfYourMainPhase, TriggerSource::Permanent(sayo2));
    r2.game.drain_effect_queue();
    assert_eq!(r2.memory(), mem_before2);

    // [Security] plays Sayo without paying cost.
    let mut r3 = setup();
    r3.game.players[1].security.clear();
    let data_idx = r3
        .game
        .card_data
        .iter()
        .position(|c| c.card_id == CARD_ID)
        .expect("BT22-102 card data");
    let next = r3.game.next_card_index();
    r3.game.players[1]
        .security
        .push(digimon_engine::card_source::CardSource::new(data_idx, 1, next));
    let atk = r3.place_on_field(0, "OPP-D", Some(0));
    r3.attack_player(atk, 1, false);
    r3.auto_resolve().unwrap();
    assert!(r3.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r3.game.card_data) == CARD_ID));
}

#[test]
fn bt22_102_on_ally_attack_with_2_same_level_cards_digivolves_from_trash_cost_minus_2() {
    let mut r = setup();
    let sayo = r.place_on_field(0, CARD_ID, Some(0));
    // Two Lv.4 cards in the attacking stack satisfies `event_target_stack_same_level_count_gte: 2`.
    let attacker = r.place_stack(0, &["LV4-A", "LV4-B"]);
    r.inject_trash(0, "NC-LV5");
    r.inject_trash(0, "PLAIN-LV5");

    let mem_before = r.memory();
    r.attack_player(attacker, 1, false);

    assert!(r.pending_is_optional(), "Sayo attack trigger is optional");
    r.accept_optional_trigger().expect("suspend Sayo");

    r.assert_prompt(SelectionKind::Trash, true, 0);
    let candidates: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(
        candidates,
        vec!["NC-LV5"],
        "only [Night Claw]/[Light Fang]/[Galaxy]/[CS] Digimon in trash is selectable"
    );

    r.choose_prompt_card("NC-LV5", None)
        .expect("digivolve attacker into NC-LV5 from trash");
    r.auto_resolve().unwrap();

    assert!(
        r.game.players[0].battle_area[sayo.index as usize].is_suspended,
        "Sayo suspended as cost"
    );
    assert_eq!(
        r.game.players[0].battle_area[attacker.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "NC-LV5",
        "attacking Digimon digivolved into NC-LV5 from trash"
    );
    assert_eq!(
        mem_before - r.memory(),
        1,
        "evo cost 3 reduced by 2 = 1 memory"
    );
}

#[test]
fn bt22_102_does_not_trigger_when_attacker_has_all_distinct_levels() {
    let mut r = setup();
    let _sayo = r.place_on_field(0, CARD_ID, Some(0));
    let attacker = r.place_stack(0, &["LV3-A", "LV4-B"]);
    r.inject_trash(0, "NC-LV5");

    r.attack_player(attacker, 1, false);
    assert!(
        r.pending_selection().is_none(),
        "no 2 same-level cards in stack => Sayo must not trigger"
    );
}
