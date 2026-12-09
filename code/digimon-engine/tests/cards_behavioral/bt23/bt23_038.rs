//! BT23-038 FunBeemon — Digimon, Lv.3, Green/Black, DP 1000, Cost 3.
//! Traits: Insectoid, X Antibody, Royal Base, CS.
//! {Security}[All Turns] All of your [Royal Base] trait Digimon get +1000 DP.
//! [On Play] Reveal top 3; add 1 [Royal Base] in text and 1 [CS] trait card to hand; rest bottom.
//! Inherited: [All Turns] This Digimon gets +1000 DP.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT23-038";

fn digimon(id: &str, dp: i32, traits: &[&str], text: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.level = Some(4);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c.effect_text = text.to_string();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-038 loads")
        .add_card(digimon("RB-ALLY", 5000, &["Royal Base"], ""))
        .add_card(digimon("RB-TXT", 4000, &[], "Search 1 [Royal Base] card."))
        .add_card(digimon("CS-CARD", 4000, &["CS"], ""))
        .add_card(digimon("PLAIN", 4000, &["Beast"], ""))
        .add_card(digimon("FILL", 3000, &[], ""))
}

#[test]
fn bt23_038_security_face_up_aura_buffs_royal_base_all_turns() {
    let mut r = builder()
        .security(0, &[ID])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start();

    let rb = r.place_on_field(0, "RB-ALLY", Some(0));
    let plain = r.place_on_field(0, "PLAIN", Some(0));

    // Face-down security must NOT apply the aura.
    assert_eq!(r.effective_dp(rb), Some(5000));
    assert_eq!(r.effective_dp(plain), Some(4000));

    // Flip security card face up -> Royal Base gets +1000 DP on both turns.
    let sec_idx = r.game.players[0].security[0].card_index;
    r.game.players[0].face_up_security.insert(sec_idx);
    r.game.tick_declarative_effects();
    assert_eq!(r.effective_dp(rb), Some(6000));
    assert_eq!(r.effective_dp(plain), Some(4000));

    r.end_turn();
    assert_eq!(r.effective_dp(rb), Some(6000), "[All Turns] active on opponent turn");
}

#[test]
fn bt23_038_on_play_reveal_3_adds_royal_base_text_and_cs_trait_rest_bottom() {
    let mut r = builder()
        .hand(0, &[ID])
        .deck(0, &["FILL", "FILL", "PLAIN", "CS-CARD", "RB-TXT"])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start();

    assert!(r.play(0, 0).is_some());
    r.choose_prompt_card("RB-TXT", None).expect("pick Royal Base text");
    r.choose_prompt_card("CS-CARD", None).expect("pick CS trait");
    let _ = r.auto_resolve();

    let mut hand: Vec<&str> = r.game.players[0].hand.iter().map(|c| c.card_id(&r.game.card_data)).collect();
    hand.sort();
    assert_eq!(hand, vec!["CS-CARD", "RB-TXT"]);
    assert_eq!(r.game.players[0].deck[0].card_id(&r.game.card_data), "PLAIN");
}

#[test]
fn bt23_038_inherited_aura_gives_plus_1000_dp_all_turns() {
    let mut r = builder()
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start();

    let h = r.place_stack(0, &[ID, "PLAIN"]);
    assert_eq!(r.effective_dp(h), Some(5000));
    r.end_turn();
    assert_eq!(r.effective_dp(h), Some(5000));
}
