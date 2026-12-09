//! EX11-063 Winr — Tamer, Green/Black, Cost 5 (LIBERATOR).
//!
//! Printed:
//! - [Start of Your Turn] If you have 2 or less memory, set it to 3.
//! - [On Play] Add your top face-down security card to the hand. Then, you may
//!   place 1 [Royal Base] trait Digimon card from your hand face up as the
//!   bottom security card.
//! - [End of Your Turn] By suspending this Tamer, 1 of your [Royal Base] trait
//!   Digimon gains <Collision> and <Piercing> for the turn, and attacks.
//! - [Security] Play this card without paying the cost.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, Keyword};
use digimon_engine::selection::{SelectionKind, TriggerSource};

const ID: &str = "EX11-063";

fn digimon(id: &str, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.level = Some(4);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn ex11_063_memory_setter_and_on_play_security_swap() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-063 YAML loads")
        .add_card(digimon("RB", 5000, &["Royal Base"]))
        .add_card(digimon("SEC-1", 3000, &["Beast"]))
        .security(0, &["SEC-1"])
        .hand(0, &[ID, "RB"])
        .deck(0, &["SEC-1"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;

    r.play(0, 0).expect("Winr plays");
    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "SEC-1"));

    let v = r.pending_selection_view().expect("Royal Base face-up placement pick");
    assert_eq!(v.kind, SelectionKind::Hand);
    let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick).unwrap();

    assert_eq!(r.security_count(0), 1);
    let bottom = &r.game.players[0].security[0];
    assert_eq!(bottom.card_id(&r.game.card_data), "RB");
    assert!(r.game.players[0].face_up_security.contains(&bottom.card_index));

    // Memory setter check.
    let winr = r.perm_handle(0, 0);
    r.game.memory = 0;
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourTurn,
        TriggerSource::Permanent(winr),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 3);
}

#[test]
fn ex11_063_end_of_turn_suspends_winr_grants_collision_piercing_and_attacks() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-063 YAML loads")
        .add_card(digimon("RB", 8000, &["Royal Base"]))
        .add_card(digimon("SEC", 2000, &["Beast"]))
        .security(1, &["SEC", "SEC"])
        .deck(0, &["SEC"; 6])
        .memory(0)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 2;

    let winr = r.place_on_field(0, ID, Some(0));
    let rb = r.place_on_field(0, "RB", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::EndOfYourTurn, TriggerSource::Permanent(winr));
    r.game.drain_effect_queue();

    if r.pending_kind() == Some(SelectionKind::TriggerOrder) {
        r.accept_optional_trigger().unwrap();
    }
    if r.pending_kind() == Some(SelectionKind::OwnField) {
        let v = r.pending_selection_view().unwrap();
        r.execute_action(0, v.valid_action_ids[0]).unwrap();
    }

    assert!(r.game.players[0].battle_area[winr.index as usize].is_suspended);
    assert!(r.game.has_keyword(rb, Keyword::Collision));
    assert!(r.game.has_keyword(rb, Keyword::Piercing));

    // Resolve the forced attack target choice (attack opponent player).
    if let Some(v) = r.pending_selection_view() {
        let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
        r.execute_action(0, pick).unwrap();
    }
    assert!(
        r.security_count(1) < 2,
        "forced attack must declare and check opponent security"
    );
}

#[test]
fn ex11_063_security_plays_itself_free() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-063 YAML loads")
        .add_card(digimon("ATK", 9000, &["Beast"]))
        .security(1, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    let atk = r.place_on_field(0, "ATK", Some(0));
    r.attack_player(atk, 1, false);
    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == ID));
}
