//! BT22-051 Okuwamon — Digimon, Lv.5, Green, DP 7000, Cost 8.
//! Traits: Insectoid, CS.
//! Evo: Green Lv.4 / 3; [Digivolve] Lv.4 w/[CS] trait: Cost 3.
//!
//! Printed text (official Bandai DB bundle data/card_bundles/BT22-051.md):
//!   <Fortitude>
//!   [On Play] [When Digivolving] Suspend 1 of your opponent's Digimon. Then,
//!   if this Digimon's stack has 2 or more same-level cards, return 1 of your
//!   opponent's suspended Digimon with the lowest DP to the hand.
//!   Inherited Effect: [All Turns] [Once Per Turn] When this Digimon deletes
//!   your opponent's Digimon in battle, trash their top security card.

#![allow(dead_code, unused_imports, unused_variables, unused_mut)]

use digimon_engine::action::space::ATTACK_START;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword, PlaySource};

const ID: &str = "BT22-051";

fn digimon(id: &str, color: CardColor, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT22-051 YAML loads")
        .add_card(digimon("CS-LV4", CardColor::Red, 4, 5000, &["CS"]))
        .add_card(digimon("SRC-LV5", CardColor::Green, 5, 7000, &[]))
        .add_card(digimon("BIG-TOP", CardColor::Green, 6, 11000, &["CS"]))
        .add_card(digimon("OPP-UNSUSP-1K", CardColor::Red, 3, 1000, &[]))
        .add_card(digimon("OPP-SUSP-4K", CardColor::Red, 4, 4000, &[]))
        .add_card(digimon("OPP-SUSP-8K", CardColor::Red, 5, 8000, &[]))
        .add_card(digimon("FILL", CardColor::Green, 3, 2000, &[]))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .security(1, &["FILL"; 3])
        .memory(10)
}

#[test]
fn bt22_051_has_fortitude_and_bounces_lowest_dp_among_suspended_opponent_digimon() {
    let mut r = base().hand(0, &[ID]).start();
    r.set_first_player(0);
    let base_perm = r.place_on_field(0, "CS-LV4", Some(0));
    r.push_source(base_perm, "SRC-LV5");

    // Unsuspended 1000 DP, suspended 4000 DP, and suspended 8000 DP.
    let _unsusp = r.place_on_field(1, "OPP-UNSUSP-1K", Some(0));
    let susp_4k = r.place_on_field(1, "OPP-SUSP-4K", Some(0));
    let susp_8k = r.place_on_field(1, "OPP-SUSP-8K", Some(0));
    r.game.suspend(susp_4k);
    r.game.suspend(susp_8k);

    assert!(r
        .game
        .digivolve_from_hand(0, 0, base_perm.index as usize, PlaySource::ByDigivolve));
    assert!(r.game.has_keyword(base_perm, Keyword::Fortitude));

    // Step 1: suspend OPP-SUSP-8K (already suspended), leaving OPP-UNSUSP-1K unsuspended.
    r.execute_action(0, ATTACK_START + susp_8k.index as u16)
        .expect("pick susp_8k for suspend step");

    // Step 2: bounce lowest-DP SUSPENDED opponent Digimon -> only OPP-SUSP-4K (4000 < 8000; 1000 is unsuspended).
    let v = r.pending_selection_view().expect("bounce pick");
    assert_eq!(
        v.valid_action_ids,
        vec![ATTACK_START + susp_4k.index as u16],
        "only the lowest-DP SUSPENDED Digimon (4000 DP) may be bounced"
    );
    r.execute_action(0, v.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    assert!(r.game.players[1]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "OPP-SUSP-4K"));
}

#[test]
fn bt22_051_inherited_trashes_opponent_top_security_on_battle_deletion() {
    let mut r = base().start();
    r.game.turn_count = 1;
    let attacker = r.place_stack(0, &[ID, "BIG-TOP"]);
    let opp = r.place_on_field(1, "OPP-SUSP-4K", Some(0));
    r.game.suspend(opp);
    let sec_before = r.security_count(1);

    r.attack_digimon(attacker, opp, false);
    r.auto_resolve().unwrap();
    assert_eq!(r.security_count(1), sec_before - 1);
}
