//! EX6-042 RaijiLudomon — Digimon, Lv.5, Black, Cost 7, 7000 DP, Armor/Legend-Arms.
//! - {Hand} [Main] Pay 2 & place under Lv.5 or [Legend-Arms] -> 1 opp Digimon gains
//!   "[Start of Your Main Phase] This Digimon attacks." until end of opp turn.
//! - [Your Turn] [OPT] When an effect adds to this Digimon's digivolution cards -> Blocker & Reboot.
//! - Inherited: [All Turns] [OPT] When this Digimon would be deleted other than by
//!   your effects, by trashing 1 [Legend-Arms] digivolution card, prevent deletion.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, Keyword};
use digimon_engine::replacement::ReplacementCause;

const CARD_ID: &str = "EX6-042";

fn digimon(id: &str, color: CardColor, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn ex6_042_hand_main_tucks_grants_start_main_forced_attack_and_triggers_blocker_reboot() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-042 compiles")
        .add_card(digimon("OPP", CardColor::Blue, 4, 4000, &[]))
        .add_card(digimon("FILLER", CardColor::Black, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(5)
        .start();
    r.skip_mulligan();

    let host = r.place_on_field(0, CARD_ID, Some(0));
    let opp = r.place_on_field(1, "OPP", Some(0));
    let hand_idx = r.add_to_hand(0, CARD_ID);

    assert!(r.game.activate_hand_main(0, hand_idx));
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), 3, "paid 2 cost");
    assert!(r.game.has_keyword(host, Keyword::Blocker), "gained Blocker");
    assert!(r.game.has_keyword(host, Keyword::Reboot), "gained Reboot");
    assert!(
        !r.game
            .modifiers
            .granted_triggered_for_timing(opp, EffectTiming::StartOfYourMainPhase)
            .is_empty(),
        "opponent Digimon gained [Start of Your Main Phase] attack trigger"
    );
}

#[test]
fn ex6_042_inherited_prevents_opponent_deletion_by_trashing_legend_arms_source_but_not_own_effect() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-042 compiles")
        .add_card(digimon("HOST", CardColor::Black, 6, 12000, &["Legend-Arms"]))
        .add_card(digimon("FILLER", CardColor::Black, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(5)
        .start();
    r.skip_mulligan();

    // Positive: OpponentEffect deletion -> offers optional prevention by trashing EX6-042 (Legend-Arms).
    let host = r.place_stack(0, &[CARD_ID, "HOST"]);
    r.game
        .delete_permanent_with_cause(host, ReplacementCause::OpponentEffect);
    assert!(r.pending_is_optional(), "deletion prevention is optional");
    r.accept_optional_trigger().unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(0), 1, "HOST survived opponent deletion");
    assert_eq!(
        r.game.players[0].battle_area[0].card_sources.len(),
        1,
        "EX6-042 source trashed to pay prevention cost"
    );

    // Negative: OwnEffect deletion -> does NOT offer prevention.
    let host2 = r.place_stack(0, &[CARD_ID, "HOST"]);
    r.game
        .delete_permanent_with_cause(host2, ReplacementCause::OwnEffect);
    assert!(r.pending_selection().is_none(), "own effect cannot be prevented");
    assert_eq!(r.battle_area_size(0), 1, "host2 was deleted by own effect");
}
