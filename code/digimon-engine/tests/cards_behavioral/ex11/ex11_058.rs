//! EX11-058 Yao Qinglan — Tamer, Blue, Cost 3 (LIBERATOR).
//!
//! Printed:
//! - [Start of Your Main Phase] By placing 1 level 5 or lower card with [Aqua]
//!   or [Sea Animal] in any of its traits from your hand as the bottom
//!   digivolution card of any of your Digimon with [Aqua] or [Sea Animal] in
//!   any of their traits, gain 1 memory.
//! - [All Turns] When your Digimon are played or digivolve, if any of them
//!   have [Aqua] or [Sea Animal] in any of their traits, by suspending this
//!   Tamer, <Draw 1>. If played by <Decode>, 1 of your opponent's Digimon
//!   can't suspend until their turn ends.
//! - [Security] Play this card without paying the cost.

use digimon_dsl::compiled::{CompiledClause, CompiledTiming};
use digimon_engine::action::space::{PASS, REPLACEMENT_ACCEPT};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, ModifierType};
use digimon_engine::selection::{SelectionKind, TriggerSource};

const ID: &str = "EX11-058";

fn digimon(id: &str, level: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.level = Some(level);
    c.dp = Some(4000);
    c.play_cost = 4;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn ex11_058_start_of_main_phase_places_lv5_or_lower_aqua_under_aqua_digimon_for_memory() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-058 YAML loads")
        .add_card(digimon("AQUATIC4", 4, &["Aquatic"]))
        .add_card(digimon("BEAST4", 4, &["Beast"]))
        .add_card(digimon("SEA4", 4, &["Sea Animal"]))
        .add_card(digimon("AQUA6", 6, &["Aqua"]))
        .add_card(digimon("BEAST3", 3, &["Beast"]))
        .add_card(digimon("FILL", 3, &["Beast"]))
        .hand(0, &["SEA4", "AQUA6", "BEAST3"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let _yao = r.place_on_field(0, ID, Some(0));
    let aquatic = r.place_on_field(0, "AQUATIC4", Some(0));
    let _beast = r.place_on_field(0, "BEAST4", Some(0));

    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::PlayerBattleArea(0),
    );
    r.game.drain_effect_queue();

    // Only SEA4 (Lv.4 <= 5 with Sea Animal) is offered from hand; AQUA6 (Lv.6) and BEAST3 excluded.
    let hand_pick = r.pending_selection_view().expect("hand pick for placement");
    assert_eq!(hand_pick.kind, SelectionKind::Hand);
    assert!(hand_pick.is_optional);
    let non_pass_hand: Vec<u16> = hand_pick
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&a| a != PASS)
        .collect();
    assert_eq!(non_pass_hand.len(), 1, "only Lv.5 or lower Aqua/Sea Animal card offered");
    r.execute_action(0, non_pass_hand[0]).expect("pick SEA4");

    // Only AQUATIC4 (substring match on "Aqua") is offered as destination; BEAST4 excluded.
    let host_pick = r.pending_selection_view().expect("host Digimon pick");
    assert_eq!(host_pick.kind, SelectionKind::OwnField);
    let non_pass_host: Vec<u16> = host_pick
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&a| a != PASS)
        .collect();
    assert_eq!(non_pass_host.len(), 1, "only AQUATIC4 qualifies as host");
    r.execute_action(0, non_pass_host[0])
        .expect("place SEA4 under AQUATIC4");
    r.auto_resolve().expect("finish");

    let stack = &r.game.players[0].battle_area[aquatic.index as usize].card_sources;
    assert_eq!(stack.len(), 2);
    assert_eq!(stack[0].card_id(&r.game.card_data), "SEA4");
    assert_eq!(r.memory(), 4, "placing bottom source grants +1 memory");
}

#[test]
fn ex11_058_all_turns_normal_play_draws_without_suspend_lock() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-058 YAML loads")
        .add_card(digimon("AQUA4", 4, &["Aqua"]))
        .add_card(digimon("OPP", 4, &["Beast"]))
        .add_card(digimon("FILL", 3, &["Beast"]))
        .hand(0, &["AQUA4"])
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

    let yao = r.place_on_field(0, ID, Some(0));
    let opp = r.place_on_field(1, "OPP", Some(0));

    r.play(0, 0).expect("play AQUA4 normally");
    let trig = r.pending_selection_view().expect("Yao trigger offered");
    assert_eq!(trig.kind, SelectionKind::TriggerOrder);
    let accept = trig
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("accept Yao");
    r.execute_action(0, accept).expect("activate Yao");
    r.auto_resolve().expect("finish");

    assert!(r.game.players[0].battle_area[yao.index as usize].is_suspended);
    assert_eq!(r.hand_size(0), 1, "Yao draws 1");
    assert!(
        !r.game.modifiers.has(opp, ModifierType::CannotSuspend),
        "normal play (not <Decode>) must NOT lock opponent Digimon"
    );
}

#[test]
fn ex11_058_all_turns_decode_play_draws_and_locks_opponent_digimon_cannot_suspend() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-058 YAML loads")
        .dsl_card("EX11-018")
        .expect("EX11-018 Ryugumon (<Decode>) loads")
        .add_card(digimon("AQUA4", 4, &["Aqua"]))
        .add_card(digimon("OPP", 4, &["Beast"]))
        .add_card(digimon("FILL", 3, &["Beast"]))
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let yao = r.place_on_field(0, ID, Some(0));
    let ryugu = r.place_stack(0, &["AQUA4", "EX11-018"]);
    let opp = r.place_on_field(1, "OPP", Some(0));
    let hand_before = r.hand_size(0);

    // Trigger Ryugumon's <Decode> by bouncing it via opponent effect.
    r.game.return_to_hand_from_effect(ryugu, 1);

    let decode_prompt = r.pending_selection_view().expect("Decode replacement prompt");
    assert!(decode_prompt.valid_action_ids.contains(&REPLACEMENT_ACCEPT));
    r.execute_action(0, REPLACEMENT_ACCEPT)
        .expect("accept Decode");

    let decode_src = r.pending_selection_view().expect("Decode source pick");
    let src_action = decode_src
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("pick AQUA4 for Decode");
    r.execute_action(0, src_action)
        .expect("play AQUA4 via Decode");

    // Yao Qinglan triggers on AQUA4 played by <Decode>.
    let yao_trig = r.pending_selection_view().expect("Yao triggers on Decode play");
    assert_eq!(yao_trig.kind, SelectionKind::TriggerOrder);
    let accept = yao_trig
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("accept Yao");
    r.execute_action(0, accept).expect("activate Yao");

    // Because AQUA4 was played by <Decode>, Yao prompts for 1 opponent Digimon to lock.
    let lock_pick = r
        .pending_selection_view()
        .expect("CannotSuspend target pick must install after <Decode> play");
    assert_eq!(lock_pick.kind, SelectionKind::OppField);
    r.execute_action(0, lock_pick.valid_action_ids[0])
        .expect("lock OPP");
    r.auto_resolve().expect("finish");

    assert!(r.game.players[0].battle_area[yao.index as usize].is_suspended);
    // +1 from Ryugumon bounced to hand, +1 from Yao's <Draw 1>.
    assert_eq!(r.hand_size(0), hand_before + 2);
    assert!(
        r.game.modifiers.has(opp, ModifierType::CannotSuspend),
        "played by <Decode> must apply CannotSuspend to the chosen opponent Digimon"
    );
}
