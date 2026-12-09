//! BT18-023 Lanamon — Digimon, Lv.4, Blue, DP 5000, Cost 5, Hybrid, Aquatic.
//! Digivolve: Blue Lv.3: 2; Blue Tamer: 2; [Calmaramon]: 0.
//! [On Play][When Digivolving] Reveal top 3; add to hand or place under a blue
//!   Digimon 1 Digimon with [Aqua] or [Sea Animal] in any trait; rest to deck bottom.
//! Inherited: [When Attacking][OPT] You may return 1 level 3 Digimon to hand.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, EffectTiming};
use digimon_engine::selection::TriggerSource;

fn aqua_mon() -> CardData {
    let mut c = make_test_card_with_level("AQUA-MON", "Sangomon", 3);
    c.colors = vec![CardColor::Blue];
    c.traits = vec!["Mollusk".into(), "Aquatic".into()];
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    let mut lv3 = make_test_card_with_level("OPP-LV3", "Agumon", 3);
    lv3.colors = vec![CardColor::Red];
    let mut lv4 = make_test_card_with_level("OPP-LV4", "Greymon", 4);
    lv4.colors = vec![CardColor::Red];
    let mut blue_host = make_test_card_with_level("BLUE-HOST", "Calmaramon", 4);
    blue_host.colors = vec![CardColor::Blue];

    DebugRunner::builder()
        .dsl_card("BT18-023")
        .expect("BT18-023 YAML loads")
        .add_card(aqua_mon())
        .add_card(lv3)
        .add_card(lv4)
        .add_card(blue_host)
        .add_card(make_test_card("PAD", "Pad"))
        .memory(10)
}

#[test]
fn bt18_023_on_play_reveals_aqua_digimon_and_can_add_to_hand_or_tuck() {
    let mut r = builder()
        .hand(0, &["BT18-023"])
        .deck(0, &["PAD", "PAD", "PAD", "AQUA-MON"])
        .deck(1, &["PAD"; 10])
        .start();

    r.play(0, 0).expect("play Lanamon");
    // Choose AQUA-MON from reveal, then choose branch 0 ("Add to hand").
    let view1 = r.pending_selection_view().expect("reveal bucket pick");
    let pick1 = view1
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("select AQUA-MON");
    r.execute_action(0, pick1).unwrap();

    // Branch choice: 0 = Add to hand, 1 = Place as bottom source of blue Digimon.
    r.execute_branch(0).unwrap();
    r.auto_resolve().unwrap();

    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "AQUA-MON"));
}

#[test]
fn bt18_023_inherited_may_bounce_level_3_digimon_only() {
    let mut r = builder()
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .start();
    let attacker = r.place_stack(0, &["BT18-023", "BLUE-HOST"]);
    r.place_on_field(1, "OPP-LV3", Some(0));
    r.place_on_field(1, "OPP-LV4", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(attacker));
    r.game.drain_effect_queue();

    let view = r.pending_selection_view().expect("optional lv3 bounce");
    assert!(view.is_optional);
    let non_pass: Vec<u16> = view
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&a| a != PASS)
        .collect();
    assert_eq!(non_pass.len(), 1, "only the Lv.3 Digimon is selectable");
    r.execute_action(0, non_pass[0]).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1);
    assert!(r.game.players[1]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "OPP-LV3"));
}
