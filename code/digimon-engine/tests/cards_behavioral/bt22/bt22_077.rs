//! BT22-077 Dianamon — Digimon, Lv.6, Purple/Blue, DP 12000, Cost 12.
//! Traits: Shaman, Olympos XII, Night Claw, CS.
//! Evo: Purple/Blue Lv.5 / 4; Lv.5 w/[Night Claw]/[Light Fang]/[CS] trait: 3.
//!
//! Printed text (official Bandai DB bundle data/card_bundles/BT22-077.md):
//!   <Iceclad> <Blocker>
//!   [When Digivolving] If this Digimon's stack has 2 or more same-level
//!   cards, trash any 4 digivolution cards from your opponent's Digimon. Then,
//!   return 1 of your opponent's Digimon with 1 or fewer digivolution cards to
//!   the bottom of the deck.
//!   [End of Your Turn] [Once Per Turn] 1 of your Digimon may unsuspend.
//!   Inherited Effect: [End of Your Turn] [Once Per Turn] 1 of your Digimon
//!   may unsuspend.

#![allow(dead_code, unused_imports, unused_variables, unused_mut)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, Keyword, PlaySource};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT22-077";

fn digimon(id: &str, color: CardColor, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 6;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT22-077 YAML loads")
        .add_card(digimon("NC-LV5", CardColor::Red, 5, 7000, &["Night Claw"]))
        .add_card(digimon("SRC-LV5", CardColor::Blue, 5, 7000, &[]))
        .add_card(digimon("TOP-LV7", CardColor::Blue, 7, 15000, &["Galaxy"]))
        .add_card(digimon("OPP-TOP", CardColor::Red, 5, 7000, &[]))
        .add_card(digimon("OPP-SRC", CardColor::Red, 3, 2000, &[]))
        .add_card(digimon("FILL", CardColor::Blue, 3, 2000, &[]))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
}

#[test]
fn bt22_077_has_iceclad_blocker_and_when_digivolving_strips_4_then_bottom_decks() {
    let mut r = base().hand(0, &[ID]).start();
    r.set_first_player(0);
    // Base has two Lv.5 cards -> stack has 2 same-level cards.
    let host = r.place_on_field(0, "NC-LV5", Some(0));
    r.push_source(host, "SRC-LV5");

    // Opponent Digimon with 4 digivolution cards -> after trashing 4, it has 0 sources (<= 1) and gets bottom-decked!
    let opp = r.place_stack(1, &["OPP-SRC", "OPP-SRC", "OPP-SRC", "OPP-SRC", "OPP-TOP"]);
    let mem_before = r.memory();
    assert!(r
        .game
        .digivolve_from_hand(0, 0, host.index as usize, PlaySource::ByDigivolve));
    assert_eq!(mem_before - r.memory(), 3, "Night Claw Lv.5 alt route costs 3");
    assert!(r.game.has_keyword(host, Keyword::Iceclad));
    assert!(r.game.has_keyword(host, Keyword::Blocker));

    r.auto_resolve().unwrap();
    assert_eq!(
        r.battle_area_size(1),
        0,
        "after stripping 4 sources, opp Digimon has 0 sources <= 1 and is returned to deck bottom"
    );
    assert_eq!(r.trash_size(1), 4, "all 4 stripped sources went to opponent's trash");
}

#[test]
fn bt22_077_when_digivolving_without_same_level_pair_skips_strip_but_still_bottom_decks_eligible() {
    let mut r = base().hand(0, &[ID]).start();
    r.set_first_player(0);
    let host = r.place_on_field(0, "NC-LV5", Some(0));
    // Opp A has 2 sources (not <= 1), Opp B has 1 source (<= 1).
    let _opp_a = r.place_stack(1, &["OPP-SRC", "OPP-SRC", "OPP-TOP"]);
    let _opp_b = r.place_stack(1, &["OPP-SRC", "OPP-TOP"]);

    assert!(r
        .game
        .digivolve_from_hand(0, 0, host.index as usize, PlaySource::ByDigivolve));
    r.auto_resolve().unwrap();

    // Only Opp B (1 source) could be bottom-decked; Opp A stays intact with 2 sources.
    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(r.game.players[1].battle_area[0].card_sources.len(), 3);
}

#[test]
fn bt22_077_end_of_your_turn_own_and_inherited_may_unsuspend_digimon() {
    // Own [End of Your Turn][OPT]
    let mut r = base().start();
    let diana = r.place_on_field(0, ID, Some(0));
    r.game.suspend(diana);
    r.game
        .enqueue_triggered(EffectTiming::EndOfYourTurn, TriggerSource::Permanent(diana));
    r.game.drain_effect_queue();
    assert!(r.pending_is_optional());
    r.accept_optional_trigger().unwrap();
    r.auto_resolve().unwrap();
    assert!(!r.game.players[0].battle_area[diana.index as usize].is_suspended);

    // Inherited [End of Your Turn][OPT]
    let mut r = base().start();
    let top = r.place_stack(0, &[ID, "TOP-LV7"]);
    r.game.suspend(top);
    r.game
        .enqueue_triggered(EffectTiming::EndOfYourTurn, TriggerSource::Permanent(top));
    r.game.drain_effect_queue();
    assert!(r.pending_is_optional());
    r.accept_optional_trigger().unwrap();
    r.auto_resolve().unwrap();
    assert!(!r.game.players[0].battle_area[top.index as usize].is_suspended);
}
