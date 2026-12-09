//! BT23-056 WereGarurumon — Digimon, Lv.5, Black, DP 7000, Cost 7.
//! Traits: Beastkin, CS.
//! <Blocker>
//! [On Play][When Digivolving] If you have a [CS] Tamer, give 1 opponent Digimon
//!   "[Start of Your Main Phase] This Digimon attacks." until their turn ends.
//! Inherited: [All Turns][OPT] When attack targets change, <De-Digivolve 1> 1 opponent Digimon.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword};
use digimon_engine::{EffectTiming, TriggerSource};

const ID: &str = "BT23-056";

fn digimon(id: &str, lv: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Black];
    c.level = Some(lv);
    c.dp = Some(dp);
    c.play_cost = 5;
    c
}

fn cs_tamer(id: &str, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Black];
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-056 loads")
        .add_card(cs_tamer("CS-TAMER", &["CS"]))
        .add_card(cs_tamer("PLAIN-TAMER", &[]))
        .add_card(digimon("LV3", 3, 2000))
        .add_card(digimon("LV4", 4, 5000))
        .add_card(digimon("LV6", 6, 11000))
        .add_card(digimon("FILL", 3, 2000))
}

#[test]
fn bt23_056_has_blocker_and_grants_forced_start_of_main_attack_with_cs_tamer() {
    let mut r = builder()
        .hand(0, &[ID])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
        .start();

    r.place_on_field(0, "CS-TAMER", Some(0));
    let opp = r.place_on_field(1, "LV4", Some(0));

    assert!(r.play(0, 0).is_some());
    let _ = r.auto_resolve();

    let were = r.perm_handle(0, 1);
    assert!(r.game.has_keyword(were, Keyword::Blocker));

    // On opponent's Start of Main Phase, opp's LV4 is forced to attack.
    r.end_turn();
    assert_eq!(r.turn_player(), 1);
    r.game.enter_main_phase();
    assert!(
        r.pending_selection().is_some(),
        "opponent's LV4 must be forced to attack at Start of Main Phase (target {:?})",
        opp
    );
}

#[test]
fn bt23_056_on_play_does_not_grant_without_cs_tamer() {
    let mut r = builder()
        .hand(0, &[ID])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
        .start();

    r.place_on_field(0, "PLAIN-TAMER", Some(0));
    let _opp = r.place_on_field(1, "LV4", Some(0));

    assert!(r.play(0, 0).is_some());
    let _ = r.auto_resolve();

    r.end_turn();
    r.game.enter_main_phase();
    assert!(
        r.pending_selection().is_none(),
        "without [CS] Tamer, forced attack must not be granted"
    );
}

#[test]
fn bt23_056_inherited_de_digivolves_on_attack_target_change_opt() {
    let mut r = builder()
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start();

    let carrier = r.place_stack(0, &[ID, "LV6"]);
    let opp = r.place_stack(1, &["LV3", "LV4", "LV6"]);
    assert_eq!(r.game.players[1].battle_area[opp.index as usize].card_sources.len(), 3);

    r.game.enqueue_triggered(EffectTiming::OnAttackTargetChange, TriggerSource::Permanent(carrier));
    r.game.drain_effect_queue();
    let _ = r.auto_resolve();
    assert_eq!(r.game.players[1].battle_area[opp.index as usize].card_sources.len(), 2);

    // OPT suppresses second De-Digivolve on same turn
    r.game.enqueue_triggered(EffectTiming::OnAttackTargetChange, TriggerSource::Permanent(carrier));
    r.game.drain_effect_queue();
    let _ = r.auto_resolve();
    assert_eq!(r.game.players[1].battle_area[opp.index as usize].card_sources.len(), 2);
}
