//! BT23-042 Waspmon — Digimon, Lv.4, Green/Black, DP 4000, Cost 4.
//! Traits: Cyborg, X Antibody, Royal Base, CS, Insectoid.
//! {Security}[All Turns] All of your [Royal Base] trait Digimon get +1000 DP.
//! [When Digivolving] If you have 1 or fewer Tamers, may free-play 1 Tamer with [Royal Base] in text from hand.
//! Inherited: [All Turns] This Digimon gets +1000 DP.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, PlaySource};

const ID: &str = "BT23-042";

fn digimon(id: &str, color: CardColor, lv: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(lv);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn tamer(id: &str, text: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Green];
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c.effect_text = text.to_string();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-042 loads")
        .add_card(digimon("BASE-LV3", CardColor::Green, 3, 2000, &["Royal Base"]))
        .add_card(digimon("RB-ALLY", CardColor::Green, 4, 5000, &["Royal Base"]))
        .add_card(digimon("PLAIN", CardColor::Green, 4, 4000, &[]))
        .add_card(tamer("RB-TAMER", "If you have a [Royal Base] Digimon, gain 1 memory."))
        .add_card(tamer("PLAIN-TAMER", "Gain 1 memory."))
        .add_card(digimon("FILL", CardColor::Green, 3, 2000, &[]))
}

#[test]
fn bt23_042_when_digivolving_plays_royal_base_text_tamer_when_1_or_fewer_tamers() {
    let mut r = builder()
        .hand(0, &[ID, "RB-TAMER", "PLAIN-TAMER"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(6)
        .start();

    let base = r.place_on_field(0, "BASE-LV3", Some(0));
    let _existing = r.place_on_field(0, "PLAIN-TAMER", Some(0));

    // Digivolve via alt path (Lv.3 Royal Base cost 2) or standard Green Lv.3 cost 3.
    r.set_phase(digimon_engine::enums::GamePhase::Main);
    let _ = r.game.digivolve_from_hand(0, 0, base.index as usize, PlaySource::ByHand);
    // Pick cheapest cost route if prompted
    if let Some(p) = r.pending_selection() {
        if matches!(p.kind, digimon_engine::selection::SelectionKind::EffectChoice) {
            let a = *p.valid_action_ids.last().unwrap();
            r.execute_action(0, a).unwrap();
        }
    }

    let cands: Vec<String> = r.prompt_card_candidates().into_iter().map(|(_, id)| id).collect();
    assert_eq!(cands, vec!["RB-TAMER".to_string()]);
    r.choose_prompt_card("RB-TAMER", None).expect("play RB-TAMER");
    let _ = r.auto_resolve();

    let on_field: Vec<&str> = r.game.players[0]
        .battle_area
        .iter()
        .map(|p| p.top_card().card_id(&r.game.card_data))
        .collect();
    assert!(on_field.contains(&"RB-TAMER"));
}

#[test]
fn bt23_042_when_digivolving_blocked_with_2_tamers_on_field() {
    let mut r = builder()
        .hand(0, &[ID, "RB-TAMER"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(6)
        .start();

    let base = r.place_on_field(0, "BASE-LV3", Some(0));
    r.place_on_field(0, "PLAIN-TAMER", Some(0));
    r.place_on_field(0, "PLAIN-TAMER", Some(0));

    r.set_phase(digimon_engine::enums::GamePhase::Main);
    let _ = r.game.digivolve_from_hand(0, 0, base.index as usize, PlaySource::ByHand);
    if let Some(p) = r.pending_selection() {
        if matches!(p.kind, digimon_engine::selection::SelectionKind::EffectChoice) {
            let a = *p.valid_action_ids.last().unwrap();
            r.execute_action(0, a).unwrap();
        }
    }
    assert!(r.pending_selection().is_none(), "2 Tamers blocks When Digivolving");
}

#[test]
fn bt23_042_security_face_up_and_inherited_dp_auras() {
    let mut r = builder()
        .security(0, &[ID])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start();

    let rb = r.place_on_field(0, "RB-ALLY", Some(0));
    let stacked = r.place_stack(0, &[ID, "PLAIN"]);
    assert_eq!(r.effective_dp(rb), Some(5000));
    assert_eq!(r.effective_dp(stacked), Some(5000), "inherited +1000 DP");

    let sec_idx = r.game.players[0].security[0].card_index;
    r.game.players[0].face_up_security.insert(sec_idx);
    r.game.tick_declarative_effects();
    assert_eq!(r.effective_dp(rb), Some(6000), "face-up security +1000 DP");
}
