//! BT20-090 Yuuki — Tamer, Purple, Cost 4 (LIBERATOR).
//!
//! - [Start of Your Turn] If you have 2 or less memory, set it to 3.
//! - [End of Your Turn] If you have 4 or fewer cards in your hand, by suspending
//!   this Tamer, 1 of your Digimon with the [Dark Dragon] or [Evil Dragon] trait
//!   attacks a player.
//! - [Security] Play this card without paying the cost.

use digimon_engine::action::space::ATTACK_START;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT20-090";

fn digi(id: &str, name: &str, lv: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(lv);
    c.dp = Some(dp);
    c.colors = vec![CardColor::Purple];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn bt20_090_start_of_turn_sets_memory_to_3_when_lte_2() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-090 production YAML")
        .add_card(digi("FILL", "Filler", 3, 2000, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(0)
        .start();
    r.skip_mulligan();
    let t = r.place_on_field(0, ID, Some(0));
    r.game
        .enqueue_triggered(EffectTiming::StartOfYourTurn, TriggerSource::Permanent(t));
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 3);
}

#[test]
fn bt20_090_end_of_turn_suspends_self_and_dark_dragon_attacks_player() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-090 production YAML")
        .add_card(digi("DARKD", "Punkmon", 4, 5000, &["Dark Dragon"]))
        .add_card(digi("PLAIN", "Plain", 4, 5000, &["Beast"]))
        .add_card(digi("FILL", "Filler", 3, 2000, &[]))
        .hand(0, &["FILL", "FILL", "FILL", "FILL"])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .security(1, &["FILL", "FILL"])
        .memory(0)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 2;
    r.game.current_phase = GamePhase::Main;

    let t = r.place_on_field(0, ID, Some(1));
    let darkd = r.place_on_field(0, "DARKD", Some(1));
    r.place_on_field(0, "PLAIN", Some(1));

    r.game
        .enqueue_triggered(EffectTiming::EndOfYourTurn, TriggerSource::Permanent(t));
    r.game.drain_effect_queue();

    r.accept_optional_trigger().expect("suspend Yuuki");
    assert!(r.game.players[0].battle_area[t.index as usize].is_suspended);

    // Only Dark Dragon / Evil Dragon Digimon is eligible to attack player.
    let view = r.pending_selection_view().expect("choose attacker");
    assert_eq!(view.valid_action_ids, vec![ATTACK_START + darkd.index as u16]);
    r.execute_action(0, ATTACK_START + darkd.index as u16)
        .expect("select DARKD to attack player");
    r.auto_resolve().expect("finish attack");

    assert!(r.game.players[0].battle_area[darkd.index as usize].is_suspended);
    assert_eq!(r.security_count(1), 1);
}

#[test]
fn bt20_090_end_of_turn_blocked_with_5_cards_in_hand() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-090 production YAML")
        .add_card(digi("DARKD", "Punkmon", 4, 5000, &["Dark Dragon"]))
        .add_card(digi("FILL", "Filler", 3, 2000, &[]))
        .hand(0, &["FILL"; 5])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(0)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 2;
    r.game.current_phase = GamePhase::Main;

    let t = r.place_on_field(0, ID, Some(1));
    r.place_on_field(0, "DARKD", Some(1));

    r.game
        .enqueue_triggered(EffectTiming::EndOfYourTurn, TriggerSource::Permanent(t));
    r.game.drain_effect_queue();
    assert!(r.pending_selection().is_none());
}

#[test]
fn bt20_090_security_plays_self_free() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-090 production YAML")
        .add_card(digi("ATK", "Attacker", 4, 5000, &[]))
        .add_card(digi("FILL", "Filler", 3, 2000, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .security(1, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 2;
    r.game.current_phase = GamePhase::Main;

    let atk = r.place_on_field(0, "ATK", Some(1));
    let _ = r.attack_player(atk, 1, false);
    r.auto_resolve().expect("finish");
    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == ID));
}
