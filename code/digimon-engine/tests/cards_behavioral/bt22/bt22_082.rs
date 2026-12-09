//! BT22-082 Eater Adam — Digimon, White, DP 10000, Cost 8 (Form: Eater, Trait: CS).
//! Evo: [Digivolve] [Arata Sanada]: Cost 4.
//!
//! Printed text (official Bandai DB bundle data/card_bundles/BT22-082.md):
//!   <Security A. +1>
//!   [On Play] [When Digivolving] Delete 1 of your opponent's play cost 7 or
//!   lower Digimon. Then, if this Digimon has no digivolution cards, you may
//!   place 1 [Arata Sanada] from your hand or trash as this Digimon's bottom
//!   digivolution card.
//!   [All Turns] When this Digimon would leave the battle area, you may play 1
//!   [Arata Sanada] from its digivolution cards without paying the cost.

#![allow(dead_code, unused_imports, unused_variables, unused_mut)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword, PlaySource};

const ID: &str = "BT22-082";

fn digimon(id: &str, cost: u16, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Red];
    c.level = Some(4);
    c.dp = Some(dp);
    c.play_cost = cost;
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Black];
    c.play_cost = 4;
    c.traits = vec!["CS".to_string()];
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT22-082 YAML loads")
        .add_card(tamer("ARATA", "Arata Sanada"))
        .add_card(digimon("OPP-C7", 7, 7000))
        .add_card(digimon("OPP-C8", 8, 8000))
        .add_card(digimon("FILL", 3, 2000))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
}

#[test]
fn bt22_082_on_play_deletes_cost_7_or_less_and_tucks_arata_when_no_sources() {
    let mut r = base().hand(0, &[ID, "ARATA"]).start();
    r.place_on_field(1, "OPP-C7", Some(0));
    r.place_on_field(1, "OPP-C8", Some(0));

    r.play(0, 0).expect("play Eater Adam");
    r.auto_resolve().unwrap();

    let adam = r.perm_handle(0, 0);
    assert!(r.game.has_keyword(adam, Keyword::SecurityAttackPlus(1)));
    // Only OPP-C7 deleted; OPP-C8 remains.
    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-C8"
    );
    // Arata Sanada placed as bottom digivolution card.
    assert_eq!(
        r.game.players[0].battle_area[0].card_sources[0].card_id(&r.game.card_data),
        "ARATA"
    );
}

#[test]
fn bt22_082_digivolves_from_arata_cost_4_and_skips_tuck_because_it_already_has_sources() {
    let mut r = base().hand(0, &[ID]).start();
    r.set_first_player(0);
    r.inject_trash(0, "ARATA");
    let arata = r.place_on_field(0, "ARATA", Some(0));
    let mem_before = r.memory();

    assert!(r
        .game
        .digivolve_from_hand(0, 0, arata.index as usize, PlaySource::ByDigivolve));
    assert_eq!(mem_before - r.memory(), 4, "digivolve over Arata Sanada costs 4");
    assert!(
        r.pending_selection().is_none(),
        "already has Arata source -> must not offer tucking another Arata"
    );
}

#[test]
fn bt22_082_when_would_leave_battle_area_plays_arata_from_sources_free() {
    let mut r = base().start();
    let adam = r.place_stack(0, &["ARATA", ID]);
    let mem_before = r.memory();

    r.game.delete_permanent_with_effects(adam);
    r.game.drain_effect_queue();
    assert!(r.pending_is_optional());
    r.accept_optional_trigger().expect("accept playing Arata");
    r.auto_resolve().unwrap();

    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "ARATA"));
    assert_eq!(r.memory(), mem_before, "played without paying the cost");
}
