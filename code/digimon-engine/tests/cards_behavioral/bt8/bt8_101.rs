//! BT8-101 Plasma Shot — Option, Yellow, Cost 4.
//!
//! Printed text (official Bandai DB):
//!   While you have a Digimon with [Armor Form] in its traits in play, you may
//!     use this card without meeting its color requirements.
//!   [Main] 1 of your opponent's Digimon gets -4000 DP for the turn, and all of
//!     your opponent's Digimon get -1000 DP for the turn for each card with
//!     [Armor Form] in its traits in your trash.
//!   [Security] Activate this card's [Main] effect.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};
use digimon_engine::selection::OptionPlayResult;

const ID: &str = "BT8-101";

fn make_mon(id: &str, color: CardColor, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(4);
    c.dp = Some(dp);
    c.colors = vec![color];
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn bt8_101_ignores_color_requirement_with_armor_form_digimon_and_applies_single_plus_mass_dp_minus() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT8-101 YAML loads")
        .add_card(make_mon("BLUE-ARMOR", CardColor::Blue, 5000, &["Armor Form"]))
        .add_card(make_mon("ARMOR-TRASH", CardColor::Red, 5000, &["Armor Form"]))
        .add_card(make_mon("OPP-A", CardColor::Red, 9000, &[]))
        .add_card(make_mon("OPP-B", CardColor::Red, 6000, &[]))
        .add_card(make_mon("OPP-LATE", CardColor::Red, 5000, &[]))
        .hand(0, &[ID])
        .deck(0, &["OPP-A"; 6])
        .deck(1, &["OPP-A"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    // Blue (non-Yellow!) Armor Form Digimon satisfies the color-bypass use_requirement.
    r.place_on_field(0, "BLUE-ARMOR", Some(0));
    r.inject_trash(0, "ARMOR-TRASH");
    r.inject_trash(0, "ARMOR-TRASH");
    let opp_a = r.place_on_field(1, "OPP-A", Some(0));
    let opp_b = r.place_on_field(1, "OPP-B", Some(0));

    let res = r.game.play_option_from_hand(0, 0);
    assert!(
        !matches!(res, OptionPlayResult::Invalid),
        "Armor Form Digimon must bypass Yellow color requirement"
    );

    let view = r
        .pending_selection_view()
        .expect("must prompt to pick 1 opponent Digimon for -4000 DP");
    let pick_a = *view.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick_a).expect("pick OPP-A");
    r.game.tick_declarative_effects();

    // OPP-A: 9000 - 4000 - 2000 = 3000; OPP-B: 6000 - 2000 = 4000.
    assert_eq!(r.effective_dp(opp_a), Some(3000));
    assert_eq!(r.effective_dp(opp_b), Some(4000));

    // Continuous mass debuff also applies to Digimon entering later in the turn.
    let opp_late = r.place_on_field(1, "OPP-LATE", Some(1));
    r.game.tick_declarative_effects();
    assert_eq!(r.effective_dp(opp_late), Some(3000));

    // Expires at end of turn.
    r.end_turn();
    r.game.tick_declarative_effects();
    assert_eq!(r.effective_dp(opp_a), Some(9000));
    assert_eq!(r.effective_dp(opp_b), Some(6000));
    assert_eq!(r.effective_dp(opp_late), Some(5000));
}

#[test]
fn bt8_101_cannot_be_used_without_yellow_or_armor_form() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT8-101 YAML loads")
        .add_card(make_mon("BLUE-PLAIN", CardColor::Blue, 5000, &["Dragon"]))
        .hand(0, &[ID])
        .deck(0, &["BLUE-PLAIN"; 6])
        .deck(1, &["BLUE-PLAIN"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    r.place_on_field(0, "BLUE-PLAIN", Some(0));
    let res = r.game.play_option_from_hand(0, 0);
    assert!(
        matches!(res, OptionPlayResult::Invalid),
        "must reject when neither Yellow nor Armor Form is in play"
    );
}
