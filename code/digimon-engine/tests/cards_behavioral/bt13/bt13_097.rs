//! BT13-097 Thomas H. Norstein — behavioral tests.
//!
//! [Start of Your Turn] If you have 2 or fewer memory, set it to 3.
//! [Your Turn] When one of your Digimon with [Gaomon] or [GaoGamon] in its
//!   name attacks, by suspending this Tamer, both players draw 1 card from
//!   their decks.
//! [Security] Play this card without paying the cost.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT13-097";

fn mon(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(4);
    c.colors = vec![CardColor::Blue];
    c.dp = Some(5000);
    c.play_cost = 4;
    c
}

#[test]
fn bt13_097_start_of_turn_sets_memory_to_3_and_attack_observer_draws_both() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT13-097 loads")
        .add_card(mon("GAO", "Gaogamon"))
        .add_card(mon("OTHER", "Agumon"))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(1, &["FILLER"; 3])
        .memory(1)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let tamer = r.place_on_field(0, ID, Some(0));
    // Start of turn with memory 1 -> sets to 3.
    r.game
        .enqueue_triggered(EffectTiming::StartOfYourTurn, TriggerSource::Permanent(tamer));
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 3);

    // Non-Gaomon/Gaogamon attack does NOT trigger Thomas.
    let other = r.place_on_field(0, "OTHER", Some(0));
    let p0_hand = r.hand_size(0);
    let p1_hand = r.hand_size(1);
    r.attack_player(other, 1, false);
    assert!(r.pending_selection_view().is_none());
    assert!(!r.game.players[0].battle_area[0].is_suspended);
    assert_eq!(r.hand_size(0), p0_hand);
    assert_eq!(r.hand_size(1), p1_hand);

    // Gaogamon attack triggers optional suspend -> both players draw 1.
    let gao = r.place_on_field(0, "GAO", Some(0));
    r.attack_player(gao, 1, false);
    let v = r
        .pending_selection_view()
        .expect("Thomas must offer suspend on Gaogamon attack");
    let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(v.selecting_player, pick).unwrap();
    r.auto_resolve().ok();

    assert!(r.game.players[0].battle_area[0].is_suspended);
    assert_eq!(r.hand_size(0), p0_hand + 1);
    assert_eq!(r.hand_size(1), p1_hand + 1);
}

#[test]
fn bt13_097_security_plays_self_free() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("OPP", "Greymon"))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(0, &[ID])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(1);
    let atk = r.place_on_field(1, "OPP", Some(0));
    r.attack_player(atk, 0, false);
    r.auto_resolve().unwrap();
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == ID));
    assert_eq!(r.memory(), 3);
}
