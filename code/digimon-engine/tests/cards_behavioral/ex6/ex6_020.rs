//! EX6-020 Gatomon — Digimon, Lv.4, Yellow, Cost 4, 4000 DP, Holy Beast.
//! - Digivolve: Yellow Lv.3 / cost 2; Purple Lv.3 / cost 2.
//! - [On Play] [When Digivolving] Reveal 3; add 1 [Angel]/[Archangel]/[Fallen Angel]
//!   and 1 [Mirei Mikagura]; bottom-deck the rest.
//! - Inherited: [When Attacking] [OPT] 1 opponent Digimon gets -2000 DP for turn.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "EX6-020";

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Purple, CardColor::Yellow];
    c
}

#[test]
fn ex6_020_on_play_reveals_3_adds_angel_and_mirei_and_bottom_decks_rest() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-020 compiles")
        .add_card(digimon("FALLEN", "LadyDevimon", CardColor::Purple, 5, 7000, &["Fallen Angel"]))
        .add_card(tamer("MIREI", "Mirei Mikagura"))
        .add_card(digimon("PLAIN", "Plain", CardColor::Blue, 3, 2000, &["Beast"]))
        .deck(0, &["PLAIN", "MIREI", "FALLEN"])
        .deck(1, &["PLAIN"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();

    let gato = r.place_on_field(0, CARD_ID, None);
    r.fire_on_play(0, gato.index as usize);
    r.auto_resolve().unwrap();

    let hand_ids: Vec<&str> = r.game.players[0]
        .hand
        .iter()
        .map(|c| c.card_id(&r.game.card_data))
        .collect();
    assert!(hand_ids.contains(&"FALLEN"), "Fallen Angel added to hand");
    assert!(hand_ids.contains(&"MIREI"), "Mirei Mikagura added to hand");
    assert_eq!(r.deck_size(0), 1, "unpicked card returned to bottom of deck");
    assert_eq!(r.trash_size(0), 0);
}

#[test]
fn ex6_020_inherited_minus_2000_dp_opt_for_turn() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-020 compiles")
        .add_card(digimon("HOST", "Angewomon", CardColor::Yellow, 5, 7000, &["Archangel"]))
        .add_card(digimon("OPP", "Opp", CardColor::Blue, 4, 6000, &[]))
        .add_card(digimon("FILLER", "Filler", CardColor::Yellow, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(5)
        .start();
    r.skip_mulligan();

    let host = r.place_stack(0, &[CARD_ID, "HOST"]);
    let opp = r.place_on_field(1, "OPP", Some(0));

    r.game.enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();
    r.auto_resolve().unwrap();
    assert_eq!(r.effective_dp(opp), Some(4000), "-2000 DP applied");

    // 2nd attack same turn -> OPT blocks second -2000 DP.
    r.game.enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();
    r.auto_resolve().unwrap();
    assert_eq!(r.effective_dp(opp), Some(4000), "OPT prevents second -2000 DP");
}
