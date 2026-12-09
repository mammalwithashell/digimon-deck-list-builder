//! BT18-022 Kumamon — Digimon, Lv.4, Blue/Red, DP 5000, Cost 5, Hybrid, Ice-Snow.
//! Digivolve: Blue/Red Lv.3: 3; Blue/Red Tamer: 3; [Tommy Himi]: 2; [Korikakumon]: 0.
//! [When Digivolving] Trash the bottom 2 digivolution cards of 1 opponent Digimon.
//! [When Attacking][OPT] 1 of your Digimon or Tamers may digivolve into a blue
//!   or red [Hybrid] Digimon in hand with cost reduced by 1.
//! Inherited: [All Turns] When leaving other than by your effects, may play 1
//!   Tamer with inherited effects from digivolution cards free.

use digimon_engine::action::mask::build_action_mask;
use digimon_engine::action::space::{encode_digivolve, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::TriggerSource;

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
    let mut kori = make_test_card_with_level("KORIKAKUMON", "Korikakumon", 4);
    kori.colors = vec![CardColor::Blue, CardColor::Red];
    kori.traits = vec!["Hybrid".into(), "Ice-Snow".into()];

    DebugRunner::builder()
        .dsl_card("BT18-022")
        .expect("BT18-022 YAML loads")
        .add_card(tamer("TOMMY", "Tommy Himi", CardColor::Blue, "[Your Turn] +1000 DP."))
        .add_card(kori)
        .add_card(make_test_card_with_level("TOP", "Daipenmon", 5))
        .add_card(make_test_card_with_level("OPP", "OppMon", 4))
        .add_card(make_test_card("SRC-1", "Src1"))
        .add_card(make_test_card("SRC-2", "Src2"))
        .add_card(make_test_card("SRC-3", "Src3"))
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .memory(10)
}

#[test]
fn bt18_022_has_rule_trait_ice_snow_and_tommy_himi_route() {
    let mut r = builder().hand(0, &["BT18-022"]).start();
    let compiled = r.compiled_card("BT18-022").unwrap();
    assert!(compiled.all_traits().contains(&"Ice-Snow".into()));

    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.place_on_field(0, "TOMMY", Some(0));
    let action = encode_digivolve(0, 0);
    assert_eq!(build_action_mask(&r.game, 0)[action as usize], 1.0);
    r.game.decode_action(action, 0);
    if let Some(view) = r.pending_selection_view() {
        if let Some(choices) = view.effect_choices {
            let route = choices
                .iter()
                .find(|c| c.label == "Digivolve for cost 2")
                .expect("Tommy Himi cost 2 route");
            r.execute_action(0, route.action_id).unwrap();
        }
    }
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), 8);
}

#[test]
fn bt18_022_when_digivolving_trashes_bottom_2_digivolution_cards() {
    let mut r = builder().start();
    let kuma = r.place_on_field(0, "BT18-022", Some(0));
    let opp = r.place_stack(1, &["SRC-1", "SRC-2", "SRC-3", "OPP"]);

    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(kuma));
    r.game.drain_effect_queue();

    let view = r.pending_selection_view().expect("mandatory opp Digimon pick");
    r.execute_action(0, view.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    let remaining: Vec<String> = r.game.players[1].battle_area[opp.index as usize]
        .card_sources
        .iter()
        .map(|c| c.card_id(&r.game.card_data).to_string())
        .collect();
    assert_eq!(remaining, vec!["SRC-3", "OPP"], "bottom 2 sources trashed");
}

#[test]
fn bt18_022_inherited_plays_tamer_with_inherited_on_opponent_effect_leave() {
    let mut r = builder().start();
    let host = r.place_stack(0, &["TOMMY", "BT18-022", "TOP"]);
    r.game
        .delete_permanent_with_cause(host, ReplacementCause::OpponentEffect);

    while let Some(view) = r.pending_selection_view() {
        let pick = view
            .valid_action_ids
            .iter()
            .copied()
            .find(|&a| a != PASS)
            .expect("accept and play Tommy Himi");
        r.execute_action(view.selecting_player, pick).unwrap();
    }

    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "TOMMY"));
    assert!(!r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "TOP"));
}
