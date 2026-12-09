//! BT24-044 Muchomon — Digimon, Lv.3, Green, DP 1000, Cost 3.
//! Traits: Avian. Form: Rookie. Attribute: Data.
//!
//! Printed text (data/card_bundles/BT24-044.md):
//!   [On Play] You may suspend 1 level 6 or lower Digimon. If this effect
//!     suspended your Digimon, reveal the top 3 cards of your deck. Add 1
//!     [Shoto Kazama] and 1 card with [Avian] or [Bird] in any of its traits or
//!     the [Vortex Warriors] trait among them to the hand. Return the rest to
//!     the bottom of the deck.
//!   Inherited: [All Turns] [Once Per Turn] When this Digimon deletes your
//!     opponent's Digimon in battle, gain 1 memory.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::space::{encode_attack, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::{SelectionKind, TriggerSource};

const CARD_ID: &str = "BT24-044";

fn digimon(id: &str, name: &str, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.dp = Some(dp);
    c.play_cost = level as u16;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn shoto() -> CardData {
    let mut c = make_test_card_with_level("SHOTO", "Shoto Kazama", 0);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c.colors = vec![CardColor::Green];
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT24-044 compiles")
        .add_card(shoto())
        .add_card(digimon("GIANT-BIRD", "Kokatorimon", 4, 4000, &["Giant Bird"]))
        .add_card(digimon("VW-MON", "Pteromon", 3, 2000, &["Vortex Warriors"]))
        .add_card(digimon("OPP-LV6", "OppLv6", 6, 11000, &[]))
        .add_card(digimon("OPP-LV7", "OppLv7", 7, 14000, &[]))
        .add_card(digimon("OPP-WEAK", "OppWeak", 3, 1000, &[]))
        .add_card(digimon("HOST", "Host", 5, 8000, &["Avian"]))
        .add_card(digimon("FILLER", "Filler", 3, 2000, &[]))
}

#[test]
fn bt24_044_on_play_suspending_own_digimon_reveals_3_and_adds_shoto_and_bird() {
    let mut r = base()
        .deck(0, &["FILLER", "FILLER", "FILLER", "GIANT-BIRD", "SHOTO"])
        .deck(1, &["FILLER"; 6])
        .memory(5)
        .start();
    let mucho = r.place_on_field(0, CARD_ID, Some(0));
    let opp7 = r.place_on_field(1, "OPP-LV7", Some(0));

    r.fire_on_play(0, mucho.index as usize);
    let view = r.pending_selection_view().expect("suspend choice");
    assert_eq!(view.kind, SelectionKind::AnyField);
    assert!(view.is_optional);
    let own_act = encode_attack(0, mucho.index as u16);
    let opp7_act = encode_attack(1, opp7.index as u16);
    assert!(view.valid_action_ids.contains(&own_act));
    assert!(
        !view.valid_action_ids.contains(&opp7_act),
        "Lv.7 Digimon cannot be suspended by level 6 or lower filter"
    );

    r.execute_action(0, own_act).unwrap();
    // Reveal top 3 (SHOTO, GIANT-BIRD, FILLER) -> add Shoto and Giant Bird.
    r.choose_prompt_card("SHOTO", None).unwrap();
    r.choose_prompt_card("GIANT-BIRD", None).unwrap();
    let _ = r.auto_resolve();

    let hand: Vec<String> = r.game.players[0]
        .hand
        .iter()
        .map(|c| c.card_id(&r.game.card_data).to_string())
        .collect();
    assert!(hand.contains(&"SHOTO".to_string()));
    assert!(hand.contains(&"GIANT-BIRD".to_string()));
}

#[test]
fn bt24_044_on_play_suspending_opponent_digimon_does_not_reveal() {
    let mut r = base()
        .deck(0, &["FILLER", "GIANT-BIRD", "SHOTO"])
        .deck(1, &["FILLER"; 6])
        .memory(5)
        .start();
    let mucho = r.place_on_field(0, CARD_ID, Some(0));
    let opp6 = r.place_on_field(1, "OPP-LV6", Some(0));

    r.fire_on_play(0, mucho.index as usize);
    let opp6_act = encode_attack(1, opp6.index as u16);
    r.execute_action(0, opp6_act).unwrap();
    let _ = r.auto_resolve();

    assert!(r.game.players[1].battle_area[opp6.index as usize].is_suspended);
    assert_eq!(
        r.hand_size(0),
        0,
        "suspending opponent Digimon does not trigger reveal"
    );
}

#[test]
fn bt24_044_inherited_battle_deletion_gains_1_memory_once_per_turn() {
    let mut r = base()
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
        .memory(2)
        .start();
    let host = r.place_stack(0, &[CARD_ID, "HOST"]);
    let opp = r.place_on_field(1, "OPP-WEAK", Some(0));
    r.game.players[1].battle_area[opp.index as usize].is_suspended = true;

    r.battle_digimon(host, opp);
    let _ = r.auto_resolve();
    assert_eq!(r.memory(), 3, "battle deletion gains 1 memory");
}
