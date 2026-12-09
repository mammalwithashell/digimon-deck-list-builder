//! BT18-004 Puroromon — Digi-Egg, Lv.2, Green, [Larva, X Antibody, Royal Base].
//! Inherited: [Start of Your Main Phase] By placing 1 [Royal Base] Digimon from
//!   hand face up as bottom security card, add your top security card to hand.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, EffectTiming};
use digimon_engine::selection::TriggerSource;

fn royal_base(id: &str, name: &str) -> CardData {
    let mut c = make_test_card_with_level(id, name, 3);
    c.colors = vec![CardColor::Green];
    c.traits = vec!["Royal Base".into()];
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card("BT18-004")
        .expect("BT18-004 YAML loads")
        .add_card(royal_base("RB-HAND", "FunBeemon"))
        .add_card(make_test_card_with_level("LV3", "Agumon", 3))
        .add_card(make_test_card("TOP-SEC", "Top Security"))
        .add_card(make_test_card("BOT-SEC", "Bottom Security"))
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
}

#[test]
fn bt18_004_inherited_places_royal_base_face_up_bottom_and_adds_top_security_to_hand() {
    let mut r = builder()
        .hand(0, &["RB-HAND", "LV3"])
        .security(0, &["BOT-SEC", "TOP-SEC"])
        .start();
    r.set_first_player(0);
    let carrier = r.place_stack(0, &["BT18-004", "LV3"]);

    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(carrier),
    );
    r.game.drain_effect_queue();

    let view = r
        .pending_selection_view()
        .expect("optional Royal Base hand placement prompt");
    let pick = view
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("select RB-HAND");
    r.execute_action(0, pick).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.security_count(0), 2, "placed 1 bottom and took 1 top");
    assert!(
        r.game.players[0]
            .hand
            .iter()
            .any(|c| c.card_id(&r.game.card_data) == "TOP-SEC"),
        "top security added to hand"
    );
    let bottom = r.game.players[0].security.first().expect("bottom security");
    assert_eq!(bottom.card_id(&r.game.card_data), "RB-HAND");
    assert!(
        r.game.players[0].face_up_security.contains(&bottom.card_index),
        "placed Royal Base card is face up in security"
    );
}

#[test]
fn bt18_004_inherited_decline_leaves_hand_and_security_unchanged() {
    let mut r = builder()
        .hand(0, &["RB-HAND"])
        .security(0, &["TOP-SEC"])
        .start();
    r.set_first_player(0);
    let carrier = r.place_stack(0, &["BT18-004", "LV3"]);

    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(carrier),
    );
    r.game.drain_effect_queue();

    let view = r.pending_selection_view().expect("optional prompt");
    assert!(view.is_optional);
    r.execute_action(0, PASS).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.security_count(0), 1);
    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "RB-HAND"));
}
