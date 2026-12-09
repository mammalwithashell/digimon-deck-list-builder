//! BT24-066 Guilmon — Digimon, Lv.3, Purple, DP 1000, Cost 3.
//! Traits: Reptile, Evil (Rule-granted). Form: Rookie. Attribute: Virus.
//!
//! Printed text (data/card_bundles/BT24-066.md):
//!   [Digivolve] [Gigimon]: Cost 0.
//!   [On Play] Reveal the top 3 cards of your deck. Among them, add 1 [Evil],
//!     [Dark Dragon], [Evil Dragon] or [Dark Knight] trait card or purple Tamer
//!     card to the hand and trash 1 such card. Return the rest to the bottom of
//!     the deck. Then, trash 1 card in your hand.
//!   (Rule) Trait: Has [Evil] Type.
//!   Inherited: [When Attacking] [Once Per Turn] Delete 1 of your opponent's
//!     level 3 Digimon.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::space::encode_attack;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, PlaySource};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "BT24-066";

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = level as u16;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn purple_tamer(id: &str) -> CardData {
    let mut c = make_test_card_with_level(id, id, 0);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c.colors = vec![CardColor::Purple];
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT24-066 compiles")
        .add_card(digimon("GIGIMON", "Gigimon", CardColor::Red, 2, 0, &[]))
        .add_card(digimon(
            "DARK-DRAGON",
            "Growlmon",
            CardColor::Purple,
            4,
            5000,
            &["Dark Dragon"],
        ))
        .add_card(purple_tamer("P-TAMER"))
        .add_card(digimon("HOST-LV4", "HostLv4", CardColor::Purple, 4, 5000, &[]))
        .add_card(digimon("OPP-LV3", "OppLv3", CardColor::Red, 3, 2000, &[]))
        .add_card(digimon("OPP-LV4", "OppLv4", CardColor::Red, 4, 5000, &[]))
        .add_card(digimon("FILLER", "Filler", CardColor::Red, 3, 2000, &[]))
}

#[test]
fn bt24_066_has_rule_evil_trait_and_digivolves_on_gigimon_for_0() {
    let mut r = base()
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
        .memory(3)
        .start();
    let compiled = r.compiled_card(CARD_ID).unwrap();
    assert!(compiled.traits.iter().any(|t| t == "Evil"));
    assert!(compiled.traits.iter().any(|t| t == "Reptile"));

    let gigi = r.place_on_field(0, "GIGIMON", Some(0));
    let hand_idx = r.add_to_hand(0, CARD_ID);
    assert!(r
        .game
        .digivolve_from_hand(0, hand_idx, gigi.index as usize, PlaySource::ByHand));
    assert_eq!(r.memory(), 3);
}

#[test]
fn bt24_066_on_play_reveals_3_adds_1_trashes_1_and_discards_1_from_hand() {
    let mut r = base()
        .deck(0, &["FILLER", "FILLER", "FILLER", "P-TAMER", "DARK-DRAGON"])
        .deck(1, &["FILLER"; 6])
        .hand(0, &["FILLER"])
        .memory(5)
        .start();
    let guil = r.place_on_field(0, CARD_ID, Some(0));
    r.fire_on_play(0, guil.index as usize);

    // Top 3 are DARK-DRAGON, P-TAMER, FILLER.
    // Bucket 1 (to hand): pick DARK-DRAGON; Bucket 2 (to trash): pick P-TAMER.
    r.choose_prompt_card("DARK-DRAGON", None).unwrap();
    r.choose_prompt_card("P-TAMER", None).unwrap();
    // Then trash 1 card in hand: discard FILLER.
    r.choose_prompt_card("FILLER", None).unwrap();
    let _ = r.auto_resolve();

    let hand: Vec<String> = r.game.players[0]
        .hand
        .iter()
        .map(|c| c.card_id(&r.game.card_data).to_string())
        .collect();
    let trash: Vec<String> = r.game.players[0]
        .trash
        .iter()
        .map(|c| c.card_id(&r.game.card_data).to_string())
        .collect();
    assert_eq!(hand, vec!["DARK-DRAGON".to_string()]);
    assert!(trash.contains(&"P-TAMER".to_string()));
    assert!(trash.contains(&"FILLER".to_string()));
}

#[test]
fn bt24_066_inherited_when_attacking_deletes_opponent_level_3_only() {
    let mut r = base()
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
        .memory(5)
        .start();
    let stack = r.place_stack(0, &[CARD_ID, "HOST-LV4"]);
    let lv3 = r.place_on_field(1, "OPP-LV3", Some(0));
    let lv4 = r.place_on_field(1, "OPP-LV4", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(stack));
    r.game.drain_effect_queue();

    let view = r.pending_selection_view().expect("Lv.3 delete prompt");
    assert!(view
        .valid_action_ids
        .contains(&encode_attack(0, lv3.index as u16)));
    assert!(!view
        .valid_action_ids
        .contains(&encode_attack(0, lv4.index as u16)));
    r.execute_action(0, encode_attack(0, lv3.index as u16))
        .unwrap();
    let _ = r.auto_resolve();
    assert_eq!(r.battle_area_size(1), 1);
}
