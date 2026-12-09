//! BT10-021 MailBirdramon — Digimon, Lv.4, Blue, Cost 5, DP 5000, Machine/Blue Flare.
//!
//! Printed text (data/card_bundles/BT10-021.md):
//!   [On Play] If you have a [Kiriha Aonuma] in play, you may return 1
//!   [MetalGreymon] from your trash to your hand. If you don't have a
//!   [Kiriha Aonuma] in play, you may play 1 [Kiriha Aonuma] from your hand
//!   without paying its play cost.
//!   [On Deletion] <Save> (You may place this card under one of your Tamers.)
//!   Inherited:
//!   [When Attacking][Once Per Turn] If this Digimon has [Blue Flare] in its
//!   traits and your opponent has 2 or more Digimon in play, 1 of your opponent's
//!   Digimon can't attack or block until the end of your opponent's turn.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword, ModifierType};
use digimon_engine::selection::SelectionKind;

fn mon(id: &str, name: &str, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.level = Some(level);
    c.dp = Some(dp);
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Blue];
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c
}

#[test]
fn bt10_021_on_play_without_kiriha_plays_kiriha_free_and_may_decline() {
    for accept in [true, false] {
        let mut r = DebugRunner::builder()
            .dsl_card("BT10-021")
            .expect("BT10-021 YAML loads")
            .add_card(tamer("KIRIHA", "Kiriha Aonuma"))
            .add_card(mon("PAD", "Pad", 3, 1000, &["Beast"]))
            .hand(0, &["BT10-021", "KIRIHA"])
            .deck(0, &["PAD"; 5])
            .deck(1, &["PAD"; 5])
            .memory(8)
            .start();
        r.game.enter_main_phase();

        let _ = r.play(0, 0);
        r.assert_prompt(SelectionKind::Hand, true, 0);
        if accept {
            r.choose_prompt_card("KIRIHA", None).unwrap();
            assert_eq!(r.memory(), 3, "paid 5 for MailBirdramon, 0 for Kiriha");
            assert_eq!(r.battle_area_size(0), 2);
        } else {
            r.decline_prompt().unwrap();
            assert_eq!(r.battle_area_size(0), 1);
            assert_eq!(r.hand_size(0), 1);
        }
        assert!(r.pending_selection().is_none());
    }
}

#[test]
fn bt10_021_on_play_with_kiriha_returns_metalgreymon_from_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT10-021")
        .expect("BT10-021 YAML loads")
        .add_card(tamer("KIRIHA", "Kiriha Aonuma"))
        .add_card(mon("MG", "MetalGreymon", 5, 7000, &["Cyborg", "Blue Flare"]))
        .add_card(mon("PAD", "Pad", 3, 1000, &["Beast"]))
        .hand(0, &["BT10-021", "KIRIHA"])
        .deck(0, &["PAD"; 5])
        .deck(1, &["PAD"; 5])
        .memory(8)
        .start();
    r.game.enter_main_phase();

    r.place_on_field(0, "KIRIHA", Some(0));
    r.inject_trash(0, "MG");
    let _ = r.play(0, 0);

    r.assert_prompt(SelectionKind::Trash, true, 0);
    r.choose_prompt_card("MG", None).unwrap();
    assert!(r.pending_selection().is_none());
    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "MG"));
}

#[test]
fn bt10_021_save_and_inherited_cannot_attack_or_block_until_opponents_turn_ends() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT10-021")
        .expect("BT10-021 YAML loads")
        .add_card(mon("MG", "MetalGreymon", 5, 8000, &["Cyborg", "Blue Flare"]))
        .add_card(mon("OPP-A", "OppA", 4, 4000, &["Beast"]))
        .add_card(mon("OPP-B", "OppB", 4, 4000, &["Beast"]))
        .deck(0, &["OPP-A"; 5])
        .deck(1, &["OPP-A"; 5])
        .security(1, &["OPP-A"; 3])
        .memory(5)
        .start();
    r.game.enter_main_phase();

    let solo = r.place_on_field(0, "BT10-021", Some(0));
    assert!(r.game.has_keyword(solo, Keyword::Save));

    let attacker = r.place_stack(0, &["BT10-021", "MG"]);
    let opp_a = r.place_on_field(1, "OPP-A", Some(0));
    let _opp_b = r.place_on_field(1, "OPP-B", Some(0));

    let _ = r.attack_player(attacker, 1, false);
    r.assert_prompt(SelectionKind::OppField, false, 0);
    r.choose_prompt_card("OPP-A", None).unwrap();
    assert!(r.pending_selection().is_none());

    assert!(r.modifiers().has(opp_a, ModifierType::CannotAttack));
    assert!(r.modifiers().has(opp_a, ModifierType::CannotBlock));

    // Still locked during opponent's turn; expires after opponent's turn ends.
    r.end_turn(); // P0 -> P1
    assert!(r.modifiers().has(opp_a, ModifierType::CannotAttack));
    assert!(r.modifiers().has(opp_a, ModifierType::CannotBlock));
    r.end_turn(); // P1 -> P0
    assert!(!r.modifiers().has(opp_a, ModifierType::CannotAttack));
    assert!(!r.modifiers().has(opp_a, ModifierType::CannotBlock));
}
