//! ST22-03 Kyubimon — Digimon, Lv.4, Yellow, DP 6000, Cost 5.
//!
//! Printed text (official Bandai DB — data/card_bundles/ST22-03.md):
//!   [When Moving] [When Digivolving] Reveal the top 3 cards of your deck. Add
//!   1 card with [Renamon], [Kyubimon], [Taomon], [Sakuyamon] or [Rika Nonaka]
//!   in its name or the [Onmyōjutsu] or [Plug-In] trait among them to the
//!   hand. Return the rest to the bottom of the deck.
//!   Inherited Effect: ＜Barrier＞

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword};
use digimon_engine::selection::TriggerSource;

fn digimon(id: &str, name: &str, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Yellow];
    c.level = Some(3);
    c.play_cost = 3;
    c.dp = Some(2000);
    c.traits = traits.iter().map(|t| (*t).to_string()).collect();
    c
}

#[test]
fn st22_03_when_digivolving_reveals_3_and_adds_matching_card() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST22-03")
        .expect("ST22-03 YAML compiles")
        .add_card(digimon("TAOMON", "Taomon", &["Wizard"]))
        .add_card(digimon("MISS", "Agumon", &["Reptile"]))
        // Top 3 cards (back of vec) are MISS, TAOMON, MISS.
        .deck(0, &["MISS", "MISS", "TAOMON", "MISS"])
        .deck(1, &["MISS"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let kyubi = r.place_on_field(0, "ST22-03", Some(0));
    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(kyubi));
    r.game.drain_effect_queue();

    r.choose_prompt_card("TAOMON", None)
        .expect("pick Taomon from reveal");
    let _ = r.auto_resolve();

    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "TAOMON"));
    assert_eq!(r.deck_size(0), 3, "2 remaining cards returned to bottom");
}

#[test]
fn st22_03_when_moving_triggers_reveal_search() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST22-03")
        .expect("ST22-03 YAML compiles")
        .add_card(digimon("PLUGIN", "Test Plug-In", &["Plug-In"]))
        .add_card(digimon("MISS", "Agumon", &["Reptile"]))
        .deck(0, &["MISS", "MISS", "PLUGIN", "MISS"])
        .deck(1, &["MISS"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Breeding);
    r.set_turn(3);

    r.place_in_breeding(0, "ST22-03");
    assert!(r.move_from_breeding(0));

    r.choose_prompt_card("PLUGIN", None)
        .expect("pick Plug-In trait card on [When Moving]");
    let _ = r.auto_resolve();

    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "PLUGIN"));
}

#[test]
fn st22_03_inherited_grants_barrier() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST22-03")
        .expect("ST22-03 YAML compiles")
        .add_card(digimon("HOST", "Taomon", &["Wizard"]))
        .deck(0, &["HOST"; 6])
        .deck(1, &["HOST"; 6])
        .start();
    r.skip_mulligan();
    let host = r.place_stack(0, &["ST22-03", "HOST"]);
    assert!(r.game.has_keyword(host, Keyword::Barrier));
}
