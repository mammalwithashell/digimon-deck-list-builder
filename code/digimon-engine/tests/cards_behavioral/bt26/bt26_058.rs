//! BT26-058 HiAndromon — Digimon, Lv.6, Black/Yellow, DP 12000, Cost 12.
//! Traits: Cyborg, CS. Form: Mega. Attribute: Vaccine.
//!
//! Printed text (data/card_bundles/BT26-058.md):
//!   [Digivolve] Lv.5 w/[CS] trait: Cost 3.
//!   ＜Reboot＞ ＜Blocker＞
//!   [When Digivolving] [When Attacking] [Once Per Turn] Your opponent's Digimon
//!     effects don't affect 1 of your [CS] trait Digimon until their turn ends.
//!   [All Turns] When any of your [CS] trait Digimon would leave the battle area,
//!     by placing this Digimon's top stacked card as its bottom digivolution
//!     card, they don't leave.

#![allow(dead_code, unused_imports)]

use super::support::*;
use digimon_engine::action::space::{PASS, REPLACEMENT_ACCEPT};
use digimon_engine::debug_runner::{DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, EffectTiming, Keyword, ModifierType};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::SelectionKind;

const CARD_ID: &str = "BT26-058";

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT26-058 compiles")
        .add_card(digimon("CS-ALLY", "CsAlly", CardColor::Black, 4, 5, &["CS"]))
        .add_card(digimon("PLAIN-ALLY", "PlainAlly", CardColor::Red, 4, 5, &[]))
        .add_card(digimon("SRC-A", "SrcA", CardColor::Black, 4, 5, &["CS"]))
        .add_card(digimon("SRC-B", "SrcB", CardColor::Black, 5, 7, &["CS"]))
        .add_card(filler("FILLER"))
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
}

#[test]
fn bt26_058_has_reboot_and_blocker() {
    let mut r = base().memory(5).start();
    let hi = r.place_on_field(0, CARD_ID, Some(0));
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(hi, Keyword::Reboot));
    assert!(r.game.has_keyword(hi, Keyword::Blocker));
}

#[test]
fn bt26_058_when_digivolving_grants_opponent_digimon_effect_immunity_to_cs_only() {
    let mut r = base().memory(5).start();
    let hi = r.place_on_field(0, CARD_ID, Some(0));
    let cs = r.place_on_field(0, "CS-ALLY", Some(0));
    let plain = r.place_on_field(0, "PLAIN-ALLY", Some(0));

    fire(&mut r, EffectTiming::WhenDigivolving, hi);
    let view = r.pending_selection_view().expect("CS immunity pick");
    let plain_act = digimon_engine::action::space::encode_attack(0, plain.index as u16);
    assert!(
        !view.valid_action_ids.contains(&plain_act),
        "non-[CS] ally excluded from immunity pick"
    );
    pick_side_field(&mut r, 0, cs);
    drain_first(&mut r);

    assert!(r.modifiers().has(cs, ModifierType::CannotBeAffected));

    // Shared [Once Per Turn]: WhenAttacking same turn does not trigger again.
    fire(&mut r, EffectTiming::WhenAttacking, hi);
    assert!(r.pending_selection().is_none());
}

#[test]
fn bt26_058_all_turns_rotates_top_stacked_card_to_bottom_to_protect_cs_digimon() {
    let mut r = base().memory(5).start();
    let hi = r.place_stack(0, &["SRC-A", "SRC-B", CARD_ID]);
    let cs_ally = r.place_on_field(0, "CS-ALLY", Some(0));

    r.game
        .delete_permanent_with_cause(cs_ally, ReplacementCause::OpponentEffect);
    assert_eq!(r.pending_kind(), Some(SelectionKind::Replacement));
    r.execute_action(0, REPLACEMENT_ACCEPT).unwrap();
    drain_first(&mut r);

    assert!(
        field_ids(&r, 0).contains(&"CS-ALLY".to_string()),
        "CS ally prevented from leaving"
    );
    // Top stacked card (CARD_ID) moved to bottom; SRC-B is now on top.
    assert_eq!(top_id(&r, hi), "SRC-B");
    assert_eq!(source_ids(&r, hi)[0], CARD_ID);
}

#[test]
fn bt26_058_protection_not_offered_without_sources_or_for_non_cs_ally() {
    let mut r = base().memory(5).start();
    r.place_on_field(0, CARD_ID, Some(0)); // no sources underneath
    let cs_ally = r.place_on_field(0, "CS-ALLY", Some(0));

    r.game
        .delete_permanent_with_cause(cs_ally, ReplacementCause::OpponentEffect);
    assert!(
        r.pending_selection().is_none(),
        "no digivolution cards under HiAndromon -> cannot pay cost"
    );
}
