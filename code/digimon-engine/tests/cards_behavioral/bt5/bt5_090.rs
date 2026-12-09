//! BT5-090 Arata Sanada — Black Tamer, Cost 3.
//!
//! Printed:
//! - [Start of Your Turn] If you have a Digimon card with the [Unidentified]
//!   trait in your trash, gain 1 memory.
//! - [Your Turn] When any of your Digimon digivolve into [Diaboromon], by
//!   suspending this Tamer, play 1 [Diaboromon] Token without paying the cost.
//! - [Security] Play this card without paying the cost.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT5-090";

fn mon(id: &str, name: &str, level: u8, color: CardColor, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = 6;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn bt5_090_start_of_turn_gains_1_memory_only_with_unidentified_digimon_in_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT5-090 loads")
        .add_card(mon("KERA", "Keramon", 3, CardColor::White, 2000, &["Unidentified"]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(2)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    r.place_on_field(0, ID, Some(0));

    // Empty trash -> no memory gain.
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourTurn,
        TriggerSource::PlayerBattleArea(0),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 2);

    // Unidentified Digimon in trash -> gain 1 memory.
    r.inject_trash(0, "KERA");
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourTurn,
        TriggerSource::PlayerBattleArea(0),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 3);
}

#[test]
fn bt5_090_on_digivolve_into_diaboromon_suspends_to_play_diaboromon_token() {
    let mut diabo = mon("DIABO", "Diaboromon", 6, CardColor::White, 11000, &["Unidentified"]);
    diabo.evo_costs = vec![EvoCost {
        card_color: 5, // Black
        level: 5,
        memory_cost: 3,
    }];

    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT5-090 loads")
        .add_card(mon("INFER", "Infermon", 5, CardColor::Black, 7000, &["Unidentified"]))
        .add_card(diabo)
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["DIABO"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let arata = r.place_on_field(0, ID, Some(0));
    let infer = r.place_on_field(0, "INFER", Some(0));

    let act = encode_digivolve(0, infer.index as u16);
    r.game.decode_action(act, 0);
    r.accept_optional_trigger().unwrap();
    let _ = r.auto_resolve();

    assert!(r.game.players[0].battle_area[arata.index as usize].is_suspended);
    assert_eq!(
        r.battle_area_size(0),
        3,
        "Arata + Diaboromon + 1 Diaboromon Token"
    );
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_name(&r.game.card_data) == "Diaboromon" && p.top_card().is_token));
}

#[test]
fn bt5_090_security_plays_self_free() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT5-090 loads")
        .add_card(mon("ATK", "Attacker", 4, CardColor::Red, 6000, &[]))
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

    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == ID));
}
