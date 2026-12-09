//! Behavioral tests for BT7-035 Kazemon.
//!
//! Printed text (official Bandai DB):
//!   Standard circle: Yellow Lv.3 / Cost 2
//!   You may digivolve this card from your hand onto one of your yellow Tamers
//!     as if the Tamer is a level 3 yellow Digimon.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::{
    build_action_mask,
    space::encode_digivolve,
};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, CardSourceRef, CostDelta, GamePhase, PlaySource};

const CARD_ID: &str = "BT7-035";

fn tamer(id: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.colors = vec![color];
    c
}

fn rookie(id: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(3);
    c.dp = Some(2000);
    c.colors = vec![color];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT7-035 YAML compiles")
        .add_card(rookie("FILL", CardColor::White))
        .add_card(rookie("Y-LV3", CardColor::Yellow))
        .add_card(rookie("R-LV3", CardColor::Red))
        .add_card(tamer("Y-TAMER", CardColor::Yellow))
        .add_card(tamer("R-TAMER", CardColor::Red))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
}

#[test]
fn bt7_035_digivolves_onto_yellow_tamer_or_yellow_lv3_for_2_and_rejects_red() {
    for (base_id, allowed) in [
        ("Y-TAMER", true),
        ("Y-LV3", true),
        ("R-TAMER", false),
        ("R-LV3", false),
    ] {
        let mut r = builder().hand(0, &[CARD_ID]).start();
        let h = r.place_on_field(0, base_id, Some(0));
        r.set_phase(GamePhase::Main);

        let a = encode_digivolve(0, h.index as u16);
        assert_eq!(build_action_mask(&r.game, 0)[a as usize] > 0.5, allowed, "{base_id}");
        if allowed {
            r.game.decode_action(a, 0);
            r.auto_resolve().unwrap();
            assert_eq!(r.memory(), 8);
            assert_eq!(
                r.game.players[0].battle_area[0]
                    .top_card()
                    .card_id(&r.game.card_data),
                CARD_ID
            );
        }
    }
}

#[test]
fn bt7_035_yellow_tamer_route_is_hand_only() {
    let mut r = builder().hand(0, &[CARD_ID]).start();
    let card = r.game.players[0].hand.remove(0);
    r.game.players[0].trash.push(card);
    let h = r.place_on_field(0, "Y-TAMER", Some(0));
    r.set_phase(GamePhase::Main);

    let ok = r.game.effect_initiated_digivolve_from_source(
        0,
        CardSourceRef::Trash(0, 0),
        h,
        CostDelta::Reduce(0),
        false,
        PlaySource::ByEffect,
    );
    assert!(!ok, "Tamer evolution permission is from hand only");
}
