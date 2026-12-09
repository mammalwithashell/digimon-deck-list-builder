//! BT16-008 Aquilamon — behavioral tests.
//!
//! [Digivolve] [Hawkmon]: Cost 2.
//! <Jamming>
//! [On Play][When Digivolving] Delete 1 of your opponent's Digimon with 3000
//!   DP or less.
//! Inherited: [When Attacking][Once Per Turn] Suspend 1 of your opponent's
//!   Digimon.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, Keyword};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT16-008";

fn mon(id: &str, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(4);
    c.colors = vec![CardColor::Red];
    c.dp = Some(dp);
    c.play_cost = 4;
    c
}

#[test]
fn bt16_008_jamming_and_on_play_when_digivolving_deletes_3000_dp_or_less() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT16-008 loads")
        .add_card(mon("OPP-3K", 3000))
        .add_card(mon("OPP-4K", 4000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let aq = r.place_on_field(0, ID, Some(0));
    assert!(r.game.has_keyword(aq, Keyword::Jamming));

    r.place_on_field(1, "OPP-3K", Some(0));
    r.place_on_field(1, "OPP-4K", Some(0));

    r.fire_on_play(0, aq.index as usize);
    while let Some(v) = r.pending_selection_view() {
        r.execute_action(v.selecting_player, v.valid_action_ids[0]).unwrap();
    }
    assert_eq!(r.battle_area_size(1), 1, "3000 DP deleted, 4000 DP survives");
    assert_eq!(
        r.game.players[1].battle_area[0].top_card().card_id(&r.game.card_data),
        "OPP-4K"
    );

    // When Digivolving with only 4000 DP opponent -> no selection.
    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(aq));
    r.game.drain_effect_queue();
    assert!(r.pending_selection_view().is_none());
    assert_eq!(r.battle_area_size(1), 1);
}

#[test]
fn bt16_008_inherited_when_attacking_suspends_opp_digimon_opt() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("HOST", 8000))
        .add_card(mon("OPP", 5000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .start();
    r.skip_mulligan();

    let host = r.place_stack(0, &[ID, "HOST"]);
    r.place_on_field(1, "OPP", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();
    while let Some(v) = r.pending_selection_view() {
        r.execute_action(v.selecting_player, v.valid_action_ids[0]).unwrap();
    }
    assert!(r.game.players[1].battle_area[0].is_suspended);
}
