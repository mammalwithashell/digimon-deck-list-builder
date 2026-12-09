//! ST12-09 Volcanomon — Lv.5 Red/Black Digimon, Cost 8, DP 9000.
//!
//! Printed:
//! - <Blocker>
//! - Inherited: <Security Attack +1>

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const ID: &str = "ST12-09";

fn mon(id: &str, name: &str, level: u8, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = 5;
    c
}

#[test]
fn st12_09_has_blocker_as_top_card_and_not_security_attack_plus() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST12-09 loads")
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let volc = r.place_on_field(0, ID, Some(0));
    r.game.tick_declarative_effects();
    assert!(
        r.game.has_keyword(volc, Keyword::Blocker),
        "ST12-09 must have <Blocker> while on top"
    );
    assert_eq!(
        r.game.effective_security_strike(volc),
        1,
        "ST12-09 must not grant itself its inherited <Security Attack +1>"
    );
}

#[test]
fn st12_09_inherited_grants_security_attack_plus_1_without_blocker() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST12-09 loads")
        .add_card(mon("HOST", "Gankoomon", 6, CardColor::Black, 11000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let host = r.place_stack(0, &[ID, "HOST"]);
    r.game.tick_declarative_effects();
    assert_eq!(
        r.game.effective_security_strike(host),
        2,
        "ST12-09 inherited must grant <Security Attack +1> (base 1 -> 2)"
    );
    assert!(
        !r.game.has_keyword(host, Keyword::Blocker),
        "ST12-09 face-up <Blocker> must not be inherited"
    );
}
