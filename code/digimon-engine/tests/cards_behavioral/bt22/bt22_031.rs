//! BT22-031 GoldNumemon — Digimon, Lv.4, Yellow/Black, DP 2000, Cost 5.
//! Traits: Mutant, CS.
//! Evo: Yellow/Black Lv.3 / 3; Lv.4 w/[Numemon] in name or Lv.3 w/[CS] trait: 2.
//!
//! Printed text (official Bandai DB bundle data/card_bundles/BT22-031.md):
//!   [On Play] [When Digivolving] Give 1 of your opponent's Digimon
//!   <Security A. -2> until their turn ends. Then, if this Digimon's stack has
//!   2 or more same-level cards, this Digimon may digivolve into
//!   [PlatinumNumemon] in the hand for a digivolution cost of 4, ignoring
//!   digivolution requirements.
//!   Inherited Effect: [Your Turn] [Once Per Turn] When this Digimon would
//!   digivolve into a Digimon card with the [CS] trait, reduce the digivolution
//!   cost by 1.

#![allow(dead_code, unused_imports, unused_variables, unused_mut)]

use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword, PlaySource};

const ID: &str = "BT22-031";

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn cs_lv5(id: &str) -> CardData {
    let mut c = digimon(id, id, CardColor::Yellow, 5, 7000, &["CS"]);
    c.evo_costs = vec![EvoCost {
        card_color: CardColor::Yellow as u8,
        level: 4,
        memory_cost: 3,
    }];
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT22-031 YAML loads")
        .add_card(digimon("NUMEMON-4", "Numemon", CardColor::Black, 4, 4000, &["Mollusk"]))
        .add_card(digimon("CS-LV3", "CsThree", CardColor::Red, 3, 2000, &["CS"]))
        .add_card(digimon("PLAT-NUME", "PlatinumNumemon", CardColor::Black, 6, 10000, &["Mutant"]))
        .add_card(cs_lv5("CS-LV5"))
        .add_card(digimon("HOST-LV4", "HostFour", CardColor::Yellow, 4, 5000, &["CS"]))
        .add_card(digimon("OPP-DIGI", "OppDigi", CardColor::Red, 4, 5000, &[]))
        .add_card(digimon("FILL", "Filler", CardColor::Yellow, 3, 2000, &[]))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
}

#[test]
fn bt22_031_when_digivolving_over_lv4_numemon_gives_sec_minus_2_and_may_digivolve_into_platinum() {
    let mut r = base().hand(0, &[ID, "PLAT-NUME"]).start();
    r.set_first_player(0);
    let base_perm = r.place_on_field(0, "NUMEMON-4", Some(0));
    let opp = r.place_on_field(1, "OPP-DIGI", Some(0));

    // Alt-digivolve onto Lv.4 Numemon for cost 2 -> stack has two Lv.4 cards!
    assert!(r
        .game
        .digivolve_from_hand(0, 0, base_perm.index as usize, PlaySource::ByDigivolve));
    let mem_after_evo = r.memory();
    assert_eq!(mem_after_evo, 8, "alt digivolve over Lv.4 Numemon costs 2");

    // Pick opp Digimon for <Security A. -2>, then optional hand pick PlatinumNumemon.
    r.auto_resolve().unwrap();
    assert!(r.modifiers().has_keyword(opp, Keyword::SecurityAttackMinus(2)));
    assert_eq!(
        r.game.players[0].battle_area[base_perm.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "PLAT-NUME",
        "2 same-level cards in stack unlocks digivolving into PlatinumNumemon"
    );
    assert_eq!(mem_after_evo - r.memory(), 4, "digivolve into PlatinumNumemon costs 4");
}

#[test]
fn bt22_031_on_play_without_same_level_pair_gives_sec_minus_2_only() {
    let mut r = base().hand(0, &[ID, "PLAT-NUME"]).start();
    let opp = r.place_on_field(1, "OPP-DIGI", Some(0));
    r.play(0, 0).expect("play GoldNumemon");
    r.auto_resolve().unwrap();

    assert!(r.modifiers().has_keyword(opp, Keyword::SecurityAttackMinus(2)));
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        ID,
        "without 2 same-level cards, PlatinumNumemon digivolve must not trigger"
    );
}

#[test]
fn bt22_031_inherited_reduces_digivolution_cost_into_cs_by_1_your_turn() {
    let mut r = base().hand(0, &["CS-LV5"]).start();
    r.set_first_player(0);
    let host = r.place_stack(0, &[ID, "HOST-LV4"]);
    let mem_before = r.memory();

    assert!(r
        .game
        .digivolve_from_hand(0, 0, host.index as usize, PlaySource::ByDigivolve));
    r.auto_resolve().unwrap();
    assert_eq!(
        mem_before - r.memory(),
        2,
        "printed cost 3 reduced by 1 via BT22-031 inherited"
    );
}
