//! EX11-051 Necromon — Digimon, Lv.6, Purple, DP 12000, Cost 11 (Ghost, LIBERATOR).
//!
//! Printed:
//! - Standard digivolve: Purple Lv.5 / Cost 3.
//! - <Piercing> <Execute>
//! - [On Play] [When Digivolving] [On Deletion] Delete 1 of your opponent's
//!   Digimon with the lowest level. Then, you may play 1 level 4 or lower
//!   [Ghost] trait Digimon card from your trash without paying the cost.
//! - [On Deletion] 1 of your [Ghost] trait Digimon may digivolve into a [Ghost]
//!   trait Digimon card in the hand without paying the cost.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::SelectionKind;

const ID: &str = "EX11-051";

fn digimon(id: &str, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn ex11_051_keywords_and_on_play_deletes_lowest_level_and_plays_lv4_ghost_from_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-051 YAML loads")
        .add_card(digimon("OPP3", 3, 2000, &["Beast"]))
        .add_card(digimon("OPP5", 5, 7000, &["Beast"]))
        .add_card(digimon("GHOST4", 4, 4000, &["Ghost"]))
        .add_card(digimon("GHOST5", 5, 7000, &["Ghost"]))
        .add_card(digimon("OTHER3", 3, 2000, &["Beast"]))
        .deck(0, &["OTHER3"; 6])
        .memory(15)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;

    let necro = r.place_on_field(0, ID, Some(0));
    assert!(r.game.has_keyword(necro, Keyword::Piercing));
    assert!(r.game.has_keyword(necro, Keyword::Execute));

    let _opp3 = r.place_on_field(1, "OPP3", Some(0));
    let _opp5 = r.place_on_field(1, "OPP5", Some(0));
    r.inject_trash(0, "GHOST4");
    r.inject_trash(0, "GHOST5");
    r.inject_trash(0, "OTHER3");

    r.fire_on_play(0, necro.index as usize);

    // Step 1: delete lowest-level opponent Digimon (only OPP3).
    let del_view = r.pending_selection_view().expect("delete lowest level pick");
    assert_eq!(del_view.kind, SelectionKind::OppField);
    let del_picks: Vec<u16> = del_view.valid_action_ids.iter().copied().filter(|&a| a != PASS).collect();
    assert_eq!(del_picks.len(), 1);
    r.execute_action(0, del_picks[0]).unwrap();
    assert_eq!(r.battle_area_size(1), 1);

    // Step 2: optional play Lv.4- [Ghost] from trash (only GHOST4; GHOST5 & OTHER3 excluded).
    let tr_view = r.pending_selection_view().expect("trash Ghost play pick");
    assert_eq!(tr_view.kind, SelectionKind::Trash);
    assert!(tr_view.is_optional);
    let tr_picks: Vec<u16> = tr_view.valid_action_ids.iter().copied().filter(|&a| a != PASS).collect();
    assert_eq!(tr_picks.len(), 1);
    r.execute_action(0, tr_picks[0]).unwrap();

    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "GHOST4"));
}

#[test]
fn ex11_051_on_deletion_digivolves_ghost_into_ghost_in_hand_free() {
    let mut ghost4 = digimon("GHOST4", 4, 4000, &["Ghost"]);
    ghost4.evo_costs = vec![EvoCost {
        card_color: CardColor::Purple as u8,
        level: 3,
        memory_cost: 2,
    }];
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-051 YAML loads")
        .add_card(digimon("GHOST3", 3, 2000, &["Ghost"]))
        .add_card(ghost4)
        .add_card(digimon("F", 3, 2000, &["Beast"]))
        .hand(0, &["GHOST4"])
        .deck(0, &["F"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;

    let necro = r.place_on_field(0, ID, Some(0));
    let ghost3 = r.place_on_field(0, "GHOST3", Some(0));
    let mem_before = r.memory();

    r.game
        .delete_permanent_with_cause(necro, ReplacementCause::OpponentEffect);
    // Resolve trigger order (both On Deletion clauses trigger) and picks.
    for _ in 0..8 {
        let Some(v) = r.pending_selection_view() else { break };
        let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap_or(&PASS);
        r.execute_action(0, pick).unwrap();
    }

    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "GHOST4",
        "GHOST3 digivolved into GHOST4 from hand free"
    );
    let _ = ghost3;
    assert_eq!(r.memory(), mem_before, "digivolve was free");
}
