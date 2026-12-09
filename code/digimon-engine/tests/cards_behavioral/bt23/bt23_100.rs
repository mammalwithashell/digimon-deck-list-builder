//! BT23-100 Hudie Net Café — Option, White, Cost 3. Traits: Hudie, CS.
//! While you have a [CS] Digimon or Tamer on field, ignore color requirements.
//! [Main] <Draw 1>. Then, place this card in the battle area.
//! [Main] <Delay>: You may free-play 1 [CS] Tamer from hand.
//! [Security] May free-play 1 Lv.3 [CS] Digimon from hand or trash; then place in battle area.

use digimon_engine::action::space::PLAY_HAND_START;
use digimon_engine::build_action_mask;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT23-100";

fn digimon(id: &str, color: CardColor, lv: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(lv);
    c.dp = Some(1000 * lv as i32);
    c.play_cost = lv as u16;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn tamer(id: &str, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![color];
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-100 loads")
        .add_card(digimon("RED-CS-3", CardColor::Red, 3, &["CS"]))
        .add_card(digimon("RED-CS-4", CardColor::Red, 4, &["CS"]))
        .add_card(digimon("RED-PLAIN", CardColor::Red, 3, &[]))
        .add_card(tamer("CS-TAMER", CardColor::Green, &["CS"]))
        .add_card(tamer("PLAIN-TAMER", CardColor::Green, &[]))
        .add_card(digimon("FILL", CardColor::Red, 3, &[]))
}

#[test]
fn bt23_100_color_ignore_main_draw_place_and_delay_plays_cs_tamer() {
    let mut r = builder()
        .hand(0, &[ID, "CS-TAMER", "PLAIN-TAMER"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(10)
        .start();

    // Without a White or [CS] permanent on field, White Option is masked off.
    r.place_on_field(0, "RED-PLAIN", Some(0));
    let mask_blocked = build_action_mask(&r.game, 0);
    assert!(mask_blocked[PLAY_HAND_START as usize] < 0.5, "blocked off-color without CS");

    // Place a Red [CS] Digimon -> color requirement ignored -> playable.
    r.place_on_field(0, "RED-CS-3", Some(0));
    let mask_ok = build_action_mask(&r.game, 0);
    assert!(mask_ok[PLAY_HAND_START as usize] > 0.5, "playable with [CS] Digimon");

    let hand_before = r.hand_size(0); // 3
    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid);
    let _ = r.auto_resolve();
    // Played 1 (-1), Drew 1 (+1) => still 3 cards in hand; Net Café placed on field.
    assert_eq!(r.hand_size(0), hand_before);
    let cafe = r.perm_handle(0, 2);

    // Advance to next own turn -> activate [Main] <Delay> -> play CS-TAMER free.
    r.end_turn();
    r.end_turn();
    r.set_phase(digimon_engine::enums::GamePhase::Main);
    r.game.memory = 5;
    assert!(r.game.activate_delayed_option_main(cafe));
    let cands: Vec<String> = r.prompt_card_candidates().into_iter().map(|(_, id)| id).collect();
    assert_eq!(cands, vec!["CS-TAMER".to_string()]);
    r.choose_prompt_card("CS-TAMER", None).expect("play CS-TAMER");
    let _ = r.auto_resolve();

    let field: Vec<&str> = r.game.players[0]
        .battle_area
        .iter()
        .map(|p| p.top_card().card_id(&r.game.card_data))
        .collect();
    assert!(field.contains(&"CS-TAMER"));
    assert!(!field.contains(&ID), "Delay trashed Net Café");
}

#[test]
fn bt23_100_security_plays_lv3_cs_digimon_from_trash_and_places_in_battle_area() {
    let mut r = builder()
        .security(1, &[ID])
        .hand(1, &["RED-CS-4"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(3)
        .start();

    r.inject_trash(1, "RED-CS-3");
    let atk = r.place_on_field(0, "RED-PLAIN", Some(0));
    let _ = r.attack_player(atk, 1, false);

    // Only Lv.3 CS Digimon (RED-CS-3 from trash) offered; RED-CS-4 excluded.
    let cands: Vec<String> = r.prompt_card_candidates().into_iter().map(|(_, id)| id).collect();
    assert_eq!(cands, vec!["RED-CS-3".to_string()]);
    r.choose_prompt_card("RED-CS-3", None).expect("play RED-CS-3");
    let _ = r.auto_resolve();

    let p1_field: Vec<&str> = r.game.players[1]
        .battle_area
        .iter()
        .map(|p| p.top_card().card_id(&r.game.card_data))
        .collect();
    assert!(p1_field.contains(&"RED-CS-3"));
    assert!(p1_field.contains(&ID));
}
