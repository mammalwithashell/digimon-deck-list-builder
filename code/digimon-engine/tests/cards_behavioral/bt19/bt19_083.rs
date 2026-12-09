//! BT19-083 Rika Nonaka — Tamer, Yellow, Cost 3.
//!
//! Printed text (official Bandai DB — data/card_bundles/BT19-083.md):
//!   [On Play] Reveal the top 3 cards of your deck. Add 1 Digimon card with
//!   [Renamon], [Kyubimon], [Taomon] or [Sakuyamon] in its name and 1 Option
//!   card with [Plug-In] in its name among them to the hand. Return the rest to
//!   the bottom of the deck.
//!   [Your Turn] When you use Option cards with a use cost of 2 or more, by
//!   suspending this Tamer, gain 1 memory.
//!   [Security] Play this card without paying the cost.

use digimon_dsl::compiled::{CompiledClause, CompiledTiming};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};
use digimon_engine::selection::OptionPlayResult;

const CARD_ID: &str = "BT19-083";

fn digimon(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Yellow];
    c.level = Some(4);
    c.play_cost = 4;
    c.dp = Some(5000);
    c
}

fn option_card(id: &str, name: &str, cost: u16) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Option;
    c.colors = vec![CardColor::Yellow];
    c.level = None;
    c.dp = None;
    c.play_cost = cost;
    c
}

fn base_builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT19-083 YAML loads")
        .add_card(digimon("KYUBI", "Kyubimon"))
        .add_card(digimon("PLAIN", "Agumon"))
        .add_card(option_card("PLUGIN", "High-Speed Plug-In H", 2))
        .add_card(option_card("OPT-1", "Tiny Option", 1))
        .add_card(option_card("OPT-2", "CostTwo Option", 2))
        .deck(1, &["PLAIN"; 8])
        .memory(10)
}

#[test]
fn bt19_083_on_play_reveals_3_adds_sakuyamon_line_digimon_and_plugin_option() {
    let mut r = base_builder()
        .deck(0, &["PLAIN", "PLUGIN", "KYUBI"])
        .hand(0, &[CARD_ID])
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    r.play(0, 0).expect("play BT19-083 Rika Nonaka");

    // Bucket 0: Digimon with Renamon/Kyubimon/Taomon/Sakuyamon in name.
    let b0: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(b0, vec!["KYUBI".to_string()]);
    r.choose_prompt_card("KYUBI", None).expect("pick KYUBI");

    // Bucket 1: Option with [Plug-In] in name.
    let b1: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(b1, vec!["PLUGIN".to_string()]);
    r.choose_prompt_card("PLUGIN", None).expect("pick PLUGIN");

    r.auto_resolve().expect("bottom remainder");

    let hand_ids: Vec<String> = r.game.players[0]
        .hand
        .iter()
        .map(|c| c.card_id(&r.game.card_data).to_string())
        .collect();
    assert!(hand_ids.contains(&"KYUBI".to_string()));
    assert!(hand_ids.contains(&"PLUGIN".to_string()));
    assert_eq!(r.deck_size(0), 1);
    assert_eq!(
        r.game.players[0].deck[0].card_id(&r.game.card_data),
        "PLAIN"
    );
}

#[test]
fn bt19_083_your_turn_on_use_option_cost_2_plus_suspends_for_1_memory() {
    let mut r = base_builder()
        .deck(0, &["PLAIN"; 8])
        .hand(0, &["OPT-1", "OPT-2", "OPT-2"])
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let rika = r.place_on_field(0, CARD_ID, Some(0));

    // Cost 1 Option must NOT trigger Rika.
    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Trashed);
    assert!(r.pending_selection().is_none());
    assert!(!r.game.players[0].battle_area[rika.index as usize].is_suspended);
    assert_eq!(r.memory(), 9);

    // Cost 2 Option triggers Rika's optional suspend-for-memory.
    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Pending);
    r.accept_optional_trigger().expect("suspend Rika for +1 memory");
    assert!(r.game.players[0].battle_area[rika.index as usize].is_suspended);
    // 9 - 2 (option cost) + 1 (Rika) = 8.
    assert_eq!(r.memory(), 8);

    // Already suspended: second cost 2 Option must NOT trigger Rika.
    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Trashed);
    assert!(r.pending_selection().is_none());
    assert_eq!(r.memory(), 6);
}

#[test]
fn bt19_083_has_security_play_clause() {
    let r = base_builder().deck(0, &["PLAIN"; 4]).start();
    let compiled = r.compiled_card(CARD_ID).expect("BT19-083 compiles");
    assert!(compiled.effects.iter().any(|clause| matches!(
        clause,
        CompiledClause::Triggered(t) if t.when.contains(&CompiledTiming::OnSecurity)
    )));
}
