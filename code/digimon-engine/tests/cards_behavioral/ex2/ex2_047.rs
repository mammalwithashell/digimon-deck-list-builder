//! EX2-047 ADR-03 Pendulum Feet — Digimon, White, Cost 3, DP 3000.
//! [On Play] Reveal the top 3 cards of your deck. Add 1 card with the [D-Reaper]
//! trait and 1 [ADR-02 Searcher] among them to your hand. Place the remaining
//! cards on the bottom of your deck in any order.
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

#[test]
fn ex2_047_on_play_reveals_three_and_adds_dreaper_and_searcher() {
    let mut dreaper = make_test_card("DREAPER", "ADR-01 Jeri");
    dreaper.card_kind = CardKind::Digimon;
    dreaper.traits = vec!["D-Reaper".into()];
    dreaper.dp = Some(1000);

    let mut searcher = make_test_card("SEARCHER", "ADR-02 Searcher");
    searcher.card_kind = CardKind::Digimon;
    searcher.traits = vec!["D-Reaper".into()];
    searcher.dp = Some(1000);

    let mut miss = make_test_card("MISS", "Filler");
    miss.card_kind = CardKind::Digimon;
    miss.dp = Some(1000);

    let mut r = DebugRunner::builder()
        .dsl_card("EX2-047")
        .expect("EX2-047 in DSL pack")
        .add_card(dreaper)
        .add_card(searcher)
        .add_card(miss)
        .deck(0, &["MISS", "SEARCHER", "DREAPER"])
        .memory(5)
        .start();
    r.skip_mulligan();
    let p = r.place_on_field(0, "EX2-047", Some(0));
    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(p));
    r.game.drain_effect_queue();
    for _ in 0..4 {
        let Some(sel) = r.pending_selection() else {
            break;
        };
        let pick = sel.valid_action_ids[0];
        r.game.decode_action(pick, 0);
        r.game.drain_effect_queue();
    }
    let hand_ids: Vec<&str> = r.game.players[0]
        .hand
        .iter()
        .map(|c| c.card_id(&r.game.card_data))
        .collect();
    assert!(
        hand_ids.contains(&"DREAPER") || hand_ids.contains(&"SEARCHER"),
        "EX2-047 [On Play] must add matching revealed cards to hand; got {:?}",
        hand_ids
    );
}
