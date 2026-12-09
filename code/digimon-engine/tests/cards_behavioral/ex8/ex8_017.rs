//! EX8-017 Crabmon — Digimon, Blue, Lv.3, cost 3, 1000 DP. Traits: Crustacean, DS.
//!
//! # Card text (official Bandai DB — data/card_bundles/EX8-017.md)
//! [Digivolve] Blue Lv.2: Cost 0
//! [Digivolve] Lv.2 w/[DS] trait: Cost 0
//! [On Play] 1 of your Digimon gains ＜Blocker＞ until the end of your opponent's turn.
//! Inherited Effect
//! ＜Jamming＞

#![allow(dead_code)]

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::{encode_attack, encode_digivolve};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword, PlaySource};

const CARD_ID: &str = "EX8-017";

fn digimon(id: &str, level: u8, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(1000 * level as i32);
    c.play_cost = u16::from(level);
    c.colors = vec![color];
    c.traits = traits.iter().map(|t| (*t).to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX8-017 YAML loads")
        .add_card(make_test_card("FILL", "Filler"))
        .add_card(digimon("LV2-BLUE", 2, CardColor::Blue, &["Lesser"]))
        .add_card(digimon("LV2-RED-DS", 2, CardColor::Red, &["Lesser", "DS"]))
        .add_card(digimon("LV2-RED", 2, CardColor::Red, &["Lesser"]))
        .add_card(digimon("ALLY", 4, CardColor::Blue, &["DS"]))
        .add_card(digimon("HOST", 4, CardColor::Blue, &["DS"]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
}

#[test]
fn ex8_017_digivolves_from_blue_lv2_or_any_color_ds_lv2_for_0() {
    for (base, expected) in [
        ("LV2-BLUE", true),
        ("LV2-RED-DS", true),
        ("LV2-RED", false),
    ] {
        let mut r = builder().hand(0, &[CARD_ID]).start();
        r.game.turn_count = 1;
        r.game.current_phase = GamePhase::Main;
        let slot = r.place_on_field(0, base, Some(0)).index as usize;
        let legal = build_action_mask(&r.game, 0)[encode_digivolve(0, slot as u16) as usize] > 0.5;
        assert_eq!(legal, expected, "{base}");
        if expected {
            let mem = r.memory();
            assert!(r.game.digivolve_from_hand(0, 0, slot, PlaySource::ByHand));
            assert_eq!(mem - r.memory(), 0, "{base} costs 0");
        }
    }
}

#[test]
fn ex8_017_on_play_grants_blocker_until_end_of_opponents_turn() {
    let mut r = builder().start();
    let crab = r.place_on_field(0, CARD_ID, Some(0));
    let ally = r.place_on_field(0, "ALLY", Some(0));
    r.fire_on_play(0, crab.index as usize);

    let view = r.pending_selection_view().expect("mandatory own Digimon pick");
    assert!(!view.is_optional);
    let ally_action = encode_attack(0, ally.index as u16);
    assert!(view.valid_action_ids.contains(&ally_action));
    r.execute_action(0, ally_action).unwrap();
    let _ = r.auto_resolve();

    assert!(r.game.has_keyword(ally, Keyword::Blocker));
    assert!(!r.game.has_keyword(crab, Keyword::Blocker));

    // Persists through opponent's turn, expires when opponent's turn ends.
    r.end_turn();
    assert!(r.game.has_keyword(ally, Keyword::Blocker), "still active on opponent's turn");
    r.end_turn();
    assert!(!r.game.has_keyword(ally, Keyword::Blocker), "expired after opponent's turn");
}

#[test]
fn ex8_017_inherited_grants_jamming() {
    let mut r = builder().start();
    let stack = r.place_stack(0, &[CARD_ID, "HOST"]);
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(stack, Keyword::Jamming));

    // Non-inherited Crabmon on top does NOT have Jamming.
    let solo = r.place_on_field(0, CARD_ID, Some(0));
    r.game.tick_declarative_effects();
    assert!(!r.game.has_keyword(solo, Keyword::Jamming));
}
