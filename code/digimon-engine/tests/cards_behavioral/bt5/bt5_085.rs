//! BT5-085 Armageddemon — Lv.7 White Digimon, Cost 15, DP 15000.
//!
//! Printed:
//! - When this card would be played from the hand, by deleting 1 of your
//!   [Diaboromon], reduce the play cost by 12.
//! - <Rush>
//! - [All Turns] The [When Digivolving] effects on level 7 Digimon don't
//!   activate.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::effect::{CardEffect, Effect};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, Keyword, ModifierType};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT5-085";

struct Lv7WhenDigivolvingGainMemory;
impl CardEffect for Lv7WhenDigivolvingGainMemory {
    fn effects(&self, card: digimon_engine::card_source::CardHandle) -> Vec<Effect> {
        vec![Effect::when_digivolving(card)
            .name("gain 3 memory")
            .process(|ctx| {
                ctx.gain_memory(3);
            })
            .build()]
    }
}

fn mon(id: &str, name: &str, level: u8, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = 12;
    c
}

#[test]
fn bt5_085_deletes_own_diaboromon_to_reduce_play_cost_by_12_and_has_rush() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT5-085 loads")
        .add_card(mon("DIABO", "Diaboromon", 6, CardColor::White, 11000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    r.place_on_field(0, "DIABO", Some(0));
    r.game.decode_action(0, 0);
    // Accept the optional cost reduction and select Diaboromon to delete.
    r.accept_optional_trigger().unwrap();
    if let Some(v) = r.pending_selection_view() {
        r.execute_action(0, v.valid_action_ids[0]).unwrap();
    }
    let _ = r.auto_resolve();

    // Cost 15 - 12 = 3 -> memory 5 - 3 = 2.
    assert_eq!(r.memory(), 2, "play cost reduced from 15 to 3");
    assert_eq!(r.battle_area_size(0), 1, "Diaboromon deleted, Armageddemon played");
    let arma = r.perm_handle(0, 0);
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        ID
    );
    assert!(r.game.has_keyword(arma, Keyword::Rush), "Armageddemon has <Rush>");
}

#[test]
fn bt5_085_suppresses_when_digivolving_effects_on_level_7_digimon_for_both_players() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT5-085 loads")
        .add_card(mon("LV7-FOE", "Omnimon", 7, CardColor::White, 15000))
        .add_card(mon("LV6-FOE", "WarGreymon", 6, CardColor::Red, 12000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.register_effect("LV7-FOE", std::sync::Arc::new(Lv7WhenDigivolvingGainMemory));
    r.register_effect("LV6-FOE", std::sync::Arc::new(Lv7WhenDigivolvingGainMemory));

    let _arma = r.place_on_field(0, ID, Some(0));
    let lv7 = r.place_on_field(1, "LV7-FOE", Some(0));
    let lv6 = r.place_on_field(1, "LV6-FOE", Some(0));
    r.game.tick_declarative_effects();

    assert!(r
        .modifiers()
        .has(lv7, ModifierType::CannotActivateWhenDigivolvingEffects));
    assert!(!r
        .modifiers()
        .has(lv6, ModifierType::CannotActivateWhenDigivolvingEffects));

    // Lv.7 [When Digivolving] must NOT activate.
    let mem_before = r.memory();
    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(lv7));
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), mem_before, "Lv.7 [When Digivolving] suppressed");

    // Lv.6 [When Digivolving] MUST still activate (P1 gains 3 memory -> P0 memory -3).
    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(lv6));
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), mem_before - 3, "Lv.6 [When Digivolving] still activates");
}
