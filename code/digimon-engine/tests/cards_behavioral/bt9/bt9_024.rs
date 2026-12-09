//! BT9-024 Garurumon (X Antibody) — Digimon, Lv.4, Blue, DP 6000, Cost 5.
//!
//! Printed:
//!   [Digivolve] [Garurumon]: Cost 0
//!   Inherited: [All Turns] When this Digimon has [Garurumon] or [Omnimon] in
//!   its name and would be deleted in battle, you may trash 2 cards of the same
//!   level in this Digimon's digivolution cards to prevent that deletion.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::replacement::ReplacementCause;

const ID: &str = "BT9-024";

fn digimon(id: &str, name: &str, lv: u8, dp: i32) -> CardData {
    let mut c = make_test_card_with_level(id, name, lv);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.dp = Some(dp);
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT9-024 compiles")
        .add_card(digimon("GARURU4", "Garurumon", 4, 5000))
        .add_card(digimon("METAL6", "MetalGarurumon", 6, 11000))
        .add_card(digimon("GABU3", "Gabumon", 3, 2000))
        .add_card(digimon("FILL", "Filler", 3, 2000))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
}

#[test]
fn bt9_024_alt_digivolves_onto_garurumon_for_0() {
    let mut r = base().hand(0, &[ID]).start();
    r.skip_mulligan();
    let host = r.place_on_field(0, "GARURU4", Some(0));
    let before = r.memory();

    r.game.decode_action(encode_digivolve(0, host.index as u16), 0);
    assert_eq!(before - r.memory(), 0);
}

#[test]
fn bt9_024_inherited_prevents_battle_deletion_by_trashing_two_same_level_sources() {
    let mut r = base().start();
    r.skip_mulligan();
    let host = r.place_stack(0, &["GABU3", "GARURU4", ID, "METAL6"]);

    r.game
        .delete_permanent_with_cause(host, ReplacementCause::Battle);
    assert!(r.pending_is_optional(), "offered on battle deletion");
    r.accept_optional_trigger().unwrap();
    r.choose_prompt_card("GARURU4", None).unwrap();
    r.choose_prompt_card(ID, None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(0), 1, "MetalGarurumon survived battle deletion");
    assert_eq!(r.game.players[0].battle_area[0].card_sources.len(), 2);
}

#[test]
fn bt9_024_inherited_does_not_prevent_effect_deletion() {
    let mut r = base().start();
    r.skip_mulligan();
    let host = r.place_stack(0, &["GARURU4", ID, "METAL6"]);

    r.game
        .delete_permanent_with_cause(host, ReplacementCause::OpponentEffect);
    assert!(
        r.pending_selection().is_none(),
        "effect deletion is not battle deletion"
    );
    assert_eq!(r.battle_area_size(0), 0);
}
