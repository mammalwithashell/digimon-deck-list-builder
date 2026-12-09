//! BT15-025 Seadramon — behavioral tests.
//!
//! Printed:
//!   <Rush>
//!   Inherited: <Jamming>

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

fn mon(id: &str, level: u8, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.dp = Some(dp);
    c
}

#[test]
fn bt15_025_grants_rush_on_field_and_inherited_jamming() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT15-025")
        .expect("BT15-025 loads")
        .add_card(mon("HOST-5", 5, CardColor::Blue, 7000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();

    let seadra = r.place_on_field(0, "BT15-025", Some(0));
    assert!(
        r.game.has_keyword(seadra, Keyword::Rush),
        "Seadramon must have <Rush>"
    );
    assert!(
        !r.game.has_keyword(seadra, Keyword::Jamming),
        "<Jamming> is inherited only and must not apply when Seadramon is the top card"
    );

    let host = r.place_stack(0, &["BT15-025", "HOST-5"]);
    assert!(
        r.game.has_keyword(host, Keyword::Jamming),
        "Seadramon as a digivolution card must grant <Jamming>"
    );
    assert!(
        !r.game.has_keyword(host, Keyword::Rush),
        "<Rush> is face-up only and must not be inherited"
    );
}
