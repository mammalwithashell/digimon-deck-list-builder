//! EX6-009 Duramon — Digimon, Lv.5, Red, Cost 7, 7000 DP, Weapon/Legend-Arms.
//! - {Hand} [Main] Pay 2 & place under Lv.5 or [Legend-Arms] -> Security A. +1 for turn.
//! - [Your Turn] [OPT] When an effect adds to this Digimon's digivolution cards -> Raid & Piercing.
//! - Inherited: [Your Turn] [OPT] When this Digimon's attack target is switched, trash opp top security.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, Keyword};
use digimon_engine::selection::{AttackTarget, TriggerSource};
use digimon_engine::trigger_context::AttackTargetChangeReason;

const CARD_ID: &str = "EX6-009";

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
fn ex6_009_hand_main_grants_sec_plus_1_and_triggers_raid_and_piercing() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-009 compiles")
        .add_card(digimon("FILLER", CardColor::Red, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(5)
        .start();
    r.skip_mulligan();

    let host = r.place_on_field(0, CARD_ID, Some(0));
    let hand_idx = r.add_to_hand(0, CARD_ID);

    assert!(r.game.activate_hand_main(0, hand_idx));
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), 3, "paid 2 cost");
    assert_eq!(r.game.security_attack_keyword_bonus(host), 1, "gained Security A. +1");
    assert!(r.game.has_keyword(host, Keyword::Raid), "gained Raid");
    assert!(r.game.has_keyword(host, Keyword::Piercing), "gained Piercing");
}

#[test]
fn ex6_009_inherited_trashes_opp_security_only_when_this_digimons_attack_target_switches_opt() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-009 compiles")
        .add_card(digimon("HOST", CardColor::Red, 6, 12000, &["Legend-Arms"]))
        .add_card(digimon("OTHER", CardColor::Red, 4, 5000, &[]))
        .add_card(digimon("OPP", CardColor::Blue, 4, 4000, &[]))
        .add_card(digimon("FILLER", CardColor::Red, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .security(1, &["FILLER", "FILLER", "FILLER"])
        .memory(5)
        .start();
    r.skip_mulligan();

    let host = r.place_stack(0, &[CARD_ID, "HOST"]);
    let other = r.place_on_field(0, "OTHER", Some(0));
    let opp = r.place_on_field(1, "OPP", Some(0));

    // Negative: another Digimon's attack target switches -> must NOT fire.
    let other_card = r.top_card(other);
    r.game.enqueue_triggered(
        EffectTiming::OnAttackTargetChange,
        TriggerSource::AttackTargetChanged {
            player: 0,
            attacker: other,
            card: other_card,
            old_target: AttackTarget::Player(1),
            new_target: AttackTarget::Digimon(opp),
            reason: AttackTargetChangeReason::Raid,
        },
    );
    r.game.drain_effect_queue();
    assert_eq!(r.security_count(1), 3, "other Digimon switch does not trigger Duramon");

    // Positive: host's attack target switches -> trashes 1 opponent security (OPT).
    let host_card = r.top_card(host);
    r.game.enqueue_triggered(
        EffectTiming::OnAttackTargetChange,
        TriggerSource::AttackTargetChanged {
            player: 0,
            attacker: host,
            card: host_card,
            old_target: AttackTarget::Player(1),
            new_target: AttackTarget::Digimon(opp),
            reason: AttackTargetChangeReason::Raid,
        },
    );
    r.game.drain_effect_queue();
    assert_eq!(r.security_count(1), 2, "trashed top opponent security");

    // 2nd switch same turn -> Once Per Turn prevents a second trash.
    r.game.enqueue_triggered(
        EffectTiming::OnAttackTargetChange,
        TriggerSource::AttackTargetChanged {
            player: 0,
            attacker: host,
            card: host_card,
            old_target: AttackTarget::Digimon(opp),
            new_target: AttackTarget::Player(1),
            reason: AttackTargetChangeReason::Blocker,
        },
    );
    r.game.drain_effect_queue();
    assert_eq!(r.security_count(1), 2, "OPT prevents second security trash");
}
