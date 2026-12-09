//! ST8-03 Dracomon — Digimon, Lv.3, Blue, DP 2000, Cost 3.
//!
//! Printed:
//!   [On Play] Reveal the top 3 cards of your deck. Add 1 Digimon card with
//!   [Dramon] in its name among them to your hand. Place the remaining cards at
//!   the bottom of your deck in any order.

use digimon_engine::action::space::{PLAY_HAND_START, SEL_REVEAL_START};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::selection::SelectionKind;

const ID: &str = "ST8-03";

fn digimon(id: &str, name: &str, lv: u8) -> CardData {
    let mut c = make_test_card_with_level(id, name, lv);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.dp = Some(4000);
    c
}

fn option(id: &str, name: &str) -> CardData {
    let mut c = make_test_card_with_level(id, name, 0);
    c.card_kind = CardKind::Option;
    c.colors = vec![CardColor::Blue];
    c.level = None;
    c.dp = None;
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST8-03 compiles")
        .add_card(digimon("CORE", "Coredramon", 4))
        .add_card(option("OPT-DRAMON", "Dramon Strike"))
        .add_card(digimon("FILL", "Gabumon", 3))
        .add_card(digimon("TAIL", "Tail", 3))
        .deck(1, &["TAIL"; 6])
        .memory(10)
}

#[test]
fn st8_03_on_play_reveals_3_and_adds_dramon_digimon_only() {
    let mut r = base()
        .hand(0, &[ID])
        .deck(0, &["TAIL", "FILL", "OPT-DRAMON", "CORE"])
        .start();
    r.skip_mulligan();
    r.game.decode_action(PLAY_HAND_START, 0);

    assert_eq!(r.game.revealed_cards.len(), 3);
    let cands: Vec<String> = r.prompt_card_candidates().into_iter().map(|(_, id)| id).collect();
    assert_eq!(cands, vec!["CORE".to_string()], "Option with Dramon in name excluded");
    r.choose_prompt_card("CORE", None).unwrap();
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
    assert_eq!(hand_ids, vec!["CORE".to_string()]);
    assert_eq!(r.deck_size(0), 3, "TAIL + 2 bottomed cards");
}
