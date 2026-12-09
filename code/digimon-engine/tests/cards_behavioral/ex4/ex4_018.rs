//! EX4-018 MailBirdramon — Digimon, Lv.4, Blue, DP 5000, Cost 5.
//!
//! Printed text (official Bandai DB — data/card_bundles/EX4-018.md):
//!   [On Play] 1 of your opponent's Digimon with the lowest level gains
//!   "[When Attacking] Lose 2 memory" until the end of your opponent's turn.
//!   [On Deletion] ＜Save＞ (You may place this card under one of your Tamers.)
//!   Inherited Effect: ＜Jamming＞

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword};
use digimon_engine::selection::TriggerSource;

fn digimon(id: &str, level: u8) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.level = Some(level);
    c.play_cost = 4;
    c.dp = Some(4000);
    c
}

#[test]
fn ex4_018_on_play_grants_when_attacking_lose_2_memory_to_lowest_level_opp_digimon() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX4-018")
        .expect("EX4-018 YAML compiles")
        .add_card(digimon("OPP-LV3", 3))
        .add_card(digimon("OPP-LV5", 5))
        .add_card(digimon("PAD", 3))
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .security(0, &["PAD"; 3])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let mb = r.place_on_field(0, "EX4-018", Some(0));
    assert!(r.game.has_keyword(mb, Keyword::Save));

    let opp_lv3 = r.place_on_field(1, "OPP-LV3", Some(0));
    r.place_on_field(1, "OPP-LV5", Some(0));

    r.fire_on_play(0, mb.index as usize);
    let sel = r
        .pending_selection_view()
        .expect("pick lowest-level opponent Digimon");
    assert_eq!(
        sel.valid_action_ids.len(),
        1,
        "only OPP-LV3 is eligible as lowest level"
    );
    r.execute_action(0, sel.valid_action_ids[0])
        .expect("grant debuff to OPP-LV3");

    // Advance to opponent's turn and attack with OPP-LV3 -> opponent loses 2 memory.
    r.game.turn_player_idx = 1;
    r.game.set_memory(3);
    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(opp_lv3));
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 1, "OPP-LV3's controller must lose 2 memory");
}

#[test]
fn ex4_018_inherited_grants_jamming() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX4-018")
        .expect("EX4-018 YAML compiles")
        .add_card(digimon("HOST", 5))
        .deck(0, &["HOST"; 6])
        .deck(1, &["HOST"; 6])
        .start();
    r.skip_mulligan();
    let host = r.place_stack(0, &["EX4-018", "HOST"]);
    assert!(r.game.has_keyword(host, Keyword::Jamming));
}
