//! BT13-034 Kudamon — behavioral tests.
//!
//! [On Play] Reveal the top 3 cards of your deck. Add 1 yellow Digimon card
//!   with the [Vaccine] trait and 1 yellow Tamer card among them to the hand.
//!   Place the rest at the bottom of the deck in any order.
//! Inherited: [When Attacking][Once Per Turn] If there're 6 or fewer total
//!   cards in both players' security stacks, 1 of your opponent's Digimon gets
//!   -2000 DP for the turn.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT13-034";

fn yellow_vaccine(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(4);
    c.colors = vec![CardColor::Yellow];
    c.dp = Some(4000);
    c.traits = vec!["Vaccine".to_string()];
    c
}

fn yellow_tamer(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Yellow];
    c.play_cost = 3;
    c
}

fn red_vaccine(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(4);
    c.colors = vec![CardColor::Red];
    c.dp = Some(5000);
    c.traits = vec!["Vaccine".to_string()];
    c
}

#[test]
fn bt13_034_on_play_reveals_3_adds_yellow_vaccine_digimon_and_yellow_tamer() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT13-034 loads")
        .add_card(yellow_vaccine("YVAC"))
        .add_card(yellow_tamer("YTAM"))
        .add_card(red_vaccine("RVAC"))
        .add_card(make_test_card("FILLER", "Filler"))
        // Top of deck is end of slice; put YVAC, YTAM, RVAC on top.
        .deck(0, &["FILLER", "FILLER", "RVAC", "YTAM", "YVAC"])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let kuda = r.place_on_field(0, ID, Some(0));
    r.fire_on_play(0, kuda.index as usize);
    while let Some(v) = r.pending_selection_view() {
        let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
        r.execute_action(v.selecting_player, pick).unwrap();
    }

    let hand_ids: Vec<&str> = r.game.players[0]
        .hand
        .iter()
        .map(|c| c.card_id(&r.game.card_data))
        .collect();
    assert!(hand_ids.contains(&"YVAC"), "added yellow Vaccine Digimon");
    assert!(hand_ids.contains(&"YTAM"), "added yellow Tamer");
    assert!(!hand_ids.contains(&"RVAC"), "red Vaccine Digimon must go to deck bottom");
    assert_eq!(r.deck_size(0), 3, "2 fillers + 1 remainder returned to bottom");
}

#[test]
fn bt13_034_inherited_when_attacking_debuffs_only_when_total_security_lte_6_opt() {
    // Case 1: total security = 7 (4 + 3) -> does NOT fire.
    let mut r7 = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(yellow_vaccine("HOST"))
        .add_card(red_vaccine("OPP"))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(0, &["FILLER"; 4])
        .security(1, &["FILLER"; 3])
        .start();
    r7.skip_mulligan();
    let host7 = r7.place_stack(0, &[ID, "HOST"]);
    let opp7 = r7.place_on_field(1, "OPP", Some(0));
    r7.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host7));
    r7.game.drain_effect_queue();
    assert!(r7.pending_selection_view().is_none(), "total security 7 > 6");
    assert_eq!(r7.effective_dp(opp7), Some(5000));

    // Case 2: total security = 6 (3 + 3) -> fires once per turn, -2000 DP.
    let mut r6 = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(yellow_vaccine("HOST"))
        .add_card(red_vaccine("OPP"))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(0, &["FILLER"; 3])
        .security(1, &["FILLER"; 3])
        .start();
    r6.skip_mulligan();
    let host6 = r6.place_stack(0, &[ID, "HOST"]);
    let opp6 = r6.place_on_field(1, "OPP", Some(0));
    r6.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host6));
    r6.game.drain_effect_queue();
    while let Some(v) = r6.pending_selection_view() {
        r6.execute_action(v.selecting_player, v.valid_action_ids[0]).unwrap();
    }
    assert_eq!(r6.effective_dp(opp6), Some(3000), "-2000 DP applied");

    // OPT: second attack trigger on same turn must not apply another -2000 DP.
    r6.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host6));
    r6.game.drain_effect_queue();
    assert!(r6.pending_selection_view().is_none(), "OPT caps to once per turn");
    assert_eq!(r6.effective_dp(opp6), Some(3000));
}
