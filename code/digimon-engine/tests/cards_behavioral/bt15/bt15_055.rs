//! BT15-055 Hagurumon — behavioral tests.
//!
//! Printed:
//!   [On Play] Reveal the top 3 cards of your deck. Add 1 card with the
//!     [Machine] or [Cyborg] trait and 1 black Tamer card among them to the
//!     hand. Return the rest to the bottom of the deck.
//!   Inherited: <Reboot>

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

fn mon(id: &str, level: u8, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.dp = Some(4000);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn tamer(id: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![color];
    c.level = None;
    c.dp = None;
    c
}

#[test]
fn bt15_055_on_play_adds_machine_or_cyborg_and_black_tamer_and_inherited_reboot() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT15-055")
        .expect("BT15-055 loads")
        .add_card(mon("CYBORG-CARD", 4, CardColor::Black, &["Cyborg"]))
        .add_card(tamer("BLK-TAMER", CardColor::Black))
        .add_card(mon("MISS-CARD", 3, CardColor::Red, &["Reptile"]))
        .add_card(mon("HOST-4", 4, CardColor::Black, &["Machine"]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER", "FILLER", "MISS-CARD", "BLK-TAMER", "CYBORG-CARD"])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let hand_before = r.hand_size(0);
    let hagu = r.place_on_field(0, "BT15-055", Some(0));
    r.fire_on_play(0, hagu.index as usize);

    // Bucket 1: [Machine]/[Cyborg]
    let sel1 = r.pending_selection_view().expect("bucket 1 pick");
    let pick1 = *sel1.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick1).unwrap();

    // Bucket 2: black Tamer
    let sel2 = r.pending_selection_view().expect("bucket 2 pick");
    let pick2 = *sel2.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick2).unwrap();

    while matches!(
        r.pending_kind(),
        Some(digimon_engine::selection::SelectionKind::OrderedPermutation { .. })
    ) {
        let a = r.pending_selection_view().unwrap().valid_action_ids[0];
        r.execute_action(0, a).unwrap();
    }
    assert!(r.pending_selection_view().is_none());
    assert_eq!(r.hand_size(0), hand_before + 2, "must add both matching cards to hand");
    assert_eq!(
        r.deck_size(0),
        3,
        "1 unpicked revealed card returns to bottom of deck (5 - 2 = 3)"
    );

    let host = r.place_stack(0, &["BT15-055", "HOST-4"]);
    assert!(
        r.game.has_keyword(host, Keyword::Reboot),
        "Hagurumon must grant inherited <Reboot>"
    );
}
