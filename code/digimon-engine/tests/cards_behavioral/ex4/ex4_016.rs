//! EX4-016 Greymon — Digimon, Lv.4, Blue, DP 4000, Cost 4.
//!
//! Printed text (official Bandai DB — data/card_bundles/EX4-016.md):
//!   [On Play] Reveal the top 3 cards of your deck. Add 1 [Kiriha Aonuma] and
//!   1 blue or black card with DigiXros requirements among them to your hand.
//!   Trash the rest.
//!   [On Deletion] ＜Save＞ (You may place this card under one of your Tamers.)
//!   Inherited Effect:
//!   [When Attacking] ＜Draw 1＞.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword};
use digimon_engine::selection::TriggerSource;

fn digimon(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.level = Some(5);
    c.play_cost = 7;
    c.dp = Some(7000);
    c
}

#[test]
fn ex4_016_on_play_reveals_3_adds_kiriha_and_blue_digixros_and_trashes_rest() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX4-016")
        .expect("EX4-016 YAML compiles")
        .dsl_card("EX4-062")
        .expect("EX4-062 (also treated as Kiriha Aonuma) compiles")
        .dsl_card("BT19-025")
        .expect("BT19-025 (Blue/Black DigiXros) compiles")
        .add_card(digimon("MISS", "Agumon"))
        // Top 3 cards (back of vec): MISS, BT19-025, EX4-062.
        .deck(0, &["MISS", "MISS", "BT19-025", "EX4-062"])
        .deck(1, &["MISS"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let greymon = r.place_on_field(0, "EX4-016", Some(0));
    assert!(r.game.has_keyword(greymon, Keyword::Save));

    r.fire_on_play(0, greymon.index as usize);
    r.choose_prompt_card("EX4-062", None)
        .expect("pick Kiriha Aonuma (EX4-062 alias)");
    r.choose_prompt_card("BT19-025", None)
        .expect("pick Blue/Black DigiXros MetalGreymon");
    let _ = r.auto_resolve();

    let hand_ids: Vec<String> = r.game.players[0]
        .hand
        .iter()
        .map(|c| c.card_id(&r.game.card_data).to_string())
        .collect();
    assert!(hand_ids.contains(&"EX4-062".to_string()));
    assert!(hand_ids.contains(&"BT19-025".to_string()));
    assert_eq!(r.trash_size(0), 1, "remaining revealed card must be trashed");
}

#[test]
fn ex4_016_inherited_when_attacking_draws_1() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX4-016")
        .expect("EX4-016 YAML compiles")
        .add_card(digimon("HOST", "MetalGreymon"))
        .add_card(digimon("PAD", "Pad"))
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let host = r.place_stack(0, &["EX4-016", "HOST"]);
    let before = r.hand_size(0);
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();
    assert_eq!(r.hand_size(0), before + 1);
}
