//! EX5-031 Chirinmon — Digimon, Lv.5, Yellow, DP 7000, Cost 7.
//! Traits: Holy Beast. Form: Ultimate. Attribute: Vaccine.
//!
//! Printed text (official Bandai DB):
//!   [When Digivolving] By trashing the top card of your security stack,
//!     unsuspend this Digimon.
//!   Inherited:
//!   [When Attacking][Once Per Turn] If there're 6 or fewer total cards in both
//!     players' security stacks, you may place 1 yellow card from your hand on
//!     top of your security stack.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::TriggerSource;

const ID: &str = "EX5-031";

fn colored_card(id: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(4);
    c.dp = Some(4000);
    c.colors = vec![color];
    c
}

#[test]
fn ex5_031_when_digivolving_trashes_top_security_to_unsuspend_and_is_optional() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX5-031 YAML loads")
        .add_card(colored_card("SEC", CardColor::Yellow))
        .security(0, &["SEC", "SEC"])
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let host = r.place_field_stack(0, &[ID], true, 0);
    r.game.enqueue_triggered(
        EffectTiming::WhenDigivolving,
        TriggerSource::Permanent(host),
    );
    r.game.drain_effect_queue();
    r.accept_optional_trigger().expect("accept security trash");

    assert_eq!(r.security_count(0), 1);
    assert_eq!(r.trash_size(0), 1);
    assert!(!r.game.players[0].battle_area[host.index as usize].is_suspended);
}

#[test]
fn ex5_031_when_digivolving_decline_keeps_security_and_suspended() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX5-031 YAML loads")
        .add_card(colored_card("SEC", CardColor::Yellow))
        .security(0, &["SEC"])
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let host = r.place_field_stack(0, &[ID], true, 0);
    r.game.enqueue_triggered(
        EffectTiming::WhenDigivolving,
        TriggerSource::Permanent(host),
    );
    r.game.drain_effect_queue();
    r.decline_optional_trigger().expect("decline security trash");

    assert_eq!(r.security_count(0), 1);
    assert!(r.game.players[0].battle_area[host.index as usize].is_suspended);
}

#[test]
fn ex5_031_inherited_places_yellow_hand_card_on_top_of_security_when_total_lte_6() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX5-031 YAML loads")
        .add_card(colored_card("HOST", CardColor::Yellow))
        .add_card(colored_card("Y-HAND", CardColor::Yellow))
        .add_card(colored_card("R-HAND", CardColor::Red))
        .add_card(colored_card("SEC", CardColor::Yellow))
        .hand(0, &["Y-HAND", "R-HAND"])
        .security(0, &["SEC", "SEC", "SEC"])
        .security(1, &["SEC", "SEC", "SEC"])
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let host = r.place_stack(0, &[ID, "HOST"]);
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();

    // Only Y-HAND is offered (R-HAND is red, not yellow).
    let cands = r.prompt_card_candidates();
    assert_eq!(cands.len(), 1);
    assert_eq!(cands[0].1, "Y-HAND");
    r.choose_prompt_card("Y-HAND", None)
        .expect("place Y-HAND on top of security");

    assert_eq!(r.security_count(0), 4);
    assert_eq!(
        r.game.players[0]
            .security
            .last()
            .unwrap()
            .card_id(&r.game.card_data),
        "Y-HAND",
        "chosen yellow card must sit on top of security"
    );
}
