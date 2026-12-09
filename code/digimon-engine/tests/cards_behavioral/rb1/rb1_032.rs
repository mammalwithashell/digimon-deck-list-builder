//! RB1-032 Hiro Amanokawa — Tamer, Red, Cost 3.
//!
//! Printed:
//!   [Start of Your Main Phase] By placing 1 Digimon card with [Gammamon] in
//!   its name from your hand as 1 of your Digimon's bottom digivolution card,
//!   gain 1 memory and <Draw 1>.
//!   [Your Turn] When one of your Digimon digivolves into a Digimon with
//!   [Gammamon] in its text, by suspending this Tamer, that Digimon gets
//!   +2000 DP for the turn.
//!   [Security] Play this card without paying the cost.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const ID: &str = "RB1-032";

fn digimon(id: &str, name: &str, lv: u8, dp: i32, text: &str) -> CardData {
    let mut c = make_test_card_with_level(id, name, lv);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Red];
    c.dp = Some(dp);
    c.effect_text = text.to_string();
    if lv >= 4 {
        c.evo_costs = vec![EvoCost {
            card_color: CardColor::Red as u8,
            level: lv - 1,
            memory_cost: 2,
        }];
    }
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("RB1-032 compiles")
        .add_card(digimon("GAMMA3", "Gammamon", 3, 2000, ""))
        .add_card(digimon("BETEL4", "BetelGammamon", 4, 6000, "[Gammamon]"))
        .add_card(digimon("FILL", "Agumon", 3, 2000, ""))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
}

#[test]
fn rb1_032_start_of_main_places_gammamon_bottom_gains_1_memory_and_draws_1() {
    let mut r = base().hand(0, &["GAMMA3", "FILL"]).start();
    r.skip_mulligan();
    r.place_on_field(0, ID, Some(0));
    let host = r.place_on_field(0, "FILL", Some(0));
    let mem_before = r.memory();
    let deck_before = r.deck_size(0);

    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::PlayerBattleArea(0),
    );
    r.game.drain_effect_queue();
    r.choose_prompt_card("GAMMA3", None).unwrap();
    r.choose_prompt_card("FILL", None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), mem_before + 1);
    assert_eq!(r.deck_size(0), deck_before - 1);
    assert_eq!(r.game.players[0].battle_area[host.index as usize].card_sources.len(), 2);
}

#[test]
fn rb1_032_suspends_on_gammamon_text_digivolve_for_plus_2000_dp() {
    let mut r = base().hand(0, &["BETEL4"]).start();
    r.skip_mulligan();
    let hiro = r.place_on_field(0, ID, Some(0));
    let host = r.place_on_field(0, "GAMMA3", Some(0));

    r.game.decode_action(encode_digivolve(0, host.index as u16), 0);
    assert!(r.pending_is_optional());
    r.accept_optional_trigger().unwrap();
    r.auto_resolve().unwrap();

    assert!(r.game.players[0].battle_area[hiro.index as usize].is_suspended);
    assert_eq!(r.effective_dp(host), Some(8000), "6000 + 2000 DP");
}

#[test]
fn rb1_032_security_plays_self_without_paying_cost() {
    let mut r = base().security(1, &[ID]).start();
    r.skip_mulligan();
    let attacker = r.place_on_field(0, "BETEL4", Some(0));
    r.attack_player(attacker, 1, false);
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        ID
    );
}
