//! BT14-101 WarGreymon — Lv.6 Red Digimon, Cost 12, DP 12000.
//!
//! Printed:
//! - [Digivolve] Lv.5 w/[Greymon] in name: Cost 4
//! - While you have a Tamer with [Tai Kamiya] in its name and your opponent
//!   has a Digimon with 10000 DP or more, one of your [Agumon] may digivolve
//!   into this card in your hand for a digivolution cost of 4, ignoring
//!   digivolution requirements.
//! - [When Digivolving] This Digimon gains <Raid> for the turn. Then, it may
//!   attack.
//! - [When Attacking] If you have a Tamer, this Digimon gains <Security A. +1>
//!   and <Piercing> for the turn.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::build_action_mask;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, Keyword};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT14-101";

fn mon(id: &str, name: &str, level: u8, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = 6;
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.colors = vec![CardColor::Red];
    c.play_cost = 4;
    c
}

#[test]
fn bt14_101_warp_digivolves_from_agumon_only_with_tai_and_10000_dp_opponent() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT14-101 loads")
        .add_card(mon("AGU", "Agumon", 3, CardColor::Red, 2000))
        .add_card(tamer("TAI", "Tai Kamiya"))
        .add_card(mon("BIG-FOE", "Machinedramon", 6, CardColor::Black, 11000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &[ID])
        .memory(6)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let agu = r.place_on_field(0, "AGU", Some(0));
    let act = encode_digivolve(0, agu.index as u16);

    // Without Tai or 10000+ DP opponent: cannot warp.
    assert!(build_action_mask(&r.game, 0)[act as usize] < 0.5);

    // With Tai only: still cannot warp.
    r.place_on_field(0, "TAI", Some(0));
    assert!(build_action_mask(&r.game, 0)[act as usize] < 0.5);

    // With both Tai and 10000+ DP opponent: warp is legal for cost 4!
    r.place_on_field(1, "BIG-FOE", Some(0));
    assert!(build_action_mask(&r.game, 0)[act as usize] > 0.5);
    r.game.decode_action(act, 0);
    assert_eq!(r.memory(), 2, "warp digivolve costs 4 (6 -> 2)");
    // [When Digivolving] grants <Raid> and offers optional attack.
    assert!(r.game.has_keyword(agu, Keyword::Raid));
    // Decline the optional attack.
    if r.pending_selection().is_some() {
        r.decline_prompt().unwrap();
    }
}

#[test]
fn bt14_101_when_attacking_grants_security_attack_plus_1_and_piercing_only_with_tamer() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT14-101 loads")
        .add_card(tamer("TAI", "Tai Kamiya"))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let wg = r.place_on_field(0, ID, Some(0));

    // Without a Tamer: no SA+1 or Piercing.
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(wg));
    r.game.drain_effect_queue();
    assert_eq!(r.game.effective_security_strike(wg), 1);
    assert!(!r.game.has_keyword(wg, Keyword::Piercing));

    // With a Tamer: gains SA+1 and Piercing for the turn.
    r.place_on_field(0, "TAI", Some(0));
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(wg));
    r.game.drain_effect_queue();
    assert_eq!(r.game.effective_security_strike(wg), 2);
    assert!(r.game.has_keyword(wg, Keyword::Piercing));
}
