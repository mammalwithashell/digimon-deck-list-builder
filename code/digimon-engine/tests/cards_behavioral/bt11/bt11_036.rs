//! BT11-036 Chuumon — Digimon, Lv.3, Yellow/Black, DP 1000, Cost 3.
//! [Your Turn] When this Digimon would digivolve into a card with [Sukamon] in
//!   its name, reduce the digivolution cost by 1.
//! Inherited: [On Deletion] If this Digimon has [Sukamon] or [Etemon] in its
//!   name, you may play 1 [Chuumon] from your trash suspended without paying the cost.

use digimon_engine::action::space::{encode_digivolve, PASS};
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, GamePhase};
use digimon_engine::replacement::ReplacementCause;

fn sukamon() -> CardData {
    let mut c = make_test_card_with_level("SUKAMON", "Sukamon", 4);
    c.colors = vec![CardColor::Yellow];
    c.evo_costs = vec![EvoCost {
        card_color: 2,
        level: 3,
        memory_cost: 3,
    }];
    c
}

fn non_sukamon() -> CardData {
    let mut c = make_test_card_with_level("OTHER4", "Angemon", 4);
    c.colors = vec![CardColor::Yellow];
    c.evo_costs = vec![EvoCost {
        card_color: 2,
        level: 3,
        memory_cost: 3,
    }];
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card("BT11-036")
        .expect("BT11-036 YAML loads")
        .add_card(sukamon())
        .add_card(non_sukamon())
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .memory(10)
}

#[test]
fn bt11_036_reduces_digivolve_cost_into_sukamon_by_1() {
    let mut r = builder().hand(0, &["SUKAMON"]).start();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.place_on_field(0, "BT11-036", Some(0));

    let action = encode_digivolve(0, 0);
    r.game.decode_action(action, 0);
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), 8, "cost 3 reduced by 1 to 2");
}

#[test]
fn bt11_036_does_not_reduce_digivolve_cost_into_non_sukamon() {
    let mut r = builder().hand(0, &["OTHER4"]).start();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.place_on_field(0, "BT11-036", Some(0));

    let action = encode_digivolve(0, 0);
    r.game.decode_action(action, 0);
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), 7, "non-Sukamon pays full cost 3");
}

#[test]
fn bt11_036_inherited_on_deletion_plays_chuumon_suspended_from_trash() {
    let mut r = builder().start();
    let host = r.place_stack(0, &["BT11-036", "SUKAMON"]);
    r.game
        .delete_permanent_with_cause(host, ReplacementCause::OpponentEffect);

    // Chuumon itself is now in trash and eligible; accept the play.
    let view = r.pending_selection_view().expect("optional Chuumon play prompt");
    let pick = view
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("Chuumon in trash selectable");
    r.execute_action(view.selecting_player, pick).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(0), 1);
    let played = &r.game.players[0].battle_area[0];
    assert_eq!(played.top_card().card_id(&r.game.card_data), "BT11-036");
    assert!(played.is_suspended, "Chuumon is played suspended");
    assert_eq!(r.memory(), 10, "free play");
}

#[test]
fn bt11_036_inherited_does_not_trigger_on_non_sukamon_non_etemon() {
    let mut r = builder().start();
    let host = r.place_stack(0, &["BT11-036", "OTHER4"]);
    r.game
        .delete_permanent_with_cause(host, ReplacementCause::OpponentEffect);
    assert!(r.pending_selection().is_none());
    assert_eq!(r.battle_area_size(0), 0);
}
