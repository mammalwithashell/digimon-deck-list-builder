//! BT11-068 Mamemon — Digimon, Lv.5, Black, DP 6000, Cost 7.
//! [On Play][When Digivolving] Reveal top 5; you may play 1 Tamer cost <= 4
//!   free; place rest at top or bottom of deck.
//! Inherited: [Your Turn][OPT] When you play another Digimon by an effect,
//!   1 of your Digimon gains <Blocker> until the end of your opponent's turn.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

fn tamer(id: &str, name: &str, cost: u16) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Black];
    c.play_cost = cost;
    c.level = None;
    c.dp = None;
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card("BT11-068")
        .expect("BT11-068 YAML loads")
        .add_card(tamer("CHEAP-TAMER", "Izzy Izumi", 4))
        .add_card(tamer("COSTLY-TAMER", "Mirei", 5))
        .add_card(make_test_card_with_level("LV6", "PrinceMamemon", 6))
        .add_card(make_test_card_with_level("ALLY", "Agumon", 3))
        .add_card(make_test_card("PAD", "Pad"))
        .memory(10)
}

#[test]
fn bt11_068_on_play_reveals_5_plays_cost_4_tamer_free_and_places_rest() {
    let mut r = builder()
        .hand(0, &["BT11-068"])
        .deck(
            0,
            &["PAD", "PAD", "PAD", "PAD", "COSTLY-TAMER", "CHEAP-TAMER"],
        )
        .deck(1, &["PAD"; 10])
        .start();

    r.play(0, 0).expect("play Mamemon");
    while let Some(view) = r.pending_selection_view() {
        let pick = view
            .valid_action_ids
            .iter()
            .copied()
            .find(|&a| a != PASS)
            .expect("select cheap tamer / remainder placement");
        r.execute_action(view.selecting_player, pick).unwrap();
    }

    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "CHEAP-TAMER"),
        "cost 4 Tamer was played free from reveal"
    );
    assert!(
        !r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "COSTLY-TAMER"),
        "cost 5 Tamer cannot be played"
    );
    assert_eq!(r.memory(), 3, "only Mamemon's cost 7 paid");
}

#[test]
fn bt11_068_inherited_grants_blocker_on_effect_played_other_digimon() {
    let mut r = builder()
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .start();
    r.set_first_player(0);
    let host = r.place_stack(0, &["BT11-068", "LV6"]);
    let ally = r.place_on_field(0, "ALLY", Some(0));

    // Effect-initiated play of another Digimon triggers inherited Blocker grant.
    r.fire_play_event_triggers(0, ally.index as usize, true, false);
    while let Some(view) = r.pending_selection_view() {
        let pick = view
            .valid_action_ids
            .iter()
            .copied()
            .find(|&a| a != PASS)
            .expect("choose Blocker recipient");
        r.execute_action(view.selecting_player, pick).unwrap();
    }

    assert!(
        r.game.has_keyword(host, Keyword::Blocker) || r.game.has_keyword(ally, Keyword::Blocker),
        "1 of your Digimon gained Blocker"
    );
}
