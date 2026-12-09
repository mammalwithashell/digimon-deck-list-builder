//! EX6-037 Spadamon — Digimon, Lv.3, Black/Red, Cost 3, 1000 DP, Weapon/Legend-Arms.
//! - {Hand} [Main] Pay 1 & place under Lv.3 or [Legend-Arms] -> Draw 1.
//! - [On Play] By trashing 1 [Legend-Arms] card in hand, Draw 2.
//! - Inherited: [When Attacking] [OPT] Delete 1 opp Digimon with 3000 DP or less.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "EX6-037";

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
fn ex6_037_hand_main_tucks_and_draws_1_and_on_play_trashes_legend_arms_for_draw_2() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-037 compiles")
        .add_card(digimon("LA-CARD", CardColor::Black, 4, 4000, &["Legend-Arms"]))
        .add_card(digimon("FILLER", CardColor::Black, 3, 1000, &[]))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(5)
        .start();
    r.skip_mulligan();

    let target = r.place_on_field(0, "LA-CARD", Some(0));
    let hand_idx = r.add_to_hand(0, CARD_ID);
    let deck_before = r.deck_size(0);

    assert!(r.game.activate_hand_main(0, hand_idx));
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), 4, "paid 1 cost");
    assert_eq!(r.deck_size(0), deck_before - 1, "drew 1");
    assert_eq!(
        r.game.players[0].battle_area[target.index as usize].card_sources.len(),
        2
    );

    // [On Play] trash 1 Legend-Arms in hand -> Draw 2
    r.add_to_hand(0, "LA-CARD");
    let spad = r.place_on_field(0, CARD_ID, None);
    let deck_pre_op = r.deck_size(0);
    r.fire_on_play(0, spad.index as usize);
    assert!(r.pending_is_optional());
    r.accept_optional_trigger().unwrap();
    r.auto_resolve().unwrap();
    assert_eq!(r.deck_size(0), deck_pre_op - 2, "drew 2 after trashing Legend-Arms");
    assert_eq!(r.trash_size(0), 1);
}

#[test]
fn ex6_037_inherited_deletes_3000_dp_or_less_only_opt() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-037 compiles")
        .add_card(digimon("HOST", CardColor::Red, 4, 5000, &["Legend-Arms"]))
        .add_card(digimon("SMALL", CardColor::Blue, 3, 3000, &[]))
        .add_card(digimon("BIG", CardColor::Blue, 4, 4000, &[]))
        .add_card(digimon("FILLER", CardColor::Black, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(5)
        .start();
    r.skip_mulligan();

    let host = r.place_stack(0, &[CARD_ID, "HOST"]);
    r.place_on_field(1, "SMALL", Some(0));
    r.place_on_field(1, "BIG", Some(0));

    r.game.enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1, "only SMALL (3000 DP) deleted, BIG (4000 DP) survives");
    assert_eq!(
        r.game.players[1].battle_area[0].top_card().card_id(&r.game.card_data),
        "BIG"
    );

    // OPT check: another SMALL placed and attacked again same turn -> no deletion.
    r.place_on_field(1, "SMALL", Some(0));
    r.game.enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();
    assert_eq!(r.battle_area_size(1), 2, "OPT prevents second deletion");
}
