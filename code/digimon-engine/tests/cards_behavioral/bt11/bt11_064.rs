//! BT11-064 Greymon (X Antibody) — Digimon, Lv.4, Black/Red, DP 6000, Cost 5.
//! Alt-digivolve: Black/Red Lv.3 cost 3; [Greymon] cost 0.
//! [Your Turn] When this Digimon would digivolve into a card with [Greymon] in
//!   its name, reduce the cost by 1 for each of that card's colors.
//! Inherited: [All Turns] Prevent effect deletion/hand-return/deck-return of
//!   [Greymon]/[Omnimon] by placing [X Antibody] source on deck bottom.

use digimon_engine::action::space::{encode_digivolve, PASS};
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};
use digimon_engine::replacement::ReplacementCause;

fn target_greymon(id: &str, name: &str, colors: Vec<CardColor>, evo_cost: u16) -> CardData {
    let mut c = make_test_card_with_level(id, name, 5);
    c.colors = colors;
    c.evo_costs = vec![EvoCost {
        card_color: 5,
        level: 4,
        memory_cost: evo_cost,
    }];
    c
}

fn x_antibody() -> CardData {
    let mut c = make_test_card("X-AB", "X Antibody");
    c.card_kind = CardKind::Option;
    c.colors = vec![CardColor::White];
    c.level = None;
    c.dp = None;
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card("BT11-064")
        .expect("BT11-064 YAML loads")
        .add_card(target_greymon("MONO-GREY", "MetalGreymon", vec![CardColor::Black], 4))
        .add_card(target_greymon(
            "DUAL-GREY",
            "MetalGreymon",
            vec![CardColor::Black, CardColor::Red],
            4,
        ))
        .add_card(target_greymon(
            "NON-GREY",
            "Andromon",
            vec![CardColor::Black, CardColor::Red],
            4,
        ))
        .add_card(x_antibody())
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .memory(10)
}

#[test]
fn bt11_064_reduces_cost_by_1_per_color_of_target_greymon() {
    // Mono-color Greymon: cost 4 - 1 = 3.
    let mut r1 = builder().hand(0, &["MONO-GREY"]).start();
    r1.set_first_player(0);
    r1.set_phase(GamePhase::Main);
    r1.place_on_field(0, "BT11-064", Some(0));
    r1.game.decode_action(encode_digivolve(0, 0), 0);
    r1.auto_resolve().unwrap();
    assert_eq!(r1.memory(), 7, "1-color Greymon pays 4 - 1 = 3");

    // 2-color Greymon: cost 4 - 2 = 2.
    let mut r2 = builder().hand(0, &["DUAL-GREY"]).start();
    r2.set_first_player(0);
    r2.set_phase(GamePhase::Main);
    r2.place_on_field(0, "BT11-064", Some(0));
    r2.game.decode_action(encode_digivolve(0, 0), 0);
    r2.auto_resolve().unwrap();
    assert_eq!(r2.memory(), 8, "2-color Greymon pays 4 - 2 = 2");

    // Non-Greymon 2-color Digimon: full cost 4.
    let mut r3 = builder().hand(0, &["NON-GREY"]).start();
    r3.set_first_player(0);
    r3.set_phase(GamePhase::Main);
    r3.place_on_field(0, "BT11-064", Some(0));
    r3.game.decode_action(encode_digivolve(0, 0), 0);
    r3.auto_resolve().unwrap();
    assert_eq!(r3.memory(), 6, "non-Greymon pays full cost 4");
}

#[test]
fn bt11_064_inherited_prevents_effect_deletion_with_x_antibody() {
    let mut r = builder().start();
    let host = r.place_stack(0, &["X-AB", "BT11-064", "MONO-GREY"]);
    r.game
        .delete_permanent_with_cause(host, ReplacementCause::OpponentEffect);

    while let Some(view) = r.pending_selection_view() {
        let pick = view
            .valid_action_ids
            .iter()
            .copied()
            .find(|&a| a != PASS)
            .expect("accept and pick X Antibody");
        r.execute_action(view.selecting_player, pick).unwrap();
    }
    assert_eq!(r.battle_area_size(0), 1, "MetalGreymon stayed on field");
}
