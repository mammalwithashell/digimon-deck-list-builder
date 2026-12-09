//! EX11-064 Altea — Tamer, Black/Blue, Cost 4 (LIBERATOR).
//!
//! Printed:
//! - [Start of Your Main Phase] If your opponent has a Digimon, gain 1 memory.
//! - [On Play] Flip your opponent's top face-down security card face up.
//! - [Your Turn] When one of your [Cyborg] or [Machine] trait Digimon attacks,
//!   by suspending this Tamer, that Digimon may digivolve into a [Cyborg] or
//!   [Machine] trait Digimon card in the hand. For each of your opponent's
//!   face-up security cards, reduce this effect's digivolution cost by 1.
//! - [Security] Play this card without paying the cost.

use digimon_dsl::compiled::{CompiledClause, CompiledTiming};
use digimon_engine::action::space::PASS;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::{SelectionKind, TriggerSource};

const ID: &str = "EX11-064";

fn digimon(id: &str, level: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Black];
    c.level = Some(level);
    c.dp = Some(5000);
    c.play_cost = 5;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn evo_lv5(id: &str, traits: &[&str]) -> CardData {
    let mut c = digimon(id, 5, traits);
    c.dp = Some(8000);
    c.evo_costs = vec![EvoCost {
        card_color: CardColor::Black as u8,
        level: 4,
        memory_cost: 4,
    }];
    c
}

#[test]
fn ex11_064_on_play_flips_top_face_down_opponent_security_and_start_main_gains_memory() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-064 YAML loads")
        .add_card(digimon("SEC-BOT", 3, &["Beast"]))
        .add_card(digimon("SEC-MID", 3, &["Beast"]))
        .add_card(digimon("SEC-TOP", 3, &["Beast"]))
        .add_card(digimon("OPP", 4, &["Beast"]))
        .add_card(digimon("FILL", 3, &["Beast"]))
        .security(1, &["SEC-BOT", "SEC-MID", "SEC-TOP"])
        .hand(0, &[ID])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(6)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    // Mark opponent's top security card (SEC-TOP, index 2) already face up.
    let top_idx = r.game.players[1].security[2].card_index;
    let mid_idx = r.game.players[1].security[1].card_index;
    let bot_idx = r.game.players[1].security[0].card_index;
    r.game.players[1].face_up_security.insert(top_idx);

    r.play(0, 0).expect("Altea plays");
    r.auto_resolve().expect("resolve On Play");

    assert!(r.game.players[1].face_up_security.contains(&top_idx));
    assert!(
        r.game.players[1].face_up_security.contains(&mid_idx),
        "On Play must flip opponent's top face-down security card (SEC-MID) face up"
    );
    assert!(
        !r.game.players[1].face_up_security.contains(&bot_idx),
        "SEC-BOT must remain face down"
    );

    // Start of Your Main Phase: no opponent Digimon -> no memory gain.
    let mem_before = r.memory();
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::PlayerBattleArea(0),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), mem_before);

    // With an opponent Digimon -> gain 1 memory.
    r.place_on_field(1, "OPP", Some(0));
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::PlayerBattleArea(0),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), mem_before + 1);
}

#[test]
fn ex11_064_your_turn_attack_digivolves_cyborg_or_machine_with_cost_reduced_per_opp_face_up_security()
{
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-064 YAML loads")
        .add_card(digimon("CYBORG4", 4, &["Cyborg"]))
        .add_card(evo_lv5("MACHINE5", &["Machine"]))
        .add_card(evo_lv5("PLAIN5", &["Beast"]))
        .add_card(digimon("DEF", 3, &["Beast"]))
        .add_card(digimon("FILL", 3, &["Beast"]))
        .security(1, &["FILL", "FILL", "FILL"])
        .hand(0, &["MACHINE5", "PLAIN5"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    // 2 of opponent's 3 security cards are face up -> cost reduction of 2.
    let s1 = r.game.players[1].security[1].card_index;
    let s2 = r.game.players[1].security[2].card_index;
    r.game.players[1].face_up_security.insert(s1);
    r.game.players[1].face_up_security.insert(s2);

    let altea = r.place_on_field(0, ID, Some(0));
    let attacker = r.place_on_field(0, "CYBORG4", Some(0));
    let defender = r.place_on_field(1, "DEF", Some(0));
    r.game.players[1].battle_area[defender.index as usize].is_suspended = true;

    let _ = r.attack_digimon(attacker, defender, false);

    // Accept Altea's optional attack observer from TriggerOrder.
    let trig = r.pending_selection_view().expect("Altea trigger offered");
    assert_eq!(trig.kind, SelectionKind::TriggerOrder);
    let accept = trig
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("accept Altea");
    r.execute_action(0, accept).expect("activate Altea");

    assert!(
        r.game.players[0].battle_area[altea.index as usize].is_suspended,
        "Altea must suspend as cost"
    );

    let hand_pick = r.pending_selection_view().expect("optional hand digivolve pick");
    assert_eq!(hand_pick.kind, SelectionKind::Hand);
    assert!(hand_pick.is_optional);
    let non_pass: Vec<u16> = hand_pick
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&a| a != PASS)
        .collect();
    assert_eq!(non_pass.len(), 1, "only [Machine] Lv.5 offered, not PLAIN5");
    r.execute_action(0, non_pass[0])
        .expect("digivolve attacker into MACHINE5");
    r.auto_resolve().expect("finish attack");

    assert_eq!(
        r.game.players[0].battle_area[attacker.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "MACHINE5"
    );
    // Printed evo cost 4 reduced by 2 opponent face-up security = 2 memory spent (10 -> 8).
    assert_eq!(r.memory(), 8);
}

#[test]
fn ex11_064_ignores_non_cyborg_machine_attackers_and_has_security_play() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-064 YAML loads")
        .add_card(digimon("BEAST4", 4, &["Beast"]))
        .add_card(evo_lv5("MACHINE5", &["Machine"]))
        .add_card(digimon("DEF", 3, &["Beast"]))
        .add_card(digimon("FILL", 3, &["Beast"]))
        .hand(0, &["MACHINE5"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let card = r.compiled_card(ID).expect("compiled");
    assert!(card.effects.iter().any(|c| matches!(
        c,
        CompiledClause::Triggered(t) if t.when.contains(&CompiledTiming::OnSecurity)
    )));

    let altea = r.place_on_field(0, ID, Some(0));
    let attacker = r.place_on_field(0, "BEAST4", Some(0));
    let defender = r.place_on_field(1, "DEF", Some(0));
    r.game.players[1].battle_area[defender.index as usize].is_suspended = true;

    let _ = r.attack_digimon(attacker, defender, false);
    assert!(
        r.pending_selection_view().is_none(),
        "non-[Cyborg]/[Machine] attacker must not trigger Altea"
    );
    assert!(!r.game.players[0].battle_area[altea.index as usize].is_suspended);
}
