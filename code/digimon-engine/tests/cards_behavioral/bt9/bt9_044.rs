//! BT9-044 Magnamon (X Antibody) — Digimon, Lv.6, Yellow/Blue, DP 11000, Cost 12.
//!
//! Printed:
//!   [Digivolve] [Magnamon]: Cost 4
//!   [Opponent's Turn] When an opponent's Digimon attacks, if a card with the
//!   [Armor Form] trait or [X Antibody] is in this Digimon's digivolution
//!   cards, you may switch the target of an attack to this Digimon.
//!   [All Turns] When this Digimon would be deleted, you may place the top card
//!   of this Digimon on top of your security stack face down to prevent that
//!   deletion.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT9-044";

fn digimon(id: &str, name: &str, color: CardColor, lv: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, lv);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.dp = Some(dp);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT9-044 compiles")
        .add_card(digimon("MAGNA4", "Magnamon", CardColor::Blue, 4, 7000, &["Armor Form"]))
        .add_card(digimon("OPP-ATK", "Opp Attacker", CardColor::Red, 4, 6000, &[]))
        .add_card(digimon("FILL", "Filler", CardColor::Yellow, 3, 2000, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .security(0, &["FILL", "FILL"])
        .memory(10)
}

#[test]
fn bt9_044_alt_digivolves_onto_magnamon_for_4() {
    let mut r = base().hand(0, &[ID]).start();
    r.skip_mulligan();
    let host = r.place_on_field(0, "MAGNA4", Some(0));
    let before = r.memory();

    r.game.decode_action(encode_digivolve(0, host.index as u16), 0);
    assert_eq!(before - r.memory(), 4);
}

#[test]
fn bt9_044_redirects_opponent_attack_when_armor_form_in_sources() {
    let mut r = base().start();
    r.skip_mulligan();
    r.place_stack(0, &["MAGNA4", ID]);
    r.end_turn();
    r.auto_resolve().ok();
    assert_eq!(r.turn_player(), 1);
    let opp_atk = r.place_on_field(1, "OPP-ATK", Some(0));
    let sec_before = r.security_count(0);

    r.attack_player(opp_atk, 0, false);
    assert!(r.pending_is_optional(), "redirect offered to P0");
    r.accept_optional_trigger().unwrap();
    r.auto_resolve().unwrap();

    // Attack redirected into 11000 DP Magnamon X; 6000 DP attacker deleted, security untouched.
    assert_eq!(r.security_count(0), sec_before);
    assert_eq!(r.battle_area_size(1), 0);
}

#[test]
fn bt9_044_prevents_deletion_by_placing_top_card_face_down_on_top_of_security() {
    let mut r = base().start();
    r.skip_mulligan();
    let host = r.place_stack(0, &["MAGNA4", ID]);
    let sec_before = r.security_count(0);

    r.game.delete_permanent_with_effects(host);
    assert!(r.pending_is_optional(), "deletion prevention offered");
    r.accept_optional_trigger().unwrap();
    r.auto_resolve().unwrap();

    // Permanent stays in play with MAGNA4 now on top; BT9-044 placed face down on top of security.
    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "MAGNA4"
    );
    assert_eq!(r.security_count(0), sec_before + 1);
    let top_sec = r.game.players[0].security.last().expect("top security card");
    assert_eq!(top_sec.card_id(&r.game.card_data), ID);
}
