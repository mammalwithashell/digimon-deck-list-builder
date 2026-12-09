//! BT18-011 Agunimon — Digimon, Lv.4, Red/Purple, DP 5000, Cost 5, Hybrid.
//! Digivolve: Red/Purple Lv.3: 3; Red/Purple Tamer: 3; [Takuya Kanbara]: 2; [BurningGreymon]: 0.
//! [When Digivolving] You may return 1 [Hybrid]/[Ten Warriors] card or 1 Tamer
//!   card with inherited effects from your trash to hand.
//! Inherited: [Your Turn] This Digimon gets +2000 DP.

use digimon_engine::action::mask::build_action_mask;
use digimon_engine::action::space::{encode_digivolve, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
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
    let mut hybrid = make_test_card_with_level("HYBRID-TRASH", "BurningGreymon", 4);
    hybrid.traits = vec!["Hybrid".into()];
    let mut non_hybrid = make_test_card_with_level("OTHER", "Agumon", 3);
    non_hybrid.colors = vec![CardColor::Red];

    DebugRunner::builder()
        .dsl_card("BT18-011")
        .expect("BT18-011 YAML loads")
        .add_card(tamer("TAKUYA", "Takuya Kanbara", CardColor::Red, "[Your Turn] +1000 DP."))
        .add_card(tamer("BLANK-TAMER", "Plain Tamer", CardColor::Purple, ""))
        .add_card(hybrid)
        .add_card(non_hybrid)
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .memory(10)
}

#[test]
fn bt18_011_digivolve_routes_cover_tamer_takuya_and_burninggreymon() {
    for (base, expected_cost) in [
        ("OTHER", 3),
        ("BLANK-TAMER", 3),
        ("TAKUYA", 2),
        ("HYBRID-TRASH", 0),
    ] {
        let mut r = builder().hand(0, &["BT18-011"]).start();
        r.set_first_player(0);
        r.set_phase(GamePhase::Main);
        r.place_on_field(0, base, Some(0));

        let action = encode_digivolve(0, 0);
        assert_eq!(build_action_mask(&r.game, 0)[action as usize], 1.0, "{base}");
        r.game.decode_action(action, 0);
        if let Some(view) = r.pending_selection_view() {
            if let Some(choices) = view.effect_choices {
                let route = choices
                    .iter()
                    .find(|c| c.label == format!("Digivolve for cost {expected_cost}"))
                    .expect("expected cost offered");
                r.execute_action(0, route.action_id).unwrap();
            }
        }
        r.auto_resolve().unwrap();
        assert_eq!(r.memory(), 10 - expected_cost, "{base}");
    }
}

#[test]
fn bt18_011_when_digivolving_returns_tamer_with_inherited_excluding_blank_tamer() {
    let mut r = builder().start();
    let aguni = r.place_on_field(0, "BT18-011", Some(0));
    r.inject_trash(0, "TAKUYA");
    r.inject_trash(0, "BLANK-TAMER");
    r.inject_trash(0, "OTHER");

    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(aguni));
    r.game.drain_effect_queue();

    let view = r.pending_selection_view().expect("optional trash return");
    assert!(view.is_optional);
    let non_pass: Vec<u16> = view
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&a| a != PASS)
        .collect();
    assert_eq!(non_pass.len(), 1, "only Takuya (Tamer with inherited) qualifies");
    r.execute_action(0, non_pass[0]).unwrap();
    r.auto_resolve().unwrap();

    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "TAKUYA"));
}

#[test]
fn bt18_011_inherited_gives_2000_dp_on_your_turn_only() {
    let mut r = builder().start();
    r.set_first_player(0);
    let host = r.place_stack(0, &["BT18-011", "HYBRID-TRASH"]);
    assert_eq!(r.game.source_dp_contribution(host, 0), 2000);
    r.end_turn();
    assert_eq!(r.game.source_dp_contribution(host, 0), 0);
}
