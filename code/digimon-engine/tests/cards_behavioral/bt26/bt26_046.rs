//! BT26-046 Gryphonmon — Digimon, Lv.6, Green/Blue, DP 11000, Cost 11.
//! Traits: Mythical Beast, Iliad, TS, Avian (Rule-granted). Form: Mega. Attribute: Data.
//!
//! Printed text (data/card_bundles/BT26-046.md):
//!   [Digivolve] Lv.5 w/[TS] trait: Cost 3.
//!   When this card would be played, if there are 2 or more suspended Digimon,
//!     reduce the cost by 4.
//!   ＜Piercing＞ ＜Vortex＞
//!   [On Play] [When Digivolving] Suspend 1 of your opponent's Digimon or Tamers.
//!     1 of their Digimon or Tamers can't unsuspend until their turn ends. Then,
//!     1 of your Digimon can't be deleted in battle until their turn ends.
//!   (Rule) Trait: Has [Avian] Type.

#![allow(dead_code, unused_imports)]

use super::support::*;
use digimon_engine::debug_runner::{DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, Keyword, ModifierType};

const CARD_ID: &str = "BT26-046";

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT26-046 compiles")
        .add_card(digimon("OWN-A", "OwnA", CardColor::Green, 4, 4, &[]))
        .add_card(digimon("OPP-A", "OppA", CardColor::Red, 4, 4, &[]))
        .add_card(tamer("OPP-T", "OppT", CardColor::Red, &[]))
        .add_card(filler("FILLER"))
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
}

#[test]
fn bt26_046_has_avian_rule_trait_piercing_and_vortex() {
    let mut r = base().memory(5).start();
    let compiled = r.compiled_card(CARD_ID).unwrap();
    assert!(compiled.traits.iter().any(|t| t == "Avian"));
    let g = r.place_on_field(0, CARD_ID, Some(0));
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(g, Keyword::Piercing));
    assert!(r.game.has_keyword(g, Keyword::Vortex));
}

#[test]
fn bt26_046_reduces_play_cost_by_4_with_2_or_more_suspended_digimon() {
    let mut r = base().hand(0, &[CARD_ID]).memory(10).start();
    let a = r.place_on_field(0, "OWN-A", Some(0));
    let b = r.place_on_field(1, "OPP-A", Some(0));
    r.game.players[0].battle_area[a.index as usize].is_suspended = true;
    r.game.players[1].battle_area[b.index as usize].is_suspended = true;
    r.game.enter_main_phase();

    r.play(0, 0);
    drain_first(&mut r);
    assert_eq!(r.memory(), 10 - (11 - 4), "play cost reduced by 4 (11 -> 7)");
}

#[test]
fn bt26_046_no_cost_reduction_with_only_1_suspended_digimon() {
    let mut r = base().hand(0, &[CARD_ID]).memory(12).start();
    let a = r.place_on_field(0, "OWN-A", Some(0));
    r.game.players[0].battle_area[a.index as usize].is_suspended = true;
    r.game.enter_main_phase();

    r.play(0, 0);
    drain_first(&mut r);
    assert_eq!(r.memory(), 12 - 11, "full cost 11 paid with only 1 suspended Digimon");
}

#[test]
fn bt26_046_on_play_suspends_locks_unsuspend_and_grants_battle_protection() {
    let mut r = base().memory(5).start();
    let g = r.place_on_field(0, CARD_ID, Some(0));
    let opp_d = r.place_on_field(1, "OPP-A", Some(0));
    let opp_t = r.place_on_field(1, "OPP-T", Some(0));

    r.fire_on_play(0, g.index as usize);
    // 1. Suspend OPP-A
    pick_side_field(&mut r, 0, opp_d);
    // 2. Lock OPP-T from unsuspending
    pick_side_field(&mut r, 0, opp_t);
    // 3. Protect Gryphonmon from battle deletion
    pick_side_field(&mut r, 0, g);
    drain_first(&mut r);

    assert!(r.game.players[1].battle_area[opp_d.index as usize].is_suspended);
    assert!(r.modifiers().has(opp_t, ModifierType::CannotUnsuspend));
    assert!(r.modifiers().has(g, ModifierType::CannotBeDestroyedByBattle));
}
