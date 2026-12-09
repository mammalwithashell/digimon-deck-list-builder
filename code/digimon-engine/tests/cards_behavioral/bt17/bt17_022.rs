//! Behavioral tests for BT17-022 Lobomon.
//!
//! Printed text (official Bandai DB):
//!   [Digivolve] Blue Lv.3: Cost 3 / Yellow Lv.3: Cost 3
//!   [Digivolve] [Koji Minamoto]: Cost 2 / [KendoGarurumon]: Cost 1
//!   This card may digivolve from the hand onto one of your yellow Tamers as if
//!     that card is a level 3 yellow Digimon.
//!   [When Digivolving] If [KendoGarurumon] is in this Digimon's digivolution
//!     cards or you have a black or purple Digimon or Tamer, this Digimon may
//!     digivolve into [AncientGarurumon] in the hand for a digivolution cost of
//!     3, ignoring its digivolution requirements. If this effect digivolved,
//!     delete this Digimon at the end of this turn.
//!   Inherited: [When Attacking] If you have 7 or fewer cards in your hand,
//!     <Draw 1>.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::{
    build_action_mask,
    space::{encode_digivolve, PASS},
};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, PlaySource};
use digimon_engine::permanent::PermanentHandle;

const CARD_ID: &str = "BT17-022";

fn test_card(id: &str, name: &str, kind: CardKind, level: Option<u8>, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = kind;
    c.level = level;
    c.dp = if kind == CardKind::Digimon { Some(5000) } else { None };
    c.colors = vec![color];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT17-022 YAML compiles")
        .add_card(test_card("FILL", "Filler", CardKind::Digimon, Some(3), CardColor::White))
        .add_card(test_card("BLUE-LV3", "Blue Rookie", CardKind::Digimon, Some(3), CardColor::Blue))
        .add_card(test_card("YELLOW-LV3", "Yellow Rookie", CardKind::Digimon, Some(3), CardColor::Yellow))
        .add_card(test_card("RED-LV3", "Red Rookie", CardKind::Digimon, Some(3), CardColor::Red))
        .add_card(test_card("YELLOW-TAMER", "Yellow Tamer", CardKind::Tamer, None, CardColor::Yellow))
        .add_card(test_card("KOJI-BLUE", "Koji Minamoto", CardKind::Tamer, None, CardColor::Blue))
        .add_card(test_card("KENDO", "KendoGarurumon", CardKind::Digimon, Some(4), CardColor::Blue))
        .add_card(test_card("BLACK-DIGI", "Black Digimon", CardKind::Digimon, Some(4), CardColor::Black))
        .add_card(test_card("ANCIENT", "AncientGarurumon", CardKind::Digimon, Some(6), CardColor::Blue))
        .add_card(test_card("CARRIER", "Carrier", CardKind::Digimon, Some(5), CardColor::Blue))
        .deck(0, &["FILL"; 20])
        .deck(1, &["FILL"; 20])
        .security(1, &["FILL"; 5])
        .memory(10)
}

#[test]
fn bt17_022_alt_digivolve_routes_and_costs() {
    for (base_id, expected_cost) in [
        ("BLUE-LV3", Some(3)),
        ("YELLOW-LV3", Some(3)),
        ("YELLOW-TAMER", Some(3)),
        ("KOJI-BLUE", Some(2)),
        ("KENDO", Some(1)),
        ("RED-LV3", None),
    ] {
        let mut r = builder().hand(0, &[CARD_ID]).start();
        let h = r.place_on_field(0, base_id, Some(0));
        r.set_phase(GamePhase::Main);
        let action = encode_digivolve(0, h.index as u16);
        let mask = build_action_mask(&r.game, 0);
        assert_eq!(mask[action as usize] > 0.5, expected_cost.is_some(), "{base_id}");
        if let Some(cost) = expected_cost {
            r.game.decode_action(action, 0);
            r.auto_resolve().unwrap();
            assert_eq!(r.memory(), 10 - cost, "{base_id}");
            assert_eq!(
                r.game.players[0].battle_area[0]
                    .top_card()
                    .card_id(&r.game.card_data),
                CARD_ID
            );
        }
    }
}

#[test]
fn bt17_022_when_digivolving_with_kendo_source_evolves_ancient_and_deletes_at_eot() {
    let mut r = builder().hand(0, &[CARD_ID, "ANCIENT"]).start();
    let base = r.place_on_field(0, "KENDO", Some(0));
    r.set_phase(GamePhase::Main);

    assert!(r
        .game
        .digivolve_from_hand(0, 0, base.index as usize, PlaySource::ByHand));
    // Pick AncientGarurumon in hand (now index 0 after Lobomon left hand).
    let p = r.pending_selection_view().expect("optional hand pick for AncientGarurumon");
    assert!(p.is_optional);
    r.choose_prompt_card("ANCIENT", None).unwrap();
    r.auto_resolve().unwrap();

    // Paid 1 (Kendo -> Lobomon) + 3 (Lobomon -> AncientGarurumon) = 4.
    assert_eq!(r.memory(), 6);
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "ANCIENT"
    );

    // At end of this turn, the scheduled delayed deletion deletes this Digimon.
    r.end_turn();
    r.auto_resolve().unwrap();
    assert_eq!(r.battle_area_size(0), 0);
}

#[test]
fn bt17_022_when_digivolving_condition_fails_without_kendo_or_black_purple() {
    let mut r = builder().hand(0, &[CARD_ID, "ANCIENT"]).start();
    let base = r.place_on_field(0, "BLUE-LV3", Some(0));
    r.set_phase(GamePhase::Main);

    assert!(r
        .game
        .digivolve_from_hand(0, 0, base.index as usize, PlaySource::ByHand));
    assert!(
        r.pending_selection_view().is_none(),
        "condition not met -> no AncientGarurumon prompt"
    );
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        CARD_ID
    );
}

#[test]
fn bt17_022_when_digivolving_triggers_with_black_permanent_and_can_be_declined() {
    let mut r = builder().hand(0, &[CARD_ID, "ANCIENT"]).start();
    let base = r.place_on_field(0, "BLUE-LV3", Some(0));
    r.place_on_field(0, "BLACK-DIGI", Some(0));
    r.set_phase(GamePhase::Main);

    assert!(r
        .game
        .digivolve_from_hand(0, 0, base.index as usize, PlaySource::ByHand));
    let p = r.pending_selection_view().expect("optional hand pick");
    assert!(p.is_optional);
    r.decline_prompt().unwrap();
    r.auto_resolve().unwrap();

    // Declined -> stays Lobomon and survives end of turn.
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        CARD_ID
    );
    r.end_turn();
    r.auto_resolve().unwrap();
    assert_eq!(r.battle_area_size(0), 2);
}

#[test]
fn bt17_022_inherited_when_attacking_draws_only_at_seven_or_fewer_cards() {
    for (initial_hand, expected_hand) in [(7usize, 8usize), (8usize, 8usize)] {
        let mut r = builder().hand(0, &vec!["FILL"; initial_hand]).start();
        let h = r.place_stack(0, &[CARD_ID, "CARRIER"]);
        r.game.players[0].battle_area[h.index as usize].turn_played = 0;
        r.attack_player(h, 1, false);
        r.auto_resolve().unwrap();
        assert_eq!(r.hand_size(0), expected_hand);
    }
}
