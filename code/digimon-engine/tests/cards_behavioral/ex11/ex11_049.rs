//! EX11-049 Punkmon — Digimon, Lv.4, Purple/Red, DP 6000, Cost 5 (Dark Dragon, LIBERATOR).
//!
//! Printed:
//! - Standard digivolve: Purple Lv.3 / Cost 3 OR Red Lv.3 / Cost 3.
//! - Alt digivolve: [Digivolve] Lv.3 w/[Evil] trait: Cost 2.
//! - [When Attacking] Trash 2 cards in your hand. Then, this Digimon may
//!   digivolve into a [Dark Dragon] or [Evil Dragon] trait Digimon card in the
//!   trash with the digivolution cost reduced by 2.
//! - Inherited: [Your Turn] This Digimon gets +2000 DP.

use crate::alt_digivolve_support::*;
use digimon_engine::action::space::PASS;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::selection::SelectionKind;

const ID: &str = "EX11-049";

#[test]
fn ex11_049_digivolve_routes_and_cost_choice() {
    assert_single_route(ID, base("P3", "Purple Rookie", 3, &[PURPLE], &["Beast"]), 3);
    assert_single_route(ID, base("R3", "Red Rookie", 3, &[RED], &["Beast"]), 3);
    assert_single_route(ID, base("GEVIL3", "Green Evil", 3, &[GREEN], &["Evil"]), 2);
    assert_cost_choice(ID, base("PEVIL3", "Purple Evil", 3, &[PURPLE], &["Evil"]), 2, 3);
    assert_not_offered(ID, base("G3", "Green Beast", 3, &[GREEN], &["Beast"]));
}

fn evo_lv5(id: &str, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(5);
    c.dp = Some(8000);
    c.play_cost = 7;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c.evo_costs = vec![EvoCost {
        card_color: CardColor::Purple as u8,
        level: 4,
        memory_cost: 3,
    }];
    c
}

#[test]
fn ex11_049_when_attacking_trashes_2_and_digivolves_from_trash_at_cost_minus_2() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-049 YAML loads")
        .add_card(evo_lv5("DD5", &["Dark Dragon"]))
        .add_card(evo_lv5("OTHER5", &["Beast"]))
        .add_card(base("H1", "Hand1", 3, &[PURPLE], &["Evil"]))
        .add_card(base("H2", "Hand2", 3, &[PURPLE], &["Evil"]))
        .add_card(base("SEC", "Sec", 3, &[RED], &["Beast"]))
        .hand(0, &["H1", "H2"])
        .security(1, &["SEC"])
        .deck(0, &["H1"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;

    let punk = r.place_on_field(0, ID, Some(0));
    r.inject_trash(0, "DD5");
    r.inject_trash(0, "OTHER5");
    let mem_before = r.memory();

    r.attack_player(punk, 1, false);

    // Trash 2 cards in hand (2 mandatory picks).
    for _ in 0..2 {
        let v = r.pending_selection_view().expect("discard pick");
        assert_eq!(v.kind, SelectionKind::Hand);
        assert!(!v.is_optional);
        r.execute_action(0, v.valid_action_ids[0]).unwrap();
    }

    // Optional trash digivolve into DD5 (cost 3 - 2 = 1). OTHER5 excluded.
    let tv = r.pending_selection_view().expect("trash digivolve pick");
    assert_eq!(tv.kind, SelectionKind::Trash);
    assert!(tv.is_optional);
    let picks: Vec<u16> = tv.valid_action_ids.iter().copied().filter(|&a| a != PASS).collect();
    assert_eq!(picks.len(), 1, "only [Dark Dragon]/[Evil Dragon] Lv5 in trash offered");
    r.execute_action(0, picks[0]).unwrap();

    assert_eq!(
        r.game.players[0].battle_area[punk.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "DD5"
    );
    assert_eq!(mem_before - r.memory(), 1, "digivolve cost 3 reduced by 2 = 1");
}

#[test]
fn ex11_049_inherited_plus_2000_dp_on_your_turn_only() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-049 YAML loads")
        .add_card(evo_lv5("DD5", &["Dark Dragon"]))
        .deck(0, &["DD5"; 6])
        .deck(1, &["DD5"; 6])
        .start();
    r.skip_mulligan();
    let host = r.place_stack(0, &[ID, "DD5"]);
    assert_eq!(r.effective_dp(host), Some(8000 + 2000));

    r.end_turn();
    assert_eq!(r.effective_dp(host), Some(8000), "only active on [Your Turn]");
}
