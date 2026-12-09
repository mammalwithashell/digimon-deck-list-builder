//! BT20-075 Loudmon — Digimon, Lv.5, Purple/Red, DP 8000, Cost 8 (Cyborg, LIBERATOR, Dark Dragon).
//!
//! - Evo: Purple Lv.4 / cost 4; Red Lv.4 / cost 4; Lv.4 w/[Dark Dragon]/[Evil Dragon]: cost 3.
//! - [On Play] [When Digivolving] Trash 2 cards in your hand. Then, for the
//!   turn, 1 of your Digimon gains <Raid> and <Piercing> and gets +4000 DP.
//! - Inherited: [Your Turn] While you have 4 or fewer cards in your hand, all
//!   of your Digimon with the [Dark Dragon] or [Evil Dragon] trait gain
//!   <Security A. +1>.

use crate::alt_digivolve_support::*;
use digimon_engine::action::space::ATTACK_START;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword};

const ID: &str = "BT20-075";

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
fn bt20_075_alt_digivolve_routes_and_cost_choice() {
    assert_single_route(ID, base("P4", "Purple Champ", 4, &[PURPLE], &["Beast"]), 4);
    assert_single_route(ID, base("R4", "Red Champ", 4, &[RED], &["Beast"]), 4);
    assert_single_route(ID, base("DD4", "Blue DarkD", 4, &[BLUE], &["Dark Dragon"]), 3);
    assert_single_route(ID, base("ED4", "Blue EvilD", 4, &[BLUE], &["Evil Dragon"]), 3);
    assert_cost_choice(ID, base("PDD4", "Purple DarkD", 4, &[PURPLE], &["Dark Dragon"]), 3, 4);
    assert_not_offered(ID, base("B4", "Blue Champ", 4, &[BLUE], &["Beast"]));
}

#[test]
fn bt20_075_on_play_trashes_2_then_grants_raid_piercing_and_4000_dp_for_turn() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-075 production YAML")
        .add_card(digi("ALLY", "Ally", 4, 5000, &["Dark Dragon"]))
        .add_card(digi("D1", "Discard 1", 3, 2000, &[]))
        .add_card(digi("D2", "Discard 2", 3, 2000, &[]))
        .add_card(digi("FILL", "Filler", 3, 2000, &[]))
        .hand(0, &[ID, "D1", "D2"])
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let ally = r.place_on_field(0, "ALLY", Some(0));
    r.play(0, 0).expect("play BT20-075");

    r.choose_prompt_card("D1", None).expect("trash 1st card");
    r.choose_prompt_card("D2", None).expect("trash 2nd card");
    assert_eq!(r.trash_size(0), 2);

    r.execute_action(0, ATTACK_START + ally.index as u16)
        .expect("buff ALLY");
    assert!(r.game.has_keyword(ally, Keyword::Raid));
    assert!(r.game.has_keyword(ally, Keyword::Piercing));
    assert_eq!(r.effective_dp(ally), Some(9000));

    // Expires at end of turn.
    r.end_turn();
    assert!(!r.game.has_keyword(ally, Keyword::Raid));
    assert!(!r.game.has_keyword(ally, Keyword::Piercing));
    assert_eq!(r.effective_dp(ally), Some(5000));
}

#[test]
fn bt20_075_inherited_grants_sa_plus_1_to_dark_and_evil_dragons_only_while_hand_lte_4() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-075 production YAML")
        .add_card(digi("HOST", "HeavyMetaldramon", 6, 12000, &["Evil Dragon"]))
        .add_card(digi("DARKD", "Punkmon", 4, 5000, &["Dark Dragon"]))
        .add_card(digi("PLAIN", "Plain", 4, 5000, &["Beast"]))
        .add_card(digi("FILL", "Filler", 3, 2000, &[]))
        .hand(0, &["FILL", "FILL", "FILL", "FILL"])
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let host = r.place_stack(0, &[ID, "HOST"]);
    let darkd = r.place_on_field(0, "DARKD", Some(0));
    let plain = r.place_on_field(0, "PLAIN", Some(0));
    r.game.tick_declarative_effects();

    assert!(r.game.has_security_attack_change(host));
    assert!(r.game.has_security_attack_change(darkd));
    assert!(!r.game.has_security_attack_change(plain));

    // 5 cards in hand disables the aura.
    r.add_to_hand(0, "FILL");
    r.game.tick_declarative_effects();
    assert!(!r.game.has_security_attack_change(host));
    assert!(!r.game.has_security_attack_change(darkd));
}
