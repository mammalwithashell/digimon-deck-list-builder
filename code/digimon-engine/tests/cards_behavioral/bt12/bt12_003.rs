//! BT12-003 Koromon — Lv.2 Yellow Digi-Egg.
//!
//! Printed:
//! - Inherited: [Your Turn] [Once Per Turn] When one of your yellow or red
//!   Tamers becomes suspended, 1 of your opponent's Digimon gets -1000 DP for
//!   the turn.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::effect::{CardEffect, Effect};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::permanent::PermanentHandle;
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT12-003";

struct SuspendTarget {
    target: PermanentHandle,
}
impl CardEffect for SuspendTarget {
    fn effects(&self, card: digimon_engine::card_source::CardHandle) -> Vec<Effect> {
        let target = self.target;
        vec![Effect::on_play(card)
            .name("suspend target")
            .process(move |ctx| {
                ctx.suspend(target);
            })
            .build()]
    }
}

fn mon(id: &str, name: &str, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(3);
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = 3;
    c
}

fn tamer(id: &str, name: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.colors = vec![color];
    c.play_cost = 3;
    c
}

#[test]
fn bt12_003_inherited_debuffs_opponent_digimon_opt_when_yellow_or_red_tamer_suspends() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT12-003 loads")
        .add_card(mon("HOST", "Agumon", CardColor::Yellow, 2000))
        .add_card(mon("FOE", "Greymon", CardColor::Red, 5000))
        .add_card(tamer("Y-TAMER", "Marcus Damon", CardColor::Yellow))
        .add_card(tamer("R-TAMER", "Tai Kamiya", CardColor::Red))
        .add_card(tamer("B-TAMER", "Matt Ishida", CardColor::Blue))
        .add_card(mon("SUSP1", "Suspender1", CardColor::Yellow, 1000))
        .add_card(mon("SUSP2", "Suspender2", CardColor::Yellow, 1000))
        .add_card(mon("SUSP3", "Suspender3", CardColor::Yellow, 1000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let _host = r.place_stack(0, &[ID, "HOST"]);
    let foe = r.place_on_field(1, "FOE", Some(0));
    let blue_tamer = r.place_on_field(0, "B-TAMER", Some(0));
    let yellow_tamer = r.place_on_field(0, "Y-TAMER", Some(0));
    let red_tamer = r.place_on_field(0, "R-TAMER", Some(0));

    // Negative: suspending a Blue Tamer must NOT trigger Koromon.
    r.register_effect("SUSP1", std::sync::Arc::new(SuspendTarget { target: blue_tamer }));
    let s1 = r.place_on_field(0, "SUSP1", Some(0));
    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(s1));
    r.game.drain_effect_queue();
    assert_eq!(r.effective_dp(foe), Some(5000), "blue tamer does not trigger");

    // Positive: suspending a Yellow Tamer triggers -1000 DP.
    r.register_effect("SUSP2", std::sync::Arc::new(SuspendTarget { target: yellow_tamer }));
    let s2 = r.place_on_field(0, "SUSP2", Some(0));
    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(s2));
    r.game.drain_effect_queue();
    r.auto_resolve().unwrap();
    assert_eq!(r.effective_dp(foe), Some(4000), "yellow tamer gives -1000 DP");

    // OPT: suspending a second qualifying (Red) Tamer same turn does NOT trigger again.
    r.register_effect("SUSP3", std::sync::Arc::new(SuspendTarget { target: red_tamer }));
    let s3 = r.place_on_field(0, "SUSP3", Some(0));
    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(s3));
    r.game.drain_effect_queue();
    let _ = r.auto_resolve();
    assert_eq!(r.effective_dp(foe), Some(4000), "OPT blocks second debuff same turn");
}
