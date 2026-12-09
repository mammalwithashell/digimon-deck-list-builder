//! BT19-034 Kyubimon — Digimon, Lv.4, Yellow, DP 5000, Cost 5.
//!
//! Printed text (official Bandai DB — data/card_bundles/BT19-034.md):
//!   [When Digivolving] If you have 1 or fewer Tamers, you may play 1
//!   [Rika Nonaka] from your hand without paying the cost.
//!   Inherited Effect:
//!   [Your Turn] [Once Per Turn] When you use Option cards with a use cost of 2
//!   or more, 1 of your opponent's Digimon gets -2000 DP for the turn.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};
use digimon_engine::selection::OptionPlayResult;

const CARD_ID: &str = "BT19-034";

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.play_cost = 4;
    c.dp = Some(dp);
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
        .expect("BT19-034 YAML loads")
        .add_card(digimon("LV3-Y", "Renamon", CardColor::Yellow, 3, 2000))
        .add_card(digimon("LV5-Y", "Taomon", CardColor::Yellow, 5, 7000))
        .add_card(digimon("OPP", "OppDigimon", CardColor::Red, 4, 5000))
        .add_card(tamer("RIKA", "Rika Nonaka"))
        .add_card(tamer("OTHER-TAMER", "T.K. Takaishi"))
        .add_card(option_card("OPT-1", 1))
        .add_card(option_card("OPT-2", 2))
        .add_card(digimon("PAD", "Pad", CardColor::Yellow, 3, 2000))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .memory(10)
}

#[test]
fn bt19_034_when_digivolving_plays_rika_nonaka_free_with_one_or_fewer_tamers() {
    let mut r = base_builder()
        .hand(0, &[CARD_ID, "RIKA", "OTHER-TAMER"])
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let lv3 = r.place_on_field(0, "LV3-Y", Some(0));
    // 1 Tamer already on field still satisfies "1 or fewer Tamers".
    r.place_on_field(0, "OTHER-TAMER", Some(0));

    let mem_before = r.memory();
    r.game.decode_action(encode_digivolve(0, lv3.index as u16), 0);

    assert!(r.pending_is_optional(), "playing [Rika Nonaka] is optional");
    let cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(cands, vec!["RIKA".to_string()], "only [Rika Nonaka] is offered");

    r.choose_prompt_card("RIKA", None)
        .expect("play Rika Nonaka from hand free");
    let _ = r.auto_resolve();

    // Paid only the 2 digivolve cost; Rika played for free.
    assert_eq!(r.memory(), mem_before - 2);
    assert_eq!(r.battle_area_size(0), 3, "LV3->BT19-034, OTHER-TAMER, and RIKA on field");
}

#[test]
fn bt19_034_when_digivolving_does_not_trigger_with_two_tamers() {
    let mut r = base_builder().hand(0, &[CARD_ID, "RIKA"]).start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let lv3 = r.place_on_field(0, "LV3-Y", Some(0));
    r.place_on_field(0, "OTHER-TAMER", Some(0));
    r.place_on_field(0, "OTHER-TAMER", Some(0));

    r.game.decode_action(encode_digivolve(0, lv3.index as u16), 0);

    assert!(
        r.pending_selection().is_none(),
        "with 2 Tamers on field, [When Digivolving] must not offer playing Rika"
    );
    assert_eq!(r.battle_area_size(0), 3);
}

#[test]
fn bt19_034_inherited_on_use_option_cost_2_plus_gives_minus_2000_dp_opt() {
    let mut r = base_builder()
        .hand(0, &["OPT-1", "OPT-2", "OPT-2"])
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let _carrier = r.place_stack(0, &[CARD_ID, "LV5-Y"]);
    let opp = r.place_on_field(1, "OPP", Some(0));
    assert_eq!(r.effective_dp(opp), Some(5000));

    // Cost 1 Option must NOT trigger inherited -2000 DP.
    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Trashed);
    assert!(r.pending_selection().is_none());
    assert_eq!(r.effective_dp(opp), Some(5000));

    // Cost 2 Option MUST trigger inherited -2000 DP.
    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Pending);
    let view = r.pending_selection_view().expect("pick opponent Digimon for -2000 DP");
    assert!(!view.is_optional);
    r.execute_action(0, view.valid_action_ids[0])
        .expect("apply -2000 DP to OPP");
    assert_eq!(r.effective_dp(opp), Some(3000));

    // Second cost 2 Option on same turn must NOT trigger again ([Once Per Turn]).
    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Trashed);
    assert!(r.pending_selection().is_none());
    assert_eq!(r.effective_dp(opp), Some(3000));

    // -2000 DP expires at end of turn.
    r.end_turn();
    assert_eq!(r.effective_dp(opp), Some(5000));
}
