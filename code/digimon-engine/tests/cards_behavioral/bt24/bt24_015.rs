//! BT24-015 MetalGreymon — Digimon, Lv.5, Red/Black, DP 7000, Cost 7.
//! Traits: Cyborg, Titan, TS. Form: Ultimate. Attribute: Virus.
//!
//! Printed text (data/card_bundles/BT24-015.md):
//!   [Security] If your opponent has a level 6 or higher Digimon, play this card
//!     without battling and without paying the cost.
//!   ＜Blocker＞
//!   [All Turns] [Once Per Turn] When attack targets change, delete 1 of your
//!     opponent's Digimon with the lowest DP.
//!   Inherited: [When Attacking] [Once Per Turn] Delete 1 of your opponent's
//!     Digimon with ＜Blocker＞.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::space::{encode_attack, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, Keyword, PlaySource};
use digimon_engine::selection::{AttackTarget, SelectionKind, TriggerSource};
use digimon_engine::trigger_context::AttackTargetChangeReason;

const CARD_ID: &str = "BT24-015";

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = level as u16;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

const BLOCKER_YAML: &str = r#"
card: OPP-BLOCKER
name: OppBlocker
kind: digimon
level: 4
color: [black]
cost: 4
dp: 5000
traits: []
effects:
  - kind: grant_keyword
    keyword: Blocker
"#;

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT24-015 compiles")
        .from_dsl_yaml(BLOCKER_YAML)
        .expect("OPP-BLOCKER compiles")
        .add_card(digimon("GREY-LV4", "Greymon", CardColor::Yellow, 4, 5000, &[]))
        .add_card(digimon("TS-LV4", "TsMon", CardColor::Green, 4, 5000, &["TS"]))
        .add_card(digimon("OPP-LV6", "OppLv6", CardColor::Red, 6, 11000, &[]))
        .add_card(digimon("OPP-LV5", "OppLv5", CardColor::Red, 5, 8000, &[]))
        .add_card(digimon("OPP-LOW", "OppLow", CardColor::Red, 3, 2000, &[]))
        .add_card(digimon("OPP-HIGH", "OppHigh", CardColor::Red, 5, 9000, &[]))
        .add_card(digimon("HOST-LV6", "HostLv6", CardColor::Red, 6, 11000, &[]))
        .add_card(digimon("FILLER", "Filler", CardColor::Red, 3, 2000, &[]))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
}

#[test]
fn bt24_015_alt_digivolve_from_greymon_or_ts_costs_3_and_has_blocker() {
    let mut r = base().memory(10).start();
    let grey = r.place_on_field(0, "GREY-LV4", Some(0));
    let hand_idx = r.add_to_hand(0, CARD_ID);
    assert!(
        r.game
            .digivolve_from_hand(0, hand_idx, grey.index as usize, PlaySource::ByHand),
        "BT24-015 digivolves onto Lv.4 [Greymon]-name for cost 3"
    );
    assert_eq!(r.memory(), 7);
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(grey, Keyword::Blocker));
}

#[test]
fn bt24_015_security_plays_without_battling_when_opponent_has_lv6_or_higher() {
    let mut r = base().security(1, &[CARD_ID]).memory(5).start();
    let atk = r.place_on_field(0, "OPP-LV6", Some(0));
    r.attack_player(atk, 1, false);
    let _ = r.auto_resolve();
    assert!(
        r.game.players[1]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == CARD_ID),
        "BT24-015 plays from security when opponent has Lv.6+"
    );
    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "OPP-LV6"),
        "plays without battling"
    );
}

#[test]
fn bt24_015_security_does_not_play_when_opponent_lacks_lv6() {
    let mut r = base().security(1, &[CARD_ID]).memory(5).start();
    let atk = r.place_on_field(0, "OPP-LV5", Some(0));
    r.attack_player(atk, 1, false);
    let _ = r.auto_resolve();
    assert!(
        r.game.players[1].battle_area.is_empty(),
        "without opponent Lv.6+, BT24-015 does not play from security"
    );
}

#[test]
fn bt24_015_all_turns_opt_deletes_lowest_dp_when_attack_target_changes() {
    let mut r = base().memory(5).start();
    r.place_on_field(0, CARD_ID, Some(0));
    let low = r.place_on_field(1, "OPP-LOW", Some(0));
    let high = r.place_on_field(1, "OPP-HIGH", Some(0));
    let card = r.top_card(high);
    r.game.enqueue_triggered(
        EffectTiming::OnAttackTargetChange,
        TriggerSource::AttackTargetChanged {
            player: 1,
            attacker: high,
            card,
            old_target: AttackTarget::Player(0),
            new_target: AttackTarget::Digimon(digimon_engine::permanent::PermanentHandle {
                player: 0,
                index: 0,
            }),
            reason: AttackTargetChangeReason::Blocker,
        },
    );
    r.game.drain_effect_queue();
    let view = r.pending_selection_view().expect("lowest DP delete prompt");
    assert_eq!(view.kind, SelectionKind::OppField);
    let low_act = encode_attack(0, low.index as u16);
    let high_act = encode_attack(0, high.index as u16);
    assert!(view.valid_action_ids.contains(&low_act));
    assert!(!view.valid_action_ids.contains(&high_act));
    r.execute_action(0, low_act).unwrap();
    let _ = r.auto_resolve();
    assert_eq!(r.battle_area_size(1), 1);

    // Once per turn: a second target change does not prompt again.
    r.game.enqueue_triggered(
        EffectTiming::OnAttackTargetChange,
        TriggerSource::AttackTargetChanged {
            player: 1,
            attacker: digimon_engine::permanent::PermanentHandle { player: 1, index: 0 },
            card,
            old_target: AttackTarget::Player(0),
            new_target: AttackTarget::Digimon(digimon_engine::permanent::PermanentHandle {
                player: 0,
                index: 0,
            }),
            reason: AttackTargetChangeReason::Blocker,
        },
    );
    r.game.drain_effect_queue();
    assert!(r.pending_selection().is_none(), "OPT prevents second trigger");
}

#[test]
fn bt24_015_inherited_when_attacking_deletes_opponent_blocker_only() {
    let mut r = base().memory(5).start();
    let stack = r.place_stack(0, &[CARD_ID, "HOST-LV6"]);
    let blocker = r.place_on_field(1, "OPP-BLOCKER", Some(0));
    let plain = r.place_on_field(1, "OPP-LOW", Some(0));
    r.game.tick_declarative_effects();

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(stack));
    r.game.drain_effect_queue();

    let view = r.pending_selection_view().expect("blocker delete prompt");
    let blocker_act = encode_attack(0, blocker.index as u16);
    let plain_act = encode_attack(0, plain.index as u16);
    assert!(view.valid_action_ids.contains(&blocker_act));
    assert!(!view.valid_action_ids.contains(&plain_act));
    r.execute_action(0, blocker_act).unwrap();
    let _ = r.auto_resolve();
    assert!(r.game.players[1]
        .battle_area
        .iter()
        .all(|p| p.top_card().card_id(&r.game.card_data) != "OPP-BLOCKER"));
}
