//! BT18-031 Neemon — Digimon, Lv.3, Yellow, DP 1000, Cost 3.
//! [On Play] Reveal top 3; add 1 [Hybrid]/[Ten Warriors] card and 1 yellow
//!   Tamer card with inherited effects to hand; rest to deck bottom.
//! [Your Turn][OPT] When any of your Tamers with inherited effects are played,
//!   gain 1 memory.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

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
    let mut hybrid = make_test_card_with_level("HYBRID", "Lobomon", 4);
    hybrid.traits = vec!["Hybrid".into()];

    DebugRunner::builder()
        .dsl_card("BT18-031")
        .expect("BT18-031 YAML loads")
        .add_card(hybrid)
        .add_card(tamer("YEL-INH-TAMER", "Koji Minamoto", CardColor::Yellow, "[Your Turn] +1000 DP."))
        .add_card(tamer("YEL-BLANK-TAMER", "T.K. Takaishi", CardColor::Yellow, ""))
        .add_card(tamer("RED-INH-TAMER", "Takuya Kanbara", CardColor::Red, "[Your Turn] +1000 DP."))
        .add_card(make_test_card("PAD", "Pad"))
        .memory(10)
}

#[test]
fn bt18_031_on_play_reveals_3_and_adds_hybrid_and_yellow_inherited_tamer() {
    let mut r = builder()
        .hand(0, &["BT18-031"])
        .deck(0, &["PAD", "YEL-BLANK-TAMER", "YEL-INH-TAMER", "HYBRID"])
        .deck(1, &["PAD"; 10])
        .start();

    r.play(0, 0).expect("play Neemon");
    while let Some(view) = r.pending_selection_view() {
        let pick = view
            .valid_action_ids
            .iter()
            .copied()
            .find(|&a| a != PASS)
            .expect("select Hybrid and yellow inherited Tamer");
        r.execute_action(view.selecting_player, pick).unwrap();
    }

    let hand_ids: Vec<String> = r.game.players[0]
        .hand
        .iter()
        .map(|c| c.card_id(&r.game.card_data).to_string())
        .collect();
    assert!(hand_ids.contains(&"HYBRID".to_string()));
    assert!(hand_ids.contains(&"YEL-INH-TAMER".to_string()));
    assert!(!hand_ids.contains(&"YEL-BLANK-TAMER".to_string()));
}

#[test]
fn bt18_031_your_turn_opt_gains_1_memory_when_inherited_tamer_played() {
    let mut r = builder()
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .start();
    r.set_first_player(0);
    r.place_on_field(0, "BT18-031", Some(0));
    r.game.memory = 5;
    let before = r.memory();

    // Blank Tamer does NOT trigger memory gain.
    let blank = r.place_on_field(0, "YEL-BLANK-TAMER", Some(0));
    r.fire_play_event_triggers(0, blank.index as usize, false, true);
    assert_eq!(r.memory(), before, "Tamer without inherited effects does not trigger");

    // Inherited Tamer (any color) DOES trigger +1 memory, once per turn.
    let inh = r.place_on_field(0, "RED-INH-TAMER", Some(0));
    r.fire_play_event_triggers(0, inh.index as usize, false, true);
    assert_eq!(r.memory(), before + 1, "Tamer with inherited effects grants +1 memory");

    let inh2 = r.place_on_field(0, "YEL-INH-TAMER", Some(0));
    r.fire_play_event_triggers(0, inh2.index as usize, false, true);
    assert_eq!(r.memory(), before + 1, "OPT blocks second memory gain");
}
