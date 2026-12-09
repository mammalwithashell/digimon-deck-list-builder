//! BT6-091 Sora Takenouchi & Mimi Tachikawa — Purple Tamer, Cost 4.
//!
//! Printed:
//! - [Start of Your Turn] If your opponent doesn't have a level 4 or lower
//!   Digimon in play, gain 2 memory.
//! - [Your Turn] When one of your purple Digimon attacks, you may suspend this
//!   Tamer to <Draw 1>. Then, trash 1 card in your hand.
//! - [Security] Play this card without paying its memory cost.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT6-091";

fn mon(id: &str, name: &str, level: u8, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = 4;
    c
}

#[test]
fn bt6_091_start_of_turn_gains_2_memory_only_when_opponent_has_no_lv4_or_lower_digimon() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT6-091 loads")
        .add_card(mon("LV5", "MetalGreymon", 5, CardColor::Red, 8000))
        .add_card(mon("LV4", "Greymon", 4, CardColor::Red, 5000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(2)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    r.place_on_field(0, ID, Some(0));
    r.place_on_field(1, "LV5", Some(0));

    // Opponent only has Lv.5 -> gains 2 memory.
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourTurn,
        TriggerSource::PlayerBattleArea(0),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 4, "gains 2 memory when opponent has no Lv.4-or-lower Digimon");

    // Opponent now also has a Lv.4 Digimon -> does NOT gain memory.
    r.place_on_field(1, "LV4", Some(0));
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourTurn,
        TriggerSource::PlayerBattleArea(0),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 4, "no memory gain while opponent has a Lv.4 Digimon");
}

#[test]
fn bt6_091_on_purple_attack_suspends_to_draw_1_then_trash_1() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT6-091 loads")
        .add_card(mon("PURP", "Devimon", 4, CardColor::Purple, 5000))
        .add_card(mon("RED", "Greymon", 4, CardColor::Red, 5000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(1, &["FILLER"; 3])
        .hand(0, &["FILLER"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let tamer = r.place_on_field(0, ID, Some(0));
    let purp = r.place_on_field(0, "PURP", Some(0));
    let deck_before = r.deck_size(0);
    let trash_before = r.trash_size(0);

    r.attack_player(purp, 1, false);
    // Optional trigger prompt: accept.
    r.accept_optional_trigger().unwrap();
    // Mandatory hand discard prompt.
    let v = r
        .pending_selection_view()
        .expect("must prompt to trash 1 card from hand");
    assert!(!v.is_optional);
    let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick).unwrap();
    let _ = r.auto_resolve();

    assert!(r.game.players[0].battle_area[tamer.index as usize].is_suspended);
    assert_eq!(r.deck_size(0), deck_before - 1, "drew 1 card");
    assert_eq!(r.trash_size(0), trash_before + 1, "trashed 1 card from hand");
}

#[test]
fn bt6_091_security_plays_self_free() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT6-091 loads")
        .add_card(mon("ATK", "Attacker", 4, CardColor::Red, 6000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(1, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let atk = r.place_on_field(0, "ATK", Some(0));
    r.attack_player(atk, 1, false);
    r.auto_resolve().unwrap();

    assert_eq!(r.security_count(1), 0);
    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == ID));
}
