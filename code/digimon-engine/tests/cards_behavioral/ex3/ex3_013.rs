//! EX3-013 Chaosdramon — Digimon, Lv.6, Red/Black, DP 12000, Cost 12.
//! Traits: Machine. Form: Mega. Attribute: Virus.
//!
//! Printed text (official Bandai DB):
//!   [Digivolve] 1 from [Machinedramon]
//!   [On Play][When Digivolving] By placing up to 3 red and/or black level 5
//!     cards with [Cyborg] in their traits and different card numbers from your
//!     hand and/or trash under this Digimon as its bottom digivolution cards,
//!     <De-Digivolve 1> 1 of your opponent's Digimon for each card placed by
//!     this effect.
//!   [All Turns] When this Digimon would be deleted or returned to your hand or
//!     deck, you may trash 2 level 5 cards in this Digimon's digivolution cards
//!     to prevent it from leaving play.

use crate::alt_digivolve_support::*;
use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, StackPosition};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::{SelectionKind, TriggerSource};

const ID: &str = "EX3-013";

fn cyborg_lv5(id: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(5);
    c.dp = Some(7000);
    c.colors = vec![color];
    c.traits = vec!["Cyborg".to_string()];
    c
}

fn opp_card(id: &str, level: u8) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(i32::from(level) * 1500);
    c.colors = vec![CardColor::Blue];
    c
}

#[test]
fn ex3_013_digivolve_routes_and_machinedramon_cost_1() {
    assert_single_route(ID, base("R5", "Red Lv5", 5, &[CardColor::Red], &[]), 4);
    assert_single_route(ID, base("K5", "Black Lv5", 5, &[CardColor::Black], &[]), 4);
    assert_single_route(ID, base("M6", "Machinedramon", 6, &[CardColor::Black], &["Machine"]), 1);
    assert_cost_choice(ID, base("M5", "Machinedramon", 5, &[CardColor::Black], &["Machine"]), 1, 4);
    assert_not_offered(ID, base("B5", "Blue Lv5", 5, &[CardColor::Blue], &[]));
}

#[test]
fn ex3_013_on_play_places_up_to_3_distinct_cyborg_lv5_and_de_digivolves_for_each() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX3-013 YAML loads")
        .add_card(cyborg_lv5("CYB-A", CardColor::Red))
        .add_card(cyborg_lv5("CYB-B", CardColor::Black))
        .add_card(opp_card("OPP-3", 3))
        .add_card(opp_card("OPP-4", 4))
        .add_card(opp_card("OPP-5", 5))
        .hand(0, &["CYB-A", "CYB-A"]) // Duplicate card number: only 1 copy of CYB-A selectable!
        .deck(0, &["CYB-A"; 6])
        .deck(1, &["OPP-3"; 6])
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let chaos = r.place_on_field(0, ID, Some(0));
    r.inject_trash(0, "CYB-B");
    let opp = r.place_stack(1, &["OPP-3", "OPP-4", "OPP-5"]);

    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(chaos));
    r.game.drain_effect_queue();

    // Accept optional [On Play], pick CYB-A from hand, then CYB-B from trash; second CYB-A must be disallowed by distinct_by: card_number.
    r.accept_optional_trigger().expect("accept Chaosdramon On Play");
    r.choose_prompt_card("CYB-A", Some(0)).expect("pick CYB-A");
    let cands_after_a = r.prompt_card_candidates();
    assert!(
        !cands_after_a.iter().any(|(_, cid)| cid == "CYB-A"),
        "duplicate card number CYB-A must be excluded"
    );
    r.choose_prompt_card("CYB-B", None).expect("pick CYB-B");

    // Mandatory opponent target pick for 2x <De-Digivolve 1>.
    let view = r.pending_selection_view().expect("select opp Digimon to De-Digivolve");
    let pick = *view.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick).expect("pick opp");

    // Chaosdramon has 2 placed bottom sources (stack size 3).
    assert_eq!(
        r.game.players[0].battle_area[chaos.index as usize].card_sources.len(),
        3
    );
    // Opponent Lv.5 -> De-Digivolve 1 twice -> Lv.3!
    assert_eq!(
        r.game.players[1].battle_area[opp.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-3",
        "2 placed cards must apply <De-Digivolve 1> twice"
    );
}

#[test]
fn ex3_013_replacement_prevents_deletion_hand_bounce_and_deck_bounce_by_trashing_2_lv5_sources() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX3-013 YAML loads")
        .add_card(cyborg_lv5("LV5-1", CardColor::Red))
        .add_card(cyborg_lv5("LV5-2", CardColor::Black))
        .add_card(cyborg_lv5("LV5-3", CardColor::Red))
        .add_card(cyborg_lv5("LV5-4", CardColor::Black))
        .add_card(cyborg_lv5("LV5-5", CardColor::Red))
        .add_card(cyborg_lv5("LV5-6", CardColor::Black))
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let chaos = r.place_stack(
        0,
        &["LV5-1", "LV5-2", "LV5-3", "LV5-4", "LV5-5", "LV5-6", ID],
    );

    // 1) Prevent deletion by trashing 2 Lv.5 sources.
    r.game
        .delete_permanent_with_cause(chaos, ReplacementCause::OpponentEffect);
    assert_eq!(r.pending_kind(), Some(SelectionKind::Replacement));
    r.accept_optional_trigger().expect("accept delete prevention");
    for _ in 0..2 {
        let v = r.pending_selection_view().expect("pick Lv.5 source");
        r.execute_action(0, v.valid_action_ids[0]).expect("trash source");
    }
    let _ = r.auto_resolve();
    assert_eq!(r.battle_area_size(0), 1, "survived deletion");
    assert_eq!(r.game.players[0].battle_area[0].card_sources.len(), 5);

    // 2) Prevent return to hand by trashing 2 Lv.5 sources.
    r.game.return_to_hand(chaos);
    assert_eq!(r.pending_kind(), Some(SelectionKind::Replacement));
    r.accept_optional_trigger().expect("accept hand-bounce prevention");
    for _ in 0..2 {
        let v = r.pending_selection_view().expect("pick Lv.5 source");
        r.execute_action(0, v.valid_action_ids[0]).expect("trash source");
    }
    let _ = r.auto_resolve();
    assert_eq!(r.battle_area_size(0), 1, "survived hand bounce");
    assert_eq!(r.game.players[0].battle_area[0].card_sources.len(), 3);

    // 3) Prevent return to deck by trashing last 2 Lv.5 sources.
    r.game.return_to_deck(chaos, StackPosition::Bottom);
    assert_eq!(r.pending_kind(), Some(SelectionKind::Replacement));
    r.accept_optional_trigger().expect("accept deck-bounce prevention");
    for _ in 0..2 {
        let v = r.pending_selection_view().expect("pick Lv.5 source");
        r.execute_action(0, v.valid_action_ids[0]).expect("trash source");
    }
    let _ = r.auto_resolve();
    assert_eq!(r.battle_area_size(0), 1, "survived deck bounce");
    assert_eq!(r.game.players[0].battle_area[0].card_sources.len(), 1);
}
