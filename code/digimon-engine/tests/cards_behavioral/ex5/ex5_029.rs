//! EX5-029 Reppamon — Digimon, Lv.4, Yellow, DP 4000, Cost 4.
//! Traits: Holy Beast. Form: Champion. Attribute: Vaccine.
//!
//! Printed text (official Bandai DB):
//!   [When Attacking] By trashing the top card of your security stack, for the
//!     turn, when one of your Digimon would next digivolve, reduce the
//!     digivolution cost by 2.
//!   Inherited:
//!   [When Attacking][Once Per Turn] If there're 6 or fewer total cards in both
//!     players' security stacks, 1 of your opponent's Digimon gets -2000 DP for
//!     the turn.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, PlaySource};
use digimon_engine::selection::TriggerSource;

const ID: &str = "EX5-029";

fn yellow_digi(id: &str, level: u8, dp: i32, evo_cost: u16) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.colors = vec![CardColor::Yellow];
    c.evo_costs.push(digimon_engine::card_data::EvoCost {
        card_color: CardColor::Yellow as u8,
        level: level.saturating_sub(1),
        memory_cost: evo_cost,
    });
    c
}

#[test]
fn ex5_029_when_attacking_trashes_top_security_to_reduce_next_digivolve_by_2_once() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX5-029 YAML loads")
        .add_card(yellow_digi("Y-LV5", 5, 7000, 3))
        .add_card(yellow_digi("Y-LV6", 6, 11000, 4))
        .add_card(yellow_digi("FILL", 3, 2000, 0))
        .hand(0, &["Y-LV5", "Y-LV6"])
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .security(0, &["FILL", "FILL"])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let reppa = r.place_on_field(0, ID, Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(reppa));
    r.game.drain_effect_queue();
    r.accept_optional_trigger().expect("accept security trash cost");

    assert_eq!(r.security_count(0), 1, "top security card trashed");
    assert_eq!(r.trash_size(0), 1);

    // Next digivolve (base cost 3) is reduced by 2 -> pays 1.
    let mem_before = r.memory();
    r.game
        .digivolve_from_hand(0, 0, reppa.index as usize, PlaySource::ByHand);
    assert_eq!(r.memory(), mem_before - 1, "cost 3 reduced by 2 = 1");

    // Subsequent digivolve (base cost 4) is NOT reduced (single_fire).
    let mem_before_2 = r.memory();
    r.game
        .digivolve_from_hand(0, 0, reppa.index as usize, PlaySource::ByHand);
    assert_eq!(
        r.memory(),
        mem_before_2 - 4,
        "second digivolve pays full cost 4"
    );
}

#[test]
fn ex5_029_inherited_gives_minus_2000_dp_only_when_total_security_lte_6() {
    let mut opp = make_test_card("OPP", "Opp");
    opp.card_kind = CardKind::Digimon;
    opp.level = Some(4);
    opp.dp = Some(5000);

    let mut host_card = make_test_card("HOST", "Host");
    host_card.card_kind = CardKind::Digimon;
    host_card.level = Some(5);
    host_card.dp = Some(7000);

    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX5-029 YAML loads")
        .add_card(opp)
        .add_card(host_card)
        .security(0, &["HOST", "HOST", "HOST"])
        .security(1, &["HOST", "HOST", "HOST"])
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let host = r.place_stack(0, &[ID, "HOST"]);
    let opp_perm = r.place_on_field(1, "OPP", Some(0));

    // Total security = 3 + 3 = 6 -> triggers!
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();
    let view = r.pending_selection_view().expect("DP -2000 target prompt");
    let pick = *view.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick).expect("pick opp");
    assert_eq!(r.effective_dp(opp_perm), Some(3000));
}

#[test]
fn ex5_029_inherited_does_not_fire_when_total_security_is_7() {
    let mut opp = make_test_card("OPP", "Opp");
    opp.card_kind = CardKind::Digimon;
    opp.level = Some(4);
    opp.dp = Some(5000);

    let mut host_card = make_test_card("HOST", "Host");
    host_card.card_kind = CardKind::Digimon;
    host_card.level = Some(5);
    host_card.dp = Some(7000);

    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX5-029 YAML loads")
        .add_card(opp)
        .add_card(host_card)
        .security(0, &["HOST", "HOST", "HOST", "HOST"])
        .security(1, &["HOST", "HOST", "HOST"])
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let host = r.place_stack(0, &[ID, "HOST"]);
    let opp_perm = r.place_on_field(1, "OPP", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();
    assert!(r.pending_selection().is_none(), "total security 7 must not trigger");
    assert_eq!(r.effective_dp(opp_perm), Some(5000));
}
