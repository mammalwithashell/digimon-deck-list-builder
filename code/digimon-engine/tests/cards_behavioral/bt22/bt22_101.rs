//! BT22-101 Kyoko Kuremi — Tamer, Black/Yellow, Cost 5 (Trait: CS).
//!
//! Printed text (official Bandai DB bundle data/card_bundles/BT22-101.md):
//!   [Start of Your Turn] If you have 2 or less memory, set it to 3.
//!   [All Turns] When any of your level 4 or higher [CS] trait Digimon are
//!   deleted, by suspending this Tamer, return 1 [CS] trait Digimon card from
//!   your trash to the hand.
//!   [Your Turn] [Once Per Turn] When this Tamer unsuspends, if you don't have
//!   [Alphamon], this Tamer may digivolve into [Alphamon] in the hand with the
//!   digivolution cost reduced by 2.
//!   [Security] Play this card without paying the cost.

#![allow(dead_code, unused_imports, unused_variables, unused_mut)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT22-101";

fn digimon(id: &str, name: &str, level: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Black];
    c.level = Some(level);
    c.dp = Some(5000);
    c.play_cost = 5;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT22-101 YAML loads")
        .dsl_card("BT22-063")
        .expect("BT22-063 Alphamon YAML loads")
        .add_card(digimon("CS-LV4", "CsFour", 4, &["CS"]))
        .add_card(digimon("CS-LV3", "CsThree", 3, &["CS"]))
        .add_card(digimon("PLAIN-LV4", "PlainFour", 4, &["Beast"]))
        .add_card(digimon("OPP-ATK", "OppAtk", 4, &[]))
        .add_card(digimon("FILL", "Filler", 3, &[]))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
}

#[test]
fn bt22_101_security_plays_self_and_start_of_turn_sets_memory_to_3() {
    let mut r = base().security(1, &[ID]).start();
    let atk = r.place_on_field(0, "OPP-ATK", Some(0));
    r.attack_player(atk, 1, false);
    r.auto_resolve().unwrap();
    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == ID));

    for (before, after) in [(0, 3), (2, 3), (5, 5)] {
        let mut r = base().memory(before).start();
        let kyoko = r.place_on_field(0, ID, Some(0));
        r.game
            .enqueue_triggered(EffectTiming::StartOfYourTurn, TriggerSource::Permanent(kyoko));
        r.game.drain_effect_queue();
        assert_eq!(r.memory(), after);
    }
}

#[test]
fn bt22_101_on_lv4_cs_deletion_suspends_to_return_cs_digimon_from_trash() {
    let mut r = base().start();
    let kyoko = r.place_on_field(0, ID, Some(0));
    let victim = r.place_on_field(0, "CS-LV4", Some(0));
    r.inject_trash(0, "CS-LV3");
    r.inject_trash(0, "PLAIN-LV4");

    r.game.delete_permanent_with_effects(victim);
    r.game.drain_effect_queue();
    assert!(r.pending_is_optional());
    r.accept_optional_trigger().expect("suspend Kyoko");
    // Only CS-LV3 (and deleted CS-LV4) in trash are CS Digimon; PLAIN-LV4 is excluded.
    let v = r.pending_selection_view().expect("trash pick");
    assert_eq!(v.valid_action_ids.len(), 2, "only CS Digimon in trash (CS-LV3 + CS-LV4)");
    r.execute_action(0, v.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    assert!(r.game.players[0].battle_area[kyoko.index as usize].is_suspended);
    assert_eq!(r.hand_size(0), 1);

    // Negative: Lv.3 CS Digimon deletion does NOT trigger.
    let mut r = base().start();
    r.place_on_field(0, ID, Some(0));
    let small = r.place_on_field(0, "CS-LV3", Some(0));
    r.game.delete_permanent_with_effects(small);
    r.game.drain_effect_queue();
    assert!(r.pending_selection().is_none(), "Lv.3 CS must not trigger");
}

#[test]
fn bt22_101_on_unsuspend_digivolves_into_alphamon_at_minus_2_cost_when_requirements_met() {
    // Security = 3 (satisfies BT22-063 Alphamon's Kyoko alt-path cost 5) -> reduced by 2 = cost 3!
    let mut r = base()
        .hand(0, &["BT22-063"])
        .security(0, &["FILL"; 3])
        .start();
    r.set_first_player(0);
    let kyoko = r.place_on_field(0, ID, Some(0));
    r.game.suspend(kyoko);
    let mem_before = r.memory();

    r.game.unsuspend(kyoko);
    assert!(r.pending_is_optional());
    r.accept_optional_trigger().expect("accept digivolve into Alphamon");
    r.auto_resolve().unwrap();

    assert_eq!(
        r.game.players[0].battle_area[kyoko.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "BT22-063"
    );
    assert_eq!(mem_before - r.memory(), 3, "cost 5 reduced by 2 = 3");

    // Negative: already have Alphamon on field -> does not trigger.
    let mut r = base()
        .hand(0, &["BT22-063"])
        .security(0, &["FILL"; 3])
        .start();
    r.set_first_player(0);
    let kyoko = r.place_on_field(0, ID, Some(0));
    r.place_on_field(0, "BT22-063", Some(0));
    r.game.suspend(kyoko);
    r.game.unsuspend(kyoko);
    assert!(
        r.pending_selection().is_none(),
        "must not trigger when you already have [Alphamon]"
    );

    // Negative (Official Q&A): security = 4 -> Alphamon digivolution requirement not met -> does not trigger.
    let mut r = base()
        .hand(0, &["BT22-063"])
        .security(0, &["FILL"; 4])
        .start();
    r.set_first_player(0);
    let kyoko = r.place_on_field(0, ID, Some(0));
    r.game.suspend(kyoko);
    r.game.unsuspend(kyoko);
    assert!(
        r.pending_selection().is_none(),
        "digivolution requirements must be met (Alphamon requires <= 3 security)"
    );
}
