//! EX7-064 Shoto Kazama — Tamer, Green, Cost 3, LIBERATOR.
//!
//! Printed text (data/card_bundles/EX7-064.md):
//!   [Start of Your Main Phase] If your opponent has a Digimon, gain 1 memory.
//!   [End of Your Turn] By suspending this Tamer, 1 of your Digimon gains
//!   <Piercing> and <Blocker> until the end of your opponent's turn. If it has
//!   the [Vortex Warriors] trait, it unsuspends.
//!   [Security] Play this card without paying the cost.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};
use digimon_engine::selection::SelectionKind;

fn mon(id: &str, name: &str, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.level = Some(5);
    c.dp = Some(8000);
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn ex7_064_start_of_main_gains_memory_only_when_opponent_has_digimon() {
    for opp_has_mon in [false, true] {
        let mut r = DebugRunner::builder()
            .dsl_card("EX7-064")
            .expect("EX7-064 YAML loads")
            .add_card(mon("OPP", "Opp", &["Beast"]))
            .deck(0, &["OPP"; 5])
            .deck(1, &["OPP"; 5])
            .memory(3)
            .start();
        r.place_on_field(0, "EX7-064", Some(0));
        if opp_has_mon {
            r.place_on_field(1, "OPP", Some(0));
        }
        r.game.enter_main_phase();
        assert_eq!(r.memory(), if opp_has_mon { 4 } else { 3 });
    }
}

#[test]
fn ex7_064_end_of_turn_grants_piercing_and_blocker_and_unsuspends_vortex_warriors_only() {
    for (target_id, should_unsuspend) in [("VW", true), ("PLAIN", false)] {
        let mut r = DebugRunner::builder()
            .dsl_card("EX7-064")
            .expect("EX7-064 YAML loads")
            .add_card(mon("VW", "Zephagamon", &["Vortex Warriors", "LIBERATOR"]))
            .add_card(mon("PLAIN", "PlainMon", &["Beast"]))
            .deck(0, &["PLAIN"; 5])
            .deck(1, &["PLAIN"; 5])
            .memory(3)
            .start();
        r.game.enter_main_phase();

        let shoto = r.place_on_field(0, "EX7-064", Some(0));
        let mon_h = r.place_field_stack(0, &[target_id], true, 0);

        r.pass_turn();
        r.assert_prompt(SelectionKind::TriggerOrder, true, 0);
        r.accept_optional_trigger().unwrap();
        r.assert_prompt(SelectionKind::OwnField, false, 0);
        r.choose_prompt_card(target_id, None).unwrap();
        assert!(r.pending_selection().is_none());

        assert!(r.game.players[0].battle_area[shoto.index as usize].is_suspended);
        assert!(r.game.has_keyword(mon_h, Keyword::Piercing));
        assert!(r.game.has_keyword(mon_h, Keyword::Blocker));
        assert_eq!(
            !r.game.players[0].battle_area[mon_h.index as usize].is_suspended,
            should_unsuspend,
            "only [Vortex Warriors] unsuspends"
        );
    }
}

#[test]
fn ex7_064_security_plays_itself_without_paying_cost() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX7-064")
        .expect("EX7-064 YAML loads")
        .add_card(mon("ATK", "Attacker", &["Beast"]))
        .security(1, &["EX7-064"])
        .deck(0, &["ATK"; 5])
        .deck(1, &["ATK"; 5])
        .memory(5)
        .start();
    r.game.enter_main_phase();

    let atk = r.place_on_field(0, "ATK", Some(0));
    let _ = r.attack_player(atk, 1, false);
    assert!(r.pending_selection().is_none());
    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "EX7-064"));
}
