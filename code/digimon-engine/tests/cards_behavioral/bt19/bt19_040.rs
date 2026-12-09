//! BT19-040 Sakuyamon — Digimon, Lv.6, Yellow, DP 11000, Cost 11.
//!
//! Printed text (official Bandai DB — data/card_bundles/BT19-040.md):
//!   [Digivolve] [Sakuyamon: Maid Mode]: Cost 1
//!   [When Digivolving] ＜Draw 2＞. Then, you may use 1 single-color Option card
//!   with a use cost of 5 or less from your hand without paying the cost.
//!   [Your Turn] [Once Per Turn] When you use Option cards with a use cost of 2
//!   or more, play 1 [Pipe Fox] Token. (Digimon/yellow/6000 DP/＜Blocker＞)

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword};
use digimon_engine::selection::OptionPlayResult;

const CARD_ID: &str = "BT19-040";

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.play_cost = 6;
    c.dp = Some(dp);
    c
}

fn option_card(id: &str, colors: Vec<CardColor>, cost: u16) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Option;
    c.colors = colors;
    c.level = None;
    c.dp = None;
    c.play_cost = cost;
    c
}

fn base_builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT19-040 YAML loads")
        .add_card(digimon("LV5-Y", "Taomon", CardColor::Yellow, 5, 7000))
        .add_card(digimon(
            "MAID",
            "Sakuyamon: Maid Mode",
            CardColor::Yellow,
            6,
            12000,
        ))
        .add_card(option_card("OPT-1", vec![CardColor::Yellow], 1))
        .add_card(option_card("OPT-2", vec![CardColor::Yellow], 2))
        .add_card(option_card("OPT-5-SINGLE", vec![CardColor::Yellow], 5))
        .add_card(option_card(
            "OPT-3-MULTI",
            vec![CardColor::Yellow, CardColor::Purple],
            3,
        ))
        .add_card(option_card("OPT-6-SINGLE", vec![CardColor::Yellow], 6))
        .add_card(digimon("PAD", "Pad", CardColor::Yellow, 3, 2000))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .memory(10)
}

#[test]
fn bt19_040_alt_digivolves_over_sakuyamon_maid_mode_for_cost_1() {
    let mut r = base_builder().hand(0, &[CARD_ID]).start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let maid = r.place_on_field(0, "MAID", Some(0));
    let mem_before = r.memory();
    r.game.decode_action(encode_digivolve(0, maid.index as u16), 0);
    let _ = r.auto_resolve();

    assert_eq!(r.memory(), mem_before - 1);
    assert_eq!(
        r.game.players[0].battle_area[maid.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        CARD_ID
    );
}

#[test]
fn bt19_040_when_digivolving_draws_2_uses_single_color_cost_5_option_and_plays_pipe_fox() {
    let mut r = base_builder()
        .hand(0, &[CARD_ID, "OPT-5-SINGLE", "OPT-3-MULTI", "OPT-6-SINGLE"])
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let lv5 = r.place_on_field(0, "LV5-Y", Some(0));
    let mem_before = r.memory();
    let deck_before = r.deck_size(0);

    r.game.decode_action(encode_digivolve(0, lv5.index as u16), 0);

    // 1 draw for digivolve + 2 draws from [When Digivolving] = 3 cards drawn.
    assert_eq!(r.deck_size(0), deck_before - 3);
    assert!(r.pending_is_optional(), "using the Option from hand is optional");

    // Only single-color cost <= 5 Option is offered (multi-color and cost 6 excluded).
    let cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(cands, vec!["OPT-5-SINGLE".to_string()]);

    r.choose_prompt_card("OPT-5-SINGLE", None)
        .expect("use single-color cost-5 Option free");
    let _ = r.auto_resolve();

    // Paid only the 3 digivolve cost (Option was free), and Pipe Fox token was played!
    assert_eq!(r.memory(), mem_before - 3);
    let token_idx = r.game.players[0]
        .battle_area
        .iter()
        .position(|p| p.top_card().card_id(&r.game.card_data) == "TOKEN_PIPE_FOX")
        .expect("Pipe Fox token must be played after using cost >= 2 Option");
    let token_h = r.perm_handle(0, token_idx);
    assert_eq!(r.effective_dp(token_h), Some(6000));
    assert!(r.game.has_keyword(token_h, Keyword::Blocker));
}

#[test]
fn bt19_040_on_use_option_ignores_cost_1_and_respects_once_per_turn() {
    let mut r = base_builder()
        .hand(0, &["OPT-1", "OPT-2", "OPT-2"])
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    r.place_on_field(0, CARD_ID, Some(0));

    // Cost 1 Option: no token.
    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Trashed);
    assert_eq!(r.battle_area_size(0), 1);

    // First cost 2 Option: plays 1 Pipe Fox token.
    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Trashed);
    assert_eq!(r.battle_area_size(0), 2);
    let pipe_fox_count = r.game.players[0]
        .battle_area
        .iter()
        .filter(|p| p.top_card().card_id(&r.game.card_data) == "TOKEN_PIPE_FOX")
        .count();
    assert_eq!(pipe_fox_count, 1);

    // Second cost 2 Option same turn: [Once Per Turn] prevents a second token.
    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Trashed);
    assert_eq!(r.battle_area_size(0), 2);
}
