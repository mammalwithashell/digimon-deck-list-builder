//! BT6-021 ModokiBetamon — Lv.3 Blue Digimon, Cost 3, DP 2000.
//!
//! Printed:
//! - [All Turns] Your opponent can't gain memory except with Tamer effects.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::effect::{CardEffect, Effect};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, ModifierType};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT6-021";

struct GainMem;
impl CardEffect for GainMem {
    fn effects(&self, card: digimon_engine::card_source::CardHandle) -> Vec<Effect> {
        vec![Effect::on_play(card)
            .name("gain 2 memory")
            .process(|ctx| {
                ctx.gain_memory(2);
            })
            .build()]
    }
}

fn mon(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(3);
    c.colors = vec![CardColor::Red];
    c.dp = Some(2000);
    c.play_cost = 3;
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.colors = vec![CardColor::Red];
    c.play_cost = 3;
    c
}

#[test]
fn bt6_021_blocks_opponent_digimon_memory_gain_but_allows_tamer_and_own_gain() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT6-021 loads")
        .add_card(mon("OPP-DIGI", "OppDigimon"))
        .add_card(tamer("OPP-TAMER", "OppTamer"))
        .add_card(mon("OWN-DIGI", "OwnDigimon"))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.register_effect("OPP-DIGI", std::sync::Arc::new(GainMem));
    r.register_effect("OPP-TAMER", std::sync::Arc::new(GainMem));
    r.register_effect("OWN-DIGI", std::sync::Arc::new(GainMem));

    let _modoki = r.place_on_field(0, ID, Some(0));
    r.game.tick_declarative_effects();
    assert!(
        r.modifiers()
            .player_has(1, ModifierType::CannotGainMemoryExceptFromTamers),
        "ModokiBetamon must install CannotGainMemoryExceptFromTamers on opponent"
    );
    assert!(
        !r.modifiers()
            .player_has(0, ModifierType::CannotGainMemoryExceptFromTamers),
        "ModokiBetamon must not restrict its own controller"
    );

    // Opponent Digimon effect cannot gain memory.
    let opp_digi = r.place_on_field(1, "OPP-DIGI", Some(0));
    let mem_before = r.memory();
    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(opp_digi));
    r.game.drain_effect_queue();
    assert_eq!(
        r.memory(),
        mem_before,
        "opponent Digimon memory gain must be blocked"
    );

    // Opponent Tamer effect CAN still gain memory (moves memory toward P1 -> -2 from P0 perspective).
    let opp_tamer = r.place_on_field(1, "OPP-TAMER", Some(0));
    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(opp_tamer));
    r.game.drain_effect_queue();
    assert_eq!(
        r.memory(),
        mem_before - 2,
        "opponent Tamer memory gain must still succeed"
    );

    // Controller's own Digimon effect CAN still gain memory.
    let own_digi = r.place_on_field(0, "OWN-DIGI", Some(0));
    let mem_before_own = r.memory();
    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(own_digi));
    r.game.drain_effect_queue();
    assert_eq!(
        r.memory(),
        mem_before_own + 2,
        "controller's own Digimon memory gain must still succeed"
    );
}
