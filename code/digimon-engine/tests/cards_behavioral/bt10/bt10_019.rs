//! BT10-019 Greymon — Digimon, Lv.4, Blue, Cost 4, DP 4000, Dinosaur/Blue Flare.
//!
//! Printed text (data/card_bundles/BT10-019.md):
//!   [On Play] Reveal the top 4 cards of your deck. Add 2 cards with [Blue Flare]
//!   in their traits among them to your hand. Place the rest at the bottom of your
//!   deck in any order. If you have a [Kiriha Aonuma] in play, you may return 1
//!   [MetalGreymon] from your trash to your hand instead.
//!   [On Deletion] <Save> (You may place this card under one of your Tamers.)
//!   Inherited:
//!   [When Attacking][Once Per Turn] If this Digimon has [Blue Flare] in its
//!   traits and your opponent has 2 or more Digimon in play, unsuspend this Digimon.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};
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
    c
}

#[test]
fn bt10_019_on_play_with_kiriha_and_metalgreymon_offers_choice_and_returns_from_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT10-019")
        .expect("BT10-019 YAML loads")
        .add_card(tamer("KIRIHA", "Kiriha Aonuma"))
        .add_card(mon("MG", "MetalGreymon", 5, 7000, &["Cyborg", "Blue Flare"]))
        .add_card(mon("BF1", "Gaossmon", 3, 1000, &["Reptile", "Blue Flare"]))
        .add_card(mon("PAD", "Pad", 3, 1000, &["Beast"]))
        .hand(0, &["BT10-019"])
        .deck(0, &["BF1", "BF1", "PAD", "PAD", "PAD"])
        .deck(1, &["PAD"; 5])
        .memory(6)
        .start();
    r.game.enter_main_phase();

    r.place_on_field(0, "KIRIHA", Some(0));
    r.inject_trash(0, "MG");
    let _ = r.play(0, 0);

    r.assert_prompt(SelectionKind::EffectChoice, false, 0);
    r.execute_branch(1).unwrap();
    r.assert_prompt(SelectionKind::Trash, false, 0);
    r.choose_prompt_card("MG", None).unwrap();
    assert!(r.pending_selection().is_none());
    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "MG"));
    assert_eq!(r.deck_size(0), 5, "deck untouched when returning from trash instead");
}

#[test]
fn bt10_019_on_play_without_kiriha_reveals_four_and_adds_two_blue_flare() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT10-019")
        .expect("BT10-019 YAML loads")
        .add_card(mon("BF1", "Gaossmon", 3, 1000, &["Reptile", "Blue Flare"]))
        .add_card(mon("BF2", "MailBirdramon", 4, 5000, &["Machine", "Blue Flare"]))
        .add_card(mon("PAD1", "Pad1", 3, 1000, &["Beast"]))
        .add_card(mon("PAD2", "Pad2", 3, 1000, &["Beast"]))
        .hand(0, &["BT10-019"])
        .deck(0, &["PAD1", "BF1", "BF2", "PAD2", "PAD1"])
        .deck(1, &["PAD1"; 5])
        .memory(6)
        .start();
    r.game.enter_main_phase();

    let _ = r.play(0, 0);
    // Only reveal branch is legal -> goes directly to reveal bucket pick.
    r.choose_prompt_card("BF1", None).unwrap();
    r.choose_prompt_card("BF2", None).unwrap();
    // Order remaining 2 cards to bottom of deck.
    while let Some(SelectionKind::OrderedPermutation { remaining }) = r.pending_kind() {
        if remaining == 0 {
            break;
        }
        let act = r.pending_selection_view().unwrap().valid_action_ids[0];
        r.execute_action(0, act).unwrap();
    }
    assert!(r.pending_selection().is_none());
    assert_eq!(r.hand_size(0), 2);
    assert_eq!(r.deck_size(0), 3);
}

#[test]
fn bt10_019_save_keyword_and_inherited_unsuspend_requires_blue_flare_and_two_opp_digimon() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT10-019")
        .expect("BT10-019 YAML loads")
        .add_card(mon("MG", "MetalGreymon", 5, 8000, &["Cyborg", "Blue Flare"]))
        .add_card(mon("NON-BF", "PlainMega", 6, 11000, &["Dragon"]))
        .add_card(mon("OPP", "Opp", 3, 1000, &["Beast"]))
        .deck(0, &["OPP"; 5])
        .deck(1, &["OPP"; 5])
        .security(1, &["OPP"; 3])
        .memory(5)
        .start();
    r.game.enter_main_phase();

    let greymon_solo = r.place_on_field(0, "BT10-019", Some(0));
    assert!(r.game.has_keyword(greymon_solo, Keyword::Save));

    let bf_stack = r.place_stack(0, &["BT10-019", "MG"]);
    let non_bf_stack = r.place_stack(0, &["BT10-019", "NON-BF"]);
    r.place_on_field(1, "OPP", Some(0));
    r.place_on_field(1, "OPP", Some(0));

    // Blue Flare carrier unsuspends on attack when opponent has 2+ Digimon.
    let _ = r.attack_player(bf_stack, 1, false);
    assert!(r.pending_selection().is_none());
    assert!(
        !r.game.players[0].battle_area[bf_stack.index as usize].is_suspended,
        "Blue Flare carrier must unsuspend"
    );

    // Second attack same turn -> OPT does not unsuspend again.
    let _ = r.attack_player(bf_stack, 1, false);
    assert!(
        r.game.players[0].battle_area[bf_stack.index as usize].is_suspended,
        "Once Per Turn prevents second unsuspend"
    );

    // Non-Blue-Flare carrier stays suspended.
    let _ = r.attack_player(non_bf_stack, 1, false);
    assert!(
        r.game.players[0].battle_area[non_bf_stack.index as usize].is_suspended,
        "non-Blue-Flare carrier must not unsuspend"
    );
}
