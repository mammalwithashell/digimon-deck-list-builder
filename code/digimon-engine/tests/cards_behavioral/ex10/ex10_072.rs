//! EX10-072 Spiral Mountain — Option, White, Cost 3, Traits: [Dark Masters].
//!
//! # Printed card text (data/card_bundles/EX10-072.md + data/cards.json)
//! `While you don't have [Spiral Mountain] in the battle area, you can ignore`
//! `  this card's color requirements.`
//! `[Main] <Draw 2>. Then, place this card in the battle area.`
//! `[End of Opponent's Turn] <Delay> ・You may play 1 face-up Digimon card`
//! `  with the [Dark Masters] trait from your security stack without paying`
//! `  the cost. At the end of your turn, delete the Digimon this effect played.`
//! `[Security] You may play 1 Digimon card with the [Dark Masters] trait from`
//! `  your hand or trash without paying the cost. Then, add this card to the`
//! `  hand. At turn end, delete the Digimon this effect played.`

#![allow(dead_code, unused_imports)]

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::PLAY_HAND_START;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};

fn make_dark_master(id: &str, name: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(6);
    c.dp = Some(11000);
    c.play_cost = 11;
    c.colors = vec![color];
    c.traits = vec!["Dark Masters".to_string()];
    c
}

fn make_plain_mon(id: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(4);
    c.dp = Some(5000);
    c.play_cost = 4;
    c.colors = vec![color];
    c
}

#[test]
fn ex10_072_color_waiver_draws_2_and_places_as_delay_option() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-072")
        .expect("EX10-072 in pack")
        .add_card(make_plain_mon("FILLER", CardColor::Blue))
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
        .hand(0, &["EX10-072", "EX10-072"])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    // No white source on field, no Spiral Mountain in battle area -> color ignored!
    assert_eq!(
        build_action_mask(&r.game, 0)[PLAY_HAND_START as usize],
        1.0,
        "first Spiral Mountain ignores color requirements"
    );
    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid, "play first Spiral Mountain");

    assert_eq!(r.hand_size(0), 3, "started 2 - 1 played + 2 drawn = 3");
    assert_eq!(r.battle_area_size(0), 1, "Spiral Mountain placed in battle area");
    assert_eq!(r.memory(), 7, "paid cost 3");

    // Second copy in hand now sees [Spiral Mountain] in battle area and no white source -> blocked!
    let second_idx = r.game.players[0]
        .hand
        .iter()
        .position(|c| c.card_id(&r.game.card_data) == "EX10-072")
        .expect("second copy in hand");
    assert_eq!(
        build_action_mask(&r.game, 0)[PLAY_HAND_START as usize + second_idx],
        0.0,
        "second Spiral Mountain must require White once one is already in battle area"
    );
}

#[test]
fn ex10_072_delay_at_end_of_opponents_turn_plays_face_up_dm_and_deletes_at_end_of_your_turn() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-072")
        .expect("EX10-072 in pack")
        .add_card(make_dark_master("DM-UP", "Piedmon", CardColor::Purple))
        .add_card(make_dark_master("DM-DOWN", "Puppetmon", CardColor::Green))
        .add_card(make_plain_mon("FILLER", CardColor::Blue))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(0, &["DM-UP", "DM-DOWN"])
        .hand(0, &["EX10-072"])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(1);

    // Only DM-UP (index 0) is face-up in security; DM-DOWN (index 1) is face-down.
    let face_up_key = r.game.players[0].security[0].card_index;
    r.game.players[0].face_up_security.insert(face_up_key);

    // Turn 1 (P0): play Spiral Mountain -> placed in battle area as Delay.
    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid);
    assert_eq!(r.battle_area_size(0), 1);

    // End P0's turn 1 -> opponent P1's turn 2 begins.
    r.pass_turn();
    assert!(r.pending_selection().is_none(), "Delay does not fire on placing turn");

    // End P1's turn 2 -> [End of Opponent's Turn] <Delay> fires for P0!
    r.pass_turn();
    assert!(
        r.pending_selection().is_some(),
        "[End of Opponent's Turn] <Delay> must prompt P0"
    );
    r.accept_optional_trigger()
        .expect("accept Spiral Mountain Delay");

    let v = r
        .pending_selection_view()
        .expect("select face-up [Dark Masters] Digimon from security");
    let non_pass: Vec<u16> = v
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&a| a != digimon_engine::action::space::PASS)
        .collect();
    assert_eq!(
        non_pass.len(),
        1,
        "only the FACE-UP [Dark Masters] Digimon is selectable (face-down excluded)"
    );
    r.execute_action(v.selecting_player, non_pass[0])
        .expect("play DM-UP from security");

    // Spiral Mountain trashed; DM-UP entered P0's battle area AND SURVIVED P1's turn end!
    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "DM-UP",
        "played Dark Master must survive opponent's turn end into controller's turn"
    );
    assert_eq!(r.security_count(0), 1, "DM-DOWN remains in security");

    // Now it is P0's turn 3. End P0's turn -> DM-UP is deleted at end of YOUR turn!
    r.pass_turn();
    let _ = r.auto_resolve();
    assert_eq!(
        r.battle_area_size(0),
        0,
        "played Dark Master must be deleted at the end of controller's (P0's) turn"
    );
}

#[test]
fn ex10_072_security_plays_dm_adds_self_to_hand_and_deletes_at_turn_end() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-072")
        .expect("EX10-072 in pack")
        .add_card(make_dark_master("DM-TRASH", "Piedmon", CardColor::Purple))
        .add_card(make_plain_mon("OPP-ATK", CardColor::Red))
        .add_card(make_plain_mon("FILLER", CardColor::Blue))
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
        .security(0, &["EX10-072"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    r.inject_trash(0, "DM-TRASH");
    let atk = r.place_on_field(1, "OPP-ATK", Some(0));

    r.pass_turn(); // P1 starts turn with +3 memory and attacks P0's security
    r.attack_player(atk, 0, false);

    let v = r
        .pending_selection_view()
        .expect("EX10-072 [Security] prompts play [Dark Masters] from hand/trash");
    r.execute_action(v.selecting_player, v.valid_action_ids[0])
        .expect("play DM-TRASH");
    let _ = r.auto_resolve();

    assert_eq!(r.battle_area_size(0), 1, "DM-TRASH played to battle area");
    assert!(
        r.game.players[0]
            .hand
            .iter()
            .any(|c| c.card_id(&r.game.card_data) == "EX10-072"),
        "Spiral Mountain added to defender's hand"
    );

    // "At turn end, delete the Digimon this effect played" -> deleted at end of P1's turn!
    r.end_turn();
    let _ = r.auto_resolve();
    assert_eq!(
        r.battle_area_size(0),
        0,
        "Dark Master played by [Security] must be deleted at turn end"
    );
}

#[test]
fn ex10_072_security_decline_still_adds_self_to_hand() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-072")
        .expect("EX10-072 in pack")
        .add_card(make_dark_master("DM-TRASH", "Piedmon", CardColor::Purple))
        .add_card(make_plain_mon("OPP-ATK", CardColor::Red))
        .add_card(make_plain_mon("FILLER", CardColor::Blue))
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
        .security(0, &["EX10-072"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    r.inject_trash(0, "DM-TRASH");
    let atk = r.place_on_field(1, "OPP-ATK", Some(0));

    r.end_turn();
    r.attack_player(atk, 0, false);
    r.decline_prompt().expect("decline playing DM-TRASH");
    let _ = r.auto_resolve();

    assert_eq!(r.battle_area_size(0), 0, "no Digimon played");
    assert!(
        r.game.players[0]
            .hand
            .iter()
            .any(|c| c.card_id(&r.game.card_data) == "EX10-072"),
        "Spiral Mountain is STILL added to hand even when play is declined"
    );
}
