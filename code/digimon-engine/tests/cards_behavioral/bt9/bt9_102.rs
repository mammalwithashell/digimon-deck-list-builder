//! BT9-102 Attack of the Heavy Mobile Digimon! — Option, Black, Cost 0.
//!
//! Printed:
//!   [Main] You may trash 1 card with the [Cyborg] or [Machine] trait from your
//!   hand to have all of your level 6 Digimon with the [Machine] trait gain
//!   <Rush> and "[On Play] If this Digimon has a digivolution card, <Blitz>"
//!   for the turn.
//!   [Security] You may trash 1 card with the [Cyborg] or [Machine] trait in
//!   your hand to delete 1 of your opponent's Digimon whose play cost less than
//!   or equal to the trashed card's play cost.

use digimon_engine::action::space::PLAY_HAND_START;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const ID: &str = "BT9-102";

fn digimon(id: &str, name: &str, color: CardColor, lv: u8, cost: u16, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, lv);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.play_cost = cost;
    c.dp = Some(6000);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT9-102 compiles")
        .add_card(digimon("BLK-COLOR", "Black Base", CardColor::Black, 3, 3, &[]))
        .add_card(digimon("CYB5", "Megadramon", CardColor::Black, 5, 7, &["Cyborg"]))
        .add_card(digimon("MACH6", "Machinedramon", CardColor::Black, 6, 12, &["Machine"]))
        .add_card(digimon("OPP-C7", "Opp Cost 7", CardColor::Red, 5, 7, &[]))
        .add_card(digimon("OPP-C8", "Opp Cost 8", CardColor::Red, 5, 8, &[]))
        .add_card(digimon("FILL", "Filler", CardColor::Black, 3, 3, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
}

#[test]
fn bt9_102_main_trashes_cyborg_and_grants_rush_to_existing_and_later_lv6_machine() {
    let mut r = base().hand(0, &[ID, "CYB5"]).start();
    r.skip_mulligan();
    r.place_on_field(0, "BLK-COLOR", Some(0));
    let mach_existing = r.place_on_field(0, "MACH6", Some(0));

    r.game.decode_action(PLAY_HAND_START, 0);
    r.choose_prompt_card("CYB5", None).unwrap();
    r.auto_resolve().unwrap();

    r.game.tick_declarative_effects();
    assert!(
        r.game.has_keyword(mach_existing, Keyword::Rush),
        "Lv.6 Machine Digimon gains <Rush>"
    );
    let mach_later = r.place_on_field(0, "MACH6", None);
    r.game.tick_declarative_effects();
    assert!(
        r.game.has_keyword(mach_later, Keyword::Rush),
        "later-played Lv.6 Machine Digimon also gains <Rush> for the turn"
    );
}

#[test]
fn bt9_102_security_trashes_cyborg_to_delete_opp_digimon_with_cost_lte_trashed() {
    let mut r = base().hand(1, &["CYB5"]).security(1, &[ID]).start();
    r.skip_mulligan();
    let atk = r.place_on_field(0, "OPP-C8", Some(0));
    r.place_on_field(0, "OPP-C7", Some(0));

    r.attack_player(atk, 1, false);
    r.choose_prompt_card("CYB5", None).unwrap();
    let cands: Vec<String> = r.prompt_card_candidates().into_iter().map(|(_, id)| id).collect();
    assert!(cands.contains(&"OPP-C7".to_string()));
    assert!(!cands.contains(&"OPP-C8".to_string()));
    r.choose_prompt_card("OPP-C7", None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(0), 1, "OPP-C7 deleted, OPP-C8 remains");
}
