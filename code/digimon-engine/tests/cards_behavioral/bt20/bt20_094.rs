//! BT20-094 Emperor Dragon of Calamity — Option, Red/Purple, Cost 3.
//!
//! - [Main] You may play 1 [Free] trait Digimon card from your trash with the
//!   play cost reduced by 5. Then, place this card in the battle area.
//! - [All Turns] When your opponent's security stack is removed from, <Delay>
//!   ・You may play 1 [Imperialdramon: Dragon Mode] from any of your
//!   [Imperialdramon: Fighter Mode]'s digivolution cards without paying the cost.
//! - [Security] You may play 1 level 3 Digimon card with the [Free] trait from
//!   your hand or trash without paying the cost. Then, add this card to the hand.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};

const ID: &str = "BT20-094";

fn digi(id: &str, name: &str, lv: u8, cost: u16, colors: &[CardColor], traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(lv);
    c.dp = Some(5000);
    c.play_cost = cost;
    c.colors = colors.to_vec();
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn bt20_094_main_plays_free_digimon_from_trash_at_minus_5_and_places_self_as_delay() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-094 production YAML")
        .add_card(digi("COLORS", "Color Anchor", 4, 4, &[CardColor::Red, CardColor::Purple], &[]))
        .add_card(digi("FREE-TRASH", "Paildramon", 5, 7, &[CardColor::Red], &["Free"]))
        .add_card(digi("NON-FREE", "NonFree", 5, 7, &[CardColor::Red], &["Vaccine"]))
        .add_card(digi("FILL", "Filler", 3, 3, &[CardColor::Red], &[]))
        .hand(0, &[ID])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    r.place_on_field(0, "COLORS", Some(0));
    r.inject_trash(0, "FREE-TRASH");
    r.inject_trash(0, "NON-FREE");

    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid, "use BT20-094");
    let cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(cands, vec!["FREE-TRASH".to_string()]);
    r.choose_prompt_card("FREE-TRASH", None)
        .expect("play FREE-TRASH at cost 7-5=2");
    r.auto_resolve().expect("finish");

    // Memory: 10 - 3 (option) - 2 (7-5) = 5.
    assert_eq!(r.memory(), 5);
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "FREE-TRASH"));
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == ID));
}

#[test]
fn bt20_094_security_plays_lv3_free_from_hand_or_trash_and_adds_self_to_hand_even_on_decline() {
    for accept in [true, false] {
        let mut r = DebugRunner::builder()
            .dsl_card(ID)
            .expect("BT20-094 production YAML")
            .add_card(digi("FREE3", "Veemon", 3, 3, &[CardColor::Blue], &["Free"]))
            .add_card(digi("FREE4", "ExVeemon", 4, 4, &[CardColor::Red], &["Free"]))
            .add_card(digi("ATK", "Attacker", 4, 4, &[CardColor::Red], &[]))
            .add_card(digi("FILL", "Filler", 3, 3, &[CardColor::Red], &[]))
            .hand(1, &["FREE3", "FREE4"])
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
        if accept {
            let cands: Vec<String> = r
                .prompt_card_candidates()
                .into_iter()
                .map(|(_, id)| id)
                .collect();
            assert_eq!(cands, vec!["FREE3".to_string()]);
            r.choose_prompt_card("FREE3", None).expect("play FREE3 free");
        } else {
            r.execute_action(1, PASS).expect("decline play");
        }
        r.auto_resolve().expect("finish");

        assert_eq!(
            r.game.players[1]
                .battle_area
                .iter()
                .any(|p| p.top_card().card_id(&r.game.card_data) == "FREE3"),
            accept
        );
        assert!(r.game.players[1]
            .hand
            .iter()
            .any(|c| c.card_id(&r.game.card_data) == ID));
    }
}
