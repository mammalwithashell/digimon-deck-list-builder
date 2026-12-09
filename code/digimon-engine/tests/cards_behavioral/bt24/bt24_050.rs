//! BT24-050 WereGarurumon — Digimon, Lv.5, Green/Blue, DP 7000, Cost 7.
//! Traits: Beastkin, Iliad, TS. Form: Ultimate. Attribute: Vaccine.
//!
//! Printed text (data/card_bundles/BT24-050.md):
//!   ＜Evade＞
//!   [On Play] [When Digivolving] 1 of your Digimon may unsuspend. Then, 1 of
//!     your opponent's Digimon or Tamers can't unsuspend until their turn ends.
//!   Inherited: [When Attacking] [Once Per Turn] You may play 1 4000 DP or lower
//!     Digimon card with the [Iliad] trait or [Beast], [Animal] or [Sovereign],
//!     other than [Sea Animal], in any of its traits from your hand without
//!     paying the cost.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::space::{encode_attack, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, Keyword, ModifierType};
use digimon_engine::selection::{SelectionKind, TriggerSource};

const CARD_ID: &str = "BT24-050";

fn digimon(id: &str, name: &str, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.dp = Some(dp);
    c.play_cost = level as u16;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn tamer(id: &str) -> CardData {
    let mut c = make_test_card_with_level(id, id, 0);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c.colors = vec![CardColor::Blue];
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT24-050 compiles")
        .add_card(digimon("OWN-ALLY", "OwnAlly", 4, 4000, &[]))
        .add_card(digimon("BEAST-OK", "BeastOk", 3, 4000, &["Beastkin"]))
        .add_card(digimon("SEA-ANIMAL", "SeaAnimal", 3, 3000, &["Sea Animal"]))
        .add_card(digimon("TOO-BIG", "TooBig", 5, 5000, &["Iliad"]))
        .add_card(digimon("HOST-LV6", "HostLv6", 6, 11000, &["Beastkin"]))
        .add_card(tamer("OPP-TAMER"))
        .add_card(digimon("FILLER", "Filler", 3, 2000, &[]))
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
}

#[test]
fn bt24_050_has_evade() {
    let mut r = base().memory(5).start();
    let w = r.place_on_field(0, CARD_ID, Some(0));
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(w, Keyword::Evade));
}

#[test]
fn bt24_050_on_play_may_unsuspend_own_and_locks_opponent_tamer_unsuspend() {
    let mut r = base().memory(5).start();
    let w = r.place_on_field(0, CARD_ID, Some(0));
    let ally = r.place_on_field(0, "OWN-ALLY", Some(0));
    r.game.players[0].battle_area[ally.index as usize].is_suspended = true;
    let opp_t = r.place_on_field(1, "OPP-TAMER", Some(0));

    r.fire_on_play(0, w.index as usize);
    let view = r.pending_selection_view().expect("optional unsuspend pick");
    assert_eq!(view.kind, SelectionKind::OwnField);
    assert!(view.is_optional);
    r.execute_action(0, encode_attack(0, ally.index as u16))
        .unwrap();
    assert!(!r.game.players[0].battle_area[ally.index as usize].is_suspended);

    let lock_view = r.pending_selection_view().expect("mandatory opp lock pick");
    assert_eq!(lock_view.kind, SelectionKind::OppField);
    assert!(!lock_view.is_optional);
    r.execute_action(0, encode_attack(0, opp_t.index as u16))
        .unwrap();
    let _ = r.auto_resolve();

    assert!(r.modifiers().has(opp_t, ModifierType::CannotUnsuspend));
}

#[test]
fn bt24_050_inherited_when_attacking_plays_beast_excludes_sea_animal_and_over_4000() {
    let mut r = base()
        .hand(0, &["BEAST-OK", "SEA-ANIMAL", "TOO-BIG"])
        .memory(2)
        .start();
    let stack = r.place_stack(0, &[CARD_ID, "HOST-LV6"]);
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(stack));
    r.game.drain_effect_queue();

    let candidates: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(
        candidates,
        vec!["BEAST-OK".to_string()],
        "only 4000 DP or lower non-[Sea Animal] Beast/Animal/Sovereign/Iliad is offered"
    );
    r.choose_prompt_card("BEAST-OK", None).unwrap();
    let _ = r.auto_resolve();
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "BEAST-OK"));
    assert_eq!(r.memory(), 2, "played without paying the cost");
}
