//! BT26-027 Petermon — Digimon, Lv.4, Yellow/Green, DP 5000, Cost 4.
//! Traits: Fairy, WG. Form: Champion. Attribute: Data.
//!
//! Printed text (data/card_bundles/BT26-027.md):
//!   [Digivolve] Lv.3 w/[WG] trait: Cost 2.
//!   [Start of Opponent's Main Phase] [On Play] By suspending 1 of your Digimon
//!     with the [Vegetation], [Fairy] or [WG] trait, give 1 of your opponent's
//!     Digimon ＜Security A. -2＞ until their turn ends.
//!   Inherited: ＜Barrier＞

#![allow(dead_code, unused_imports)]

use super::support::*;
use digimon_engine::debug_runner::{DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, EffectTiming, Keyword, ModifierType};

const CARD_ID: &str = "BT26-027";

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT26-027 compiles")
        .add_card(digimon("VEG-MON", "VegMon", CardColor::Green, 3, 3, &["Vegetation"]))
        .add_card(digimon("PLAIN-OWN", "PlainOwn", CardColor::Red, 3, 3, &[]))
        .add_card(digimon("HOST-LV5", "HostLv5", CardColor::Green, 5, 7, &["WG"]))
        .add_card(digimon("OPP-MON", "OppMon", CardColor::Red, 5, 7, &[]))
        .add_card(filler("FILLER"))
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
}

#[test]
fn bt26_027_on_play_suspends_wg_or_vegetation_to_give_sec_minus_2() {
    let mut r = base().memory(5).start();
    let peter = r.place_on_field(0, CARD_ID, Some(0));
    let veg = r.place_on_field(0, "VEG-MON", Some(0));
    let plain = r.place_on_field(0, "PLAIN-OWN", Some(0));
    let opp = r.place_on_field(1, "OPP-MON", Some(0));

    r.fire_on_play(0, peter.index as usize);
    let view = r.pending_selection_view().expect("suspend cost pick");
    assert!(view.is_optional);
    let plain_act = digimon_engine::action::space::encode_attack(0, plain.index as u16);
    assert!(
        !view.valid_action_ids.contains(&plain_act),
        "non-[Vegetation]/[Fairy]/[WG] Digimon excluded"
    );

    pick_side_field(&mut r, 0, veg);
    pick_side_field(&mut r, 0, opp);
    drain_first(&mut r);

    assert!(r.game.players[0].battle_area[veg.index as usize].is_suspended);
    assert_eq!(
        r.modifiers().sum(opp, ModifierType::SecurityAttackChange),
        -2
    );
}

#[test]
fn bt26_027_declining_suspend_skips_sec_minus_2() {
    let mut r = base().memory(5).start();
    let peter = r.place_on_field(0, CARD_ID, Some(0));
    let opp = r.place_on_field(1, "OPP-MON", Some(0));

    r.fire_on_play(0, peter.index as usize);
    pass(&mut r, 0);
    assert_eq!(
        r.modifiers().sum(opp, ModifierType::SecurityAttackChange),
        0
    );
}

#[test]
fn bt26_027_inherited_grants_barrier() {
    let mut r = base().memory(5).start();
    let host = r.place_stack(0, &[CARD_ID, "HOST-LV5"]);
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(host, Keyword::Barrier));
}
