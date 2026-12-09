//! BT5-031 MetalGarurumon — Lv.6 Blue Digimon, Cost 11, DP 11000.
//!
//! Printed:
//! - [When Digivolving] If a Digimon card with [Garurumon] in its name (other
//!   than [KendoGarurumon]) is in this Digimon's digivolution cards, return 1
//!   of your opponent's Digimon with an [On Deletion] effect to the bottom of
//!   its owner's deck.
//! - Inherited: [When Attacking] [Once Per Turn] Gain 1 memory.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT5-031";

fn mon(id: &str, name: &str, level: u8, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = 5;
    c
}

#[test]
fn bt5_031_when_digivolving_bottom_decks_opponent_on_deletion_digimon_with_garurumon_source() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT5-031 loads")
        .dsl_card("BT14-034")
        .expect("BT14-034 (has inherited On Deletion) loads")
        .add_card(mon("GARU", "WereGarurumon", 5, CardColor::Blue, 7000))
        .add_card(mon("FOE-OD", "Host", 5, CardColor::Yellow, 7000))
        .add_card(mon("FOE-PLAIN", "Vanilla", 4, CardColor::Red, 5000))
        .add_card(mon("FILLER", "Filler", 3, CardColor::Blue, 2000))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let mg = r.place_stack(0, &["GARU", ID]);
    // Opponent has 1 Digimon with On Deletion (BT14-034 inherited) and 1 without.
    let _od_foe = r.place_stack(1, &["BT14-034", "FOE-OD"]);
    let _plain_foe = r.place_on_field(1, "FOE-PLAIN", Some(0));
    let opp_deck_before = r.deck_size(1);

    r.game.enqueue_triggered(
        EffectTiming::WhenDigivolving,
        TriggerSource::Permanent(mg),
    );
    r.game.drain_effect_queue();
    let v = r
        .pending_selection_view()
        .expect("must offer only opponent Digimon with [On Deletion]");
    assert_eq!(v.valid_action_ids.len(), 1);
    assert!(!v.is_optional);
    r.execute_action(0, v.valid_action_ids[0]).unwrap();

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(r.deck_size(1), opp_deck_before + 1);
    assert_eq!(
        r.game.players[1]
            .deck
            .first()
            .map(|c| c.card_id(&r.game.card_data)),
        Some("FOE-OD")
    );
}

#[test]
fn bt5_031_kendogarurumon_does_not_satisfy_garurumon_source_condition() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT5-031 loads")
        .dsl_card("BT14-034")
        .expect("BT14-034 loads")
        .add_card(mon("KENDO", "KendoGarurumon", 4, CardColor::Blue, 6000))
        .add_card(mon("FOE-OD", "Host", 5, CardColor::Yellow, 7000))
        .add_card(mon("FILLER", "Filler", 3, CardColor::Blue, 2000))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let mg = r.place_stack(0, &["KENDO", ID]);
    let _od_foe = r.place_stack(1, &["BT14-034", "FOE-OD"]);

    r.game.enqueue_triggered(
        EffectTiming::WhenDigivolving,
        TriggerSource::Permanent(mg),
    );
    r.game.drain_effect_queue();
    assert!(
        r.pending_selection().is_none(),
        "KendoGarurumon must NOT satisfy [Garurumon] source condition"
    );
    assert_eq!(r.battle_area_size(1), 1);
}

#[test]
fn bt5_031_inherited_when_attacking_gains_1_memory_opt() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT5-031 loads")
        .add_card(mon("HOST", "Omnimon", 7, CardColor::White, 15000))
        .add_card(mon("FILLER", "Filler", 3, CardColor::Blue, 2000))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let host = r.place_stack(0, &[ID, "HOST"]);
    r.game.enqueue_triggered(
        EffectTiming::WhenAttacking,
        TriggerSource::Permanent(host),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 4, "inherited [When Attacking] gains 1 memory");

    // OPT: second trigger same turn does not gain memory.
    r.game.enqueue_triggered(
        EffectTiming::WhenAttacking,
        TriggerSource::Permanent(host),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 4, "OPT blocks second trigger same turn");
}
