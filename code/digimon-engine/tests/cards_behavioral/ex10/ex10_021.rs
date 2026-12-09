//! EX10-021 Belphemon: Sleep Mode — Digimon, Lv.6, Green/Purple, 11000 DP, Cost 11.
//!
//! [Digivolve] [Belphemon: Rage Mode]: Cost 1
//! [On Play] [When Digivolving] By placing 1 [Belphemon: Rage Mode] from your
//! trash as this Digimon's top digivolution card, until your opponent's turn
//! ends, this Digimon can't attack and your opponent's effects don't affect it.
//! [Opponent's Turn] [Once Per Turn] When any of your opponent's Digimon
//! suspend, by trashing 2 cards in your hand, suspend 2 of their Digimon or Tamers.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, ModifierType, PlaySource};
use digimon_engine::selection::TriggerSource;

fn make_mon(id: &str, name: &str, level: u8, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(10000);
    c.play_cost = 10;
    c.colors = vec![color];
    c
}

fn setup() -> DebugRunner {
    let mut tamer = make_test_card("OPP-TAMER", "OppTamer");
    tamer.card_kind = CardKind::Tamer;
    tamer.level = None;
    tamer.dp = None;
    tamer.colors = vec![CardColor::Yellow];

    let mut r = DebugRunner::builder()
        .dsl_card("EX10-021")
        .expect("EX10-021 YAML compiles")
        .add_card(make_mon("RAGE", "Belphemon: Rage Mode", 6, CardColor::Purple))
        .add_card(make_mon("OPP-A", "OppA", 4, CardColor::Blue))
        .add_card(make_mon("OPP-B", "OppB", 4, CardColor::Blue))
        .add_card(make_mon("PAD", "Pad", 3, CardColor::Purple))
        .add_card(tamer)
        .deck(0, &["PAD"; 12])
        .deck(1, &["PAD"; 12])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);
    r
}

#[test]
fn ex10_021_alt_digivolve_from_rage_mode_costs_1() {
    let mut r = setup();
    let rage = r.place_on_field(0, "RAGE", Some(0));
    let idx = r.add_to_hand(0, "EX10-021");
    assert!(r
        .game
        .digivolve_from_hand(0, idx, rage.index as usize, PlaySource::ByDigivolve));
    assert_eq!(r.memory(), 9, "digivolve over Rage Mode costs 1");
}

#[test]
fn ex10_021_on_play_places_rage_as_top_source_grants_cannot_attack_and_immunity() {
    let mut r = setup();
    r.inject_trash(0, "RAGE");
    let me = r.place_on_field(0, "EX10-021", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(me));
    r.game.drain_effect_queue();

    let v = r.pending_selection_view().expect("trash Rage Mode prompt");
    r.execute_action(v.selecting_player, v.valid_action_ids[0])
        .expect("place Rage Mode");

    assert!(r.pending_selection().is_none());
    assert_eq!(r.trash_size(0), 0);
    assert_eq!(
        r.game.players[0].battle_area[me.index as usize]
            .card_sources
            .len(),
        2,
        "Rage Mode placed under Sleep Mode"
    );
    assert!(r.game.modifiers.has(me, ModifierType::CannotAttack));
    assert!(r.game.modifiers.has(me, ModifierType::CannotBeAffected));
}

#[test]
fn ex10_021_on_play_declining_gives_no_buffs() {
    let mut r = setup();
    r.inject_trash(0, "RAGE");
    let me = r.place_on_field(0, "EX10-021", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(me));
    r.game.drain_effect_queue();
    r.decline_prompt().expect("decline placing Rage Mode");

    assert_eq!(r.trash_size(0), 1);
    assert!(!r.game.modifiers.has(me, ModifierType::CannotAttack));
}

#[test]
fn ex10_021_opp_turn_opt_on_suspend_trashes_2_and_suspends_2() {
    let mut r = setup();
    r.place_on_field(0, "EX10-021", Some(0));
    let opp_a = r.place_on_field(1, "OPP-A", Some(0));
    let opp_b = r.place_on_field(1, "OPP-B", Some(0));
    let opp_t = r.place_on_field(1, "OPP-TAMER", Some(0));
    r.add_to_hand(0, "PAD");
    r.add_to_hand(0, "PAD");

    r.pass_turn();
    assert_eq!(r.turn_player(), 1);

    // Opponent's Digimon suspends -> triggers EX10-021.
    r.game.suspend_with_cause(opp_a, false);

    r.accept_optional_trigger().expect("accept outer prompt");
    for _ in 0..2 {
        let v = r.pending_selection_view().expect("hand trash pick");
        r.execute_action(v.selecting_player, v.valid_action_ids[0])
            .expect("trash hand card");
    }
    // Suspend 2 of opponent's Digimon/Tamers (pick opp_b and opp_t).
    r.choose_prompt_card("OPP-B", None).expect("pick opp_b");
    r.choose_prompt_card("OPP-TAMER", None).expect("pick opp_t");
    r.auto_resolve().expect("finish multi");

    assert_eq!(r.trash_size(0), 2);
    assert!(r.game.players[1].battle_area[opp_b.index as usize].is_suspended);
    assert!(r.game.players[1].battle_area[opp_t.index as usize].is_suspended);
}
