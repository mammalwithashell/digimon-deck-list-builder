//! BT9-020 Gabumon (X Antibody) — Digimon, Lv.3, Blue, DP 2000, Cost 3.
//!
//! Printed:
//!   [Digivolve] [Gabumon]: Cost 0
//!   [On Play] [When Digivolving] Reveal the top 3 cards of your deck. Add 1
//!   card with [Garurumon] or [Omnimon] in its name and 1 [X Antibody] among
//!   them to your hand. Place the remaining cards at the bottom of your deck in
//!   any order.

use digimon_engine::action::space::{encode_digivolve, PLAY_HAND_START, SEL_REVEAL_START};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::selection::SelectionKind;

const ID: &str = "BT9-020";

fn digimon(id: &str, name: &str, lv: u8) -> CardData {
    let mut c = make_test_card_with_level(id, name, lv);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.dp = Some(3000);
    c
}

fn x_antibody(id: &str) -> CardData {
    let mut c = make_test_card_with_level(id, "X Antibody", 0);
    c.card_kind = CardKind::Option;
    c.colors = vec![CardColor::White];
    c.level = None;
    c.dp = None;
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT9-020 compiles")
        .add_card(digimon("GABU", "Gabumon", 3))
        .add_card(digimon("GARURU", "WereGarurumon", 5))
        .add_card(x_antibody("X-ANTI"))
        .add_card(digimon("FILL", "Filler", 3))
        .add_card(digimon("TAIL", "Tail", 3))
        .deck(1, &["TAIL"; 6])
        .memory(10)
}

#[test]
fn bt9_020_on_play_reveals_3_adds_garurumon_and_x_antibody() {
    let mut r = base()
        .hand(0, &[ID])
        .deck(0, &["TAIL", "FILL", "GARURU", "X-ANTI"])
        .start();
    r.skip_mulligan();
    r.game.decode_action(PLAY_HAND_START, 0);

    assert_eq!(r.game.revealed_cards.len(), 3);
    r.choose_prompt_card("GARURU", None).unwrap();
    r.choose_prompt_card("X-ANTI", None).unwrap();
    while let Some(view) = r.pending_selection_view() {
        if matches!(view.kind, SelectionKind::OrderedPermutation { .. }) {
            r.execute_action(0, SEL_REVEAL_START).unwrap();
        } else {
            break;
        }
    }
    r.auto_resolve().unwrap();

    let hand_ids: Vec<String> = r.game.players[0]
        .hand
        .iter()
        .map(|c| c.card_id(&r.game.card_data).to_string())
        .collect();
    assert!(hand_ids.contains(&"GARURU".to_string()));
    assert!(hand_ids.contains(&"X-ANTI".to_string()));
}

#[test]
fn bt9_020_alt_digivolves_onto_gabumon_for_0_and_triggers_when_digivolving() {
    let mut r = base()
        .hand(0, &[ID])
        .deck(0, &["TAIL", "FILL", "GARURU", "X-ANTI", "FILL"])
        .start();
    r.skip_mulligan();
    let host = r.place_on_field(0, "GABU", Some(0));
    let before = r.memory();

    r.game.decode_action(encode_digivolve(0, host.index as u16), 0);
    assert_eq!(before - r.memory(), 0, "alt digivolve onto Gabumon costs 0");
    assert_eq!(r.game.revealed_cards.len(), 3);
    r.choose_prompt_card("GARURU", None).unwrap();
    r.choose_prompt_card("X-ANTI", None).unwrap();
    r.auto_resolve().unwrap();
}
