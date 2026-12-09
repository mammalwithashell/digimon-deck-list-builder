//! BT15-008 Muchomon — behavioral tests.
//!
//! Printed:
//!   [Your Turn] [Once Per Turn] When one of your red Digimon attacks a
//!     player, <Draw 1>.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

fn mon(id: &str, level: u8, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.dp = Some(dp);
    c
}

#[test]
fn bt15_008_draws_once_per_turn_when_own_red_digimon_attacks_player() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT15-008")
        .expect("BT15-008 loads")
        .add_card(mon("RED-ATK-1", 4, CardColor::Red, 6000))
        .add_card(mon("RED-ATK-2", 4, CardColor::Red, 6000))
        .add_card(mon("BLUE-ATK", 4, CardColor::Blue, 6000))
        .add_card(mon("OPP-DEF", 4, CardColor::Blue, 1000))
        .add_card(mon("SEC-CARD", 3, CardColor::Blue, 1000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(1, &["SEC-CARD"; 3])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.game.turn_count = 2;

    let _mucho = r.place_on_field(0, "BT15-008", Some(0));
    let red1 = r.place_on_field(0, "RED-ATK-1", Some(0));
    let red2 = r.place_on_field(0, "RED-ATK-2", Some(0));
    let blue = r.place_on_field(0, "BLUE-ATK", Some(0));
    let opp_def = r.place_on_field(1, "OPP-DEF", Some(0));

    let hand_0 = r.hand_size(0);

    // Blue Digimon attacking player must NOT trigger Muchomon.
    let _ = r.attack_player(blue, 1, false);
    assert_eq!(r.hand_size(0), hand_0, "non-red attacker must not trigger <Draw 1>");

    // Red Digimon attacking an opponent Digimon must NOT trigger Muchomon.
    let _ = r.attack_digimon(red1, opp_def, false);
    assert_eq!(r.hand_size(0), hand_0, "attacking a Digimon must not trigger <Draw 1>");

    // Red Digimon attacking player triggers <Draw 1>.
    let _ = r.attack_player(red2, 1, false);
    assert_eq!(r.hand_size(0), hand_0 + 1, "red Digimon attacking player must trigger <Draw 1>");

    // Second red attack on same turn respects [Once Per Turn].
    r.game.unsuspend(red2);
    let _ = r.attack_player(red2, 1, false);
    assert_eq!(r.hand_size(0), hand_0 + 1, "[Once Per Turn] prevents a second draw");
}
