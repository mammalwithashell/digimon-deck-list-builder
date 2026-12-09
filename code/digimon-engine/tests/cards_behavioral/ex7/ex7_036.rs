//! EX7-036 Zephagamon — Digimon, Lv.6, Green, Cost 12, DP 12000.
//!
//! Printed text (data/card_bundles/EX7-036.md):
//!   <Security A. +1>
//!   <Vortex> (At the end of your turn, this Digimon may attack an opponent's
//!   Digimon. With this effect, it can attack the turn it was played.)
//!   [When Digivolving] [When Attacking] Suspend 1 Digimon. If this effect
//!   suspended your Digimon, return 1 of your opponent's suspended Digimon to
//!   the bottom of the deck.
//!   (Rule) Trait: Has [Bird Dragon] Type.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};
use digimon_engine::selection::SelectionKind;

fn green_mon(id: &str, name: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.level = Some(level);
    c.dp = Some(dp);
    c
}

#[test]
fn ex7_036_keywords_and_rule_trait() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX7-036")
        .expect("EX7-036 YAML loads")
        .add_card(green_mon("PAD", "Pad", 3, 1000))
        .deck(0, &["PAD"; 5])
        .deck(1, &["PAD"; 5])
        .start();
    r.game.enter_main_phase();

    let zeph = r.place_on_field(0, "EX7-036", Some(0));
    assert!(r.game.has_keyword(zeph, Keyword::Vortex));
    assert_eq!(r.game.effective_security_strike(zeph), 2, "<Security A. +1>");
    let compiled = r.compiled_card("EX7-036").unwrap();
    assert!(compiled.traits.contains(&"Bird Dragon".to_string()));
}

#[test]
fn ex7_036_suspending_own_digimon_bottom_decks_opponent_suspended_digimon() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX7-036")
        .expect("EX7-036 YAML loads")
        .add_card(green_mon("LV5", "GrandGalemon", 5, 7000))
        .add_card(green_mon("OWN", "OwnAlly", 3, 2000))
        .add_card(green_mon("OPP-SUSP", "OppSuspended", 4, 5000))
        .add_card(green_mon("OPP-UNSUSP", "OppUnsuspended", 4, 5000))
        .hand(0, &["EX7-036"])
        .deck(0, &["OWN"; 5])
        .deck(1, &["OWN"; 5])
        .memory(8)
        .start();
    r.game.enter_main_phase();

    let base = r.place_on_field(0, "LV5", Some(0));
    let own = r.place_on_field(0, "OWN", Some(0));
    r.place_field_stack(1, &["OPP-SUSP"], true, 0);
    r.place_field_stack(1, &["OPP-UNSUSP"], false, 0);

    r.game
        .decode_action(encode_digivolve(0, base.index as u16), 0);
    r.assert_prompt(SelectionKind::AnyField, false, 0);
    r.choose_prompt_card("OWN", None).unwrap();
    assert!(r.game.players[0].battle_area[own.index as usize].is_suspended);

    // Suspended our own Digimon -> return 1 of opponent's suspended Digimon to deck bottom.
    r.assert_prompt(SelectionKind::OppField, false, 0);
    let ids: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(ids, vec!["OPP-SUSP"]);
    r.choose_prompt_card("OPP-SUSP", None).unwrap();
    assert!(r.pending_selection().is_none());
    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(r.deck_size(1), 6);
}

#[test]
fn ex7_036_suspending_opponent_digimon_does_not_bottom_deck() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX7-036")
        .expect("EX7-036 YAML loads")
        .add_card(green_mon("LV5", "GrandGalemon", 5, 7000))
        .add_card(green_mon("OPP", "OppDigimon", 4, 5000))
        .hand(0, &["EX7-036"])
        .deck(0, &["OPP"; 5])
        .deck(1, &["OPP"; 5])
        .memory(8)
        .start();
    r.game.enter_main_phase();

    let base = r.place_on_field(0, "LV5", Some(0));
    let opp = r.place_on_field(1, "OPP", Some(0));

    r.game
        .decode_action(encode_digivolve(0, base.index as u16), 0);
    r.assert_prompt(SelectionKind::AnyField, false, 0);
    r.choose_prompt_card("OPP", None).unwrap();
    assert!(r.pending_selection().is_none(), "opponent Digimon suspended -> no bottom-deck");
    assert!(r.game.players[1].battle_area[opp.index as usize].is_suspended);
    assert_eq!(r.battle_area_size(1), 1);
}
