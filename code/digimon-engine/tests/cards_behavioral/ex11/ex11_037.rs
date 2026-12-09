//! EX11-037 Espimon — Digimon, Lv.3, Black/Blue, DP 1000, Cost 3
//! (Cyborg, LIBERATOR).
//!
//! Printed:
//! - Standard digivolve: Black Lv.2 / Cost 1 OR Blue Lv.2 / Cost 1.
//! - Alt digivolve: [Digivolve] [Kapurimon]: Cost 0.
//! - [When Moving] [On Play] Flip your opponent's top face-down security card
//!   face up. If this effect didn't flip, <Draw 1> and gain 1 memory.
//! - Inherited: <Jamming>

use crate::alt_digivolve_support::*;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword};

const ID: &str = "EX11-037";

fn digimon(id: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Black];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 3;
    c
}

#[test]
fn ex11_037_digivolve_routes_and_cost_choice() {
    assert_single_route(ID, base("K2", "Black Egg", 2, &[BLACK], &[]), 1);
    assert_single_route(ID, base("B2", "Blue Egg", 2, &[BLUE], &[]), 1);
    assert_single_route(ID, base("KAP-R", "Kapurimon", 2, &[RED], &[]), 0);
    assert_cost_choice(ID, base("KAP-K", "Kapurimon", 2, &[BLACK], &[]), 0, 1);
    assert_not_offered(ID, base("R2", "Red Egg", 2, &[RED], &[]));
}

#[test]
fn ex11_037_on_play_flips_opp_top_face_down_security_without_draw_or_memory() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-037 YAML loads")
        .add_card(digimon("SEC-BOT", 3, 2000))
        .add_card(digimon("SEC-TOP", 3, 2000))
        .add_card(digimon("FILL", 3, 2000))
        .security(1, &["SEC-BOT", "SEC-TOP"])
        .hand(0, &[ID])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let sec_bot = r.game.players[1].security[0].card_index;
    let sec_top = r.game.players[1].security[1].card_index;

    r.play(0, 0).expect("Espimon plays");
    r.auto_resolve().expect("resolve");

    assert!(
        r.game.players[1].face_up_security.contains(&sec_top),
        "opponent's top face-down security card must flip face up"
    );
    assert!(
        !r.game.players[1].face_up_security.contains(&sec_bot),
        "lower face-down security card must stay face down"
    );
    assert_eq!(r.hand_size(0), 0, "must NOT draw when a security card was flipped");
    assert_eq!(r.memory(), 2, "must NOT gain 1 memory (5 - 3 play cost = 2)");
}

#[test]
fn ex11_037_on_play_draws_1_and_gains_1_memory_when_no_face_down_opp_security() {
    // Case A: opponent has 0 security cards.
    let mut r_empty = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-037 YAML loads")
        .add_card(digimon("FILL", 3, 2000))
        .hand(0, &[ID])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(5)
        .start();
    r_empty.skip_mulligan();
    r_empty.game.turn_count = 1;
    r_empty.game.current_phase = GamePhase::Main;

    r_empty.play(0, 0).expect("Espimon plays");
    r_empty.auto_resolve().expect("resolve");
    assert_eq!(r_empty.hand_size(0), 1, "must draw 1 when opp security is empty");
    assert_eq!(r_empty.memory(), 3, "5 - 3 play cost + 1 memory = 3");

    // Case B: opponent's security cards are all already face up.
    let mut r_all_up = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-037 YAML loads")
        .add_card(digimon("SEC-UP", 3, 2000))
        .add_card(digimon("FILL", 3, 2000))
        .security(1, &["SEC-UP"])
        .hand(0, &[ID])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(5)
        .start();
    r_all_up.skip_mulligan();
    r_all_up.game.turn_count = 1;
    r_all_up.game.current_phase = GamePhase::Main;
    let sec_up = r_all_up.game.players[1].security[0].card_index;
    r_all_up.game.players[1].face_up_security.insert(sec_up);

    r_all_up.play(0, 0).expect("Espimon plays");
    r_all_up.auto_resolve().expect("resolve");
    assert_eq!(r_all_up.hand_size(0), 1, "must draw 1 when all opp security is already face up");
    assert_eq!(r_all_up.memory(), 3, "5 - 3 play cost + 1 memory = 3");
}

#[test]
fn ex11_037_when_moving_flips_opp_top_face_down_security() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-037 YAML loads")
        .add_card(digimon("SEC-1", 3, 2000))
        .add_card(digimon("FILL", 3, 2000))
        .security(1, &["SEC-1"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;

    let sec_idx = r.game.players[1].security[0].card_index;
    r.place_in_breeding(0, ID);
    assert!(r.move_from_breeding(0));
    r.auto_resolve().expect("resolve When Moving");

    assert!(
        r.game.players[1].face_up_security.contains(&sec_idx),
        "[When Moving] must flip opponent's top face-down security card face up"
    );
    assert_eq!(r.hand_size(0), 0);
    assert_eq!(r.memory(), 5);
}

#[test]
fn ex11_037_inherited_grants_jamming() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-037 YAML loads")
        .add_card(digimon("HOST", 4, 4000))
        .deck(0, &["HOST"; 8])
        .start();
    r.skip_mulligan();

    let host = r.place_stack(0, &[ID, "HOST"]);
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(host, Keyword::Jamming));
}
