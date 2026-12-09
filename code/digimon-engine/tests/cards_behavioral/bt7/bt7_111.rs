//! Behavioral tests for BT7-111 Lucemon: Chaos Mode.
//!
//! Printed text (official Bandai DB):
//!   Your [Lucemon] can digivolve into this card in your hand for a memory cost
//!     of 7, ignoring this card's digivolution requirements.
//!   For every 10 cards in your trash, reduce the memory cost when playing this
//!     card from your hand by 3.
//!   [On Play][When Digivolving] Delete 1 of your opponent's Tamers or level 6
//!     or lower Digimon.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::{
    build_action_mask,
    space::encode_digivolve,
};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, PlaySource};

const CARD_ID: &str = "BT7-111";

fn digi(id: &str, name: &str, level: u8, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(10000);
    c.colors = vec![color];
    c
}

fn tamer(id: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.colors = vec![color];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT7-111 YAML compiles")
        .add_card(digi("FILL", "Filler", 3, CardColor::White))
        .add_card(digi("LUCEMON", "Lucemon", 3, CardColor::Yellow))
        .add_card(digi("OTHER-LV4", "Devimon", 4, CardColor::Purple))
        .add_card(digi("OPP-LV6", "Opp Lv6", 6, CardColor::Blue))
        .add_card(digi("OPP-LV7", "Opp Lv7", 7, CardColor::Blue))
        .add_card(tamer("OPP-TAMER", CardColor::Blue))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
}

#[test]
fn bt7_111_alt_digivolve_onto_lucemon_for_7_and_rejects_other_digimon() {
    for (base_id, allowed) in [("LUCEMON", true), ("OTHER-LV4", false)] {
        let mut r = builder().hand(0, &[CARD_ID]).start();
        let h = r.place_on_field(0, base_id, Some(0));
        r.set_phase(GamePhase::Main);

        let a = encode_digivolve(0, h.index as u16);
        assert_eq!(build_action_mask(&r.game, 0)[a as usize] > 0.5, allowed, "{base_id}");
        if allowed {
            r.game.decode_action(a, 0);
            r.auto_resolve().unwrap();
            assert_eq!(r.memory(), 3); // 10 - 7
        }
    }
}

#[test]
fn bt7_111_play_cost_reduces_by_3_per_10_cards_in_trash() {
    for (trash_count, expected_cost) in [(0usize, 14i16), (9, 14), (10, 11), (20, 8)] {
        let mut r = builder().hand(0, &[CARD_ID]).memory(10).start();
        for _ in 0..trash_count {
            r.inject_trash(0, "FILL");
        }
        r.set_phase(GamePhase::Main);

        r.play(0, 0).expect("Lucemon Chaos Mode plays");
        r.auto_resolve().unwrap();
        assert_eq!(r.memory(), 10 - expected_cost, "trash={trash_count}");
    }
}

#[test]
fn bt7_111_on_play_deletes_tamer_or_lv6_or_lower_and_excludes_lv7() {
    let mut r = builder().hand(0, &[CARD_ID]).memory(15).start();
    r.place_on_field(1, "OPP-TAMER", Some(0));
    r.place_on_field(1, "OPP-LV6", Some(0));
    r.place_on_field(1, "OPP-LV7", Some(0));
    r.set_phase(GamePhase::Main);

    r.play(0, 0).expect("Lucemon Chaos Mode plays");
    let candidates = r.prompt_card_candidates();
    assert!(candidates.iter().any(|(_, id)| id == "OPP-TAMER"));
    assert!(candidates.iter().any(|(_, id)| id == "OPP-LV6"));
    assert!(!candidates.iter().any(|(_, id)| id == "OPP-LV7"));

    r.choose_prompt_card("OPP-TAMER", None).unwrap();
    r.auto_resolve().unwrap();

    assert!(!r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "OPP-TAMER"));
    assert_eq!(r.battle_area_size(1), 2);
}
