//! BT6-005 Pagumon — Lv.2 Black Digi-Egg.
//!
//! Printed:
//! - Inherited: [On Deletion] Reveal the top card of your deck. Add it to your
//!   hand if it's a black Digimon card. Otherwise, place it at the bottom of
//!   your deck.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT6-005";

fn mon(id: &str, name: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(3);
    c.colors = vec![color];
    c.dp = Some(2000);
    c.play_cost = 3;
    c
}

fn black_option(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Option;
    c.level = None;
    c.dp = None;
    c.colors = vec![CardColor::Black];
    c.play_cost = 2;
    c
}

#[test]
fn bt6_005_inherited_on_deletion_adds_revealed_black_digimon_to_hand() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT6-005 loads")
        .add_card(mon("HOST", "Hagurumon", CardColor::Black))
        .add_card(mon("BLK-DIGI", "Commandramon", CardColor::Black))
        .add_card(mon("FILLER", "Agumon", CardColor::Red))
        .deck(0, &["FILLER", "BLK-DIGI"])
        .deck(1, &["FILLER"; 5])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let host = r.place_stack(0, &[ID, "HOST"]);
    let hand_before = r.hand_size(0);
    let deck_before = r.deck_size(0);

    r.game.delete_permanent_with_effects(host);
    r.game.drain_effect_queue();
    r.auto_resolve().unwrap();

    assert_eq!(
        r.hand_size(0),
        hand_before + 1,
        "revealed black Digimon must be added to hand"
    );
    assert_eq!(r.deck_size(0), deck_before - 1);
    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "BLK-DIGI"));
}

#[test]
fn bt6_005_inherited_on_deletion_bottom_decks_non_black_or_non_digimon() {
    for top_id in ["RED-DIGI", "BLK-OPT"] {
        let mut r = DebugRunner::builder()
            .dsl_card(ID)
            .expect("BT6-005 loads")
            .add_card(mon("HOST", "Hagurumon", CardColor::Black))
            .add_card(mon("RED-DIGI", "Agumon", CardColor::Red))
            .add_card(black_option("BLK-OPT", "Iron-Fisted Onslaught"))
            .add_card(mon("FILLER", "Filler", CardColor::Blue))
            .deck(0, &["FILLER", top_id])
            .deck(1, &["FILLER"; 5])
            .memory(5)
            .start();
        r.skip_mulligan();
        r.set_first_player(0);

        let host = r.place_stack(0, &[ID, "HOST"]);
        let hand_before = r.hand_size(0);
        let deck_before = r.deck_size(0);

        r.game.delete_permanent_with_effects(host);
        r.game.drain_effect_queue();
        r.auto_resolve().unwrap();

        assert_eq!(
            r.hand_size(0),
            hand_before,
            "{top_id} must NOT be added to hand"
        );
        assert_eq!(
            r.deck_size(0),
            deck_before,
            "{top_id} must be placed at the bottom of the deck"
        );
        assert_eq!(
            r.game.players[0]
                .deck
                .first()
                .map(|c| c.card_id(&r.game.card_data)),
            Some(top_id),
            "{top_id} must sit at the bottom of deck"
        );
    }
}
