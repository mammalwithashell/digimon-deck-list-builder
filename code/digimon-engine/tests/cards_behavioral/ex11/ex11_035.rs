//! EX11-035 Zephagamon — Digimon, Lv.6, Green, DP 12000, Cost 11
//! (Magic Knight, Vortex Warriors, LIBERATOR, Bird Dragon).
//!
//! Printed:
//! - Standard digivolve: Green Lv.5 / Cost 3.
//! - <Piercing> <Vortex> <Blocker>
//! - [When Digivolving] You may unsuspend 1 Digimon. Then, you may suspend 1
//!   Digimon.
//! - [All Turns] [Once Per Turn] When any of your Digimon suspend, you may play
//!   1 3000 DP or lower green Digimon card with [Avian] or [Bird] in any of its
//!   traits from your hand without paying the cost. For each suspended Digimon,
//!   add 2000 to this effect's DP maximum.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword, PlaySource};
use digimon_engine::selection::SelectionKind;

const ID: &str = "EX11-035";

fn digimon(id: &str, level: u8, dp: i32, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn ex11_035_keywords_and_when_digivolving_unsuspend_then_suspend() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-035 YAML loads")
        .add_card(digimon("BASE5", 5, 8000, CardColor::Green, &["Bird Dragon"]))
        .add_card(digimon("OPP", 4, 4000, CardColor::Green, &["Beast"]))
        .add_card(digimon("F", 3, 2000, CardColor::Green, &["Beast"]))
        .hand(0, &[ID])
        .deck(0, &["F"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;

    let base = r.place_on_field(0, "BASE5", Some(0));
    r.game.players[0].battle_area[base.index as usize].is_suspended = true;
    let opp = r.place_on_field(1, "OPP", Some(0));
    r.game.enter_main_phase();

    assert!(r.game.digivolve_from_hand(0, 0, base.index as usize, PlaySource::ByHand));

    // Step 1: unsuspend self.
    let v1 = r.pending_selection_view().expect("unsuspend prompt");
    assert!(v1.is_optional);
    let pick_self = *v1.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick_self).unwrap();
    assert!(!r.game.players[0].battle_area[base.index as usize].is_suspended);

    // Step 2: suspend opponent Digimon.
    let v2 = r.pending_selection_view().expect("suspend prompt");
    assert!(v2.is_optional);
    let pick_opp = *v2
        .valid_action_ids
        .iter()
        .filter(|&&a| a != PASS)
        .max()
        .unwrap();
    r.execute_action(0, pick_opp).unwrap();
    assert!(r.game.players[1].battle_area[opp.index as usize].is_suspended);

    // Keywords check.
    assert!(r.game.has_keyword(base, Keyword::Piercing));
    assert!(r.game.has_keyword(base, Keyword::Vortex));
    assert!(r.game.has_keyword(base, Keyword::Blocker));
}

#[test]
fn ex11_035_all_turns_on_own_suspend_plays_green_bird_scaling_dp_by_2000() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-035 YAML loads")
        .add_card(digimon("ALLY", 4, 4000, CardColor::Green, &["Beast"]))
        .add_card(digimon("BIRD5K", 4, 5000, CardColor::Green, &["Giant Bird"]))
        .add_card(digimon("BIRD8K", 5, 8000, CardColor::Green, &["Giant Bird"]))
        .add_card(digimon("F", 3, 2000, CardColor::Green, &["Beast"]))
        .hand(0, &["BIRD5K", "BIRD8K"])
        .deck(0, &["F"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;

    let _zeph = r.place_on_field(0, ID, Some(0));
    let ally = r.place_on_field(0, "ALLY", Some(0));

    // Suspending ally -> 1 suspended Digimon -> cap = 3000 + 2000 = 5000 DP.
    r.game.suspend_with_cause(ally, true);
    if matches!(
        r.pending_kind(),
        Some(SelectionKind::Replacement | SelectionKind::TriggerOrder)
    ) {
        r.accept_optional_trigger().expect("accept EX11-035 trigger");
    }
    let view = r.pending_selection_view().expect("hand play prompt");
    assert_eq!(view.kind, SelectionKind::Hand);
    let picks: Vec<u16> = view
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&a| a != PASS)
        .collect();
    assert_eq!(picks.len(), 1, "only BIRD5K (5000 <= 5000) qualifies; BIRD8K excluded");
    r.execute_action(0, picks[0]).unwrap();
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "BIRD5K"));
}
