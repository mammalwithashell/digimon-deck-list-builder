//! EX12-033 Amphimon — DUAL card (Digimon + Option).
//! Digimon face: Lv.6, Blue/Yellow, DP 12000, Cyborg / DS, Mega, Data.
//! - Digivolve: Blue Lv.5 / Cost 4; Yellow Lv.5 / Cost 4;
//!   [Digivolve] Lv.5 w/[Jellymon] in text or w/[DS] trait: Cost 3.
//! - [When Digivolving] [When Attacking] [Counter] You may trash up to 3 cards
//!   in your hand. Then, to 1 of your opponent's Digimon, give -4000 DP until
//!   your turn ends for each card this effect trashed.
//! - [All Turns] [Once Per Turn] When any of your Digimon with [Jellymon] in
//!   their texts or the [DS] trait would leave the battle area, by returning 3
//!   cards from your trash to the bottom of the deck, they don't leave.
//! Option face: Blue, Use Cost 5, <Use Req. ([DS] trait)>, <Arts Digivolve>.
//! - [Main] Trash any 4 cards under your opponent's Digimon or Tamers. Then,
//!   you may return 1 of your opponent's Digimon or Tamers without cards under
//!   it to the hand.

#![allow(dead_code, unused_imports)]

use digimon_dsl::compiled::CompiledCardKind;
use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, PlaySource};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::{OptionPlayResult, TriggerSource};

const CARD_ID: &str = "EX12-033";

fn digimon(
    id: &str,
    name: &str,
    color: CardColor,
    level: u8,
    dp: i32,
    traits: &[&str],
) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 5;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn jellymon_text_digimon(id: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = digimon(id, "Thetismon", color, level, dp, &["Mollusk"]);
    c.effect_text = "References [Jellymon] in its text.".to_string();
    c
}

fn tamer(id: &str, name: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![color];
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c
}

#[test]
fn ex12_033_dual_metadata_and_alt_digivolve_paths() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX12-033 compiles")
        .add_card(digimon("DS-5", "DsFive", CardColor::Green, 5, 7000, &["DS"]))
        .add_card(jellymon_text_digimon("JELLY-5", CardColor::Purple, 5, 7000))
        .add_card(digimon("FILLER", "Filler", CardColor::Blue, 3, 2000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let compiled = r.compiled_card(CARD_ID).expect("compiled EX12-033");
    assert_eq!(compiled.kind, CompiledCardKind::Dual);
    let dual = compiled.dual.as_ref().expect("dual metadata");
    assert!(
        dual.option.keywords.iter().any(|k| k == "ArtsDigivolve"),
        "Option face carries Arts Digivolve"
    );

    // Green Lv.5 with [DS] trait digivolves for cost 3.
    let base_ds = r.place_on_field(0, "DS-5", Some(0));
    let h1 = r.add_to_hand(0, CARD_ID);
    assert!(r
        .game
        .digivolve_from_hand(0, h1, base_ds.index as usize, PlaySource::ByDigivolve));
    // Decline hand trash on When Digivolving.
    if let Some(v) = r.pending_selection_view() {
        r.execute_action(v.selecting_player, PASS).unwrap();
    }
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), 7, "alt-digivolve over [DS] Lv.5 costs 3");

    // Purple Lv.5 with [Jellymon] in text digivolves for cost 3.
    let base_jelly = r.place_on_field(0, "JELLY-5", Some(0));
    let h2 = r.add_to_hand(0, CARD_ID);
    assert!(r
        .game
        .digivolve_from_hand(0, h2, base_jelly.index as usize, PlaySource::ByDigivolve));
    if let Some(v) = r.pending_selection_view() {
        r.execute_action(v.selecting_player, PASS).unwrap();
    }
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), 4, "alt-digivolve over [Jellymon]-text Lv.5 costs 3");
}

#[test]
fn ex12_033_wd_trashes_2_hand_cards_and_gives_minus_8000_dp_until_your_turn_ends() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX12-033 compiles")
        .add_card(digimon("H1", "Hand1", CardColor::Blue, 3, 2000, &[]))
        .add_card(digimon("H2", "Hand2", CardColor::Blue, 3, 2000, &[]))
        .add_card(digimon("H3", "Hand3", CardColor::Blue, 3, 2000, &[]))
        .add_card(digimon("OPP", "OppBoss", CardColor::Red, 6, 12000, &[]))
        .hand(0, &["H1", "H2", "H3"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let amphi = r.place_on_field(0, CARD_ID, Some(0));
    let opp = r.place_on_field(1, "OPP", Some(0));

    r.game.enqueue_triggered(
        EffectTiming::WhenDigivolving,
        TriggerSource::Permanent(amphi),
    );
    r.game.drain_effect_queue();

    // Trash 2 of 3 cards, then PASS on the 3rd pick.
    for _ in 0..2 {
        let v = r.pending_selection_view().expect("hand trash pick");
        let pick = v
            .valid_action_ids
            .iter()
            .copied()
            .find(|&id| id != PASS)
            .expect("non-pass hand card");
        r.execute_action(v.selecting_player, pick).unwrap();
    }
    let v_stop = r.pending_selection_view().expect("may stop after 2 cards");
    assert!(v_stop.is_optional);
    r.execute_action(v_stop.selecting_player, PASS).unwrap();

    // Choose opponent Digimon for -8000 DP.
    let v_opp = r.pending_selection_view().expect("choose opp Digimon for -DP");
    r.execute_action(v_opp.selecting_player, v_opp.valid_action_ids[0])
        .unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.trash_size(0), 2, "2 cards trashed from hand");
    assert_eq!(r.hand_size(0), 1, "1 card kept in hand");
    assert_eq!(
        r.effective_dp(opp),
        Some(4000),
        "12000 - 2 * 4000 = 4000 DP"
    );
}

#[test]
fn ex12_033_all_turns_opt_returns_3_trash_to_prevent_ds_and_jellymon_leaving() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX12-033 compiles")
        .add_card(jellymon_text_digimon("ALLY-JELLY", CardColor::Blue, 4, 5000))
        .add_card(digimon("ALLY-OTHER", "PlainAlly", CardColor::Red, 4, 5000, &[]))
        .add_card(digimon("T1", "Trash1", CardColor::Blue, 3, 2000, &[]))
        .add_card(digimon("T2", "Trash2", CardColor::Blue, 3, 2000, &[]))
        .add_card(digimon("T3", "Trash3", CardColor::Blue, 3, 2000, &[]))
        .deck(0, &["T1"; 5])
        .deck(1, &["T1"; 5])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let amphi = r.place_on_field(0, CARD_ID, Some(0));
    let ally_jelly = r.place_on_field(0, "ALLY-JELLY", Some(0));
    let ally_other = r.place_on_field(0, "ALLY-OTHER", Some(0));
    for id in ["T1", "T2", "T3"] {
        r.inject_trash(0, id);
    }

    // Mass deletion targets Amphimon (DS), AllyJelly (Jellymon in text), and AllyOther (neither).
    r.game.delete_permanents_batch(
        vec![amphi, ally_jelly, ally_other],
        ReplacementCause::OpponentEffect,
    );

    assert!(
        r.pending_is_optional(),
        "Amphimon's [All Turns][OPT] replacement must be offered"
    );
    r.accept_optional_trigger().expect("accept replacement");

    // Pick 3 cards from trash to return to deck bottom.
    for _ in 0..3 {
        let v = r.pending_selection_view().expect("pick trash card to return");
        r.execute_action(v.selecting_player, v.valid_action_ids[0])
            .expect("pick trash card");
    }
    r.auto_resolve().unwrap();

    // Amphimon + AllyJelly stay; AllyOther is deleted; 3 trash cards returned to deck bottom.
    assert_eq!(
        r.battle_area_size(0),
        2,
        "DS + Jellymon-text Digimon prevented from leaving; plain Digimon deleted"
    );
    assert_eq!(r.deck_size(0), 8, "3 cards returned from trash to deck bottom");
    assert!(
        r.game.players[0]
            .trash
            .iter()
            .any(|c| c.card_id(&r.game.card_data) == "ALLY-OTHER"),
        "plain Digimon went to trash"
    );
}

#[test]
fn ex12_033_option_main_trashes_4_opp_digimon_and_tamer_sources_then_bounces_sourceless() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX12-033 compiles")
        .add_card(digimon("OWN-DS", "GreenDs", CardColor::Green, 4, 5000, &["DS"]))
        .add_card(digimon("S1", "Src1", CardColor::Red, 3, 2000, &[]))
        .add_card(digimon("S2", "Src2", CardColor::Red, 3, 2000, &[]))
        .add_card(digimon("S3", "Src3", CardColor::Red, 3, 2000, &[]))
        .add_card(digimon("S4", "Src4", CardColor::Red, 3, 2000, &[]))
        .add_card(digimon("OPP-DIGI", "OppDigi", CardColor::Red, 5, 8000, &[]))
        .add_card(tamer("OPP-TAMER", "OppTamer", CardColor::Red))
        .hand(0, &[CARD_ID])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    // Green [DS] Digimon satisfies <Use Req. ([DS] trait)> without a Blue card.
    r.place_on_field(0, "OWN-DS", Some(0));
    // Opponent has a Digimon with 2 sources and a Tamer with 2 sources (4 total).
    let opp_digi = r.place_stack(1, &["S1", "S2", "OPP-DIGI"]);
    let opp_tamer = r.place_stack(1, &["S3", "S4", "OPP-TAMER"]);

    assert_eq!(
        r.game.play_option_from_hand(0, 0),
        OptionPlayResult::Pending,
        "Option face playable via <Use Req. ([DS] trait)>"
    );

    // Trash all 4 sources across opponent's Digimon and Tamer.
    for _ in 0..4 {
        let v = r
            .pending_selection_view()
            .expect("select opponent Digimon or Tamer source to trash");
        r.execute_action(v.selecting_player, v.valid_action_ids[0])
            .expect("trash source");
    }

    assert_eq!(
        r.game.players[1].battle_area[opp_digi.index as usize]
            .card_sources
            .len(),
        1,
        "opponent Digimon has 0 sources left"
    );
    assert_eq!(
        r.game.players[1].battle_area[opp_tamer.index as usize]
            .card_sources
            .len(),
        1,
        "opponent Tamer has 0 sources left"
    );

    // Now bounce 1 of opponent's sourceless Digimon or Tamers (both eligible).
    let v_bounce = r
        .pending_selection_view()
        .expect("may return 1 sourceless opponent Digimon or Tamer to hand");
    let non_pass: Vec<u16> = v_bounce
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&id| id != PASS)
        .collect();
    assert_eq!(
        non_pass.len(),
        2,
        "both sourceless Digimon and sourceless Tamer must be bounce targets"
    );
    r.execute_action(v_bounce.selecting_player, non_pass[1])
        .expect("bounce opponent Tamer");
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1, "1 opponent permanent bounced to hand");
    assert_eq!(r.hand_size(1), 1, "bounced permanent returned to opponent's hand");
    assert_eq!(r.trash_size(1), 4, "4 sources trashed");
}
