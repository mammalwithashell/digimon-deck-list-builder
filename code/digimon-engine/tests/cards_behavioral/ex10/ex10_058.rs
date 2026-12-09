//! EX10-058 Lilithmon — Digimon, Lv.6, Purple, 11000 DP, Cost 11.
//!
//! [DigiXros -2] 2 Digimon cards w/[Bagra Army] trait
//! [On Play] [When Digivolving] Until your opponent's turn ends, give 1 of
//! their Digimon or Tamers "[End of Your Turn] Delete 1 of your Digimon."
//! [All Turns] [Once Per Turn] When any of your opponent's Digimon are played
//! or deleted, by trashing any 2 of this Digimon's digivolution cards, you may
//! play 1 level 4 or lower purple Digimon card from your trash without paying
//! the cost.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::TriggerSource;

fn make_mon(id: &str, name: &str, level: u8, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(4000);
    c.play_cost = 4;
    c.colors = vec![color];
    c
}

fn setup() -> DebugRunner {
    let mut tamer = make_test_card("OPP-TAMER", "OppTamer");
    tamer.card_kind = CardKind::Tamer;
    tamer.level = None;
    tamer.dp = None;
    tamer.colors = vec![CardColor::Blue];

    let mut r = DebugRunner::builder()
        .dsl_card("EX10-058")
        .expect("EX10-058 YAML compiles")
        .add_card(make_mon("OPP-A", "OppA", 4, CardColor::Blue))
        .add_card(make_mon("OPP-B", "OppB", 4, CardColor::Blue))
        .add_card(make_mon("PURP-LV4", "PurpLv4", 4, CardColor::Purple))
        .add_card(make_mon("PURP-LV5", "PurpLv5", 5, CardColor::Purple))
        .add_card(make_mon("RED-LV4", "RedLv4", 4, CardColor::Red))
        .add_card(make_mon("PAD", "Pad", 3, CardColor::Purple))
        .add_card(tamer)
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);
    r
}

#[test]
fn ex10_058_on_play_grants_end_of_turn_self_delete_to_opp_tamer() {
    let mut r = setup();
    let opp_t = r.place_on_field(1, "OPP-TAMER", Some(0));
    r.place_on_field(1, "OPP-A", Some(0));
    let me = r.place_on_field(0, "EX10-058", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(me));
    r.game.drain_effect_queue();

    r.choose_prompt_card("OPP-TAMER", None)
        .expect("curse opp Tamer");
    assert!(
        !r.game
            .modifiers
            .granted_triggered_for_timing(opp_t, EffectTiming::EndOfYourTurn)
            .is_empty(),
        "opp Tamer must have EndOfYourTurn granted effect"
    );

    // Move to opponent's turn and end it -> granted effect forces opp to delete their Digimon.
    r.end_turn(); // P0 -> P1
    r.end_turn(); // P1 end of turn fires granted effect
    let v = r
        .pending_selection_view()
        .expect("opponent must pick 1 of their Digimon to delete");
    assert_eq!(v.selecting_player, 1);
    r.execute_action(v.selecting_player, v.valid_action_ids[0])
        .expect("delete OPP-A");
    assert_eq!(r.battle_area_size(1), 1, "OPP-A deleted, OPP-TAMER remains");
}

#[test]
fn ex10_058_all_turns_opt_when_opp_digimon_deleted_trashes_2_sources_and_plays_lv4_purple() {
    let mut r = setup();
    let me = r.place_stack(0, &["RED-LV4", "RED-LV4", "EX10-058"]);
    r.inject_trash(0, "PURP-LV4");
    r.inject_trash(0, "PURP-LV5");
    r.inject_trash(0, "RED-LV4");
    let opp = r.place_on_field(1, "OPP-A", Some(0));

    r.game
        .delete_permanent_with_cause(opp, ReplacementCause::OwnEffect);
    r.accept_optional_trigger().expect("accept OPT clause");
    for _ in 0..2 {
        let v = r.pending_selection_view().expect("pick source to trash");
        r.execute_action(v.selecting_player, v.valid_action_ids[0])
            .expect("trash source");
    }
    let v_play = r.pending_selection_view().expect("trash revive prompt");
    assert_eq!(
        v_play.valid_action_ids.len(),
        1,
        "only Lv4- Purple Digimon (PURP-LV4) is eligible"
    );
    r.execute_action(v_play.selecting_player, v_play.valid_action_ids[0])
        .expect("play PURP-LV4");

    assert_eq!(
        r.game.players[0].battle_area[me.index as usize]
            .card_sources
            .len(),
        1,
        "2 sources trashed"
    );
    assert_eq!(r.battle_area_size(0), 2, "PURP-LV4 played free");
}

#[test]
fn ex10_058_all_turns_does_not_trigger_with_fewer_than_2_sources() {
    let mut r = setup();
    r.place_stack(0, &["PAD", "EX10-058"]); // only 1 source
    r.inject_trash(0, "PURP-LV4");
    let opp = r.place_on_field(1, "OPP-A", Some(0));

    r.game
        .delete_permanent_with_cause(opp, ReplacementCause::OwnEffect);
    assert!(r.pending_selection().is_none());
}
