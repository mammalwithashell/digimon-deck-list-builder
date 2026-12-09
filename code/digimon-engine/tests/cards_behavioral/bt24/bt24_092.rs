//! BT24-092 Shock Plasma — Option, Yellow, Cost 3. Traits: TS.
//!
//! Printed text (data/card_bundles/BT24-092.md):
//!   While you have a [TS] trait Digimon or Tamer on the field, you can ignore
//!     this card's color requirements.
//!   [Security] Activate this card's [Main] effects.
//!   [Main] 1 of your opponent's Digimon gets -6000 DP for the turn. Then, you
//!     may link this card to 1 of your Digimon on the field without paying the
//!     cost.
//!   Link DP: DP+2000. Link Condition: ＜Link＞ [TS] trait: Cost 3.
//!   Link Effect: [When Attacking] [Once Per Turn] 1 of your opponent's Digimon
//!     gets -6000 DP for the turn.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::space::{encode_attack, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::{OptionPlayResult, SelectionKind, TriggerSource};

const CARD_ID: &str = "BT24-092";

fn digimon(id: &str, color: CardColor, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, id, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = level as u16;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT24-092 compiles")
        .add_card(digimon("TS-RED", CardColor::Red, 4, 5000, &["TS"]))
        .add_card(digimon("OPP-BIG", CardColor::Blue, 6, 12000, &[]))
        .add_card(digimon("FILLER", CardColor::Blue, 3, 2000, &[]))
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
}

#[test]
fn bt24_092_main_ignores_color_with_ts_reduces_dp_6000_and_links_with_dp_plus_2000() {
    let mut r = base().hand(0, &[CARD_ID]).memory(10).start();
    // Red TS Digimon satisfies color-ignore without any Yellow card on field.
    let host = r.place_on_field(0, "TS-RED", Some(0));
    let opp = r.place_on_field(1, "OPP-BIG", Some(0));
    r.game.enter_main_phase();

    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Pending);

    // Mandatory -6000 DP pick on opponent Digimon.
    let dp_view = r.pending_selection_view().expect("DP reduce prompt");
    assert_eq!(dp_view.kind, SelectionKind::OppField);
    r.execute_action(0, encode_attack(0, opp.index as u16))
        .unwrap();
    assert_eq!(r.effective_dp(opp), Some(6000));

    // Optional link onto own TS Digimon.
    let link_view = r.pending_selection_view().expect("optional link prompt");
    assert_eq!(link_view.kind, SelectionKind::OwnField);
    assert!(link_view.is_optional);
    r.execute_action(0, encode_attack(0, host.index as u16))
        .unwrap();
    let _ = r.auto_resolve();

    assert_eq!(r.game.players[0].battle_area[0].linked_cards.len(), 1);
    r.game.tick_declarative_effects();
    assert_eq!(r.effective_dp(host), Some(7000), "Link DP+2000 (5000 -> 7000)");
}

#[test]
fn bt24_092_linked_when_attacking_opt_reduces_opponent_dp_by_6000() {
    let mut r = base().memory(5).start();
    let host = r.place_on_field(0, "TS-RED", Some(0));
    r.push_linked_owned(host, CARD_ID, 0);
    let opp = r.place_on_field(1, "OPP-BIG", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();

    r.execute_action(0, encode_attack(0, opp.index as u16))
        .unwrap();
    let _ = r.auto_resolve();
    assert_eq!(r.effective_dp(opp), Some(6000));

    // Once per turn: a second WhenAttacking does not prompt again.
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();
    assert!(r.pending_selection().is_none());
}
