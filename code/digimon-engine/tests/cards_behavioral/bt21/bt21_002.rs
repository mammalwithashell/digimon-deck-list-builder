//! BT21-002 Gurimon — Digi-Egg, Lv.2, Red, Cost 0.
//! Traits: Lesser, Hero.
//!
//! Inherited Effect:
//! [When Attacking] [Once Per Turn] If this Digimon has [Gammamon] in its text
//! or the [Hero] trait, <Draw 1>.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::CardKind;

fn make_non_digimon_sec(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.dp = None;
    c.level = None;
    c
}

fn make_gammamon_text_digimon(id: &str) -> CardData {
    let mut c = make_test_card(id, "BetelTest");
    c.level = Some(4);
    c.dp = Some(6000);
    c.effect_text = "If this Digimon has [Gammamon] in its text.".to_string();
    c
}

fn make_hero_digimon(id: &str) -> CardData {
    let mut c = make_test_card(id, "HeroTest");
    c.level = Some(3);
    c.dp = Some(4000);
    c.traits = vec!["Hero".to_string()];
    c
}

fn make_plain_digimon(id: &str) -> CardData {
    let mut c = make_test_card(id, "PlainTest");
    c.level = Some(3);
    c.dp = Some(4000);
    c
}

#[test]
fn bt21_002_inherited_draws_1_when_gammamon_text_carrier_attacks_and_is_opt() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-002")
        .expect("BT21-002 registered")
        .add_card(make_gammamon_text_digimon("CARRIER"))
        .add_card(make_non_digimon_sec("SEC"))
        .add_card(make_plain_digimon("FILLER"))
        .security(1, &["SEC", "SEC"])
        .deck(0, &["FILLER", "FILLER", "FILLER"])
        .deck(1, &["FILLER"])
        .memory(5)
        .start();

    let carrier = r.place_stack(0, &["BT21-002", "CARRIER"]);
    let hand_before = r.hand_size(0);

    r.attack_player(carrier, 1, false);
    let _ = r.auto_resolve();
    assert_eq!(r.hand_size(0), hand_before + 1, "draws 1 on first attack");

    // Second attack same turn: [Once Per Turn] must not draw again.
    r.game.players[0].battle_area[carrier.index as usize].is_suspended = false;
    r.attack_player(carrier, 1, false);
    let _ = r.auto_resolve();
    assert_eq!(r.hand_size(0), hand_before + 1, "OPT prevents second draw same turn");
}

#[test]
fn bt21_002_inherited_draws_1_when_hero_trait_carrier_attacks() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-002")
        .expect("BT21-002 registered")
        .add_card(make_hero_digimon("HERO"))
        .add_card(make_non_digimon_sec("SEC"))
        .add_card(make_plain_digimon("FILLER"))
        .security(1, &["SEC"])
        .deck(0, &["FILLER", "FILLER"])
        .deck(1, &["FILLER"])
        .memory(5)
        .start();

    let carrier = r.place_stack(0, &["BT21-002", "HERO"]);
    let hand_before = r.hand_size(0);

    r.attack_player(carrier, 1, false);
    let _ = r.auto_resolve();
    assert_eq!(r.hand_size(0), hand_before + 1, "draws 1 when carrier has [Hero] trait");
}

#[test]
fn bt21_002_inherited_does_not_draw_when_carrier_lacks_gammamon_text_and_hero_trait() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-002")
        .expect("BT21-002 registered")
        .add_card(make_plain_digimon("PLAIN"))
        .add_card(make_non_digimon_sec("SEC"))
        .add_card(make_plain_digimon("FILLER"))
        .security(1, &["SEC"])
        .deck(0, &["FILLER", "FILLER"])
        .deck(1, &["FILLER"])
        .memory(5)
        .start();

    let carrier = r.place_stack(0, &["BT21-002", "PLAIN"]);
    let hand_before = r.hand_size(0);

    r.attack_player(carrier, 1, false);
    let _ = r.auto_resolve();
    assert_eq!(r.hand_size(0), hand_before, "no draw without [Gammamon] text or [Hero] trait");
}
