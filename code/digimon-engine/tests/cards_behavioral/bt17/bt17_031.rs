//! BT17-031 Renamon — Digimon, Lv.3, Yellow, DP 1000, Cost 3.
//!
//! Printed text (official Bandai DB — data/card_bundles/BT17-031.md):
//!   [On Play] Reveal the top 3 cards of your deck. Add 1 Digimon card with
//!   [Kyubimon], [Taomon] or [Sakuyamon] in its name and 1 [Rika Nonaka] or use
//!   cost 2 or higher Option card among them to the hand. Return the rest to the
//!   bottom of the deck.
//!   Inherited Effect:
//!   [Your Turn] [Once Per Turn] When you use Option cards with a use cost of 2
//!   or more, give 1 of your opponent's Digimon ＜Security A. -1＞ until their
//!   turn ends.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, ModifierType};
use digimon_engine::selection::OptionPlayResult;

const CARD_ID: &str = "BT17-031";

fn digimon(id: &str, name: &str, color: CardColor, level: u8) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.play_cost = 4;
    c.dp = Some(5000);
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Yellow];
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c
}

fn option_card(id: &str, cost: u16) -> CardData {
    let mut c = make_test_card(id, id);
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
        .expect("BT17-031 YAML loads")
        .add_card(digimon("TAOMON", "Taomon", CardColor::Yellow, 5))
        .add_card(digimon("SAKUYA", "Sakuyamon", CardColor::Yellow, 6))
        .add_card(digimon("LV4-Y", "Kyubimon", CardColor::Yellow, 4))
        .add_card(digimon("OPP", "OppDigimon", CardColor::Red, 4))
        .add_card(digimon("PLAIN", "Agumon", CardColor::Red, 3))
        .add_card(tamer("RIKA", "Rika Nonaka"))
        .add_card(option_card("OPT-1", 1))
        .add_card(option_card("OPT-2", 2))
        .deck(1, &["PLAIN"; 10])
        .memory(10)
}

#[test]
fn bt17_031_on_play_reveals_3_adds_sakuyamon_line_and_rika_or_cost_2_plus_option() {
    // Case A: Taomon + Rika Nonaka.
    let mut r1 = base_builder()
        .deck(0, &["PLAIN", "RIKA", "TAOMON"])
        .hand(0, &[CARD_ID])
        .start();
    r1.skip_mulligan();
    r1.set_first_player(0);
    r1.set_phase(GamePhase::Main);

    r1.play(0, 0).expect("play BT17-031");
    r1.choose_prompt_card("TAOMON", None).expect("pick TAOMON");
    r1.choose_prompt_card("RIKA", None).expect("pick RIKA");
    r1.auto_resolve().expect("bottom remainder");

    let hand1: Vec<String> = r1.game.players[0]
        .hand
        .iter()
        .map(|c| c.card_id(&r1.game.card_data).to_string())
        .collect();
    assert!(hand1.contains(&"TAOMON".to_string()));
    assert!(hand1.contains(&"RIKA".to_string()));
    assert_eq!(r1.game.players[0].deck[0].card_id(&r1.game.card_data), "PLAIN");

    // Case B: Sakuyamon + cost-2 Option (cost-1 Option excluded from bucket 1).
    let mut r2 = base_builder()
        .deck(0, &["OPT-1", "OPT-2", "SAKUYA"])
        .hand(0, &[CARD_ID])
        .start();
    r2.skip_mulligan();
    r2.set_first_player(0);
    r2.set_phase(GamePhase::Main);

    r2.play(0, 0).expect("play BT17-031");
    r2.choose_prompt_card("SAKUYA", None).expect("pick SAKUYA");
    let b1: Vec<String> = r2
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(b1, vec!["OPT-2".to_string()], "cost-1 Option must not match bucket 1");
    r2.choose_prompt_card("OPT-2", None).expect("pick OPT-2");
    r2.auto_resolve().expect("bottom OPT-1");

    assert_eq!(r2.game.players[0].deck[0].card_id(&r2.game.card_data), "OPT-1");
}

#[test]
fn bt17_031_inherited_on_use_option_cost_2_plus_gives_sec_attack_minus_1_until_opp_turn_end() {
    let mut r = base_builder()
        .deck(0, &["PLAIN"; 10])
        .hand(0, &["OPT-1", "OPT-2", "OPT-2"])
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let _carrier = r.place_stack(0, &[CARD_ID, "LV4-Y"]);
    let opp = r.place_on_field(1, "OPP", Some(0));

    // Cost 1 Option must NOT trigger.
    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Trashed);
    assert_eq!(r.modifiers().sum(opp, ModifierType::SecurityAttackChange), 0);

    // Cost 2 Option MUST trigger and apply Security A. -1.
    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Pending);
    let view = r.pending_selection_view().expect("pick opponent Digimon for Sec A -1");
    assert!(!view.is_optional);
    r.execute_action(0, view.valid_action_ids[0])
        .expect("apply Security A -1 to OPP");
    assert_eq!(r.modifiers().sum(opp, ModifierType::SecurityAttackChange), -1);

    // Second cost 2 Option same turn: [Once Per Turn] prevents stacking.
    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Trashed);
    assert_eq!(r.modifiers().sum(opp, ModifierType::SecurityAttackChange), -1);

    // End of your turn -> STILL active during opponent's turn!
    r.end_turn();
    assert_eq!(
        r.modifiers().sum(opp, ModifierType::SecurityAttackChange),
        -1,
        "<Security A. -1> must persist through opponent's turn"
    );

    // End of opponent's turn -> expires!
    r.end_turn();
    assert_eq!(
        r.modifiers().sum(opp, ModifierType::SecurityAttackChange),
        0,
        "<Security A. -1> must expire at the end of opponent's turn"
    );
}
