//! EX10-015 Psychemon — Digimon, Lv.3, Green/Purple, 1000 DP, Cost 4.
//!
//! [Digivolve] Lv.2 w/<Save> in text: Cost 0
//! [DigiXros -2] 1 Digimon card w/<Save> in text
//! [Start of Your Main Phase] By trashing 1 card with <Save> in its text from
//! your hand, <Draw 1> and suspend 1 of your opponent's Digimon.
//! [On Deletion] <Save>
//! Inherited: <Piercing>

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword, PlaySource};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::TriggerSource;

fn make_mon(id: &str, name: &str, level: u8, color: CardColor, save_text: bool) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(3000);
    c.play_cost = 3;
    c.colors = vec![color];
    if save_text {
        c.effect_text = "[On Deletion] ＜Save＞".to_string();
    }
    c
}

fn setup() -> DebugRunner {
    let mut tamer = make_test_card("TAMER", "Tamer");
    tamer.card_kind = CardKind::Tamer;
    tamer.level = None;
    tamer.dp = None;
    tamer.colors = vec![CardColor::Purple];

    let mut r = DebugRunner::builder()
        .dsl_card("EX10-015")
        .expect("EX10-015 YAML compiles")
        .add_card(make_mon("EGG-SAVE", "SaveEgg", 2, CardColor::Red, true))
        .add_card(make_mon("SAVE-HAND", "SaveMon", 3, CardColor::Purple, true))
        .add_card(make_mon("PLAIN-HAND", "PlainMon", 3, CardColor::Purple, false))
        .add_card(make_mon("CARRIER", "Carrier", 4, CardColor::Green, false))
        .add_card(make_mon("OPP-A", "OppA", 4, CardColor::Blue, false))
        .add_card(tamer)
        .deck(0, &["PLAIN-HAND"; 12])
        .deck(1, &["PLAIN-HAND"; 12])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);
    r
}

#[test]
fn ex10_015_alt_digivolve_from_lv2_with_save_text_for_0() {
    let mut r = setup();
    let base = r.place_on_field(0, "EGG-SAVE", Some(0));
    let idx = r.add_to_hand(0, "EX10-015");
    assert!(r
        .game
        .digivolve_from_hand(0, idx, base.index as usize, PlaySource::ByDigivolve));
    assert_eq!(r.memory(), 10, "Lv.2 w/<Save> alt-evo costs 0");
}

#[test]
fn ex10_015_start_of_main_trashes_save_card_draws_and_suspends_opp() {
    let mut r = setup();
    let me = r.place_on_field(0, "EX10-015", Some(0));
    let opp = r.place_on_field(1, "OPP-A", Some(0));
    r.add_to_hand(0, "SAVE-HAND");
    let hand_before = r.hand_size(0);

    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(me),
    );
    r.game.drain_effect_queue();

    let v = r.pending_selection_view().expect("hand trash prompt");
    r.execute_action(v.selecting_player, v.valid_action_ids[0])
        .expect("trash SAVE-HAND");
    let v2 = r.pending_selection_view().expect("opp suspend prompt");
    r.execute_action(v2.selecting_player, v2.valid_action_ids[0])
        .expect("suspend opp");

    assert!(r.pending_selection().is_none());
    assert_eq!(r.hand_size(0), hand_before, "trashed 1 then drew 1");
    assert_eq!(r.trash_size(0), 1);
    assert!(r.game.players[1].battle_area[opp.index as usize].is_suspended);
}

#[test]
fn ex10_015_start_of_main_does_not_trigger_without_save_card_in_hand() {
    let mut r = setup();
    let me = r.place_on_field(0, "EX10-015", Some(0));
    r.place_on_field(1, "OPP-A", Some(0));
    r.add_to_hand(0, "PLAIN-HAND");

    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(me),
    );
    r.game.drain_effect_queue();
    assert!(r.pending_selection().is_none());
}

#[test]
fn ex10_015_on_deletion_save_places_self_under_tamer_and_inherited_piercing() {
    let mut r = setup();
    let tamer = r.place_on_field(0, "TAMER", Some(0));
    let me = r.place_on_field(0, "EX10-015", Some(0));

    r.game
        .delete_permanent_with_cause(me, ReplacementCause::OpponentEffect);
    let v = r.pending_selection_view().expect("Save tamer prompt");
    r.execute_action(v.selecting_player, v.valid_action_ids[0])
        .expect("place under tamer");

    assert_eq!(
        r.game.players[0].battle_area[tamer.index as usize]
            .card_sources
            .len(),
        2,
        "EX10-015 placed under Tamer"
    );

    let carrier = r.place_stack(0, &["EX10-015", "CARRIER"]);
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(carrier, Keyword::Piercing));
}
