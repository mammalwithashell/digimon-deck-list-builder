//! BT10-097 Blazing Memory Boost! — Option, Blue, Cost 5, Blue Flare.
//!
//! Printed text (data/card_bundles/BT10-097.md):
//!   [Main] Reveal the top 6 cards of your deck. You may add 2 cards with
//!   [Blue Flare] in their traits among them to your hand, and play 1
//!   [Kiriha Aonuma] among them without paying its memory cost. Place the rest
//!   at the bottom of your deck in any order. Then, place this card in your
//!   Battle Area.
//!   [Main] <Delay> (By trashing this card in your battle area, activate the
//!   effect below. You can't activate this effect the turn this card enters
//!   play.) ・Gain 2 memory.
//!   [Security] Place this card in its owner's battle area.

use digimon_engine::action::space::{
    EFFECTS_PER_PERMANENT, FIELD_EFFECT_SLOT_FOR_MAIN, FIELD_EFFECT_START,
};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::selection::{OptionPlayResult, SelectionKind};

fn mon(id: &str, name: &str, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.level = Some(4);
    c.dp = Some(4000);
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn tamer(id: &str, name: &str, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Blue];
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn bt10_097_main_reveals_six_adds_two_blue_flare_plays_kiriha_and_places_delay() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT10-097")
        .expect("BT10-097 YAML loads")
        .add_card(mon("BLUE-SRC", "BlueSrc", &["Blue Flare"]))
        .add_card(mon("BF1", "Gaossmon", &["Reptile", "Blue Flare"]))
        .add_card(mon("BF2", "Greymon", &["Dinosaur", "Blue Flare"]))
        .add_card(tamer("KIRIHA", "Kiriha Aonuma", &["General", "Blue Flare"]))
        .add_card(mon("PAD1", "Pad1", &["Beast"]))
        .add_card(mon("PAD2", "Pad2", &["Beast"]))
        .add_card(mon("PAD3", "Pad3", &["Beast"]))
        .hand(0, &["BT10-097"])
        .deck(
            0,
            &["PAD1", "PAD3", "PAD2", "PAD1", "KIRIHA", "BF2", "BF1"],
        )
        .deck(1, &["PAD1"; 5])
        .memory(8)
        .start();
    r.game.enter_main_phase();
    r.place_on_field(0, "BLUE-SRC", Some(0)); // satisfies Blue color requirement

    assert_eq!(
        r.game.play_option_from_hand(0, 0),
        OptionPlayResult::Pending
    );

    // Bucket 0: pick 2 Blue Flare cards to hand.
    r.choose_prompt_card("BF1", None).unwrap();
    r.choose_prompt_card("BF2", None).unwrap();
    // Bucket 1: pick Kiriha Aonuma to play free.
    r.choose_prompt_card("KIRIHA", None).unwrap();
    // Order remaining 3 cards to bottom.
    while let Some(SelectionKind::OrderedPermutation { remaining }) = r.pending_kind() {
        if remaining == 0 {
            break;
        }
        let act = r.pending_selection_view().unwrap().valid_action_ids[0];
        r.execute_action(0, act).unwrap();
    }
    assert!(r.pending_selection().is_none());
    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "BF1"));
    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "BF2"));
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "KIRIHA"));
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "BT10-097"));
}

#[test]
fn bt10_097_delay_gains_two_memory_on_later_turn_and_security_places_in_battle_area() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT10-097")
        .expect("BT10-097 YAML loads")
        .add_card(mon("ATK", "Attacker", &["Beast"]))
        .security(1, &["BT10-097"])
        .deck(0, &["ATK"; 10])
        .deck(1, &["ATK"; 10])
        .memory(5)
        .start();
    r.game.enter_main_phase();

    // Security places Blazing Memory Boost! into P1's battle area.
    let atk = r.place_on_field(0, "ATK", Some(0));
    let _ = r.attack_player(atk, 1, false);
    assert!(r.pending_selection().is_none());
    let delay_idx = r.game.players[1]
        .battle_area
        .iter()
        .position(|p| p.top_card().card_id(&r.game.card_data) == "BT10-097")
        .expect("security placed Blazing Memory Boost! in battle area");

    // Advance to P1's turn (after placing turn) -> Delay gains 2 memory.
    r.end_turn(); // P0 -> P1
    r.game.enter_main_phase();
    let mem_before = r.memory();
    let delay_action =
        FIELD_EFFECT_START + (delay_idx as u16) * EFFECTS_PER_PERMANENT + FIELD_EFFECT_SLOT_FOR_MAIN;
    r.game.decode_action(delay_action, 1);
    assert_eq!(r.memory(), mem_before + 2);
    assert_eq!(r.battle_area_size(1), 0, "Delay trashed Blazing Memory Boost!");
}
