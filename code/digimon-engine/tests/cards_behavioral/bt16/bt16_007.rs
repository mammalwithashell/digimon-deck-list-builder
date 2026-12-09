//! BT16-007 Hawkmon — behavioral tests.
//!
//! [Digivolve] [Poromon]: Cost 0.
//! [Your Turn][Once Per Turn] When one of your other Digimon is played or
//!   digivolves, if it has the [Free] trait or is yellow, gain 1 memory.
//! Inherited: [When Attacking][Once Per Turn] Suspend 1 of your opponent's
//!   Digimon.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT16-007";

fn mon(id: &str, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(3);
    c.colors = vec![color];
    c.dp = Some(2000);
    c.play_cost = 3;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn bt16_007_gains_1_memory_when_other_free_or_yellow_digimon_played_opt() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT16-007 loads")
        .add_card(mon("FREE-RED", CardColor::Red, &["Free"]))
        .add_card(mon("YEL-MON", CardColor::Yellow, &["Vaccine"]))
        .add_card(mon("NONMATCH", CardColor::Red, &["Vaccine"]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let _hawk = r.place_on_field(0, ID, Some(0));

    // Playing a non-Free red Digimon does NOT gain memory.
    let nm = r.place_on_field(0, "NONMATCH", Some(0));
    r.fire_play_event_triggers(0, nm.index as usize, false, false);
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 3);

    // Playing a [Free] Digimon gains 1 memory (3 -> 4).
    let fr = r.place_on_field(0, "FREE-RED", Some(0));
    r.fire_play_event_triggers(0, fr.index as usize, false, false);
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 4, "gained 1 memory for [Free] Digimon");

    // OPT: playing a yellow Digimon on the same turn does NOT trigger again.
    let yl = r.place_on_field(0, "YEL-MON", Some(0));
    r.fire_play_event_triggers(0, yl.index as usize, false, false);
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 4, "OPT caps to once per turn");
}

#[test]
fn bt16_007_inherited_when_attacking_suspends_opp_digimon_opt() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("HOST", CardColor::Red, &["Free"]))
        .add_card(mon("OPP", CardColor::Blue, &["Data"]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let host = r.place_stack(0, &[ID, "HOST"]);
    r.place_on_field(1, "OPP", Some(0));
    r.place_on_field(1, "OPP", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();
    while let Some(v) = r.pending_selection_view() {
        r.execute_action(v.selecting_player, v.valid_action_ids[0]).unwrap();
    }
    assert!(r.game.players[1].battle_area[0].is_suspended);
    assert!(!r.game.players[1].battle_area[1].is_suspended);

    // OPT: second attack trigger does not suspend the second opponent Digimon.
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();
    assert!(r.pending_selection_view().is_none());
    assert!(!r.game.players[1].battle_area[1].is_suspended);
}
