//! BT9-012 Greymon (X Antibody) — Digimon, Lv.4, Red, DP 6000, Cost 5.
//!
//! Printed:
//!   [Digivolve] [Greymon]: Cost 0
//!   Inherited: [All Turns] When this Digimon has [Greymon] or [Omnimon] in its
//!   name and an effect would delete it or return it to your hand or deck, you
//!   may trash 2 cards of the same level in this Digimon's digivolution cards
//!   to prevent it from leaving play.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, StackPosition};
use digimon_engine::replacement::ReplacementCause;

const ID: &str = "BT9-012";

fn digimon(id: &str, name: &str, color: CardColor, lv: u8, dp: i32) -> CardData {
    let mut c = make_test_card_with_level(id, name, lv);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.dp = Some(dp);
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT9-012 compiles")
        .add_card(digimon("GREY4", "Greymon", CardColor::Red, 4, 5000))
        .add_card(digimon("WARGREY", "WarGreymon", CardColor::Red, 6, 12000))
        .add_card(digimon("OTHER6", "Garudamon", CardColor::Red, 6, 10000))
        .add_card(digimon("AGU3", "Agumon", CardColor::Red, 3, 2000))
        .add_card(digimon("FILL", "Filler", CardColor::Red, 3, 2000))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
}

#[test]
fn bt9_012_alt_digivolves_onto_greymon_for_0() {
    let mut r = base().hand(0, &[ID]).start();
    r.skip_mulligan();
    let host = r.place_on_field(0, "GREY4", Some(0));
    let before = r.memory();

    r.game.decode_action(encode_digivolve(0, host.index as u16), 0);
    assert_eq!(before - r.memory(), 0, "alt digivolve onto Greymon costs 0");
}

#[test]
fn bt9_012_inherited_prevents_effect_deletion_by_trashing_two_same_level_sources() {
    let mut r = base().start();
    r.skip_mulligan();
    // Two Lv.4 sources: GREY4 + BT9-012 under WarGreymon.
    let host = r.place_stack(0, &["AGU3", "GREY4", ID, "WARGREY"]);

    r.game
        .delete_permanent_with_cause(host, ReplacementCause::OpponentEffect);
    assert!(r.pending_is_optional(), "replacement offered on effect delete");
    r.accept_optional_trigger().unwrap();
    r.choose_prompt_card("GREY4", None).unwrap();
    r.choose_prompt_card(ID, None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(0), 1, "WarGreymon survived effect deletion");
    assert_eq!(r.game.players[0].battle_area[0].card_sources.len(), 2);
}

#[test]
fn bt9_012_inherited_prevents_return_to_hand_and_deck_but_not_battle_deletion() {
    let mut r = base().start();
    r.skip_mulligan();
    let host = r.place_stack(0, &["GREY4", ID, "WARGREY"]);

    r.game.return_to_hand(host);
    assert!(r.pending_is_optional(), "replacement offered on return to hand");
    r.decline_prompt().unwrap();
    r.auto_resolve().unwrap();
    assert_eq!(r.battle_area_size(0), 0, "declining allows bounce");

    let host2 = r.place_stack(0, &["GREY4", ID, "WARGREY"]);
    r.game.return_to_deck(host2, StackPosition::Bottom);
    assert!(r.pending_is_optional(), "replacement offered on return to deck");
    r.accept_optional_trigger().unwrap();
    r.choose_prompt_card("GREY4", None).unwrap();
    r.choose_prompt_card(ID, None).unwrap();
    r.auto_resolve().unwrap();
    assert_eq!(r.battle_area_size(0), 1, "prevented deck bounce");

    // Battle deletion does NOT trigger BT9-012 (effect-only).
    let host3 = r.place_stack(0, &["GREY4", ID, "WARGREY"]);
    r.game
        .delete_permanent_with_cause(host3, ReplacementCause::Battle);
    assert!(r.pending_selection().is_none(), "battle deletion not prevented");
}
