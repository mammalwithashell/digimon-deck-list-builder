//! ST10-15 Darkness Wave — Option, Purple, Cost 1.
//!
//! Printed text (official Bandai DB):
//!   [Main] Trash the top 3 cards of your deck. Then, if you have a yellow
//!     Digimon in play, return 1 yellow or purple Digimon card from your trash
//!     to your hand.
//!   [Security] Activate this card's [Main] effect.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};
use digimon_engine::selection::OptionPlayResult;

const ID: &str = "ST10-15";

fn make_mon(id: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(4);
    c.dp = Some(4000);
    c.colors = vec![color];
    c
}

#[test]
fn st10_15_main_mills_3_and_returns_yellow_or_purple_digimon_when_yellow_digimon_in_play() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST10-15 YAML loads")
        .add_card(make_mon("P-HOST", CardColor::Purple))
        .add_card(make_mon("Y-HOST", CardColor::Yellow))
        .add_card(make_mon("Y-MILL", CardColor::Yellow))
        .add_card(make_mon("R-MILL", CardColor::Red))
        .hand(0, &[ID])
        .deck(0, &["R-MILL", "R-MILL", "R-MILL", "Y-MILL"])
        .deck(1, &["R-MILL"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    r.place_on_field(0, "P-HOST", Some(0));
    r.place_on_field(0, "Y-HOST", Some(0));

    let res = r.game.play_option_from_hand(0, 0);
    assert!(!matches!(res, OptionPlayResult::Invalid));

    // Only Y-MILL is a yellow/purple Digimon in trash (R-MILLs are red).
    let cands = r.prompt_card_candidates();
    assert_eq!(cands.len(), 1);
    assert_eq!(cands[0].1, "Y-MILL");
    r.choose_prompt_card("Y-MILL", None)
        .expect("return Y-MILL to hand");

    assert!(r.game.players[0].hand.iter().any(|c| c.card_id(&r.game.card_data) == "Y-MILL"));
    assert_eq!(r.deck_size(0), 1, "3 cards milled from deck");
}

#[test]
fn st10_15_main_mills_3_without_recovery_when_no_yellow_digimon_in_play() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST10-15 YAML loads")
        .add_card(make_mon("P-HOST", CardColor::Purple))
        .add_card(make_mon("P-MILL", CardColor::Purple))
        .hand(0, &[ID])
        .deck(0, &["P-MILL", "P-MILL", "P-MILL", "P-MILL"])
        .deck(1, &["P-MILL"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    r.place_on_field(0, "P-HOST", Some(0));

    let res = r.game.play_option_from_hand(0, 0);
    assert!(!matches!(res, OptionPlayResult::Invalid));
    assert!(
        r.pending_selection().is_none(),
        "no recovery prompt without a yellow Digimon in play"
    );
    assert_eq!(r.deck_size(0), 1, "still milled 3 cards");
}
