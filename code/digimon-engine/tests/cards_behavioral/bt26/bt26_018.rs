//! BT26-018 Sangomon — Digimon, Lv.3, Blue, DP 1000, Cost 3.
//! Traits: Mollusk, DS, Aquatic (Rule-granted). Form: Rookie. Attribute: Data.
//!
//! Printed text (data/card_bundles/BT26-018.md):
//!   [Digivolve] Lv.2 w/[DS] trait: Cost 0.
//!   [When Moving] [On Play] Reveal the top 3 cards of your deck. Add 1 card
//!     with [Aqua] or [Sea Animal] in any of its traits or 1 card with the [DS]
//!     trait among them to the hand. Return the rest to the bottom of the deck.
//!     Then, trash the bottom digivolution card of 1 of your opponent's Digimon.
//!   (Rule) Trait: Has [Aquatic] Type.
//!   Inherited: ＜Jamming＞

#![allow(dead_code, unused_imports)]

use super::support::*;
use digimon_engine::debug_runner::{DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, Keyword, PlaySource};

const CARD_ID: &str = "BT26-018";

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT26-018 compiles")
        .add_card(digimon("DS-EGG", "DsEgg", CardColor::Red, 2, 0, &["DS"]))
        .add_card(digimon("DS-CARD", "DsCard", CardColor::Blue, 4, 4, &["DS"]))
        .add_card(digimon("SEA-CARD", "SeaCard", CardColor::Blue, 4, 4, &["Sea Animal"]))
        .add_card(digimon("HOST-LV4", "HostLv4", CardColor::Blue, 4, 5, &["DS"]))
        .add_card(digimon("OPP-SRC", "OppSrc", CardColor::Red, 3, 3, &[]))
        .add_card(digimon("OPP-TOP", "OppTop", CardColor::Red, 4, 5, &[]))
        .add_card(filler("FILLER"))
}

#[test]
fn bt26_018_has_aquatic_rule_trait_alt_digivolve_and_inherited_jamming() {
    let mut r = base()
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
        .memory(3)
        .start();
    let compiled = r.compiled_card(CARD_ID).unwrap();
    assert!(compiled.traits.iter().any(|t| t == "Aquatic"));

    let egg = r.place_on_field(0, "DS-EGG", Some(0));
    push_hand(&mut r, 0, CARD_ID);
    assert!(r
        .game
        .digivolve_from_hand(0, 0, egg.index as usize, PlaySource::ByHand));
    assert_eq!(r.memory(), 3, "alt-digivolve onto Lv.2 [DS] costs 0");

    let host = r.place_stack(0, &[CARD_ID, "HOST-LV4"]);
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(host, Keyword::Jamming));
}

#[test]
fn bt26_018_on_play_reveals_3_adds_ds_and_trashes_opponent_bottom_source() {
    let mut r = base()
        .deck(0, &["FILLER", "FILLER", "FILLER", "DS-CARD", "FILLER"])
        .deck(1, &["FILLER"; 6])
        .memory(5)
        .start();
    let sango = r.place_on_field(0, CARD_ID, Some(0));
    let opp = r.place_stack(1, &["OPP-SRC", "OPP-TOP"]);

    r.fire_on_play(0, sango.index as usize);
    pick_reveal(&mut r, 0, "DS-CARD");
    while matches!(
        r.pending_kind(),
        Some(digimon_engine::selection::SelectionKind::OrderedPermutation { .. })
    ) {
        let a = r.pending_selection_view().unwrap().valid_action_ids[0];
        r.execute_action(0, a).unwrap();
    }
    pick_side_field(&mut r, 0, opp);
    drain_first(&mut r);

    assert!(hand_ids(&r, 0).contains(&"DS-CARD".to_string()));
    assert_eq!(sources(&r, opp), 0, "bottom digivolution card trashed");
    assert!(trash_ids(&r, 1).contains(&"OPP-SRC".to_string()));
}

#[test]
fn bt26_018_when_moving_triggers_reveal_and_strip() {
    let mut r = base()
        .deck(0, &["FILLER", "FILLER", "SEA-CARD"])
        .deck(1, &["FILLER"; 6])
        .memory(5)
        .start();
    r.place_in_breeding(0, CARD_ID);
    let opp = r.place_stack(1, &["OPP-SRC", "OPP-TOP"]);

    assert!(r.move_from_breeding(0));
    pick_reveal(&mut r, 0, "SEA-CARD");
    while matches!(
        r.pending_kind(),
        Some(digimon_engine::selection::SelectionKind::OrderedPermutation { .. })
    ) {
        let act = r.pending_selection_view().unwrap().valid_action_ids[0];
        r.execute_action(0, act).unwrap();
    }
    pick_side_field(&mut r, 0, opp);
    drain_first(&mut r);

    assert!(hand_ids(&r, 0).contains(&"SEA-CARD".to_string()));
    assert_eq!(sources(&r, opp), 0);
}
