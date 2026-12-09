//! P-223 Kuzuhamon — Digimon, Lv.6, Purple/Yellow, DP 11000, Cost 11.
//!
//! Printed text (official Bandai DB — data/card_bundles/P-223.md):
//!   Standard digivolve: Purple Lv.5 / Cost 3, Yellow Lv.5 / Cost 3.
//!   [Digivolve] Lv.6 w/[Maid Mode] in name: Cost 1
//!   When this card would be played, if you have 3 or fewer security cards,
//!   reduce the play cost by 4.
//!   [On Play] [When Digivolving] You may use 1 [Onmyōjutsu] or [Plug-In] trait
//!   Option card from your hand or trash without paying the cost.
//!   [All Turns] [Once Per Turn] When you use Option cards, you may play 1
//!   [Pipe Fox] Token. (Digimon/yellow/6000 DP/＜Blocker＞)
//!   (Rule) Name: Also treated as [Sakuyamon].

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword};
use digimon_engine::selection::OptionPlayResult;

const CARD_ID: &str = "P-223";

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.play_cost = 6;
    c.dp = Some(dp);
    c
}

fn option_card(id: &str, cost: u16, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Option;
    c.colors = vec![CardColor::Yellow];
    c.level = None;
    c.dp = None;
    c.play_cost = cost;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn base_builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("P-223 YAML loads")
        .add_card(digimon("LV5-P", "Doumon", CardColor::Purple, 5, 7000))
        .add_card(digimon("LV5-Y", "Taomon", CardColor::Yellow, 5, 7000))
        .add_card(digimon(
            "MAID-RED",
            "Sakuyamon: Maid Mode",
            CardColor::Red,
            6,
            12000,
        ))
        .add_card(option_card("ONMYO", 2, &["Onmyōjutsu"]))
        .add_card(option_card("PLUGIN", 1, &["Plug-In"]))
        .add_card(option_card("PLAIN-OPT", 2, &[]))
        .add_card(digimon("PAD", "Pad", CardColor::Yellow, 3, 2000))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .memory(15)
}

#[test]
fn p_223_also_treated_as_sakuyamon_and_digivolves_over_purple_yellow_lv5_and_maid_mode() {
    let r_meta = base_builder().start();
    let compiled = r_meta.compiled_card(CARD_ID).expect("P-223 compiles");
    assert!(
        compiled.also_treated_as.iter().any(|n| n == "Sakuyamon"),
        "P-223 must be also_treated_as [Sakuyamon]; got {:?}",
        compiled.also_treated_as
    );

    // Yellow Lv.5 -> cost 3 (missing from lossy cards.json, authoritative in Bandai DB).
    let mut r1 = base_builder().hand(0, &[CARD_ID]).start();
    r1.skip_mulligan();
    r1.set_first_player(0);
    r1.set_phase(GamePhase::Main);
    let lv5y = r1.place_on_field(0, "LV5-Y", Some(0));
    let mem1 = r1.memory();
    r1.game.decode_action(encode_digivolve(0, lv5y.index as u16), 0);
    let _ = r1.auto_resolve();
    assert_eq!(r1.memory(), mem1 - 3);

    // Lv.6 w/[Maid Mode] in name (any color) -> cost 1.
    let mut r2 = base_builder().hand(0, &[CARD_ID]).start();
    r2.skip_mulligan();
    r2.set_first_player(0);
    r2.set_phase(GamePhase::Main);
    let maid = r2.place_on_field(0, "MAID-RED", Some(0));
    let mem2 = r2.memory();
    r2.game.decode_action(encode_digivolve(0, maid.index as u16), 0);
    let _ = r2.auto_resolve();
    assert_eq!(r2.memory(), mem2 - 1);
}

#[test]
fn p_223_reduces_play_cost_by_4_with_3_or_fewer_security() {
    // 3 security -> cost 11 - 4 = 7.
    let mut r_low = base_builder()
        .security(0, &["PAD", "PAD", "PAD"])
        .hand(0, &[CARD_ID])
        .start();
    r_low.skip_mulligan();
    r_low.set_first_player(0);
    r_low.set_phase(GamePhase::Main);
    let mem_before = r_low.memory();
    r_low.play(0, 0).expect("play P-223 with 3 security");
    assert_eq!(r_low.memory(), mem_before - 7);

    // 4 security -> full cost 11.
    let mut r_high = base_builder()
        .security(0, &["PAD", "PAD", "PAD", "PAD"])
        .hand(0, &[CARD_ID])
        .start();
    r_high.skip_mulligan();
    r_high.set_first_player(0);
    r_high.set_phase(GamePhase::Main);
    let mem_before2 = r_high.memory();
    r_high.play(0, 0).expect("play P-223 with 4 security");
    assert_eq!(r_high.memory(), mem_before2 - 11);
}

#[test]
fn p_223_on_play_uses_onmyojutsu_option_from_trash_and_triggers_optional_pipe_fox() {
    let mut r = base_builder()
        .security(0, &["PAD", "PAD", "PAD"])
        .hand(0, &[CARD_ID])
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    r.inject_trash(0, "ONMYO");
    r.inject_trash(0, "PLAIN-OPT");

    r.play(0, 0).expect("play P-223");
    assert!(r.pending_is_optional(), "[On Play] Option use is optional");

    let cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(
        cands,
        vec!["ONMYO".to_string()],
        "only [Onmyōjutsu]/[Plug-In] Option offered"
    );

    r.choose_prompt_card("ONMYO", None)
        .expect("use ONMYO from trash free");

    // Using ONMYO triggers P-223 [All Turns][OPT] optional Pipe Fox token play.
    assert!(r.pending_is_optional(), "Pipe Fox play is optional on P-223");
    r.accept_optional_trigger().expect("accept Pipe Fox token");

    let token_idx = r.game.players[0]
        .battle_area
        .iter()
        .position(|p| p.top_card().card_id(&r.game.card_data) == "TOKEN_PIPE_FOX")
        .expect("Pipe Fox token played");
    let token_h = r.perm_handle(0, token_idx);
    assert_eq!(r.effective_dp(token_h), Some(6000));
    assert!(r.game.has_keyword(token_h, Keyword::Blocker));
}

#[test]
fn p_223_all_turns_pipe_fox_triggers_on_any_option_and_declining_preserves_opt() {
    let mut r = base_builder()
        .hand(0, &["PLUGIN", "PLUGIN", "PLUGIN"])
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    r.place_on_field(0, CARD_ID, Some(0));

    // 1st cost-1 Option: triggers P-223 (no cost >= 2 floor), decline -> no token, OPT preserved.
    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Pending);
    r.decline_optional_trigger().expect("decline Pipe Fox on 1st option");
    assert_eq!(r.battle_area_size(0), 1);

    // 2nd cost-1 Option same turn: still triggers because 1st was declined; accept -> plays token.
    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Pending);
    r.accept_optional_trigger().expect("accept Pipe Fox on 2nd option");
    assert_eq!(r.battle_area_size(0), 2);

    // 3rd cost-1 Option same turn: OPT now spent -> no trigger.
    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Trashed);
    assert!(r.pending_selection().is_none());
    assert_eq!(r.battle_area_size(0), 2);
}
