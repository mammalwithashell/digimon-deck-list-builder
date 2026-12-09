//! BT26-062 Ghostmon — Digimon, Lv.3, Purple/Red, DP 1000, Cost 3.
//! Traits: Ghost, NSo. Form: Rookie. Attribute: Data.
//!
//! Printed text (data/card_bundles/BT26-062.md):
//!   [Digivolve] [DemiMeramon]/Lv.2 w/[NSo] trait: Cost 0.
//!   [Start of Your Main Phase] By trashing 1 card with the [Ghost] or [NSo]
//!     trait from your hand, ＜Draw 1＞ and gain 1 memory.
//!   Inherited: [Your Turn] This Digimon gets +2000 DP.

#![allow(dead_code, unused_imports)]

use super::support::*;
use digimon_engine::debug_runner::{DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, EffectTiming, PlaySource};

const CARD_ID: &str = "BT26-062";

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT26-062 compiles")
        .add_card(digimon("DEMI", "DemiMeramon", CardColor::Purple, 2, 0, &[]))
        .add_card(digimon("NSO-EGG", "NsoEgg", CardColor::Blue, 2, 0, &["NSo"]))
        .add_card(digimon("GHOST-CARD", "GhostCard", CardColor::Purple, 4, 4, &["Ghost"]))
        .add_card(digimon("HOST-LV4", "HostLv4", CardColor::Purple, 4, 5, &["Ghost"]))
        .add_card(filler("FILLER"))
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
}

#[test]
fn bt26_062_alt_digivolve_from_demimeramon_and_nso_lv2_costs_0() {
    let mut r = base().memory(3).start();
    r.set_phase(digimon_engine::enums::GamePhase::Main);
    let demi = r.place_on_field(0, "DEMI", Some(0));
    push_hand(&mut r, 0, CARD_ID);
    let _ = r
        .game
        .digivolve_from_hand(0, 0, demi.index as usize, PlaySource::ByHand);
    if r.pending_kind() == Some(digimon_engine::selection::SelectionKind::EffectChoice) {
        let act = r.pending_selection_view().unwrap().valid_action_ids[0];
        r.execute_action(0, act).unwrap();
    }
    assert_eq!(r.memory(), 3);

    let nso = r.place_on_field(0, "NSO-EGG", Some(0));
    push_hand(&mut r, 0, CARD_ID);
    let _ = r
        .game
        .digivolve_from_hand(0, 0, nso.index as usize, PlaySource::ByHand);
    if r.pending_kind() == Some(digimon_engine::selection::SelectionKind::EffectChoice) {
        let act = r.pending_selection_view().unwrap().valid_action_ids[0];
        r.execute_action(0, act).unwrap();
    }
    assert_eq!(r.memory(), 3);
}

#[test]
fn bt26_062_start_of_main_trashes_ghost_or_nso_for_draw_1_and_plus_1_memory() {
    let mut r = base()
        .hand(0, &["GHOST-CARD", "FILLER"])
        .memory(2)
        .start();
    let g = r.place_on_field(0, CARD_ID, Some(0));

    fire(&mut r, EffectTiming::StartOfYourMainPhase, g);
    let candidates: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(candidates, vec!["GHOST-CARD".to_string()]);
    pick_hand(&mut r, 0, "GHOST-CARD");
    drain_first(&mut r);

    assert!(trash_ids(&r, 0).contains(&"GHOST-CARD".to_string()));
    assert_eq!(r.hand_size(0), 2, "trashed 1 then drew 1");
    assert_eq!(r.memory(), 3, "gained 1 memory");
}

#[test]
fn bt26_062_declining_trash_cost_skips_draw_and_memory() {
    let mut r = base().hand(0, &["GHOST-CARD"]).memory(2).start();
    let g = r.place_on_field(0, CARD_ID, Some(0));

    fire(&mut r, EffectTiming::StartOfYourMainPhase, g);
    pass(&mut r, 0);

    assert!(trash_ids(&r, 0).is_empty());
    assert_eq!(r.hand_size(0), 1);
    assert_eq!(r.memory(), 2);
}

#[test]
fn bt26_062_inherited_gives_plus_2000_dp_on_your_turn_only() {
    let mut r = base().memory(3).start();
    r.set_first_player(0);
    let host = r.place_stack(0, &[CARD_ID, "HOST-LV4"]);
    r.game.tick_declarative_effects();
    assert_eq!(r.effective_dp(host), Some(6000), "4000 base + 2000 on own turn");

    r.set_first_player(1);
    r.game.tick_declarative_effects();
    assert_eq!(r.effective_dp(host), Some(4000), "no bonus on opponent turn");
}
