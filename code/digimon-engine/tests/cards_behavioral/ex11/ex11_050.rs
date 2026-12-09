//! EX11-050 Loudmon — Digimon, Lv.5, Purple/Red, DP 7000, Cost 7
//! (Cyborg, LIBERATOR, Dark Dragon).
//!
//! Printed:
//! - Standard digivolve: Purple Lv.4 / Cost 4 OR Red Lv.4 / Cost 4.
//! - Alt digivolve: [Digivolve] Lv.4 w/[Dark Dragon]/[Evil Dragon] trait: Cost 3.
//! - [On Play] [When Digivolving] Trash 2 cards in your hand. Then, delete 1 of
//!   your opponent's Digimon with as much or less DP as 1 of your [Dark Dragon]
//!   or [Evil Dragon] trait Digimon.
//! - [All Turns] While you have 4 or fewer cards in your hand, all of your
//!   [Dark Dragon] or [Evil Dragon] trait Digimon gain <Scapegoat>.
//! - Inherited: [Your Turn] While you have 4 or fewer cards in your hand, all
//!   of your Digimon with the [Dark Dragon] or [Evil Dragon] trait gain
//!   <Security A. +1>.

use crate::alt_digivolve_support::*;
use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword, ModifierType};
use digimon_engine::selection::SelectionKind;

const ID: &str = "EX11-050";

#[test]
fn ex11_050_digivolve_routes_and_cost_choice() {
    assert_single_route(ID, base("P4", "Purple Lv4", 4, &[PURPLE], &["Beast"]), 4);
    assert_single_route(ID, base("R4", "Red Lv4", 4, &[RED], &["Beast"]), 4);
    assert_single_route(ID, base("GDD4", "Green DarkDragon", 4, &[GREEN], &["Dark Dragon"]), 3);
    assert_cost_choice(ID, base("PDD4", "Purple DarkDragon", 4, &[PURPLE], &["Dark Dragon"]), 3, 4);
    assert_not_offered(ID, base("G4", "Green Beast", 4, &[GREEN], &["Beast"]));
}

fn digimon(id: &str, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(5);
    c.dp = Some(dp);
    c.play_cost = 6;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn ex11_050_on_play_trashes_2_and_deletes_opp_with_dp_lte_chosen_dragon() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-050 YAML loads")
        .add_card(digimon("SMALL", 6000, &["Beast"]))
        .add_card(digimon("HUGE", 12000, &["Beast"]))
        .add_card(digimon("H1", 2000, &["Evil"]))
        .hand(0, &[ID, "H1", "H1"])
        .deck(0, &["H1"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    let _small = r.place_on_field(1, "SMALL", Some(0));
    let _huge = r.place_on_field(1, "HUGE", Some(0));

    r.play(0, 0).expect("Loudmon plays");
    for _ in 0..2 {
        let v = r.pending_selection_view().expect("discard pick");
        assert_eq!(v.kind, SelectionKind::Hand);
        r.execute_action(0, v.valid_action_ids[0]).unwrap();
    }

    // Choose Loudmon (7000 DP, has Dark Dragon rule trait) as comparator.
    let ally_view = r.pending_selection_view().expect("comparator pick");
    assert_eq!(ally_view.kind, SelectionKind::OwnField);
    r.execute_action(0, ally_view.valid_action_ids[0]).unwrap();

    // Only SMALL (6000 <= 7000) is eligible; HUGE (12000) excluded.
    let del_view = r.pending_selection_view().expect("delete pick");
    assert_eq!(del_view.kind, SelectionKind::OppField);
    let picks: Vec<u16> = del_view.valid_action_ids.iter().copied().filter(|&a| a != PASS).collect();
    assert_eq!(picks.len(), 1);
    r.execute_action(0, picks[0]).unwrap();

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "HUGE"
    );
}

#[test]
fn ex11_050_scapegoat_aura_and_inherited_sec_plus_1_gate_on_hand_lte_4() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-050 YAML loads")
        .add_card(digimon("EVIL-D", 9000, &["Evil Dragon"]))
        .add_card(digimon("BEAST", 5000, &["Beast"]))
        .hand(0, &["BEAST", "BEAST", "BEAST", "BEAST", "BEAST"])
        .deck(0, &["BEAST"; 6])
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;

    let loud = r.place_on_field(0, ID, Some(0));
    let evil_d = r.place_on_field(0, "EVIL-D", Some(0));
    let beast = r.place_on_field(0, "BEAST", Some(0));
    let stacked = r.place_stack(0, &[ID, "EVIL-D"]);

    // Hand size 5 -> auras inactive.
    r.game.tick_declarative_effects();
    assert!(!r.game.has_keyword(loud, Keyword::Scapegoat));
    assert!(!r.game.has_keyword(evil_d, Keyword::Scapegoat));
    assert_eq!(r.game.modifiers.sum(stacked, ModifierType::SecurityAttackChange), 0);

    // Drop hand to 4 -> auras active for Dark Dragon / Evil Dragon only.
    r.game.players[0].hand.pop();
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(loud, Keyword::Scapegoat));
    assert!(r.game.has_keyword(evil_d, Keyword::Scapegoat));
    assert!(!r.game.has_keyword(beast, Keyword::Scapegoat));
    assert_eq!(r.game.modifiers.sum(stacked, ModifierType::SecurityAttackChange), 1);
    assert_eq!(r.game.modifiers.sum(beast, ModifierType::SecurityAttackChange), 0);
}
