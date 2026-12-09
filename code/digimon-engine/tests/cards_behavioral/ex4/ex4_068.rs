//! EX4-068 Heaven's Judgement — Option, Yellow, Cost 7.
//!
//! Printed text (official Bandai DB — data/card_bundles/EX4-068.md):
//!   While you have a green Digimon or Tamer in play, you may use this card
//!   without meeting its color requirements.
//!   [Main] Activate the effect below. For each color your Digimon have,
//!   activate it again.
//!   ・1 of your opponent's Digimon gets -6000 DP for the turn.
//!   [Security] 1 of your opponent's Digimon gets -12000 DP for the turn.

use digimon_engine::action::mask::build_action_mask;
use digimon_engine::action::space::PLAY_HAND_START;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::{OptionPlayResult, TriggerSource};

fn digimon(id: &str, colors: &[CardColor], dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = colors.to_vec();
    c.level = Some(6);
    c.play_cost = 12;
    c.dp = Some(dp);
    c
}

#[test]
fn ex4_068_color_bypass_with_green_digimon_and_main_repeats_per_own_digimon_color() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX4-068")
        .expect("EX4-068 YAML compiles")
        .add_card(digimon("GRN-RED", &[CardColor::Green, CardColor::Red], 8000))
        .add_card(digimon("OPP-20K", &[CardColor::Black], 20000))
        .add_card(digimon("PAD", &[CardColor::Yellow], 2000))
        .hand(0, &["EX4-068"])
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    // Without green/yellow permanent, unplayable.
    assert_eq!(build_action_mask(&r.game, 0)[PLAY_HAND_START as usize], 0.0);

    // Green/Red Digimon satisfies green bypass AND gives 2 distinct Digimon colors => 1 + 2 = 3 activations (-18000 DP).
    r.place_on_field(0, "GRN-RED", Some(0));
    let opp = r.place_on_field(1, "OPP-20K", Some(0));
    assert_eq!(build_action_mask(&r.game, 0)[PLAY_HAND_START as usize], 1.0);

    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Pending);
    for _ in 0..3 {
        let sel = r.pending_selection_view().expect("-6000 DP target pick");
        r.execute_action(0, sel.valid_action_ids[0])
            .expect("apply -6000 DP");
    }
    assert!(r.pending_selection().is_none(), "must activate exactly 3 times");
    assert_eq!(r.effective_dp(opp), Some(2000), "20000 - 3*6000 = 2000 DP");
}

#[test]
fn ex4_068_security_gives_minus_12000_dp() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX4-068")
        .expect("EX4-068 YAML compiles")
        .add_card(digimon("OPP-15K", &[CardColor::Black], 15000))
        .add_card(digimon("PAD", &[CardColor::Yellow], 2000))
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .security(0, &["EX4-068"])
        .memory(0)
        .start();
    r.skip_mulligan();
    r.set_first_player(1);
    r.set_phase(GamePhase::Main);
    let opp = r.place_on_field(1, "OPP-15K", Some(0));
    let _ = r.attack_player(opp, 0, false);

    let sel = r.pending_selection_view().expect("security -12000 DP pick");
    r.execute_action(0, sel.valid_action_ids[0])
        .expect("apply -12000 DP");
    assert_eq!(r.effective_dp(opp), Some(3000));
}
