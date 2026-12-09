//! EX11-043 Invisimon — Digimon, Lv.6, Black/Blue, DP 12000, Cost 12 (Cyborg, LIBERATOR).
//!
//! Printed:
//! - Standard digivolve: Black Lv.5 / Cost 4 OR Blue Lv.5 / Cost 4.
//! - Alt digivolve: [Digivolve] Lv.5 w/[Cyborg]/[Machine] trait: Cost 3.
//! - {Security} [End of Opponent's Turn] Play this card without paying the cost.
//! - [On Play] [When Digivolving] Flip your opponent's top face-down security
//!   card face up and return 1 of their lowest play cost Digimon to the bottom
//!   of the deck. Then, this Digimon gains <Security A. +1> until your turn ends.
//! - [Your Turn] When any of your Digimon check face-up security cards, you may
//!   place this Digimon's top stacked card face up as the bottom security card.

use crate::alt_digivolve_support::*;
use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, ModifierType};
use digimon_engine::selection::SelectionKind;

const ID: &str = "EX11-043";

#[test]
fn ex11_043_digivolve_routes_and_cost_choice() {
    assert_single_route(ID, base("K5", "Black Lv5", 5, &[BLACK], &["Beast"]), 4);
    assert_single_route(ID, base("B5", "Blue Lv5", 5, &[BLUE], &["Beast"]), 4);
    assert_single_route(ID, base("RCYB5", "Red Cyborg", 5, &[RED], &["Cyborg"]), 3);
    assert_cost_choice(ID, base("KCYB5", "Black Cyborg", 5, &[BLACK], &["Cyborg"]), 3, 4);
    assert_not_offered(ID, base("R5", "Red Beast", 5, &[RED], &["Beast"]));
}

fn opp_digimon(id: &str, cost: u16, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Red];
    c.level = Some(4);
    c.play_cost = cost;
    c.dp = Some(dp);
    c
}

#[test]
fn ex11_043_on_play_flips_opp_security_bottom_decks_lowest_cost_and_gains_sec_plus_1() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-043 YAML loads")
        .add_card(opp_digimon("CHEAP", 3, 3000))
        .add_card(opp_digimon("DEAR", 7, 7000))
        .add_card(opp_digimon("SEC", 3, 2000))
        .security(1, &["SEC"])
        .deck(0, &["SEC"; 6])
        .deck(1, &["SEC"; 6])
        .memory(15)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;

    let invisi = r.place_on_field(0, ID, Some(0));
    let _cheap = r.place_on_field(1, "CHEAP", Some(0));
    let _dear = r.place_on_field(1, "DEAR", Some(0));

    r.fire_on_play(0, invisi.index as usize);
    let view = r.pending_selection_view().expect("lowest play cost bounce pick");
    assert_eq!(view.kind, SelectionKind::OppField);
    assert!(!view.is_optional);
    let picks: Vec<u16> = view.valid_action_ids.iter().copied().filter(|&a| a != PASS).collect();
    assert_eq!(picks.len(), 1, "only the lowest play cost Digimon (CHEAP) is eligible");
    r.execute_action(0, picks[0]).unwrap();

    assert_eq!(r.game.players[1].face_up_security.len(), 1, "flipped opponent top face-down security");
    assert_eq!(r.battle_area_size(1), 1, "CHEAP returned to deck bottom");
    assert_eq!(
        r.game.players[1].deck[0].card_id(&r.game.card_data),
        "CHEAP",
        "returned to bottom of opponent's deck"
    );
    assert_eq!(
        r.game.modifiers.sum(invisi, ModifierType::SecurityAttackChange),
        1,
        "Invisimon gains <Security A. +1> until your turn ends"
    );
}

#[test]
fn ex11_043_security_face_up_plays_at_end_of_opponents_turn() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-043 YAML loads")
        .add_card(opp_digimon("F", 3, 2000))
        .security(0, &[ID])
        .deck(0, &["F"; 6])
        .deck(1, &["F"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    let idx = r.game.players[0].security[0].card_index;
    r.game.players[0].face_up_security.insert(idx);

    // Switch to opponent's turn and end opponent's turn.
    r.end_turn();
    assert_eq!(r.turn_player(), 1);
    r.end_turn();

    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == ID),
        "face-up Invisimon in security must play free at End of Opponent's Turn"
    );
}
