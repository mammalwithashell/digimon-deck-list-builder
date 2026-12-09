//! ST15-14 Tai Kamiya behavioral tests (synthetic boards only).
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const ID: &str = "ST15-14";

fn mon(id: &str, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(4);
    c.colors = vec![CardColor::Black];
    c.dp = Some(dp);
    c.play_cost = 4;
    c
}

#[test]
fn st15_14_memory_setter_sets_to_3_when_2_or_less() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST15-14 loads")
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(1)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let tai = r.place_on_field(0, ID, Some(0));
    r.game.enqueue_triggered(EffectTiming::StartOfYourTurn, TriggerSource::Permanent(tai));
    r.game.drain_effect_queue();
    while let Some(v) = r.pending_selection_view() {
        r.execute_action(v.selecting_player, v.valid_action_ids[0]).unwrap();
    }
    assert_eq!(r.game.memory, 3, "should set memory to 3 when <= 2");
}

#[test]
fn st15_14_suspends_on_attack_target_switch_to_draw_and_buff_dp() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST15-14 loads")
        .add_card(mon("ALLY", 5000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let tai = r.place_on_field(0, ID, Some(0));
    let ally = r.place_on_field(0, "ALLY", Some(0));
    let hand_before = r.hand_size(0);

    r.game.enqueue_triggered(EffectTiming::OnAttackTargetChange, TriggerSource::PlayerBattleArea(0));
    r.game.drain_effect_queue();
    while let Some(v) = r.pending_selection_view() {
        let act = v.valid_action_ids.iter().copied().find(|&a| a != 62).unwrap_or(v.valid_action_ids[0]);
        r.execute_action(v.selecting_player, act).unwrap();
    }

    assert!(r.game.players[0].battle_area[tai.index as usize].is_suspended, "Tai should suspend");
    assert_eq!(r.hand_size(0), hand_before + 1, "should draw 1");
    assert_eq!(r.game.effective_dp(ally), Some(7000), "ally should get +2000 DP");
}

#[test]
fn st15_14_security_plays_self_free() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST15-14 loads")
        .add_card(mon("ATK", 10000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(1, &[ID])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let atk = r.place_on_field(0, "ATK", Some(0));
    r.attack_player(atk, 1, false);
    while let Some(v) = r.pending_selection_view() {
        r.execute_action(v.selecting_player, v.valid_action_ids[0]).unwrap();
    }
    assert!(
        r.game.players[1]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == ID),
        "ST15-14 [Security] should play itself onto P1's field"
    );
}
