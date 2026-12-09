//! EX11-052 HeavyMetaldramon — Digimon, Lv.6, Purple/Red, DP 13000, Cost 13
//! (Evil Dragon, LIBERATOR).
//!
//! Printed:
//! - Standard digivolve: Purple Lv.5 / Cost 5 OR Red Lv.5 / Cost 5.
//! - Alt digivolve: [Digivolve] Lv.5 w/[Dark Dragon]/[Evil Dragon] trait: Cost 4.
//! - [On Play] [When Digivolving] [End of Attack] Trash 2 cards in your hand
//!   and delete 1 of your opponent's unsuspended Digimon. Then, if you have 4
//!   or fewer cards in your hand, you may play 1 level 5 or lower [Evil], [Dark
//!   Dragon] or [Evil Dragon] trait Digimon card from your trash without paying
//!   the cost.
//! - [All Turns] [Once Per Turn] When any of your [Dark Dragon] or [Evil
//!   Dragon] trait Digimon would leave the battle area, if you have 4 or fewer
//!   cards in your hand, trash your opponent's top security card.

use crate::alt_digivolve_support::*;
use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::SelectionKind;

const ID: &str = "EX11-052";

#[test]
fn ex11_052_digivolve_routes_and_cost_choice() {
    assert_single_route(ID, base("P5", "Purple Lv5", 5, &[PURPLE], &["Beast"]), 5);
    assert_single_route(ID, base("R5", "Red Lv5", 5, &[RED], &["Beast"]), 5);
    assert_single_route(ID, base("GDD5", "Green DD", 5, &[GREEN], &["Dark Dragon"]), 4);
    assert_cost_choice(ID, base("PDD5", "Purple DD", 5, &[PURPLE], &["Dark Dragon"]), 4, 5);
    assert_not_offered(ID, base("G5", "Green Beast", 5, &[GREEN], &["Beast"]));
}

fn digimon(id: &str, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 6;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn ex11_052_on_play_trashes_2_deletes_unsuspended_opp_and_plays_lv5_from_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-052 YAML loads")
        .add_card(digimon("UNSUSP", 4, 4000, &["Beast"]))
        .add_card(digimon("SUSP", 4, 4000, &["Beast"]))
        .add_card(digimon("EVIL5", 5, 7000, &["Evil"]))
        .add_card(digimon("DD6", 6, 11000, &["Dark Dragon"]))
        .add_card(digimon("H1", 3, 2000, &["Beast"]))
        .hand(0, &[ID, "H1", "H1"])
        .deck(0, &["H1"; 6])
        .memory(15)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;

    let _unsusp = r.place_on_field(1, "UNSUSP", Some(0));
    let susp = r.place_on_field(1, "SUSP", Some(0));
    r.game.players[1].battle_area[susp.index as usize].is_suspended = true;
    r.inject_trash(0, "EVIL5");
    r.inject_trash(0, "DD6");

    r.play(0, 0).expect("HeavyMetaldramon plays");
    for _ in 0..2 {
        let v = r.pending_selection_view().expect("discard pick");
        assert_eq!(v.kind, SelectionKind::Hand);
        r.execute_action(0, v.valid_action_ids[0]).unwrap();
    }

    // Only UNSUSP is eligible (SUSP excluded).
    let del_view = r.pending_selection_view().expect("unsuspended opp delete pick");
    assert_eq!(del_view.kind, SelectionKind::OppField);
    let del_picks: Vec<u16> = del_view.valid_action_ids.iter().copied().filter(|&a| a != PASS).collect();
    assert_eq!(del_picks.len(), 1);
    r.execute_action(0, del_picks[0]).unwrap();
    assert_eq!(r.battle_area_size(1), 1);

    // Hand is now 0 <= 4 -> offer EVIL5 from trash (DD6 is Lv.6, excluded).
    let tr_view = r.pending_selection_view().expect("trash play pick");
    assert_eq!(tr_view.kind, SelectionKind::Trash);
    assert!(tr_view.is_optional);
    let tr_picks: Vec<u16> = tr_view.valid_action_ids.iter().copied().filter(|&a| a != PASS).collect();
    assert_eq!(tr_picks.len(), 1);
    r.execute_action(0, tr_picks[0]).unwrap();

    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "EVIL5"));
}

#[test]
fn ex11_052_all_turns_would_leave_trashes_opp_top_security_when_hand_lte_4() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-052 YAML loads")
        .add_card(digimon("DD4", 4, 5000, &["Dark Dragon"]))
        .add_card(digimon("SEC", 3, 2000, &["Beast"]))
        .hand(0, &["SEC", "SEC"])
        .security(1, &["SEC", "SEC"])
        .deck(0, &["SEC"; 6])
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;

    let _hmd = r.place_on_field(0, ID, Some(0));
    let dd4 = r.place_on_field(0, "DD4", Some(0));
    assert_eq!(r.security_count(1), 2);

    r.game
        .delete_permanent_with_cause(dd4, ReplacementCause::OpponentEffect);
    assert_eq!(
        r.security_count(1),
        1,
        "when own [Dark Dragon] would leave with hand <= 4, trash opponent's top security"
    );
    assert_eq!(r.battle_area_size(0), 1, "the leaving Digimon still leaves");
}
