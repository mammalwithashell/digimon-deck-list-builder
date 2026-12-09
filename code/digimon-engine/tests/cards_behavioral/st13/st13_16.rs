//! ST13-16 Legend-Arms Alliance — behavioral tests.
//!
//! Printed:
//!   [Main] You may play 1 Digimon card with the [Legend-Arms] trait and a
//!     play cost of 7 or less in your hand without paying its memory cost.
//!     Then, place this card in your battle area.
//!   [Main] <Delay> ・Reveal the top 4 cards of your deck. Place those cards
//!     on the top or bottom of your deck in any order.
//!   [Security] You may play 1 Digimon card with the [Legend-Arms] trait and a
//!     play cost of 7 or less in your hand without paying its memory cost.
//!     Then, place this card in your battle area.

use digimon_engine::action::space::{
    EFFECTS_PER_PERMANENT, FIELD_EFFECT_SLOT_FOR_MAIN, FIELD_EFFECT_START, PASS, PLAY_HAND_START,
};
use digimon_engine::build_action_mask;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

fn mon(
    id: &str,
    level: u8,
    color: CardColor,
    cost: u16,
    dp: i32,
    traits: &[&str],
) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.play_cost = cost;
    c.dp = Some(dp);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn st13_16_main_plays_la_free_places_delay_and_delay_reorders_top_4() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST13-16")
        .expect("ST13-16 loads")
        .add_card(mon("RED-MON", 3, CardColor::Red, 3, 2000, &[]))
        .add_card(mon("BLK-MON", 3, CardColor::Black, 3, 2000, &[]))
        .add_card(mon("LA-5", 5, CardColor::Red, 7, 7000, &["Legend-Arms"]))
        .add_card(make_test_card("D1", "D1"))
        .add_card(make_test_card("D2", "D2"))
        .add_card(make_test_card("D3", "D3"))
        .add_card(make_test_card("D4", "D4"))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["D1", "D2", "D3", "D4", "FILLER", "FILLER"])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["ST13-16", "LA-5"])
        .memory(6)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    // Satisfy Black + Red option color requirement.
    r.place_on_field(0, "RED-MON", Some(0));
    r.place_on_field(0, "BLK-MON", Some(0));

    // Play ST13-16 from hand index 0 (cost 4).
    assert!(build_action_mask(&r.game, 0)[PLAY_HAND_START as usize] > 0.5);
    r.game.decode_action(PLAY_HAND_START, 0);

    // Choose LA-5 from hand to play free.
    let sel = r.pending_selection_view().expect("select [Legend-Arms] Digimon to play free");
    let pick_la = *sel.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick_la).unwrap();

    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "LA-5"),
        "LA-5 must be played free"
    );
    let delay_idx = r.game.players[0]
        .battle_area
        .iter()
        .position(|p| p.top_card().card_id(&r.game.card_data) == "ST13-16")
        .expect("ST13-16 must remain in battle area as Delay Option");

    // Advance to a later turn so <Delay> is legal.
    r.game.turn_count += 2;
    let delay_act = FIELD_EFFECT_START
        + (delay_idx as u16) * EFFECTS_PER_PERMANENT
        + FIELD_EFFECT_SLOT_FOR_MAIN;
    assert!(
        build_action_mask(&r.game, 0)[delay_act as usize] > 0.5,
        "<Delay> action must be legal after placing turn"
    );
    let deck_before = r.deck_size(0);
    r.game.decode_action(delay_act, 0);

    // Resolve the top/bottom destination & ordering prompts for the 4 revealed cards.
    let mut steps = 0;
    while let Some(sel) = r.pending_selection_view() {
        let act = *sel
            .valid_action_ids
            .iter()
            .find(|&&a| a != PASS)
            .unwrap_or(&sel.valid_action_ids[0]);
        r.execute_action(sel.selecting_player, act).unwrap();
        steps += 1;
        assert!(steps < 12, "<Delay> reveal/order prompts must complete");
    }

    assert!(
        !r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "ST13-16"),
        "Delay Option must be trashed when activated"
    );
    assert_eq!(
        r.deck_size(0),
        deck_before,
        "all 4 revealed cards return to the deck (top or bottom)"
    );
}
