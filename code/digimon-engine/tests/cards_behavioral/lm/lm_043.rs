//! LM-043 Darkdramon — Digimon, Black/Purple, Lv.6, cost 7, 12000 DP.
//! Traits: Cyborg, D-Brigade, ACCEL. Attribute: Virus. ACE.
//!
//! # Card text (official Bandai DB — data/card_bundles/LM-043.md)
//! [Digivolve] Black Lv.5 / Purple Lv.5: Cost 4
//! [Digivolve] Lv.5 w/[D-Brigade]/[ACCEL] trait: Cost 3
//! {Hand} [Counter] ＜Blast Digivolve＞
//! ＜Scapegoat＞
//! [On Play] [When Digivolving] ＜De-Digivolve 1＞ 1 of your opponent's Digimon.
//!   Then, delete all of their Digimon with the lowest play cost.
//! Special Rule: ＜Overflow (-4)＞
//! Inherited Effect
//! ＜Collision＞

#![allow(dead_code)]

use digimon_dsl::compiled::{CompiledClause, CompiledDeclarativeClause};
use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::{encode_attack, encode_digivolve};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword, PlaySource};

const CARD_ID: &str = "LM-043";

fn digimon(id: &str, level: u8, cost: u16, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(1000 * level as i32);
    c.play_cost = cost;
    c.colors = vec![color];
    c.traits = traits.iter().map(|t| (*t).to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("LM-043 YAML loads")
        .add_card(make_test_card("FILL", "Filler"))
        .add_card(digimon("LV5-BLACK", 5, 7, CardColor::Black, &["Machine"]))
        .add_card(digimon("LV5-PURPLE", 5, 7, CardColor::Purple, &["Undead"]))
        .add_card(digimon("LV5-RED-DB", 5, 7, CardColor::Red, &["D-Brigade"]))
        .add_card(digimon("LV5-RED-ACCEL", 5, 7, CardColor::Red, &["ACCEL"]))
        .add_card(digimon("LV5-RED", 5, 7, CardColor::Red, &["Dragon"]))
        .add_card(digimon("OPP-C3", 3, 3, CardColor::Blue, &["Beast"]))
        .add_card(digimon("OPP-C5", 4, 5, CardColor::Blue, &["Beast"]))
        .add_card(digimon("OPP-C8", 5, 8, CardColor::Blue, &["Beast"]))
        .add_card(digimon("HOST-LV7", 7, 15, CardColor::Black, &["Cyborg"]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
}

#[test]
fn lm_043_ace_keywords_inherited_collision_and_digivolution_routes() {
    let r = builder().start();
    let card = r.compiled_card(CARD_ID).unwrap();
    assert_eq!(card.ace_overflow, Some(-4));
    assert!(card.effects.iter().any(|c| matches!(
        c,
        CompiledClause::Declarative(CompiledDeclarativeClause::GrantKeyword { keyword, .. })
            if keyword == "BlastDigivolve"
    )));

    for (base, expected_cost) in [
        ("LV5-BLACK", Some(4)),
        ("LV5-PURPLE", Some(4)),
        ("LV5-RED-DB", Some(3)),
        ("LV5-RED-ACCEL", Some(3)),
        ("LV5-RED", None),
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

    let mut r = builder().start();
    let me = r.place_on_field(0, CARD_ID, Some(0));
    let stack = r.place_stack(0, &[CARD_ID, "HOST-LV7"]);
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(me, Keyword::Scapegoat));
    assert!(!r.game.has_keyword(me, Keyword::Collision));
    assert!(r.game.has_keyword(stack, Keyword::Collision));
}

#[test]
fn lm_043_on_play_dedigivolves_1_then_deletes_all_tied_lowest_play_cost() {
    let mut r = builder().start();
    let me = r.place_on_field(0, CARD_ID, Some(0));
    // Stack OPP-C3 under OPP-C5 (cost 5 on top); once De-Digivolved 1, it becomes cost 3,
    // tying with the other OPP-C3 — BOTH get deleted while OPP-C8 survives!
    let opp_stacked = r.place_stack(1, &["OPP-C3", "OPP-C5"]);
    let _opp_c3_other = r.place_on_field(1, "OPP-C3", Some(0));
    let _opp_c8 = r.place_on_field(1, "OPP-C8", Some(0));

    r.fire_on_play(0, me.index as usize);
    r.execute_action(0, encode_attack(0, opp_stacked.index as u16)).unwrap();
    let _ = r.auto_resolve_declaring_max();

    assert_eq!(r.battle_area_size(1), 1, "both tied cost-3 Digimon deleted; cost-8 survives");
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-C8"
    );
}
