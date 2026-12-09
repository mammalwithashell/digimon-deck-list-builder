//! EX12-028 Gusokumon — Digimon, Lv.5, Blue/Black, DP 8000, Cost 8.
//! Traits: Crustacean, DS. Form: Ultimate. Attribute: Vaccine.
//!
//! Printed text (code/digimon-engine/cards/ex12/EX12-028.json):
//!   [Digivolve] Lv.4 w/[DS] trait: Cost 3.
//!   [DNA Digivolve] Blue/Purple Lv.4 + Black/Yellow Lv.4: Cost 0.
//!   ＜Blocker＞
//!   ＜Decode ([Lv.4 or lower w/[DS] trait])＞
//!   [All Turns] [Once Per Turn] When a Digimon attacks, by placing 1 [DS] trait
//!     Digimon card from your hand as this Digimon's bottom digivolution card,
//!     ＜De-Digivolve 1＞ 1 of your opponent's Digimon. After, if you have 0 or
//!     less memory, gain 1 memory.
//!   Inherited: [Opponent's Turn] [Once Per Turn] When one of your opponent's
//!     Digimon attacks, you may change the attack target to 1 of your [DS] trait
//!     Digimon.

#![allow(dead_code, unused_imports)]

use super::support::{
    bottom_source_id, digimon, field_contains, plain_digimon, select_first_non_pass, top_card_id,
    DebugRunner,
};
use digimon_engine::action::space::{encode_attack, REPLACEMENT_ACCEPT};
use digimon_engine::enums::{CardColor, Keyword};
use digimon_engine::selection::{AttackTarget, SelectionKind};

const CARD_ID: &str = "EX12-028";

#[test]
fn ex12_028_has_blocker_and_decode_plays_lv4_or_lower_ds_source() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX12-028 compiles")
        .add_card(digimon("DS-LV4", CardColor::Blue, 4, 5, 5000, &["DS"]))
        .add_card(plain_digimon("FILLER", CardColor::Blue, 3, 2000))
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
        .memory(3)
        .start();

    let g = r.place_stack(0, &["DS-LV4", CARD_ID]);
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(g, Keyword::Blocker));

    r.game.return_to_hand(g);
    assert_eq!(r.pending_kind(), Some(SelectionKind::Replacement));
    r.execute_action(0, REPLACEMENT_ACCEPT).unwrap();
    let _ = r.auto_resolve();

    assert!(field_contains(&r, 0, "DS-LV4"));
}

#[test]
fn ex12_028_all_turns_on_attack_places_ds_under_dedigivolves_and_gains_memory_at_0_or_less() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX12-028 compiles")
        .add_card(digimon("DS-HAND", CardColor::Blue, 3, 3, 2000, &["DS"]))
        .add_card(plain_digimon("OPP-LV4", CardColor::Red, 4, 5000))
        .add_card(plain_digimon("OPP-LV5", CardColor::Red, 5, 8000))
        .add_card(plain_digimon("FILLER", CardColor::Blue, 3, 2000))
        .hand(0, &["DS-HAND"])
        .security(1, &["FILLER"])
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
        .memory(0)
        .start();

    let g = r.place_on_field(0, CARD_ID, Some(0));
    let opp = r.place_stack(1, &["OPP-LV4", "OPP-LV5"]);

    r.attack_player(g, 1, false);
    // Optional hand pick to place DS-HAND under Gusokumon
    r.choose_prompt_card("DS-HAND", None).unwrap();
    // Mandatory De-Digivolve 1 on opponent Digimon
    r.execute_action(0, encode_attack(0, opp.index as u16))
        .unwrap();
    let _ = r.auto_resolve();

    assert_eq!(bottom_source_id(&r, 0, g.index as usize), "DS-HAND");
    assert_eq!(top_card_id(&r, 1, opp.index as usize), "OPP-LV4");
    assert_eq!(r.memory(), 1, "memory <= 0 gained +1 memory");
}

#[test]
fn ex12_028_inherited_opponent_attack_redirects_to_own_ds_digimon() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX12-028 compiles")
        .add_card(digimon("HOST-LV6", CardColor::Blue, 6, 12, 12000, &["DS"]))
        .add_card(digimon("DS-ALLY", CardColor::Blue, 4, 5, 5000, &["DS"]))
        .add_card(plain_digimon("PLAIN-ALLY", CardColor::Red, 4, 5000))
        .add_card(plain_digimon("OPP-ATK", CardColor::Red, 5, 8000))
        .add_card(plain_digimon("FILLER", CardColor::Blue, 3, 2000))
        .security(0, &["FILLER"])
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
        .memory(5)
        .start();
    r.set_first_player(1);

    r.place_stack(0, &[CARD_ID, "HOST-LV6"]);
    let ds_ally = r.place_on_field(0, "DS-ALLY", Some(0));
    let plain_ally = r.place_on_field(0, "PLAIN-ALLY", Some(0));
    let opp = r.place_on_field(1, "OPP-ATK", Some(0));

    r.attack_player(opp, 0, false);
    r.accept_optional_trigger().expect("accept redirect trigger");
    let view = r.pending_selection_view().expect("DS redirect target pick");
    assert!(view
        .valid_action_ids
        .contains(&encode_attack(0, ds_ally.index as u16)));
    assert!(
        !view
            .valid_action_ids
            .contains(&encode_attack(0, plain_ally.index as u16)),
        "non-[DS] Digimon excluded"
    );
    r.execute_action(0, encode_attack(0, ds_ally.index as u16))
        .unwrap();
    let _ = r.auto_resolve();
    assert_eq!(r.security_count(0), 1, "redirected attack never checked P0 security");
    assert!(
        !r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "DS-ALLY"),
        "5000 DP DS-ALLY was deleted in battle with 8000 DP OPP-ATK"
    );
}
