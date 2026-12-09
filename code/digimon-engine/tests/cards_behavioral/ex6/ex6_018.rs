//! EX6-018 Lucemon — Digimon, Lv.3, Yellow, Cost 10, 10000 DP, Angel.
//! - [Digivolve] [Cupimon]: Cost 5
//! - Cost -5 when you have no Lv.5 or lower Digimon.
//! - [Start of Your Main Phase] [On Play] Reveal 3; add 1 [Angel]/[Archangel]/
//!   [Three Great Angels]/[Seven Great Demon Lords]; trash rest.
//! - [End of Your Turn] [OPT] Place 1 Lv.6 Digimon on top of security; may
//!   digivolve into [Lucemon: Chaos Mode] in trash free.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "EX6-018";

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn ex6_018_play_cost_reduced_by_5_only_without_lv5_or_lower_digimon() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-018 compiles")
        .add_card(digimon("LV4", "Lv4", CardColor::Yellow, 4, 4000, &[]))
        .add_card(digimon("LV6", "Lv6", CardColor::Yellow, 6, 11000, &[]))
        .add_card(digimon("FILLER", "Filler", CardColor::Yellow, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();

    // With a Lv.6 Digimon only (no Lv.5 or lower), cost is reduced by 5 (10 -> 5).
    r.place_on_field(0, "LV6", Some(0));
    let h1 = r.add_to_hand(0, CARD_ID);
    r.play(0, h1).expect("playable");
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), 5, "play cost reduced by 5 (10 - 5 = 5)");

    // Now EX6-018 (Lv.3) is on the field, so playing a second one pays full cost 10.
    r.game.set_memory(10);
    let h2 = r.add_to_hand(0, CARD_ID);
    r.play(0, h2).expect("playable");
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), 0, "with Lv.3 on field, full play cost 10 is paid");
}

#[test]
fn ex6_018_on_play_and_start_main_reveal_3_add_matching_trait_and_trash_rest() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-018 compiles")
        .add_card(digimon("SGDL", "Daemon", CardColor::Purple, 6, 12000, &["Seven Great Demon Lords"]))
        .add_card(digimon("PLAIN-A", "PlainA", CardColor::Blue, 3, 1000, &["Beast"]))
        .add_card(digimon("PLAIN-B", "PlainB", CardColor::Blue, 3, 1000, &["Beast"]))
        .deck(0, &["PLAIN-A", "SGDL", "PLAIN-B"])
        .deck(1, &["PLAIN-A"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();

    let luce = r.place_on_field(0, CARD_ID, None);
    r.fire_on_play(0, luce.index as usize);
    r.auto_resolve().unwrap();

    let hand_ids: Vec<&str> = r.game.players[0]
        .hand
        .iter()
        .map(|c| c.card_id(&r.game.card_data))
        .collect();
    assert!(hand_ids.contains(&"SGDL"), "SGDL added to hand");
    assert_eq!(r.trash_size(0), 2, "remaining 2 cards trashed");
    assert_eq!(r.deck_size(0), 0);
}

#[test]
fn ex6_018_eot_places_lv6_on_top_security_and_digivolves_into_chaos_mode_from_trash() {
    let mut chaos = digimon(
        "CHAOS",
        "Lucemon: Chaos Mode",
        CardColor::Purple,
        5,
        13000,
        &["Demon Lord", "Seven Great Demon Lords"],
    );
    // Allow evolving from Yellow Lv.3 (EX6-018 is Yellow Lv.3) so normal requirement passes.
    chaos.evo_costs.push(EvoCost {
        card_color: CardColor::Yellow as u8,
        level: 3,
        memory_cost: 6,
    });

    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-018 compiles")
        .add_card(digimon("LV6", "Seraphimon", CardColor::Yellow, 6, 12000, &["Seraph"]))
        .add_card(chaos)
        .add_card(digimon("FILLER", "Filler", CardColor::Yellow, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .security(0, &["FILLER"])
        .memory(3)
        .start();
    r.skip_mulligan();

    let luce = r.place_on_field(0, CARD_ID, Some(0));
    let _lv6 = r.place_on_field(0, "LV6", Some(0));
    r.inject_trash(0, "CHAOS");

    r.game.enqueue_triggered(EffectTiming::EndOfYourTurn, TriggerSource::Permanent(luce));
    r.game.drain_effect_queue();
    assert!(r.pending_is_optional());
    r.accept_optional_trigger().unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.security_count(0), 2, "LV6 placed on top of security");
    assert_eq!(
        r.game.players[0].security.last().unwrap().card_id(&r.game.card_data),
        "LV6"
    );
    assert_eq!(r.battle_area_size(0), 1, "only the digivolved Lucemon stack remains");
    assert_eq!(
        r.game.players[0].battle_area[0].top_card().card_id(&r.game.card_data),
        "CHAOS",
        "digivolved into Lucemon: Chaos Mode from trash for free"
    );
    assert_eq!(r.memory(), 3, "digivolution paid 0 cost");
}
