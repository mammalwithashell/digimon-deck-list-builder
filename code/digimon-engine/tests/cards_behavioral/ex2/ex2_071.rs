//! EX2-071 Death Slinger — Option, Purple, Cost 4.
//!
//! Printed text (official Bandai DB — data/card_bundles/EX2-071.md):
//!   When this card is trashed from your deck, gain 1 memory.
//!   [Main] Delete 1 of your opponent's level 4 or lower Digimon. For every 10
//!   cards in your trash, add 1 to the maximum level of the Digimon you can
//!   choose with this effect.
//!   [Security] Activate this card's [Main] effect.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::{OptionPlayResult, TriggerSource};

fn digimon(id: &str, color: CardColor, level: u8) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.play_cost = 4;
    c.dp = Some(4000);
    c
}

#[test]
fn ex2_071_main_scales_max_level_by_trash_count() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX2-071")
        .expect("EX2-071 YAML compiles")
        .add_card(digimon("PURP-ALLY", CardColor::Purple, 3))
        .add_card(digimon("OPP-LV5", CardColor::Red, 5))
        .add_card(digimon("OPP-LV6", CardColor::Red, 6))
        .add_card(digimon("PAD", CardColor::Purple, 3))
        .hand(0, &["EX2-071"])
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    // 10 cards in trash => max level = 4 + 1 = 5.
    for _ in 0..10 {
        r.inject_trash(0, "PAD");
    }
    r.place_on_field(0, "PURP-ALLY", Some(0));
    r.place_on_field(1, "OPP-LV5", Some(0));
    r.place_on_field(1, "OPP-LV6", Some(0));

    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Pending);
    let sel = r.pending_selection_view().expect("delete Lv5- target");
    assert_eq!(
        sel.valid_action_ids.len(),
        1,
        "only Lv5 Digimon should be eligible with 10 cards in trash"
    );
    r.execute_action(0, sel.valid_action_ids[0])
        .expect("delete OPP-LV5");

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-LV6"
    );
}

#[test]
fn ex2_071_trashed_from_deck_gains_1_memory() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX2-071")
        .expect("EX2-071 YAML compiles")
        .dsl_card("EX10-037")
        .expect("EX10-037 mill driver compiles")
        .add_card(digimon("PAD", CardColor::Purple, 3))
        .deck(0, &["PAD", "PAD", "EX2-071", "PAD"])
        .deck(1, &["PAD"; 6])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let miller = r.place_on_field(0, "EX10-037", Some(0));
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(miller),
    );
    r.game.drain_effect_queue();

    assert_eq!(r.memory(), 4, "milled Death Slinger must gain 1 memory");
}

#[test]
fn ex2_071_security_deletes_lv4_or_lower() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX2-071")
        .expect("EX2-071 YAML compiles")
        .add_card(digimon("OPP-LV4", CardColor::Red, 4))
        .add_card(digimon("PAD", CardColor::Purple, 3))
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .security(0, &["EX2-071"])
        .memory(0)
        .start();
    r.skip_mulligan();
    r.set_first_player(1);
    r.set_phase(GamePhase::Main);
    let opp = r.place_on_field(1, "OPP-LV4", Some(0));
    let _ = r.attack_player(opp, 0, false);

    let sel = r.pending_selection_view().expect("security delete prompt");
    r.execute_action(0, sel.valid_action_ids[0])
        .expect("delete OPP-LV4");
    assert_eq!(r.battle_area_size(1), 0);
}
