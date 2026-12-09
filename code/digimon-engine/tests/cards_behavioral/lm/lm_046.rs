//! LM-046 Navy Memory Boost! — Option, Blue, use cost 3.
//!
//! # Card text (official Bandai DB — data/card_bundles/LM-046.md)
//! Purple also meets this card's color requirements.
//! [Main] Reveal the top 3 cards of your deck. Add 1 blue or purple Digimon
//!   card among them to the hand. Return the rest to the bottom of the deck.
//!   Then, place this card in the battle area.
//! [Main] ＜Delay＞ ・Gain 2 memory.
//! Security Effect:
//! [Security] Place this card in the battle area.

use digimon_engine::action::mask::build_action_mask;
use digimon_engine::action::space::{
    EFFECTS_PER_PERMANENT, FIELD_EFFECT_SLOT_FOR_MAIN, FIELD_EFFECT_START, PASS,
};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::permanent::OptionState;
use digimon_engine::selection::OptionPlayResult;

const CARD_ID: &str = "LM-046";

fn card(id: &str, color: CardColor, kind: CardKind) -> CardData {
    let mut c = make_test_card(id, id);
    c.colors = vec![color];
    c.card_kind = kind;
    c
}

fn fixture(deck: &[&str]) -> DebugRunner {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("registered LM-046")
        .add_card(card("B", CardColor::Blue, CardKind::Digimon))
        .add_card(card("P", CardColor::Purple, CardKind::Digimon))
        .add_card(card("R", CardColor::Red, CardKind::Digimon))
        .add_card(card("PT", CardColor::Purple, CardKind::Tamer))
        .add_card(card("BT", CardColor::Blue, CardKind::Tamer))
        .add_card(card("PO", CardColor::Purple, CardKind::Option))
        .hand(0, &[CARD_ID])
        .deck(0, deck)
        .deck(1, &["R"; 8])
        .memory(10)
        .start()
}

fn seated(r: &DebugRunner) -> usize {
    let places: Vec<_> = r.game.players[0]
        .battle_area
        .iter()
        .enumerate()
        .filter(|(_, p)| p.top_card().card_id(&r.game.card_data) == CARD_ID)
        .collect();
    assert_eq!(places.len(), 1);
    assert!(matches!(places[0].1.option_state, OptionState::Delayed { .. }));
    places[0].0
}

#[test]
fn lm_046_color_requirement_accepts_blue_or_purple_digimon_or_tamer_including_breeding() {
    for (id, owner, breeding, legal) in [
        ("B", 0, false, true),
        ("P", 0, false, true),
        ("PT", 0, false, true),
        ("P", 0, true, true),
        ("BT", 0, false, true),
        ("B", 0, true, true),
        ("R", 0, false, false),
        ("P", 1, false, false),
        ("PO", 0, false, false),
    ] {
        let mut r = fixture(&[]);
        if breeding {
            r.place_in_breeding(owner, id);
        } else {
            r.place_on_field(owner, id, Some(0));
        }
        r.game.enter_main_phase();
        assert_eq!(build_action_mask(&r.game, 0)[0], if legal { 1.0 } else { 0.0 });
        let result = r.game.play_option_from_hand(0, 0);
        assert_eq!(
            result != OptionPlayResult::Invalid,
            legal,
            "{id} owner {owner} breeding {breeding}: {result:?}"
        );
    }
}

#[test]
fn lm_046_main_reveals_3_adds_blue_or_purple_digimon_and_seats_as_delay() {
    let mut r = fixture(&["R", "PT", "P", "B"]);
    r.place_on_field(0, "P", Some(0));
    r.game.enter_main_phase();
    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Pending);

    let v = r.pending_selection_view().unwrap();
    assert_eq!(v.valid_action_ids.len(), 2, "P and B eligible; PT (Tamer) excluded");
    assert_eq!(build_action_mask(&r.game, 0)[PASS as usize], 0.0, "mandatory pick");
    r.execute_action(0, v.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.hand_size(0), 1);
    assert_eq!(r.deck_size(0), 3);
    assert_eq!(r.memory(), 7);
    seated(&r);
}

#[test]
fn lm_046_delay_on_later_main_phase_gains_2_memory_once() {
    let mut r = fixture(&["R"; 8]);
    r.place_on_field(0, "B", Some(0));
    r.game.enter_main_phase();
    r.game.play_option_from_hand(0, 0);
    r.auto_resolve().unwrap();
    let idx = seated(&r);
    let bit = FIELD_EFFECT_START + idx as u16 * EFFECTS_PER_PERMANENT + FIELD_EFFECT_SLOT_FOR_MAIN;
    assert_eq!(build_action_mask(&r.game, 0)[bit as usize], 0.0, "blocked on placing turn");

    r.end_turn();
    r.game.enter_main_phase();
    r.end_turn();
    r.game.enter_main_phase();
    r.game.set_memory(0);

    assert_eq!(build_action_mask(&r.game, 0)[bit as usize], 1.0);
    r.game.decode_action(bit, 0);
    assert_eq!(r.memory(), 2);
    assert_eq!(r.trash_size(0), 1);
}

#[test]
fn lm_046_security_seats_in_battle_area_without_searching() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .unwrap()
        .add_card(card("B", CardColor::Blue, CardKind::Digimon))
        .security(1, &[CARD_ID])
        .deck(1, &["B"; 5])
        .memory(0)
        .start();
    let a = r.place_on_field(0, "B", Some(0));
    r.attack_player(a, 1, false);
    assert_eq!(r.deck_size(1), 5);
    assert_eq!(r.hand_size(1), 0);
    assert_eq!(r.game.players[1].battle_area.len(), 1);
    assert!(matches!(
        r.game.players[1].battle_area[0].option_state,
        OptionState::Delayed { .. }
    ));
}
