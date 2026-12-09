//! ST18-04 Pteromon — behavioral tests.
//!
//! Printed:
//!   [On Play] Reveal the top 3 cards of your deck. Add 1 card with [Bird] or
//!     [Avian] in any of its traits and 1 card with the [Vortex Warriors] or
//!     [LIBERATOR] trait among them to the hand. Return the rest to the bottom
//!     of the deck.
//!   Inherited: [Your Turn] This Digimon gets +2000 DP.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

fn mon(id: &str, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![CardColor::Green];
    c.dp = Some(dp);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn st18_04_on_play_adds_bird_trait_contains_and_liberator_and_inherited_dp() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST18-04")
        .expect("ST18-04 loads")
        .add_card(mon("BIRD-DRAGON", 4, 5000, &["Bird Dragon"]))
        .add_card(mon("LIB-CARD", 4, 5000, &["LIBERATOR"]))
        .add_card(mon("MISS-CARD", 3, 2000, &["Reptile"]))
        .add_card(mon("HOST-4", 4, 5000, &["Bird Dragon"]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER", "FILLER", "MISS-CARD", "LIB-CARD", "BIRD-DRAGON"])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let hand_before = r.hand_size(0);
    let ptero = r.place_on_field(0, "ST18-04", Some(0));
    r.fire_on_play(0, ptero.index as usize);

    let sel1 = r.pending_selection_view().expect("bucket 1: [Bird]/[Avian] in traits");
    let pick1 = *sel1.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick1).unwrap();

    let sel2 = r.pending_selection_view().expect("bucket 2: [Vortex Warriors]/[LIBERATOR]");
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
    assert_eq!(r.hand_size(0), hand_before + 2, "must add both matching cards");
    assert_eq!(r.deck_size(0), 3, "unpicked card returns to deck bottom");

    // Inherited [Your Turn] +2000 DP.
    let host = r.place_stack(0, &["ST18-04", "HOST-4"]);
    assert_eq!(r.effective_dp(host), Some(7000), "5000 + 2000 = 7000 on Your Turn");
}
