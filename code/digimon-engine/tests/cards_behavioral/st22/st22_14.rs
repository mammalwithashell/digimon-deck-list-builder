//! ST22-14 Barbamon — Digimon, Lv.6, Purple, DP 12000, Cost 12.
//!
//! Printed text (official Bandai DB — data/card_bundles/ST22-14.md):
//!   [Digivolve] Lv.5 w/[Fallen Angel]/[CS] trait: Cost 3
//!   When this card would be played, if your opponent has 10 or more cards in
//!   either their hand or trash, reduce the play cost by 5.
//!   [On Play] [When Digivolving] Your opponent trashes cards in their hand so
//!   that they have 6 cards left. If this effect didn't trash, you may play 1
//!   level 5 or lower [Fallen Angel] trait Digimon card from your trash
//!   without paying the cost.
//!   [End of Your Turn] [Once Per Turn] If your opponent has 6 or more cards
//!   in their hand, they trash 1 of them. Then, if they have 5 or fewer,
//!   delete 1 of their lowest level Digimon.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::TriggerSource;

fn digimon(id: &str, level: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(level);
    c.play_cost = 5;
    c.dp = Some(5000);
    c.traits = traits.iter().map(|t| (*t).to_string()).collect();
    c
}

#[test]
fn st22_14_cost_reduction_by_5_when_opponent_has_10_in_trash_and_plays_fallen_angel_if_no_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST22-14")
        .expect("ST22-14 YAML compiles")
        .add_card(digimon("FALLEN-5", 5, &["Fallen Angel"]))
        .add_card(digimon("PAD", 3, &["Evil"]))
        .hand(0, &["ST22-14"])
        .hand(1, &["PAD"; 5])
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    for _ in 0..10 {
        r.inject_trash(1, "PAD");
    }
    r.inject_trash(0, "FALLEN-5");

    // Play ST22-14: cost 12 - 5 = 7 => memory 10 - 7 = 3.
    r.play(0, 0).expect("play Barbamon for reduced cost 7");
    assert_eq!(r.memory(), 3, "play cost must be reduced by 5");

    // Opponent has 5 cards in hand (<= 6), so [On Play] didn't trash and offers FALLEN-5 from trash.
    r.choose_prompt_card("FALLEN-5", None)
        .expect("play Lv5 Fallen Angel from trash free");
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "FALLEN-5"));
}

#[test]
fn st22_14_end_of_turn_trashes_1_from_6_card_hand_then_deletes_lowest_level() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST22-14")
        .expect("ST22-14 YAML compiles")
        .add_card(digimon("OPP-LV3", 3, &["Evil"]))
        .add_card(digimon("OPP-LV5", 5, &["Evil"]))
        .add_card(digimon("PAD", 3, &["Evil"]))
        .hand(1, &["PAD"; 6])
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .memory(0)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let barba = r.place_on_field(0, "ST22-14", Some(0));
    r.place_on_field(1, "OPP-LV3", Some(0));
    r.place_on_field(1, "OPP-LV5", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::EndOfYourTurn, TriggerSource::Permanent(barba));
    r.game.drain_effect_queue();

    // Opponent has 6 cards -> opponent must trash 1 (hand drops to 5).
    let opp_sel = r.pending_selection_view().expect("opponent hand discard");
    assert_eq!(opp_sel.selecting_player, 1);
    r.execute_action(1, opp_sel.valid_action_ids[0])
        .expect("opponent trashes 1");
    assert_eq!(r.hand_size(1), 5);

    // Then opponent has 5 or fewer -> P0 deletes 1 of opponent's lowest level Digimon (OPP-LV3).
    let del_sel = r
        .pending_selection_view()
        .expect("delete opponent lowest-level Digimon");
    assert_eq!(del_sel.selecting_player, 0);
    assert_eq!(del_sel.valid_action_ids.len(), 1);
    r.execute_action(0, del_sel.valid_action_ids[0])
        .expect("delete OPP-LV3");

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-LV5"
    );
}
