//! BT23-083 Fei — Tamer, Green/Black, Cost 4. Traits: Zaxon, CS.
//! [Start of Your Main Phase] If you have a [Royal Base] or [CS] Digimon, gain 1 memory.
//! [All Turns] When cards are placed face up in your security stack, if any have [Zaxon] or [Royal Base],
//!   by suspending this Tamer, gain 1 memory. Then, if you have 7 or fewer cards in hand, <Draw 1>.
//! [Security] Play this card without paying the cost.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, CardSourceRef, StackPosition};

const ID: &str = "BT23-083";

fn digimon(id: &str, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.level = Some(4);
    c.dp = Some(5000);
    c.play_cost = 4;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-083 loads")
        .add_card(digimon("RB", &["Royal Base"]))
        .add_card(digimon("ZAXON", &["Zaxon"]))
        .add_card(digimon("PLAIN", &["Beast"]))
        .add_card(digimon("FILL", &[]))
}

#[test]
fn bt23_083_face_up_zaxon_or_royal_base_security_placement_gains_1_memory_and_draws_when_hand_lte_7() {
    let mut r = builder()
        .hand(0, &["ZAXON", "PLAIN"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(2)
        .start();

    let fei = r.place_on_field(0, ID, Some(0));

    // Face-DOWN placement must NOT trigger Fei.
    assert!(r.game.place_on_security(0, CardSourceRef::Hand(0, 1), StackPosition::Bottom, false));
    r.game.drain_effect_queue();
    assert!(r.pending_selection().is_none(), "face-down placement does not trigger Fei");

    // Face-UP placement of [Zaxon] card triggers Fei: suspend -> +1 memory & Draw 1 (hand <= 7).
    let mem_before = r.memory();
    let hand_before = r.hand_size(0); // 1 card (ZAXON) before placement
    assert!(r.game.place_on_security(0, CardSourceRef::Hand(0, 0), StackPosition::Bottom, true));
    r.game.drain_effect_queue();
    r.accept_optional_trigger().expect("accept suspend Fei");
    let _ = r.auto_resolve();

    assert!(r.game.players[0].battle_area[fei.index as usize].is_suspended);
    assert_eq!(r.memory(), mem_before + 1);
    // Placed 1 from hand (-1), drew 1 (+1) => same hand size
    assert_eq!(r.hand_size(0), hand_before);
}

#[test]
fn bt23_083_no_draw_when_hand_above_7_and_start_of_main_gains_memory_with_royal_base() {
    let mut r = builder()
        .hand(0, &["RB", "FILL", "FILL", "FILL", "FILL", "FILL", "FILL", "FILL", "FILL"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(2)
        .start();

    let _fei = r.place_on_field(0, ID, Some(0));
    r.place_on_field(0, "RB", Some(0));

    // Start of Main Phase gains 1 memory (2 -> 3)
    r.game.enter_main_phase();
    assert_eq!(r.memory(), 3);

    // Place RB face up -> hand drops 9 -> 8 (> 7), so gains 1 memory but does NOT draw.
    assert!(r.game.place_on_security(0, CardSourceRef::Hand(0, 0), StackPosition::Bottom, true));
    r.game.drain_effect_queue();
    r.accept_optional_trigger().expect("accept suspend Fei");
    let _ = r.auto_resolve();

    assert_eq!(r.memory(), 4);
    assert_eq!(r.hand_size(0), 8, "hand > 7 suppresses Draw 1");
}
