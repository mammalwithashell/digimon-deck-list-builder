//! BT20-099 Singularity of Chaos — Option, White, Cost 2 (ACCEL).
//!
//! - While you have a Digimon with [Chaosmon] in its name or the [ACCEL] trait,
//!   you can ignore this card's color requirements.
//! - [Security] Gain 1 memory and add this card to the hand.
//! - [Main] You may play 1 Digimon card with the [ACCEL] trait from your hand
//!   with the play cost reduced by 4. Then, place this card as any of your
//!   Digimon's bottom digivolution card.
//! - Inherited: [End of Opponent's Turn] If this Digimon has [Chaosmon] in its
//!   name, trash your opponent's top security card and this Digimon gets
//!   -30000 DP for the turn.

use digimon_engine::action::space::{ATTACK_START, PLAY_HAND_START};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};

const ID: &str = "BT20-099";

fn digi(id: &str, name: &str, lv: u8, cost: u16, dp: i32, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(lv);
    c.dp = Some(dp);
    c.play_cost = cost;
    c.colors = vec![color];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn bt20_099_color_requirement_ignored_with_accel_or_chaosmon_only() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-099 production YAML")
        .add_card(digi("PLAIN", "Plain", 3, 3, 2000, CardColor::Red, &["Beast"]))
        .add_card(digi("ACCEL", "Liollmon", 3, 3, 2000, CardColor::Yellow, &["ACCEL"]))
        .add_card(digi("FILL", "Filler", 3, 3, 2000, CardColor::Red, &[]))
        .hand(0, &[ID])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    r.place_on_field(0, "PLAIN", Some(0));
    assert_eq!(
        digimon_engine::action::build_action_mask(&r.game, 0)[PLAY_HAND_START as usize],
        0.0,
        "cannot play White option without White/ACCEL/Chaosmon"
    );

    r.place_on_field(0, "ACCEL", Some(0));
    assert_eq!(
        digimon_engine::action::build_action_mask(&r.game, 0)[PLAY_HAND_START as usize],
        1.0,
        "ACCEL Digimon satisfies use_requirement"
    );
}

#[test]
fn bt20_099_main_plays_accel_digimon_at_minus_4_and_places_self_as_bottom_source() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-099 production YAML")
        .add_card(digi("ANCHOR", "Liollmon", 3, 3, 2000, CardColor::Yellow, &["ACCEL"]))
        .add_card(digi("ACCEL5", "LoaderLeomon", 5, 6, 6000, CardColor::Yellow, &["ACCEL"]))
        .add_card(digi("FILL", "Filler", 3, 3, 2000, CardColor::Red, &[]))
        .hand(0, &[ID, "ACCEL5"])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let anchor = r.place_on_field(0, "ANCHOR", Some(0));
    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid, "use BT20-099");

    r.choose_prompt_card("ACCEL5", None)
        .expect("play ACCEL5 at cost 6-4=2");
    r.execute_action(0, ATTACK_START + anchor.index as u16)
        .expect("place Singularity under ANCHOR");
    r.auto_resolve().expect("finish");

    // Memory: 10 - 2 (option) - 2 (6-4) = 6.
    assert_eq!(r.memory(), 6);
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "ACCEL5"));
    assert_eq!(
        r.game.players[0].battle_area[anchor.index as usize]
            .card_sources
            .first()
            .unwrap()
            .card_id(&r.game.card_data),
        ID
    );
}

#[test]
fn bt20_099_security_gains_1_memory_and_adds_self_to_hand() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-099 production YAML")
        .add_card(digi("ATK", "Attacker", 4, 4, 5000, CardColor::Red, &[]))
        .add_card(digi("FILL", "Filler", 3, 3, 2000, CardColor::Red, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .security(1, &[ID])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 2;
    r.game.current_phase = GamePhase::Main;

    let atk = r.place_on_field(0, "ATK", Some(1));
    let _ = r.attack_player(atk, 1, false);
    r.auto_resolve().expect("finish");

    // Player 1 gained 1 memory -> player 0 memory drops by 1 (3 -> 2).
    assert_eq!(r.memory(), 2);
    assert!(r.game.players[1]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == ID));
}

#[test]
fn bt20_099_inherited_end_of_opp_turn_trashes_opp_security_and_gives_minus_30000_dp_for_chaosmon() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-099 production YAML")
        .add_card(digi("CHAOS", "Chaosmon", 7, 15, 15000, CardColor::Yellow, &["ACCEL"]))
        .add_card(digi("FILL", "Filler", 3, 3, 2000, CardColor::Red, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .security(1, &["FILL", "FILL"])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let _chaos = r.place_stack(0, &[ID, "CHAOS"]);

    // End player 0's turn -> player 1's turn -> end player 1's turn (End of Opponent's Turn for p0).
    r.end_turn();
    assert_eq!(r.security_count(1), 2);
    r.end_turn();

    assert_eq!(r.security_count(1), 1, "trashed opponent's top security card");
    // -30000 DP reduces Chaosmon (15000 DP) to <= 0 DP, deleting it by rule processing.
    assert_eq!(r.battle_area_size(0), 0);
}
