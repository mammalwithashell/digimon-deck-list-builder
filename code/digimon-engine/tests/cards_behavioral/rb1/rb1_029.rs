//! RB1-029 GulusGammamon — Digimon, Lv.4, Purple, DP 6000, Cost 6.
//! Traits: Dragonkin.
//! Digivolve: Purple Lv.3 / cost 3; [Digivolve] 2 from [Gammamon].
//!
//! Printed text (official Bandai DB — data/card_bundles/RB1-029.md):
//!   [End of Attack] By deleting this Digimon, delete 1 of your opponent's
//!   Digimon with DP less than or equal to the deleted Digimon's DP.
//!   [On Deletion] Play 1 [Gammamon] from your trash suspended without paying
//!   the cost.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, PlaySource};

const CARD_ID: &str = "RB1-029";

const DP_BOOST_SOURCE_YAML: &str = r#"
card: T-BOOST2K
name: Gammamon
kind: digimon
level: 3
color: [red]
cost: 3
dp: 2000
traits: []
effects:
  - kind: aura
    scope: inherited
    active_when: { your_turn: true }
    target: {}
    dp_modifier: 2000
    summary: "[Inherited][Your Turn] +2000 DP"
"#;

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.play_cost = 4;
    c.dp = Some(dp);
    c
}

fn setup() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("RB1-029 YAML compiles")
        .from_dsl_yaml(DP_BOOST_SOURCE_YAML)
        .expect("T-BOOST2K compiles")
        .add_card(digimon("GAMMA", "Gammamon", CardColor::Red, 3, 2000))
        .add_card(digimon("PURP3", "Tsukaimon", CardColor::Purple, 3, 2000))
        .add_card(digimon("RED3", "Agumon", CardColor::Red, 3, 2000))
        .add_card(digimon("OPP-8K", "OppEightK", CardColor::Blue, 5, 8000))
        .add_card(digimon("OPP-9K", "OppNineK", CardColor::Blue, 6, 9000))
        .add_card(digimon("SEC-1K", "SecWeak", CardColor::Blue, 3, 1000))
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 8])
        .deck(1, &["PAD"; 8])
        .security(1, &["SEC-1K", "SEC-1K"])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);
    r
}

#[test]
fn rb1_029_alt_digivolves_from_gammamon_for_2_and_purple_lv3_for_3() {
    // Alt path: Red [Gammamon] for cost 2.
    let mut r_alt = setup();
    let g = r_alt.place_on_field(0, "GAMMA", Some(0));
    let idx = r_alt.add_to_hand(0, CARD_ID);
    assert!(r_alt
        .game
        .digivolve_from_hand(0, idx, g.index as usize, PlaySource::ByDigivolve));
    assert_eq!(r_alt.memory(), 8, "alt-digivolve from [Gammamon] costs 2");

    // Standard path: Purple Lv.3 for cost 3.
    let mut r_std = setup();
    let p = r_std.place_on_field(0, "PURP3", Some(0));
    let idx = r_std.add_to_hand(0, CARD_ID);
    assert!(r_std
        .game
        .digivolve_from_hand(0, idx, p.index as usize, PlaySource::ByDigivolve));
    assert_eq!(r_std.memory(), 7, "standard digivolve from Purple Lv.3 costs 3");

    // Negative: Red non-Gammamon Lv.3 cannot digivolve into RB1-029.
    let mut r_bad = setup();
    let red = r_bad.place_on_field(0, "RED3", Some(0));
    let idx = r_bad.add_to_hand(0, CARD_ID);
    assert!(!r_bad
        .game
        .digivolve_from_hand(0, idx, red.index as usize, PlaySource::ByDigivolve));
}

#[test]
fn rb1_029_end_of_attack_uses_pre_deletion_effective_dp_and_on_deletion_plays_gammamon_suspended() {
    let mut r = setup();
    // RB1-029 (6000 DP) over T-BOOST2K (+2000 DP) => 8000 effective DP!
    let gulus = r.place_stack(0, &["T-BOOST2K", CARD_ID]);
    assert_eq!(r.effective_dp(gulus), Some(8000));
    r.inject_trash(0, "GAMMA");
    r.place_on_field(1, "OPP-8K", Some(0));
    r.place_on_field(1, "OPP-9K", Some(0));

    // Attack player 1 (checks SEC-1K, survives, reaches [End of Attack]).
    r.attack_player(gulus, 1, false);

    // [End of Attack] optional prompt: accept deleting GulusGammamon.
    let eoa = r
        .pending_selection_view()
        .expect("[End of Attack] optional delete-self prompt must appear");
    assert!(eoa.is_optional);
    r.accept_optional_trigger()
        .expect("accept [End of Attack] self-deletion");

    // Pre-removal effective DP was 8000 => OPP-8K is legal, OPP-9K is excluded!
    let del_pick = r
        .pending_selection_view()
        .expect("must prompt to delete opponent Digimon <= 8000 DP");
    assert!(!del_pick.is_optional);
    assert_eq!(
        del_pick.valid_action_ids.len(),
        1,
        "only OPP-8K (<= 8000 DP) should be eligible, not OPP-9K"
    );
    r.execute_action(0, del_pick.valid_action_ids[0])
        .expect("delete OPP-8K");

    // Now [On Deletion] of RB1-029 fires: trash has GAMMA + T-BOOST2K (both named Gammamon).
    let on_del = r
        .pending_selection_view()
        .expect("[On Deletion] must prompt to play 1 [Gammamon] from trash");
    assert!(!on_del.is_optional);
    r.choose_prompt_card("GAMMA", None)
        .expect("play GAMMA from trash suspended");
    let _ = r.auto_resolve();

    // Opponent: OPP-8K deleted, OPP-9K survives.
    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-9K"
    );
    // Player 0: GAMMA played from trash suspended without paying cost.
    assert_eq!(r.battle_area_size(0), 1);
    let played = &r.game.players[0].battle_area[0];
    assert_eq!(played.top_card().card_id(&r.game.card_data), "GAMMA");
    assert!(played.is_suspended, "Gammamon played by [On Deletion] must enter suspended");
    assert_eq!(r.memory(), 10, "playing Gammamon from trash must cost 0 memory");
}
