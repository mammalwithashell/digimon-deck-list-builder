//! EX10-037 Impmon — Digimon, Lv.3, Purple, 2000 DP, Cost 4.
//!
//! When this card is trashed from the top of the deck, you may delete 1 of
//! your opponent's level 4 or lower Digimon.
//! [Start of Your Main Phase] Trash the top 2 cards of your deck.
//! Inherited: [Your Turn] For every 10 cards in your trash, this Digimon gets +1000 DP.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::TriggerSource;

fn make_mon(id: &str, name: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.colors = vec![CardColor::Purple];
    c
}

fn setup() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-037")
        .expect("EX10-037 YAML compiles")
        .add_card(make_mon("OPP-LV4", "OppLv4", 4, 5000))
        .add_card(make_mon("OPP-LV5", "OppLv5", 5, 7000))
        .add_card(make_mon("CARRIER", "Carrier", 5, 6000))
        .add_card(make_mon("PAD", "Pad", 3, 2000))
        .deck(0, &["PAD", "PAD", "EX10-037", "PAD"])
        .deck(1, &["PAD"; 10])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);
    r
}

#[test]
fn ex10_037_start_of_main_mills_2_and_triggers_milled_impmon_delete_lv4() {
    let mut r = setup();
    let me = r.place_on_field(0, "EX10-037", Some(0));
    r.place_on_field(1, "OPP-LV4", Some(0));
    r.place_on_field(1, "OPP-LV5", Some(0));

    let deck_before = r.deck_size(0);
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(me),
    );
    r.game.drain_effect_queue();

    assert_eq!(r.deck_size(0), deck_before - 2, "top 2 cards milled");
    assert_eq!(r.trash_size(0), 2);
    // Top 2 cards were PAD and EX10-037, so milled EX10-037 triggers optional delete of Lv4-.
    let v = r.pending_selection_view().expect("delete Lv4- prompt");
    assert!(v.is_optional);
    assert_eq!(
        v.valid_action_ids.len(),
        1,
        "only Lv4 opponent Digimon is eligible (Lv5 excluded)"
    );
    r.execute_action(v.selecting_player, v.valid_action_ids[0])
        .expect("delete OPP-LV4");

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-LV5"
    );
}

#[test]
fn ex10_037_milled_delete_is_optional() {
    let mut r = setup();
    let me = r.place_on_field(0, "EX10-037", Some(0));
    r.place_on_field(1, "OPP-LV4", Some(0));

    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(me),
    );
    r.game.drain_effect_queue();
    r.decline_prompt().expect("decline delete");

    assert_eq!(r.battle_area_size(1), 1);
}

#[test]
fn ex10_037_inherited_gives_1000_dp_per_10_trash_on_your_turn_only() {
    let mut r = setup();
    let carrier = r.place_stack(0, &["EX10-037", "CARRIER"]);
    r.game.tick_declarative_effects();
    assert_eq!(r.effective_dp(carrier), Some(6000), "0 trash -> +0 DP");

    for _ in 0..9 {
        r.inject_trash(0, "PAD");
    }
    r.game.tick_declarative_effects();
    assert_eq!(r.effective_dp(carrier), Some(6000), "9 trash -> +0 DP");

    r.inject_trash(0, "PAD");
    r.game.tick_declarative_effects();
    assert_eq!(r.effective_dp(carrier), Some(7000), "10 trash -> +1000 DP");

    for _ in 0..10 {
        r.inject_trash(0, "PAD");
    }
    r.game.tick_declarative_effects();
    assert_eq!(r.effective_dp(carrier), Some(8000), "20 trash -> +2000 DP");

    r.end_turn();
    r.game.tick_declarative_effects();
    assert_eq!(
        r.effective_dp(carrier),
        Some(6000),
        "opponent's turn -> inherited aura inactive"
    );
}
