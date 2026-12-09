//! BT9-096 Startling Thunder — Option, Blue, Cost 4.
//!
//! Printed:
//!   [Main] Return 1 of your opponent's level 4 or lower Digimon to its owner's
//!   hand. Then, if you have a Digimon in play with [Jellymon] in its name or
//!   with [Jellymon] in its digivolution cards, return 1 of your opponent's
//!   Tamers to its owner's hand.
//!   [Security] Activate this card's [Main] effects.

use digimon_engine::action::space::PLAY_HAND_START;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT9-096";

fn digimon(id: &str, name: &str, color: CardColor, lv: u8) -> CardData {
    let mut c = make_test_card_with_level(id, name, lv);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.dp = Some(4000);
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card_with_level(id, name, 0);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Red];
    c.level = None;
    c.dp = None;
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT9-096 compiles")
        .add_card(digimon("JEL3", "Jellymon", CardColor::Blue, 3))
        .add_card(digimon("BLUE-PLAIN", "Gabumon", CardColor::Blue, 3))
        .add_card(digimon("OPP-LV4", "Opp Lv4", CardColor::Red, 4))
        .add_card(digimon("OPP-LV5", "Opp Lv5", CardColor::Red, 5))
        .add_card(tamer("OPP-TAMER", "Opp Tamer"))
        .add_card(digimon("FILL", "Filler", CardColor::Blue, 3))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
}

#[test]
fn bt9_096_main_bounces_lv4_or_lower_and_tamer_when_jellymon_in_play() {
    let mut r = base().hand(0, &[ID]).start();
    r.skip_mulligan();
    r.place_on_field(0, "JEL3", Some(0));
    r.place_on_field(1, "OPP-LV4", None);
    r.place_on_field(1, "OPP-LV5", None);
    r.place_on_field(1, "OPP-TAMER", None);

    r.game.decode_action(PLAY_HAND_START, 0);
    let cands: Vec<String> = r.prompt_card_candidates().into_iter().map(|(_, id)| id).collect();
    assert!(cands.contains(&"OPP-LV4".to_string()));
    assert!(!cands.contains(&"OPP-LV5".to_string()));
    r.choose_prompt_card("OPP-LV4", None).unwrap();
    r.choose_prompt_card("OPP-TAMER", None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1, "only OPP-LV5 remains");
    assert_eq!(r.hand_size(1), 2);
}

#[test]
fn bt9_096_main_skips_tamer_bounce_without_jellymon() {
    let mut r = base().hand(0, &[ID]).start();
    r.skip_mulligan();
    r.place_on_field(0, "BLUE-PLAIN", Some(0));
    r.place_on_field(1, "OPP-LV4", None);
    r.place_on_field(1, "OPP-TAMER", None);

    r.game.decode_action(PLAY_HAND_START, 0);
    r.choose_prompt_card("OPP-LV4", None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1, "opponent Tamer stays in play");
    assert_eq!(r.hand_size(1), 1);
}
