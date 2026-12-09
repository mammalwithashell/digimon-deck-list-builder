//! BT22-063 Alphamon — Digimon, Lv.6, Black/Yellow, DP 12000, Cost 12.
//! Traits: Holy Warrior, X Antibody, Royal Knight, CS.
//! Evo: Black/Yellow Lv.5 / 4; Lv.5 w/[CS] trait: 3;
//!      While you have 3 or fewer security cards, [Kyoko Kuremi]: 5.
//!
//! Printed text (official Bandai DB bundle data/card_bundles/BT22-063.md):
//!   <Reboot> <Blocker>
//!   [On Play] [When Digivolving] [When Attacking] 1 of your opponent's Digimon
//!   gets -5000 DP for the turn.
//!   [All Turns] [Once Per Turn] When this Digimon suspends, if [Kyoko Kuremi]
//!   is in this Digimon's digivolution cards or if this Digimon's stack has 2
//!   or more same-level cards, it gets +3000 DP until your opponent's turn
//!   ends. Then, this Digimon unsuspends.

#![allow(dead_code, unused_imports, unused_variables, unused_mut)]

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword, PlaySource};

const ID: &str = "BT22-063";

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 6;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Black, CardColor::Yellow];
    c.play_cost = 5;
    c.traits = vec!["CS".to_string()];
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT22-063 YAML loads")
        .add_card(tamer("KYOKO", "Kyoko Kuremi"))
        .add_card(digimon("CS-LV5", "CsFive", CardColor::Red, 5, 7000, &["CS"]))
        .add_card(digimon("SRC-LV6", "SrcSix", CardColor::Black, 6, 11000, &[]))
        .add_card(digimon("OPP-DIGI", "OppDigi", CardColor::Red, 5, 9000, &[]))
        .add_card(digimon("FILL", "Filler", CardColor::Black, 3, 2000, &[]))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
}

#[test]
fn bt22_063_digivolves_from_kyoko_only_at_3_or_fewer_security() {
    // At 3 security: legal over Kyoko Kuremi at cost 5.
    let mut r = base().hand(0, &[ID]).security(0, &["FILL"; 3]).start();
    let kyoko = r.place_on_field(0, "KYOKO", Some(0));
    let mask = build_action_mask(&r.game, 0);
    assert_eq!(mask[encode_digivolve(0, kyoko.index as u16) as usize], 1.0);
    let mem_before = r.memory();
    assert!(r
        .game
        .digivolve_from_hand(0, 0, kyoko.index as usize, PlaySource::ByDigivolve));
    assert_eq!(mem_before - r.memory(), 5);

    // At 4 security: NOT legal over Kyoko Kuremi.
    let mut r = base().hand(0, &[ID]).security(0, &["FILL"; 4]).start();
    let kyoko = r.place_on_field(0, "KYOKO", Some(0));
    let mask = build_action_mask(&r.game, 0);
    assert_eq!(
        mask[encode_digivolve(0, kyoko.index as u16) as usize],
        0.0,
        "4 security must block Kyoko Kuremi alt-digivolve"
    );
}

#[test]
fn bt22_063_has_reboot_blocker_and_minus_5000_dp_on_play() {
    let mut r = base().start();
    let opp = r.place_on_field(1, "OPP-DIGI", Some(0));
    let alpha = r.place_on_field(0, ID, Some(0));
    r.fire_on_play(0, alpha.index as usize);
    r.auto_resolve().unwrap();

    assert!(r.game.has_keyword(alpha, Keyword::Reboot));
    assert!(r.game.has_keyword(alpha, Keyword::Blocker));
    assert_eq!(r.effective_dp(opp), Some(4000), "9000 - 5000 = 4000 DP");
}

#[test]
fn bt22_063_on_suspend_unsuspends_and_gains_3000_dp_only_when_kyoko_or_same_level_present() {
    // With Kyoko Kuremi under it -> +3000 DP AND unsuspends; OPT blocks 2nd suspend.
    let mut r = base().start();
    let alpha = r.place_stack(0, &["KYOKO", ID]);
    r.game.suspend(alpha);
    r.auto_resolve().unwrap();
    assert!(!r.game.players[0].battle_area[alpha.index as usize].is_suspended);
    assert_eq!(r.effective_dp(alpha), Some(15000), "12000 + 3000 = 15000 DP");

    r.game.suspend(alpha);
    r.auto_resolve().unwrap();
    assert!(
        r.game.players[0].battle_area[alpha.index as usize].is_suspended,
        "OPT blocks second unsuspend in the same turn"
    );

    // Without Kyoko Kuremi and without 2+ same-level cards -> still unsuspends, no +3000 DP.
    let mut r = base().start();
    let alpha = r.place_on_field(0, ID, Some(0));
    r.game.suspend(alpha);
    r.auto_resolve().unwrap();
    assert!(!r.game.players[0].battle_area[alpha.index as usize].is_suspended);
    assert_eq!(r.effective_dp(alpha), Some(12000), "no +3000 DP without condition");
}
