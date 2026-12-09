//! EX5-023 WereGarurumon (X Antibody) — Digimon, Lv.5, Blue/Purple, DP 8000, Cost 8.
//! Traits: Beastkin, X Antibody. Form: Ultimate. Attribute: Vaccine.
//!
//! Printed text (official Bandai DB):
//!   [Digivolve] [WereGarurumon]: Cost 1
//!   [When Digivolving] By trashing 2 cards in your hand, unsuspend this Digimon.
//!     Then, if [WereGarurumon] or [X Antibody] is in this Digimon's digivolution
//!     cards, you may return 1 Digimon card with [Garurumon] or [X Antibody] in
//!     its name from your trash to the hand.
//!   Inherited:
//!   [When Attacking][Once Per Turn] If this Digimon has [Garurumon] or [Omnimon]
//!     in its name, by trashing 1 card in your hand, unsuspend this Digimon.

use crate::alt_digivolve_support::*;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, PlaySource};
use digimon_engine::selection::{SelectionKind, TriggerSource};

const ID: &str = "EX5-023";

fn digi(id: &str, name: &str, level: u8, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(i32::from(level) * 1000);
    c.colors = vec![color];
    c
}

#[test]
fn ex5_023_digivolution_routes_and_cost_choice() {
    assert_single_route(ID, base("B4", "Blue Lv4", 4, &[CardColor::Blue], &[]), 4);
    assert_single_route(ID, base("P4", "Purple Lv4", 4, &[CardColor::Purple], &[]), 4);
    assert_single_route(ID, base("WG5", "WereGarurumon", 5, &[CardColor::Red], &[]), 1);
    assert_cost_choice(ID, base("WGB4", "WereGarurumon", 4, &[CardColor::Blue], &[]), 1, 4);
    assert_not_offered(ID, base("R4", "Red Lv4", 4, &[CardColor::Red], &[]));
}

#[test]
fn ex5_023_wd_trash_2_unsuspends_and_recovers_garurumon_when_weregarurumon_in_sources() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX5-023 YAML loads")
        .add_card(digi("WG", "WereGarurumon", 5, CardColor::Red))
        .add_card(digi("GARU", "MetalGarurumon", 6, CardColor::Blue))
        .add_card(digi("FILL", "Filler", 3, CardColor::Red))
        .hand(0, &[ID, "FILL", "FILL"])
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let host = r.place_field_stack(0, &["WG"], true, 0);
    r.inject_trash(0, "GARU");

    r.game
        .digivolve_from_hand(0, 0, host.index as usize, PlaySource::ByHand);

    // Outer optional prompt for "By trashing 2 cards in your hand".
    r.accept_optional_trigger().expect("accept trash 2");
    for _ in 0..2 {
        let view = r.pending_selection_view().expect("hand discard pick");
        assert_eq!(view.kind, SelectionKind::Hand);
        r.execute_action(0, view.valid_action_ids[0]).expect("discard");
    }

    // WereGarurumon is in sources -> optional trash recovery prompt.
    r.choose_prompt_card("GARU", None)
        .expect("recover MetalGarurumon from trash");

    assert!(!r.game.players[0].battle_area[host.index as usize].is_suspended);
    assert!(
        r.game.players[0]
            .hand
            .iter()
            .any(|c| c.card_id(&r.game.card_data) == "GARU"),
        "MetalGarurumon must be returned to hand"
    );
}

#[test]
fn ex5_023_wd_declining_trash_2_skips_unsuspend_and_recovery() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX5-023 YAML loads")
        .add_card(digi("WG", "WereGarurumon", 5, CardColor::Red))
        .add_card(digi("GARU", "MetalGarurumon", 6, CardColor::Blue))
        .add_card(digi("FILL", "Filler", 3, CardColor::Red))
        .hand(0, &[ID, "FILL", "FILL"])
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let host = r.place_field_stack(0, &["WG"], true, 0);
    r.inject_trash(0, "GARU");

    r.game
        .digivolve_from_hand(0, 0, host.index as usize, PlaySource::ByHand);
    r.decline_optional_trigger().expect("decline trash 2");

    assert!(r.pending_selection().is_none());
    assert!(
        r.game.players[0].battle_area[host.index as usize].is_suspended,
        "declining cost must leave Digimon suspended"
    );
    assert!(
        !r.game.players[0]
            .hand
            .iter()
            .any(|c| c.card_id(&r.game.card_data) == "GARU"),
        "declining cost must NOT recover from trash (official Q&A)"
    );
}

#[test]
fn ex5_023_inherited_when_attacking_opt_unsuspends_garurumon_host() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX5-023 YAML loads")
        .add_card(digi("MGARU", "MetalGarurumon", 6, CardColor::Blue))
        .add_card(digi("FILL", "Filler", 3, CardColor::Blue))
        .hand(0, &["FILL", "FILL"])
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let host = r.place_field_stack(0, &[ID, "MGARU"], true, 0);

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();

    r.accept_optional_trigger().expect("accept inherited trash 1");
    let view = r.pending_selection_view().expect("hand discard pick");
    r.execute_action(0, view.valid_action_ids[0]).expect("discard 1");

    assert!(!r.game.players[0].battle_area[host.index as usize].is_suspended);
    assert_eq!(r.trash_size(0), 1);

    // Once per turn: re-suspending and triggering again must not offer the effect.
    r.game.players[0].battle_area[host.index as usize].is_suspended = true;
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();
    assert!(r.pending_selection().is_none(), "OPT must block second activation");
}
