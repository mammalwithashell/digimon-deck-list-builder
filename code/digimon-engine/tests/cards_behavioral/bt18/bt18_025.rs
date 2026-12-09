//! BT18-025 Korikakumon — Digimon, Lv.4, Blue/Red, DP 7000, Cost 6, Hybrid, Ice-Snow.
//! Digivolve: Blue/Red Lv.3: 4; Blue/Red Tamer: 4; [Tommy Himi]: 3; [Kumamon]: 1.
//! <Jamming>
//! [On Play][When Digivolving] Until end of opp turn, 1 opp Digimon with no
//!   digivolution cards can't suspend.
//! Inherited: <Jamming>.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, Keyword, ModifierType};

fn digi(id: &str, name: &str, level: u8) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.colors = vec![CardColor::Blue];
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card("BT18-025")
        .expect("BT18-025 YAML loads")
        .add_card(digi("OPP-NOSRC", "Agumon", 3))
        .add_card(digi("OPP-WITHSRC", "Greymon", 4))
        .add_card(digi("TOP", "Daipenmon", 5))
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .memory(10)
}

#[test]
fn bt18_025_on_play_locks_only_sourceless_opponent_digimon() {
    let mut r = builder().hand(0, &["BT18-025"]).start();
    let sourceless = r.place_on_field(1, "OPP-NOSRC", Some(0));
    let stacked = r.place_stack(1, &["PAD", "OPP-WITHSRC"]);

    r.play(0, 0).expect("play Korikakumon");
    let view = r.pending_selection_view().expect("mandatory sourceless lock");
    assert_eq!(view.valid_action_ids.len(), 1, "only sourceless Digimon eligible");
    r.execute_action(0, view.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    assert!(r.game.modifiers.has(sourceless, ModifierType::CannotSuspend));
    assert!(!r.game.modifiers.has(stacked, ModifierType::CannotSuspend));
}

#[test]
fn bt18_025_grants_jamming_both_face_up_and_inherited() {
    let mut r = builder().start();
    let standalone = r.place_on_field(0, "BT18-025", Some(0));
    let inherited = r.place_stack(0, &["BT18-025", "TOP"]);
    assert!(r.game.has_keyword(standalone, Keyword::Jamming));
    assert!(r.game.has_keyword(inherited, Keyword::Jamming));
}
