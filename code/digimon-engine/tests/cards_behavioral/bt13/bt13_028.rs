//! BT13-028 Thetismon — behavioral tests.
//!
//! [Hand][Main] If you have [Kiyoshiro Higashimitarai], by placing 1
//!   [TeslaJellymon] from your hand as 1 of your [Jellymon]'s bottom
//!   digivolution card, that Digimon digivolves into this card for a
//!   digivolution cost of 3, ignoring digivolution requirements.
//! Inherited: [End of Attack][Once Per Turn] By returning 3 cards with
//!   [Jellymon] in their text from your trash at the bottom of the deck in any
//!   order, unsuspend this Digimon.

use digimon_engine::action::{
    build_action_mask,
    space::{HAND_EFFECT_START, PASS},
};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT13-028";

fn mon(id: &str, name: &str, level: u8, dp: i32, text: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![CardColor::Blue];
    c.dp = Some(dp);
    c.play_cost = level as u16;
    c.effect_text = text.to_string();
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Blue];
    c.play_cost = 3;
    c
}

#[test]
fn bt13_028_hand_main_tucks_teslajellymon_and_warps_jellymon_for_cost_3() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT13-028 loads")
        .add_card(tamer("KIYO", "Kiyoshiro Higashimitarai"))
        .add_card(mon("JELLY", "Jellymon", 3, 2000, ""))
        .add_card(mon("TESLA", "TeslaJellymon", 4, 5000, ""))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &[ID, "TESLA"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    r.place_on_field(0, "JELLY", Some(0));

    // Without Kiyoshiro Higashimitarai, [Hand][Main] is NOT legal.
    let mask_without = build_action_mask(&r.game, 0);
    assert_eq!(mask_without[HAND_EFFECT_START as usize], 0.0);

    // With Kiyoshiro Higashimitarai, [Hand][Main] IS legal.
    r.place_on_field(0, "KIYO", Some(0));
    let mask_with = build_action_mask(&r.game, 0);
    assert_eq!(mask_with[HAND_EFFECT_START as usize], 1.0);

    r.game.decode_action(HAND_EFFECT_START, 0);
    while let Some(v) = r.pending_selection_view() {
        let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
        r.execute_action(v.selecting_player, pick).unwrap();
    }

    assert_eq!(r.memory(), 2, "digivolve cost is 3 (5 - 3 = 2)");
    let stack = &r.game.players[0].battle_area[0];
    assert_eq!(stack.top_card().card_id(&r.game.card_data), ID);
    assert_eq!(stack.card_sources.len(), 3, "TeslaJellymon (bottom) -> Jellymon -> Thetismon");
    assert_eq!(stack.card_sources[0].card_id(&r.game.card_data), "TESLA");
}

#[test]
fn bt13_028_inherited_end_of_attack_returns_3_jellymon_text_cards_to_unsuspend_opt() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("HOST", "Amphimon", 6, 12000, ""))
        .add_card(mon("JTEXT", "Helper", 3, 2000, "If you have [Jellymon], draw 1."))
        .add_card(mon("OTHER", "Other", 3, 2000, "Unrelated text."))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let host = r.place_stack(0, &[ID, "HOST"]);
    r.game.players[0].battle_area[0].is_suspended = true;

    // Only 2 Jellymon-text cards in trash -> does not fire.
    r.inject_trash(0, "JTEXT");
    r.inject_trash(0, "JTEXT");
    r.inject_trash(0, "OTHER");
    r.game
        .enqueue_triggered(EffectTiming::EndOfAttack, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();
    assert!(r.pending_selection_view().is_none(), "needs 3 Jellymon-text cards");
    assert!(r.game.players[0].battle_area[0].is_suspended);

    // 3rd Jellymon-text card -> fires, returns 3 to deck bottom, unsuspends.
    r.inject_trash(0, "JTEXT");
    let deck_before = r.deck_size(0);
    r.game
        .enqueue_triggered(EffectTiming::EndOfAttack, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();
    assert!(r.pending_selection_view().is_some());
    while let Some(v) = r.pending_selection_view() {
        let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
        r.execute_action(v.selecting_player, pick).unwrap();
    }
    assert!(!r.game.players[0].battle_area[0].is_suspended, "host unsuspended");
    assert_eq!(r.deck_size(0), deck_before + 3, "3 cards returned to deck bottom");
    assert_eq!(r.trash_size(0), 1, "only unrelated card remains in trash");

    // OPT: second EndOfAttack on same turn must not fire even with 3 more in trash.
    r.game.players[0].battle_area[0].is_suspended = true;
    for _ in 0..3 {
        r.inject_trash(0, "JTEXT");
    }
    r.game
        .enqueue_triggered(EffectTiming::EndOfAttack, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();
    assert!(r.pending_selection_view().is_none(), "OPT prevents second trigger");
    assert!(r.game.players[0].battle_area[0].is_suspended);
}
