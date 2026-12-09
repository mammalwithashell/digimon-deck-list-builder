//! EX7-062 HeavyMetaldramon — Digimon, Lv.6, Purple/Red, Cost 13, DP 13000.
//!
//! Printed text (data/card_bundles/EX7-062.md):
//!   [Digivolve] Lv.5 w/[Dark Dragon]/[Evil Dragon] trait: Cost 4
//!   [When Digivolving] Trash 2 cards in your hand. Then, delete 1 of your
//!   opponent's Digimon with as much or less DP as this Digimon.
//!   [End of Your Turn] [Once Per Turn] You may play 1 card with the [Evil],
//!   [Dark Dragon] or [Evil Dragon] trait and a play cost of 8 or less from
//!   your trash without paying the cost. For each card in your hand, remove 1
//!   from this effect's play cost maximum.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::selection::SelectionKind;

fn mon(
    id: &str,
    name: &str,
    color: CardColor,
    level: u8,
    cost: u16,
    dp: i32,
    traits: &[&str],
) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.play_cost = cost;
    c.dp = Some(dp);
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn ex7_062_alt_digivolve_trashes_two_hand_cards_and_deletes_opp_with_dp_lte_self() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX7-062")
        .expect("EX7-062 YAML loads")
        .add_card(mon("LOUD", "Loudmon", CardColor::Blue, 5, 7, 7000, &["Dark Dragon"]))
        .add_card(mon("H1", "Hand1", CardColor::Purple, 3, 3, 1000, &["Evil"]))
        .add_card(mon("H2", "Hand2", CardColor::Purple, 3, 3, 1000, &["Evil"]))
        .add_card(mon("OPP-13K", "Opp13k", CardColor::Red, 6, 12, 13000, &["Dragon"]))
        .add_card(mon("OPP-14K", "Opp14k", CardColor::Red, 7, 15, 14000, &["Dragon"]))
        .hand(0, &["EX7-062", "H1", "H2"])
        .deck(0, &["H1"; 5])
        .deck(1, &["H1"; 5])
        .memory(8)
        .start();
    r.game.enter_main_phase();

    let base = r.place_on_field(0, "LOUD", Some(0));
    r.place_on_field(1, "OPP-13K", Some(0));
    r.place_on_field(1, "OPP-14K", Some(0));

    r.game
        .decode_action(encode_digivolve(0, base.index as u16), 0);
    assert_eq!(r.memory(), 4, "alt digivolve from Lv.5 [Dark Dragon] costs 4");

    // Mandatory discard 2 from hand.
    r.assert_prompt(SelectionKind::Hand, false, 0);
    r.choose_prompt_card("H1", Some(0)).unwrap();
    r.assert_prompt(SelectionKind::Hand, false, 0);
    r.choose_prompt_card("H2", Some(0)).unwrap();

    // Delete 1 opponent Digimon with DP <= 13000 (OPP-14K excluded).
    r.assert_prompt(SelectionKind::OppField, false, 0);
    let ids: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(ids, vec!["OPP-13K"]);
    r.choose_prompt_card("OPP-13K", None).unwrap();
    assert!(r.pending_selection().is_none());
    assert_eq!(r.battle_area_size(1), 1);
}

#[test]
fn ex7_062_end_of_turn_play_cost_cap_reduces_by_hand_size() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX7-062")
        .expect("EX7-062 YAML loads")
        .add_card(mon("EVIL-5", "EvilCost5", CardColor::Purple, 4, 5, 4000, &["Evil"]))
        .add_card(mon("DARK-6", "DarkCost6", CardColor::Purple, 4, 6, 5000, &["Dark Dragon"]))
        .add_card(mon("BEAST-3", "BeastCost3", CardColor::Purple, 3, 3, 2000, &["Beast"]))
        .hand(0, &["BEAST-3", "BEAST-3", "BEAST-3"]) // 3 cards in hand -> max cost = 8 - 3 = 5
        .deck(0, &["BEAST-3"; 5])
        .deck(1, &["BEAST-3"; 5])
        .memory(3)
        .start();
    r.game.enter_main_phase();

    r.place_on_field(0, "EX7-062", Some(0));
    r.inject_trash(0, "EVIL-5");
    r.inject_trash(0, "DARK-6");
    r.inject_trash(0, "BEAST-3");

    r.pass_turn();
    r.assert_prompt(SelectionKind::Trash, true, 0);
    let ids: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(
        ids,
        vec!["EVIL-5"],
        "with 3 cards in hand, cap is 5 -> DARK-6 (cost 6) and BEAST-3 (wrong trait) excluded"
    );
    r.choose_prompt_card("EVIL-5", None).unwrap();
    assert!(r.pending_selection().is_none());
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "EVIL-5"));
}
