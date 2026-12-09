//! EX11-039 HoverEspimon — Digimon, Lv.4, Black/Blue, DP 5000, Cost 4 (Cyborg, LIBERATOR).
//!
//! Printed:
//! - Standard digivolve: Black Lv.3 / Cost 3 OR Blue Lv.3 / Cost 3.
//! - Alt digivolve: [Digivolve] Lv.3 w/[Cyborg]/[Machine] trait: Cost 2.
//! - [When Digivolving] If you have 1 or fewer Tamers, you may play 1 [Altea]
//!   from your hand without paying the cost.
//! - Inherited: <Jamming>

use crate::alt_digivolve_support::*;
use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword, PlaySource};
use digimon_engine::selection::SelectionKind;

const ID: &str = "EX11-039";

#[test]
fn ex11_039_digivolve_routes_and_cost_choice() {
    assert_single_route(ID, base("K3", "Black Rookie", 3, &[BLACK], &["Beast"]), 3);
    assert_single_route(ID, base("B3", "Blue Rookie", 3, &[BLUE], &["Beast"]), 3);
    assert_single_route(ID, base("CYB3", "Red Cyborg", 3, &[RED], &["Cyborg"]), 2);
    assert_single_route(ID, base("MAC3", "Green Machine", 3, &[GREEN], &["Machine"]), 2);
    assert_cost_choice(ID, base("KCYB3", "Black Cyborg", 3, &[BLACK], &["Cyborg"]), 2, 3);
    assert_not_offered(ID, base("R3", "Red Beast", 3, &[RED], &["Beast"]));
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Black];
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c
}

#[test]
fn ex11_039_when_digivolving_plays_altea_when_at_most_1_tamer() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-039 YAML loads")
        .add_card(base("BASE3", "Black Lv3", 3, &[BLACK], &["Beast"]))
        .add_card(tamer("ALTEA", "Altea"))
        .add_card(tamer("OTHER", "Other Tamer"))
        .add_card(base("F", "Filler", 3, &[BLACK], &["Beast"]))
        .hand(0, &[ID, "ALTEA", "OTHER"])
        .deck(0, &["F"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    let host = r.place_on_field(0, "BASE3", Some(0));
    r.game.enter_main_phase();

    assert!(r.game.digivolve_from_hand(0, 0, host.index as usize, PlaySource::ByHand));
    let view = r.pending_selection_view().expect("Altea hand play prompt");
    assert_eq!(view.kind, SelectionKind::Hand);
    assert!(view.is_optional);
    let picks: Vec<u16> = view.valid_action_ids.iter().copied().filter(|&a| a != PASS).collect();
    assert_eq!(picks.len(), 1, "only [Altea] offered");
    r.execute_action(0, picks[0]).unwrap();
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "ALTEA"));
}

#[test]
fn ex11_039_does_not_offer_altea_with_2_tamers_and_grants_inherited_jamming() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-039 YAML loads")
        .add_card(base("BASE3", "Black Lv3", 3, &[BLACK], &["Beast"]))
        .add_card(base("HOST5", "Black Lv5", 5, &[BLACK], &["Cyborg"]))
        .add_card(tamer("ALTEA", "Altea"))
        .add_card(tamer("OTHER", "Other Tamer"))
        .add_card(base("F", "Filler", 3, &[BLACK], &["Beast"]))
        .hand(0, &[ID, "ALTEA"])
        .deck(0, &["F"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    let host = r.place_on_field(0, "BASE3", Some(0));
    r.place_on_field(0, "OTHER", Some(0));
    r.place_on_field(0, "OTHER", Some(0));
    r.game.enter_main_phase();

    assert!(r.game.digivolve_from_hand(0, 0, host.index as usize, PlaySource::ByHand));
    assert!(r.pending_selection().is_none(), "2 Tamers blocks Altea play");

    let stacked = r.place_stack(0, &[ID, "HOST5"]);
    assert!(r.game.has_keyword(stacked, Keyword::Jamming));
}
