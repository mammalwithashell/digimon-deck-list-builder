//! BT20-085 Shoto Kazama — Tamer, Green, Cost 3 (LIBERATOR).
//!
//! - [Start of Your Main Phase] By returning this Tamer to the bottom of the
//!   deck, you may play 1 [Shoto Kazama] from your hand without paying the cost.
//!   Then, if you don't have a Digimon, you may play 1 level 3 Digimon card with
//!   [Avian] or [Bird] in any of its traits from your trash without paying the
//!   cost.
//! - [End of Your Turn] By suspending this Tamer, suspend 1 of your opponent's
//!   Digimon and, until the end of their turn, 1 of your Digimon with the
//!   [Vortex Warriors] trait gets +2000 DP.
//! - [Security] Play this card without paying the cost.

use digimon_engine::action::space::ATTACK_START;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT20-085";

fn digi(id: &str, name: &str, lv: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(lv);
    c.dp = Some(dp);
    c.play_cost = 3;
    c.colors = vec![CardColor::Green];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn shoto_other() -> CardData {
    let mut c = make_test_card("SHOTO2", "Shoto Kazama");
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c.colors = vec![CardColor::Green];
    c
}

#[test]
fn bt20_085_start_of_main_returns_self_plays_shoto_and_lv3_bird_from_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-085 production YAML")
        .add_card(shoto_other())
        .add_card(digi("BIRD3", "Pteromon", 3, 2000, &["Bird Dragon"]))
        .add_card(digi("BIRD4", "Galemon", 4, 4000, &["Bird Dragon"]))
        .add_card(digi("BEAST3", "Beast", 3, 2000, &["Beast"]))
        .add_card(digi("FILL", "Filler", 3, 2000, &[]))
        .hand(0, &["SHOTO2"])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let t = r.place_on_field(0, ID, Some(0));
    r.inject_trash(0, "BIRD3");
    r.inject_trash(0, "BIRD4");
    r.inject_trash(0, "BEAST3");

    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(t),
    );
    r.game.drain_effect_queue();

    r.accept_optional_trigger().expect("return Shoto to deck bottom");
    assert_eq!(
        r.game.players[0]
            .deck
            .first()
            .unwrap()
            .card_id(&r.game.card_data),
        ID
    );

    r.choose_prompt_card("SHOTO2", None).expect("play Shoto from hand free");
    let bird_cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(bird_cands, vec!["BIRD3".to_string()]);
    r.choose_prompt_card("BIRD3", None).expect("play Lv3 Bird from trash free");
    r.auto_resolve().expect("finish");

    assert_eq!(r.memory(), 5);
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "SHOTO2"));
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "BIRD3"));
}

#[test]
fn bt20_085_end_of_turn_suspends_self_suspends_opp_and_boosts_vortex_warriors() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-085 production YAML")
        .add_card(digi("VW", "Zephagamon", 6, 12000, &["Vortex Warriors"]))
        .add_card(digi("OPP", "Opp", 5, 7000, &[]))
        .add_card(digi("FILL", "Filler", 3, 2000, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(0)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let t = r.place_on_field(0, ID, Some(0));
    let vw = r.place_on_field(0, "VW", Some(0));
    let opp = r.place_on_field(1, "OPP", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::EndOfYourTurn, TriggerSource::Permanent(t));
    r.game.drain_effect_queue();

    r.accept_optional_trigger().expect("suspend Shoto");
    assert!(r.game.players[0].battle_area[t.index as usize].is_suspended);
    r.execute_action(0, ATTACK_START + opp.index as u16)
        .expect("suspend opp");
    assert!(r.game.players[1].battle_area[opp.index as usize].is_suspended);
    r.execute_action(0, ATTACK_START + vw.index as u16)
        .expect("boost Vortex Warriors");
    assert_eq!(r.effective_dp(vw), Some(14000));
}

#[test]
fn bt20_085_security_plays_self_free() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-085 production YAML")
        .add_card(digi("ATK", "Attacker", 4, 5000, &[]))
        .add_card(digi("FILL", "Filler", 3, 2000, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .security(1, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 2;
    r.game.current_phase = GamePhase::Main;

    let atk = r.place_on_field(0, "ATK", Some(1));
    let _ = r.attack_player(atk, 1, false);
    r.auto_resolve().expect("finish");
    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == ID));
}
