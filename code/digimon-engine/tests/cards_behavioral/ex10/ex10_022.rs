//! EX10-022 Belphemon: Rage Mode — Digimon, Lv.6, Green/Purple, 14000 DP, Cost 14.
//!
//! [Digivolve] [Belphemon: Sleep Mode]: Cost 1
//! <Fortitude>
//! [Start of Your Main Phase] Suspend all of your opponent's level 5 or lower
//! Digimon. Then, if you have 6 or fewer cards in your hand, this Digimon gains
//! <Piercing>, <Security A. +2> and +3000 DP for the turn.
//! [Start of Your Main Phase] [On Play] [When Digivolving] Delete 1 of your
//! opponent's suspended Digimon or Tamers.
//! Inherited: [End of Opponent's Turn] If this Digimon is [Belphemon: Sleep Mode],
//! trash this Digimon's top stacked card.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{
    CardColor, CardKind, EffectTiming, GamePhase, Keyword, ModifierType, PlaySource,
};
use digimon_engine::selection::{SelectionKind, TriggerSource};

fn make_mon(id: &str, name: &str, level: u8, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(8000);
    c.play_cost = 6;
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
        .dsl_card("EX10-022")
        .expect("EX10-022 YAML compiles")
        .add_card(make_mon("SLEEP", "Belphemon: Sleep Mode", 6, CardColor::Purple))
        .add_card(make_mon("OTHER6", "OtherLv6", 6, CardColor::Green))
        .add_card(make_mon("OPP-LV4", "OppLv4", 4, CardColor::Blue))
        .add_card(make_mon("OPP-LV6", "OppLv6", 6, CardColor::Blue))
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
fn ex10_022_fortitude_and_alt_digivolve_from_sleep_mode_for_1() {
    let mut r = setup();
    let sleep = r.place_on_field(0, "SLEEP", Some(0));
    let idx = r.add_to_hand(0, "EX10-022");
    assert!(r
        .game
        .digivolve_from_hand(0, idx, sleep.index as usize, PlaySource::ByDigivolve));
    assert_eq!(r.memory(), 9, "alt-evo from Sleep Mode costs 1");
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(sleep, Keyword::Fortitude));
}

#[test]
fn ex10_022_start_of_main_suspends_lv5_or_lower_buffs_when_hand_le_6_and_deletes_suspended() {
    let mut r = setup();
    let me = r.place_on_field(0, "EX10-022", Some(0));
    let opp_low = r.place_on_field(1, "OPP-LV4", Some(0));
    let opp_high = r.place_on_field(1, "OPP-LV6", Some(0));
    // Hand has 0 cards (<= 6).

    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(me),
    );
    r.game.drain_effect_queue();

    // Two StartOfYourMainPhase clauses fire simultaneously: pick first (suspend + buff).
    if matches!(r.pending_kind(), Some(SelectionKind::TriggerOrder)) {
        let v = r.pending_selection_view().expect("TriggerOrder");
        r.execute_action(v.selecting_player, v.valid_action_ids[0])
            .expect("resolve clause 1 first");
    }
    // Clause 2 then prompts to delete 1 suspended opponent Digimon/Tamer (opp_low).
    let v = r.pending_selection_view().expect("delete suspended opp");
    r.execute_action(v.selecting_player, v.valid_action_ids[0])
        .expect("delete opp_low");

    assert!(r.pending_selection().is_none());
    assert_eq!(r.battle_area_size(1), 1, "opp_low deleted, opp_high remains");
    assert!(!r.game.players[1].battle_area[0].is_suspended, "lv6 not suspended");
    let _ = (opp_low, opp_high);
    assert!(r.game.has_keyword(me, Keyword::Piercing));
    assert_eq!(
        r.game.modifiers.sum(me, ModifierType::SecurityAttackChange),
        2
    );
    assert_eq!(r.effective_dp(me), Some(17000));
}

#[test]
fn ex10_022_on_play_deletes_suspended_tamer_and_ignores_unsuspended() {
    let mut r = setup();
    let opp_t = r.place_on_field(1, "OPP-TAMER", Some(0));
    r.place_on_field(1, "OPP-LV4", Some(0)); // unsuspended
    r.game.players[1].battle_area[opp_t.index as usize].is_suspended = true;

    let me = r.place_on_field(0, "EX10-022", Some(0));
    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(me));
    r.game.drain_effect_queue();

    let v = r.pending_selection_view().expect("delete suspended target");
    assert_eq!(v.valid_action_ids.len(), 1, "only the suspended Tamer is legal");
    r.execute_action(v.selecting_player, v.valid_action_ids[0])
        .expect("delete suspended tamer");
    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-LV4"
    );
}

#[test]
fn ex10_022_inherited_end_of_opp_turn_trashes_sleep_mode_top_card_only() {
    let mut r = setup();
    let sleep_stack = r.place_stack(0, &["EX10-022", "SLEEP"]);
    let other_stack = r.place_stack(0, &["EX10-022", "OTHER6"]);

    r.end_turn(); // P0 -> P1
    r.end_turn(); // End of P1's turn fires EndOfOpponentsTurn for P0

    assert_eq!(
        r.game.players[0].battle_area[sleep_stack.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "EX10-022",
        "Sleep Mode top card trashed, exposing Rage Mode"
    );
    assert_eq!(
        r.game.players[0].battle_area[other_stack.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "OTHER6",
        "non-Sleep Mode stack untouched"
    );
}
