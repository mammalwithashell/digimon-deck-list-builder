//! BT18-048 Kazemon — Digimon, Lv.4, Green/Red, DP 5000, Cost 5, Hybrid.
//! Digivolve: Green/Red Lv.3: 3; Green/Red Tamer: 3; [Zoe Orimoto]: 2; [Zephyrmon]: 0.
//! [When Digivolving] Suspend 1 of your opponent's Digimon.
//! [When Attacking][OPT] 1 of your Digimon or Tamers may digivolve into a green
//!   or red [Hybrid] Digimon in hand with cost reduced by 1.
//! Inherited: [All Turns] When leaving other than by your effects, may play 1
//!   Tamer with inherited effects from digivolution cards free.

use digimon_engine::action::mask::build_action_mask;
use digimon_engine::action::space::{encode_digivolve, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};
use digimon_engine::replacement::ReplacementCause;

fn tamer(id: &str, name: &str, color: CardColor, inherited: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![color];
    c.level = None;
    c.dp = None;
    c.inherited_text = inherited.to_string();
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card("BT18-048")
        .expect("BT18-048 YAML loads")
        .add_card(tamer("ZOE", "Zoe Orimoto", CardColor::Green, "[Your Turn] +1000 DP."))
        .add_card(make_test_card_with_level("TOP", "JetSilphymon", 5))
        .add_card(make_test_card_with_level("OPP", "OppMon", 4))
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .memory(10)
}

#[test]
fn bt18_048_digivolves_from_zoe_orimoto_for_cost_2_and_suspends_opponent() {
    let mut r = builder().hand(0, &["BT18-048"]).start();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.place_on_field(0, "ZOE", Some(0));
    let opp = r.place_on_field(1, "OPP", Some(0));

    let action = encode_digivolve(0, 0);
    assert_eq!(build_action_mask(&r.game, 0)[action as usize], 1.0);
    r.game.decode_action(action, 0);
    if let Some(view) = r.pending_selection_view() {
        if let Some(choices) = view.effect_choices {
            let route = choices
                .iter()
                .find(|c| c.label == "Digivolve for cost 2")
                .expect("Zoe Orimoto cost 2 route");
            r.execute_action(0, route.action_id).unwrap();
        }
    }
    // Mandatory suspend opponent Digimon.
    let view = r.pending_selection_view().expect("suspend 1 opp Digimon");
    r.execute_action(0, view.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), 8);
    assert!(r.game.players[1].battle_area[opp.index as usize].is_suspended);
}

#[test]
fn bt18_048_inherited_plays_tamer_on_opponent_effect_leave_not_own_effect() {
    let mut r1 = builder().start();
    let host1 = r1.place_stack(0, &["ZOE", "BT18-048", "TOP"]);
    r1.game
        .delete_permanent_with_cause(host1, ReplacementCause::OpponentEffect);
    while let Some(view) = r1.pending_selection_view() {
        let pick = view
            .valid_action_ids
            .iter()
            .copied()
            .find(|&a| a != PASS)
            .expect("play Zoe");
        r1.execute_action(view.selecting_player, pick).unwrap();
    }
    assert!(r1.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r1.game.card_data) == "ZOE"));

    // Own effect: does not trigger.
    let mut r2 = builder().start();
    let host2 = r2.place_stack(0, &["ZOE", "BT18-048", "TOP"]);
    r2.game
        .delete_permanent_with_cause(host2, ReplacementCause::OwnEffect);
    assert!(r2.pending_selection().is_none());
    assert_eq!(r2.battle_area_size(0), 0);
}
