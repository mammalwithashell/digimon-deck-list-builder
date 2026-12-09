//! BT22-091 Arata Sanada — Tamer, Black, Cost 4 (Trait: CS).
//!
//! Printed text (official Bandai DB bundle data/card_bundles/BT22-091.md):
//!   [Security] Play this card without paying the cost.
//!   [Start of Your Turn] If you have 2 or less memory, set it to 3.
//!   [Opponent's Turn] When one of your opponent's Digimon attacks, by
//!   suspending this Tamer, change the attack target to 1 of your Digimon with
//!   the [Unidentified] or [CS] trait.
//!   Inherited Effect: [Opponent's Turn] [Once Per Turn] When one of your
//!   opponent's Digimon attacks, if this Digimon is [Eater Adam], you may
//!   change the attack target to 1 of your [Unidentified] or [CS] trait
//!   Digimon.

#![allow(dead_code, unused_imports, unused_variables, unused_mut)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT22-091";

fn digimon(id: &str, name: &str, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Black];
    c.level = Some(4);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT22-091 YAML loads")
        .add_card(digimon("ADAM", "Eater Adam", 10000, &["CS"]))
        .add_card(digimon("UNID-BIG", "Diaboromon", 12000, &["Unidentified"]))
        .add_card(digimon("PLAIN", "PlainDigi", 12000, &["Beast"]))
        .add_card(digimon("OPP-ATK", "OppAtk", 5000, &[]))
        .add_card(digimon("FILL", "Filler", 2000, &[]))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .security(0, &["FILL"; 3])
        .security(1, &["FILL"; 3])
        .memory(5)
}

#[test]
fn bt22_091_security_plays_self_and_start_of_turn_sets_memory_to_3() {
    // Security free play
    let mut r = base().security(1, &[ID]).start();
    let atk = r.place_on_field(0, "OPP-ATK", Some(0));
    r.attack_player(atk, 1, false);
    r.auto_resolve().unwrap();
    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == ID));

    // Memory setter: 1 -> 3; 4 -> 4.
    for (before, after) in [(1, 3), (2, 3), (4, 4)] {
        let mut r = base().memory(before).start();
        let arata = r.place_on_field(0, ID, Some(0));
        r.game
            .enqueue_triggered(EffectTiming::StartOfYourTurn, TriggerSource::Permanent(arata));
        r.game.drain_effect_queue();
        assert_eq!(r.memory(), after);
    }
}

#[test]
fn bt22_091_opponents_turn_suspends_to_redirect_attack_to_unidentified_or_cs() {
    let mut r = base().start();
    r.game.turn_count = 2;
    r.game.turn_player_idx = 1;
    let arata = r.place_on_field(0, ID, Some(0));
    let _guard = r.place_on_field(0, "UNID-BIG", Some(0));
    let _plain = r.place_on_field(0, "PLAIN", Some(0));
    let opp_atk = r.place_on_field(1, "OPP-ATK", Some(0));
    let sec_before = r.security_count(0);

    r.attack_player(opp_atk, 0, false);
    assert!(r.pending_is_optional());
    r.accept_optional_trigger().expect("suspend Arata to redirect");
    // Only UNID-BIG qualifies (PLAIN is filtered out).
    let v = r.pending_selection_view().expect("redirect target pick");
    assert_eq!(v.valid_action_ids.len(), 1);
    r.execute_action(0, v.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    assert!(r.game.players[0].battle_area[arata.index as usize].is_suspended);
    // Attack was redirected into 12000 DP UNID-BIG: security untouched and 5000 DP attacker deleted.
    assert_eq!(r.security_count(0), sec_before);
    assert_eq!(r.battle_area_size(1), 0);
}

#[test]
fn bt22_091_inherited_redirects_only_under_eater_adam() {
    // Under Eater Adam -> redirects attack to UNID-BIG
    let mut r = base().start();
    r.game.turn_count = 2;
    r.game.turn_player_idx = 1;
    let _adam = r.place_stack(0, &[ID, "ADAM"]);
    let opp_atk = r.place_on_field(1, "OPP-ATK", Some(0));
    let sec_before = r.security_count(0);

    r.attack_player(opp_atk, 0, false);
    assert!(r.pending_is_optional());
    r.accept_optional_trigger().unwrap();
    r.auto_resolve().unwrap();
    assert_eq!(r.security_count(0), sec_before);
    assert_eq!(r.battle_area_size(1), 0);

    // Under non-Eater Adam -> does not trigger
    let mut r = base().start();
    r.game.turn_count = 2;
    r.game.turn_player_idx = 1;
    let _plain = r.place_stack(0, &[ID, "PLAIN"]);
    let _unid = r.place_on_field(0, "UNID-BIG", Some(0));
    let opp_atk = r.place_on_field(1, "OPP-ATK", Some(0));
    r.attack_player(opp_atk, 0, false);
    assert!(
        r.pending_selection().is_none(),
        "inherited redirect requires carrier to be [Eater Adam]"
    );
}
