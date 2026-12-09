//! BT20-098 Apparition Legion — Option, Purple, Cost 8 (LIBERATOR).
//!
//! - [Main] By returning 9 levels' total worth of Digimon cards from your
//!   opponent's trash to the bottom of the deck, you may play 1 [Ghost] trait
//!   Digimon card of each returned card's level from your trash without paying
//!   the costs. Then, the Digimon this effect played gain <Rush> and <Blocker>
//!   until the end of your opponent's turn.
//! - [Security] You may play 1 level 5 or lower Digimon card with the [Ghost]
//!   trait from your trash without paying the cost.

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::{PASS, TRASH_EFFECT_START};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword};
use digimon_engine::permanent::PermanentHandle;
use digimon_engine::selection::OptionPlayResult;

const ID: &str = "BT20-098";

fn digi(id: &str, name: &str, lv: u8, cost: u16, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(lv);
    c.play_cost = cost;
    c.dp = Some(dp);
    c.colors = vec![CardColor::Purple];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.play_cost = 3;
    c.dp = None;
    c.colors = vec![CardColor::Purple];
    c
}

fn trash_action_for(r: &DebugRunner, player: u8, card_id: &str) -> u16 {
    let idx = r.game.players[player as usize]
        .trash
        .iter()
        .position(|c| c.card_id(&r.game.card_data) == card_id)
        .unwrap_or_else(|| panic!("expected {card_id} in player {player}'s trash"));
    TRASH_EFFECT_START + idx as u16
}

fn find_perm(r: &DebugRunner, player: u8, card_id: &str) -> PermanentHandle {
    let idx = r.game.players[player as usize]
        .battle_area
        .iter()
        .position(|p| p.top_card().card_id(&r.game.card_data) == card_id)
        .unwrap_or_else(|| panic!("expected {card_id} on player {player}'s battle area"));
    PermanentHandle {
        player,
        index: idx as u8,
    }
}

#[test]
fn bt20_098_main_returns_exact_9_levels_plays_matching_ghosts_and_grants_rush_blocker_until_opp_turn_end()
{
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-098 production YAML")
        .add_card(digi("ANCHOR", "Purple Anchor", 3, 3, 2000, &["Evil"]))
        .add_card(digi("OPP3", "Opp Lv3", 3, 3, 2000, &[]))
        .add_card(digi("OPP4", "Opp Lv4", 4, 5, 4000, &[]))
        .add_card(digi("OPP6", "Opp Lv6", 6, 11, 11000, &[]))
        .add_card(tamer("OPP-TAMER", "Opp Tamer"))
        .add_card(digi("GHOST3", "Ghostmon", 3, 3, 2000, &["Ghost"]))
        .add_card(digi("NONGHOST3", "DemiDevimon", 3, 3, 2000, &["Evil"]))
        .add_card(digi("GHOST5", "Phantomon", 5, 7, 7000, &["Ghost"]))
        .add_card(digi("GHOST6", "Necromon", 6, 12, 12000, &["Ghost"]))
        .add_card(digi("FILL", "Filler", 3, 3, 2000, &[]))
        .hand(0, &[ID])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let anchor = r.place_on_field(0, "ANCHOR", Some(0));
    r.inject_trash(1, "OPP3");
    r.inject_trash(1, "OPP4");
    r.inject_trash(1, "OPP6");
    r.inject_trash(1, "OPP-TAMER");

    r.inject_trash(0, "GHOST3");
    r.inject_trash(0, "NONGHOST3");
    r.inject_trash(0, "GHOST5");
    r.inject_trash(0, "GHOST6");

    let opp_deck_before = r.game.players[1].deck.len();

    assert_eq!(
        r.game.play_option_from_hand(0, 0),
        OptionPlayResult::Pending,
        "use BT20-098"
    );

    // Pick 1: exact subset-sum DP offers only OPP3 (3) and OPP6 (6), plus PASS (decline).
    // OPP4 (4) cannot reach 9 with {3, 6} and OPP-TAMER is not a Digimon.
    let opp3_act = trash_action_for(&r, 1, "OPP3");
    let opp4_act = trash_action_for(&r, 1, "OPP4");
    let opp6_act = trash_action_for(&r, 1, "OPP6");
    let view = r.pending_selection_view().expect("return selection step 1");
    assert!(view.valid_action_ids.contains(&opp3_act));
    assert!(view.valid_action_ids.contains(&opp6_act));
    assert!(view.valid_action_ids.contains(&PASS));
    assert!(!view.valid_action_ids.contains(&opp4_act));
    assert_eq!(view.valid_action_ids.len(), 3);

    r.execute_action(0, opp3_act).expect("pick OPP3");

    // Pick 2: partial sum is 3 (< 9), so PASS is forbidden and only OPP6 completes 9.
    let view = r.pending_selection_view().expect("return selection step 2");
    assert_eq!(view.valid_action_ids, vec![opp6_act]);
    r.execute_action(0, opp6_act).expect("pick OPP6");

    // OPP3 and OPP6 are now at the bottom of opponent's deck; OPP4 & OPP-TAMER stay in trash.
    assert_eq!(r.game.players[1].deck.len(), opp_deck_before + 2);
    assert_eq!(r.game.players[1].trash.len(), 2);
    let deck_bottom_two: Vec<&str> = r.game.players[1]
        .deck
        .iter()
        .take(2)
        .map(|c| c.card_id(&r.game.card_data))
        .collect();
    assert!(deck_bottom_two.contains(&"OPP3"));
    assert!(deck_bottom_two.contains(&"OPP6"));

    // Play prompt 1 (for returned Lv.3): only GHOST3 is legal, plus optional PASS.
    let ghost3_act = trash_action_for(&r, 0, "GHOST3");
    let view = r.pending_selection_view().expect("play Lv.3 Ghost");
    assert!(view.is_optional);
    assert_eq!(build_action_mask(&r.game, 0)[PASS as usize], 1.0);
    assert_eq!(view.valid_action_ids, vec![ghost3_act]);
    r.execute_action(0, ghost3_act).expect("play GHOST3");

    // Play prompt 2 (for returned Lv.6): only GHOST6 is legal, plus optional PASS.
    let ghost6_act = trash_action_for(&r, 0, "GHOST6");
    let view = r.pending_selection_view().expect("play Lv.6 Ghost");
    assert!(view.is_optional);
    assert_eq!(build_action_mask(&r.game, 0)[PASS as usize], 1.0);
    assert_eq!(view.valid_action_ids, vec![ghost6_act]);
    r.execute_action(0, ghost6_act).expect("play GHOST6");

    r.auto_resolve().expect("finish main effect");

    // Option cost 8 paid; both Ghosts played free -> memory 10 - 8 = 2.
    assert_eq!(r.memory(), 2);

    let g3 = find_perm(&r, 0, "GHOST3");
    let g6 = find_perm(&r, 0, "GHOST6");
    assert!(r.game.has_keyword(g3, Keyword::Rush));
    assert!(r.game.has_keyword(g3, Keyword::Blocker));
    assert!(r.game.has_keyword(g6, Keyword::Rush));
    assert!(r.game.has_keyword(g6, Keyword::Blocker));
    assert!(!r.game.has_keyword(anchor, Keyword::Rush));
    assert!(!r.game.has_keyword(anchor, Keyword::Blocker));

    // Pass player 0's turn -> during opponent's turn, Rush & Blocker persist.
    r.end_turn();
    assert_eq!(r.game.turn_player(), 1);
    assert!(r.game.has_keyword(g3, Keyword::Rush));
    assert!(r.game.has_keyword(g3, Keyword::Blocker));
    assert!(r.game.has_keyword(g6, Keyword::Rush));
    assert!(r.game.has_keyword(g6, Keyword::Blocker));

    // End opponent's turn -> Rush & Blocker expire.
    r.end_turn();
    assert_eq!(r.game.turn_player(), 0);
    assert!(!r.game.has_keyword(g3, Keyword::Rush));
    assert!(!r.game.has_keyword(g3, Keyword::Blocker));
    assert!(!r.game.has_keyword(g6, Keyword::Rush));
    assert!(!r.game.has_keyword(g6, Keyword::Blocker));
}

#[test]
fn bt20_098_main_returns_three_lv3_and_handles_mid_loop_decline_cleanly() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-098 production YAML")
        .add_card(digi("ANCHOR", "Purple Anchor", 3, 3, 2000, &["Evil"]))
        .add_card(digi("OPP3A", "Opp Lv3 A", 3, 3, 2000, &[]))
        .add_card(digi("OPP3B", "Opp Lv3 B", 3, 3, 2000, &[]))
        .add_card(digi("OPP3C", "Opp Lv3 C", 3, 3, 2000, &[]))
        .add_card(digi("GHOST3A", "Ghost A", 3, 3, 2000, &["Ghost"]))
        .add_card(digi("GHOST3B", "Ghost B", 3, 3, 2000, &["Ghost"]))
        .add_card(digi("OTHER3", "Other Lv3", 3, 3, 2000, &["Evil"]))
        .add_card(digi("FILL", "Filler", 3, 3, 2000, &[]))
        .hand(0, &[ID])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    r.place_on_field(0, "ANCHOR", Some(0));
    r.inject_trash(1, "OPP3A");
    r.inject_trash(1, "OPP3B");
    r.inject_trash(1, "OPP3C");
    r.inject_trash(0, "GHOST3A");
    r.inject_trash(0, "GHOST3B");
    r.inject_trash(0, "OTHER3");

    assert_eq!(
        r.game.play_option_from_hand(0, 0),
        OptionPlayResult::Pending,
        "use BT20-098"
    );

    // Pick all 3 Lv.3 Digimon (3 + 3 + 3 = 9); PASS is forbidden while partial.
    let a1 = trash_action_for(&r, 1, "OPP3A");
    let a2 = trash_action_for(&r, 1, "OPP3B");
    let a3 = trash_action_for(&r, 1, "OPP3C");
    r.execute_action(0, a1).expect("pick OPP3A");
    let view = r.pending_selection_view().expect("return step 2");
    assert!(!view.valid_action_ids.contains(&PASS));
    r.execute_action(0, a2).expect("pick OPP3B");
    let view = r.pending_selection_view().expect("return step 3");
    assert!(!view.valid_action_ids.contains(&PASS));
    r.execute_action(0, a3).expect("pick OPP3C");

    // Iteration 1: play GHOST3A.
    let g3a_act = trash_action_for(&r, 0, "GHOST3A");
    r.execute_action(0, g3a_act).expect("play GHOST3A");

    // Iteration 2: decline (PASS) while GHOST3B is available.
    let view = r.pending_selection_view().expect("play prompt 2");
    assert!(view.is_optional);
    assert_eq!(build_action_mask(&r.game, 0)[PASS as usize], 1.0);
    r.execute_action(0, PASS).expect("decline iteration 2");

    // Iteration 3: play GHOST3B.
    let g3b_act = trash_action_for(&r, 0, "GHOST3B");
    let view = r.pending_selection_view().expect("play prompt 3");
    assert!(view.valid_action_ids.contains(&g3b_act));
    r.execute_action(0, g3b_act).expect("play GHOST3B");

    r.auto_resolve().expect("finish");

    let g3a = find_perm(&r, 0, "GHOST3A");
    let g3b = find_perm(&r, 0, "GHOST3B");
    assert!(r.game.has_keyword(g3a, Keyword::Rush));
    assert!(r.game.has_keyword(g3a, Keyword::Blocker));
    assert!(r.game.has_keyword(g3b, Keyword::Rush));
    assert!(r.game.has_keyword(g3b, Keyword::Blocker));
    assert!(r.game.players[0]
        .trash
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "OTHER3"));
    assert_eq!(r.battle_area_size(0), 3, "ANCHOR + GHOST3A + GHOST3B");
}

#[test]
fn bt20_098_main_decline_at_zero_returns_nothing_and_plays_nothing() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-098 production YAML")
        .add_card(digi("ANCHOR", "Purple Anchor", 3, 3, 2000, &["Evil"]))
        .add_card(digi("OPP4", "Opp Lv4", 4, 5, 4000, &[]))
        .add_card(digi("OPP5", "Opp Lv5", 5, 7, 7000, &[]))
        .add_card(digi("GHOST4", "Bakemon", 4, 5, 4000, &["Ghost"]))
        .add_card(digi("GHOST5", "Phantomon", 5, 7, 7000, &["Ghost"]))
        .add_card(digi("FILL", "Filler", 3, 3, 2000, &[]))
        .hand(0, &[ID])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    r.place_on_field(0, "ANCHOR", Some(0));
    r.inject_trash(1, "OPP4");
    r.inject_trash(1, "OPP5");
    r.inject_trash(0, "GHOST4");
    r.inject_trash(0, "GHOST5");
    let opp_deck_before = r.game.players[1].deck.len();

    assert_eq!(
        r.game.play_option_from_hand(0, 0),
        OptionPlayResult::Pending,
        "use BT20-098"
    );
    let view = r.pending_selection_view().expect("optional return prompt");
    assert!(view.valid_action_ids.contains(&PASS));
    r.execute_action(0, PASS).expect("decline return");
    r.auto_resolve().expect("finish");

    assert_eq!(r.game.players[1].trash.len(), 2);
    assert_eq!(r.game.players[1].deck.len(), opp_deck_before);
    assert_eq!(r.battle_area_size(0), 1, "only ANCHOR remains on field");
}

#[test]
fn bt20_098_main_impossible_level_sum_is_clean_no_op() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-098 production YAML")
        .add_card(digi("ANCHOR", "Purple Anchor", 3, 3, 2000, &["Evil"]))
        .add_card(digi("OPP4", "Opp Lv4", 4, 5, 4000, &[]))
        .add_card(digi("GHOST4", "Bakemon", 4, 5, 4000, &["Ghost"]))
        .add_card(digi("FILL", "Filler", 3, 3, 2000, &[]))
        .hand(0, &[ID])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    r.place_on_field(0, "ANCHOR", Some(0));
    r.inject_trash(1, "OPP4");
    r.inject_trash(1, "OPP4");
    r.inject_trash(0, "GHOST4");

    assert_eq!(
        r.game.play_option_from_hand(0, 0),
        OptionPlayResult::Trashed,
        "use BT20-098 (impossible sum resolves synchronously and trashes option)"
    );
    assert!(
        r.pending_selection_view().is_none(),
        "no subset sums to 9, so no selection should be parked"
    );
    assert_eq!(r.game.players[1].trash.len(), 2);
    assert_eq!(r.battle_area_size(0), 1);
}

#[test]
fn bt20_098_security_may_play_lv5_or_lower_ghost_from_trash_free_without_keywords() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-098 production YAML")
        .add_card(digi("ATK", "Attacker", 4, 4, 6000, &[]))
        .add_card(digi("GHOST5", "Phantomon", 5, 7, 7000, &["Ghost"]))
        .add_card(digi("GHOST6", "Necromon", 6, 12, 12000, &["Ghost"]))
        .add_card(digi("NONGHOST4", "Devimon", 4, 5, 5000, &["Fallen Angel"]))
        .add_card(digi("FILL", "Filler", 3, 3, 2000, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .security(1, &[ID])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 2;
    r.game.current_phase = GamePhase::Main;

    let atk = r.place_on_field(0, "ATK", Some(0));
    r.inject_trash(1, "GHOST5");
    r.inject_trash(1, "GHOST6");
    r.inject_trash(1, "NONGHOST4");

    let _ = r.attack_player(atk, 1, false);

    let ghost5_act = trash_action_for(&r, 1, "GHOST5");
    let view = r.pending_selection_view().expect("security trash pick");
    assert_eq!(view.selecting_player, 1);
    assert!(view.is_optional);
    assert_eq!(build_action_mask(&r.game, 1)[PASS as usize], 1.0);
    assert_eq!(view.valid_action_ids, vec![ghost5_act]);

    r.execute_action(1, ghost5_act).expect("play GHOST5");
    r.auto_resolve().expect("finish attack");

    let g5 = find_perm(&r, 1, "GHOST5");
    assert_eq!(r.memory(), 3, "security play is free");
    assert!(!r.game.has_keyword(g5, Keyword::Rush));
    assert!(!r.game.has_keyword(g5, Keyword::Blocker));
}

#[test]
fn bt20_098_security_optional_decline() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-098 production YAML")
        .add_card(digi("ATK", "Attacker", 4, 4, 6000, &[]))
        .add_card(digi("GHOST5", "Phantomon", 5, 7, 7000, &["Ghost"]))
        .add_card(digi("FILL", "Filler", 3, 3, 2000, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .security(1, &[ID])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 2;
    r.game.current_phase = GamePhase::Main;

    let atk = r.place_on_field(0, "ATK", Some(0));
    r.inject_trash(1, "GHOST5");

    let _ = r.attack_player(atk, 1, false);
    let view = r.pending_selection_view().expect("security trash pick");
    assert!(view.is_optional);
    assert_eq!(build_action_mask(&r.game, 1)[PASS as usize], 1.0);
    r.execute_action(1, PASS).expect("decline security play");
    r.auto_resolve().expect("finish attack");

    assert_eq!(r.battle_area_size(1), 0);
    assert!(r.game.players[1]
        .trash
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "GHOST5"));
}
