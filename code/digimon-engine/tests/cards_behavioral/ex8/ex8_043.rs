//! EX8-043 MetalTyrannomon — Digimon, Green/Black, Lv.5, cost 7, 7000 DP.
//! Traits: Cyborg, Dinosaur. Attribute: Virus.
//!
//! # Card text (official Bandai DB — data/card_bundles/EX8-043.md)
//! [Digivolve] Green Lv.4 / Black Lv.4: Cost 4
//! [Digivolve] Lv.4 w/[Dinosaur] trait: Cost 3
//! [On Play] [When Digivolving] You may suspend 1 Digimon. Then, if this
//!   Digimon is suspended, ＜De-Digivolve 1＞ 1 of your opponent's Digimon and,
//!   until the end of your opponent's turn, their effects can't return this
//!   Digimon to hands or decks or affect it with ＜De-Digivolve＞ effects.
//! (Rule) Trait: Has [Dinosaur] Type.
//! Inherited Effect
//! [All Turns] [Once Per Turn] When this Digimon deletes your opponent's
//!   Digimon in battle, trash their top security card.

#![allow(dead_code)]

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::{encode_attack, encode_digivolve, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, ModifierType, PlaySource};

const CARD_ID: &str = "EX8-043";

fn digimon(id: &str, level: u8, dp: i32, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = u16::from(level);
    c.colors = vec![color];
    c.traits = traits.iter().map(|t| (*t).to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX8-043 YAML loads")
        .add_card(make_test_card("FILL", "Filler"))
        .add_card(digimon("LV4-GREEN", 4, 4000, CardColor::Green, &["Beast"]))
        .add_card(digimon("LV4-BLACK", 4, 4000, CardColor::Black, &["Machine"]))
        .add_card(digimon("LV4-RED-DINO", 4, 4000, CardColor::Red, &["Dinosaur"]))
        .add_card(digimon("LV4-RED", 4, 4000, CardColor::Red, &["Beast"]))
        .add_card(digimon("OPP-LV3", 3, 3000, CardColor::Blue, &["Beast"]))
        .add_card(digimon("OPP-LV4", 4, 4000, CardColor::Blue, &["Beast"]))
        .add_card(digimon("HOST-BIG", 6, 12000, CardColor::Green, &["Dinosaur"]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .security(1, &["FILL", "FILL", "FILL"])
        .memory(10)
}

#[test]
fn ex8_043_digivolution_routes_green_black_4_and_dinosaur_3() {
    for (base, expected_cost) in [
        ("LV4-GREEN", Some(4)),
        ("LV4-BLACK", Some(4)),
        ("LV4-RED-DINO", Some(3)),
        ("LV4-RED", None),
    ] {
        let mut r = builder().hand(0, &[CARD_ID]).start();
        r.game.turn_count = 1;
        r.game.current_phase = GamePhase::Main;
        let slot = r.place_on_field(0, base, Some(0)).index as usize;
        let legal = build_action_mask(&r.game, 0)[encode_digivolve(0, slot as u16) as usize] > 0.5;
        assert_eq!(legal, expected_cost.is_some(), "{base}");
        if let Some(cost) = expected_cost {
            let mem = r.memory();
            assert!(r.game.digivolve_from_hand(0, 0, slot, PlaySource::ByHand));
            assert_eq!(mem - r.memory(), cost, "{base} costs {cost}");
        }
    }
}

#[test]
fn ex8_043_on_play_suspends_self_triggers_dedigivolve_and_protections() {
    let mut r = builder().start();
    let me = r.place_on_field(0, CARD_ID, Some(0));
    let opp = r.place_stack(1, &["OPP-LV3", "OPP-LV4"]);
    r.fire_on_play(0, me.index as usize);

    // Optional suspend any Digimon — both own MetalTyrannomon and opponent Digimon offered.
    let view = r.pending_selection_view().expect("optional suspend pick");
    assert!(view.is_optional);
    assert_eq!(view.valid_action_ids.len(), 2, "both players' Digimon offered");
    r.execute_action(0, encode_attack(0, me.index as u16)).unwrap();

    // Now suspended -> mandatory De-Digivolve 1 on opponent Digimon.
    let view2 = r.pending_selection_view().expect("mandatory De-Digivolve pick");
    assert!(!view2.is_optional);
    r.execute_action(0, encode_attack(0, opp.index as u16)).unwrap();
    let _ = r.auto_resolve_declaring_max();

    assert!(r.game.players[0].battle_area[me.index as usize].is_suspended);
    assert_eq!(
        r.game.players[1].battle_area[opp.index as usize].card_sources.len(),
        1,
        "opponent De-Digivolved by 1"
    );
    assert!(r.modifiers().has(me, ModifierType::CannotBeReturnedToHand));
    assert!(r.modifiers().has(me, ModifierType::CannotBeReturnedToDeck));
    assert!(r.modifiers().has(me, ModifierType::CannotBeDeDigivolved));
}

#[test]
fn ex8_043_on_play_declining_suspend_while_unsuspended_skips_dedigivolve_and_protections() {
    let mut r = builder().start();
    let me = r.place_on_field(0, CARD_ID, Some(0));
    let opp = r.place_stack(1, &["OPP-LV3", "OPP-LV4"]);
    r.fire_on_play(0, me.index as usize);

    r.execute_action(0, PASS).unwrap();
    let _ = r.auto_resolve();

    assert!(!r.game.players[0].battle_area[me.index as usize].is_suspended);
    assert_eq!(r.game.players[1].battle_area[opp.index as usize].card_sources.len(), 2);
    assert!(!r.modifiers().has(me, ModifierType::CannotBeReturnedToHand));
    assert!(!r.modifiers().has(me, ModifierType::CannotBeReturnedToDeck));
    assert!(!r.modifiers().has(me, ModifierType::CannotBeDeDigivolved));
}

#[test]
fn ex8_043_inherited_trashes_opponent_top_security_when_deleting_in_battle_opt() {
    let mut r = builder().start();
    let host = r.place_stack(0, &[CARD_ID, "HOST-BIG"]);
    let opp_def = r.place_field_stack(1, &["OPP-LV4"], true, 0);
    let sec_before = r.security_count(1);

    r.battle_digimon(host, opp_def);
    let _ = r.auto_resolve();

    assert_eq!(r.battle_area_size(1), 0, "opponent Digimon deleted in battle");
    assert_eq!(r.security_count(1), sec_before - 1, "trashed opponent's top security card");
}
