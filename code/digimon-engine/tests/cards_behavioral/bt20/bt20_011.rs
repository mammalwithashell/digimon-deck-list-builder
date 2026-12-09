//! BT20-011 ExVeemon — Digimon, Lv.4, Red, DP 4000, Cost 4 (Mythical Dragon, Free).
//!
//! - Evo: Red Lv.3 / cost 2; Purple Lv.3 / cost 2.
//! - [On Play] [When Digivolving] Delete 1 of your opponent's Digimon with
//!   3000 DP or less. Then, if it's your turn, 2 of your Digimon may DNA
//!   digivolve into a Digimon card with [Imperialdramon] in its name or the
//!   [Free] trait in the hand.
//! - Inherited: [Your Turn] This Digimon gets +2000 DP.

use crate::alt_digivolve_support::*;
use digimon_engine::action::space::ATTACK_START;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_dna_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};

const ID: &str = "BT20-011";

fn digi(id: &str, name: &str, lv: u8, dp: i32, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(lv);
    c.dp = Some(dp);
    c.colors = vec![color];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn bt20_011_evolves_from_red_or_purple_lv3_for_2() {
    assert_single_route(ID, base("R3", "Red Rookie", 3, &[RED], &[]), 2);
    assert_single_route(ID, base("P3", "Purple Rookie", 3, &[PURPLE], &[]), 2);
    assert_not_offered(ID, base("B3", "Blue Rookie", 3, &[BLUE], &[]));
}

#[test]
fn bt20_011_on_play_deletes_3000_or_less_then_dna_digivolves_on_your_turn() {
    let mut imp = make_test_dna_card("IMP-DNA", "Imperialdramon: Dragon Mode", 4, 4, 0);
    imp.level = Some(6);
    imp.dp = Some(12000);
    imp.colors = vec![CardColor::Red];
    imp.traits = vec!["Ancient Dragon".into(), "Free".into()];

    let mut non_match_dna = make_test_dna_card("OTHER-DNA", "Other Fusion", 4, 4, 0);
    non_match_dna.level = Some(5);
    non_match_dna.dp = Some(8000);
    non_match_dna.colors = vec![CardColor::Red];
    non_match_dna.traits = vec!["Dragon".into()];

    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-011 production YAML")
        .add_card(digi("OPP-3K", "Small Opp", 3, 3000, CardColor::Blue, &[]))
        .add_card(digi("OPP-4K", "Big Opp", 4, 4000, CardColor::Blue, &[]))
        .add_card(digi("PARTNER", "Stingmon", 4, 4000, CardColor::Green, &["Free"]))
        .add_card(imp)
        .add_card(non_match_dna)
        .add_card(digi("FILL", "Filler", 3, 2000, CardColor::Red, &[]))
        .hand(0, &[ID, "IMP-DNA", "OTHER-DNA"])
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    r.place_on_field(0, "PARTNER", Some(0));
    let small = r.place_on_field(1, "OPP-3K", Some(0));
    r.place_on_field(1, "OPP-4K", Some(0));

    r.play(0, 0).expect("play BT20-011");

    // Mandatory delete: only the 3000 DP Digimon is legal.
    let del_view = r.pending_selection_view().expect("delete pick");
    assert!(!del_view.is_optional);
    assert_eq!(del_view.valid_action_ids, vec![ATTACK_START + small.index as u16]);
    r.execute_action(0, ATTACK_START + small.index as u16)
        .expect("delete 3000 DP target");
    assert_eq!(r.battle_area_size(1), 1);

    // Optional DNA hand pick: only Imperialdramon/Free DNA card offered.
    let dna_cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(dna_cands, vec!["IMP-DNA".to_string()]);
    r.choose_prompt_card("IMP-DNA", None).expect("pick Imperialdramon");
    r.auto_resolve().expect("finish DNA pair + merge");

    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "IMP-DNA"));
}

#[test]
fn bt20_011_inherited_gives_plus_2000_dp_only_on_your_turn() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-011 production YAML")
        .add_card(digi("HOST", "Host", 5, 7000, CardColor::Red, &[]))
        .add_card(digi("FILL", "Filler", 3, 2000, CardColor::Red, &[]))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let host = r.place_stack(0, &[ID, "HOST"]);
    assert_eq!(r.effective_dp(host), Some(9000));
    r.end_turn();
    assert_eq!(r.effective_dp(host), Some(7000));
}
