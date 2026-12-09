//! EX10-053 Regulusmon — Digimon, Lv.5, Purple/Red, 10000 DP, Cost 10.
//!
//! [Digivolve] Lv.4 w/[Gammamon] in name: Cost 5
//! <Rush> <Blocker>
//! [On Play] [When Digivolving] You may place up to 5 differently named
//! Digimon cards with [Gammamon] in their names from your trash as this
//! Digimon's bottom digivolution cards. Then, delete 1 of your opponent's
//! Digimon with as much or less DP as this Digimon.
//! [End of Your Turn] [Once Per Turn] If this Digimon has 5 or more
//! digivolution cards, it may attack without suspending.
//! Inherited: [Your Turn] [Once Per Turn] When any of your opponent's Digimon
//! are deleted, gain 1 memory.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword, PlaySource};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::TriggerSource;

fn make_mon(id: &str, name: &str, level: u8, dp: i32, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.colors = vec![color];
    c
}

fn setup() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-053")
        .expect("EX10-053 YAML compiles")
        .add_card(make_mon("GAMMA-4", "BetelGammamon", 4, 6000, CardColor::Blue))
        .add_card(make_mon("GAMMA-A", "Gammamon", 3, 2000, CardColor::Red))
        .add_card(make_mon("GAMMA-A2", "Gammamon", 3, 2000, CardColor::Red))
        .add_card(make_mon("GAMMA-B", "GulusGammamon", 4, 6000, CardColor::Purple))
        .add_card(make_mon("OPP-10K", "Opp10K", 5, 10000, CardColor::Blue))
        .add_card(make_mon("OPP-12K", "Opp12K", 6, 12000, CardColor::Blue))
        .add_card(make_mon("CARRIER", "Carrier", 6, 12000, CardColor::Purple))
        .add_card(make_mon("PAD", "Pad", 3, 2000, CardColor::Purple))
        .deck(0, &["PAD"; 12])
        .deck(1, &["PAD"; 12])
        .security(1, &["PAD"; 3])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);
    r
}

#[test]
fn ex10_053_keywords_and_alt_digivolve_from_lv4_gammamon_for_5() {
    let mut r = setup();
    let base = r.place_on_field(0, "GAMMA-4", Some(0));
    let idx = r.add_to_hand(0, "EX10-053");
    assert!(r
        .game
        .digivolve_from_hand(0, idx, base.index as usize, PlaySource::ByDigivolve));
    assert_eq!(r.memory(), 5, "Lv.4 Gammamon alt-evo costs 5");
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(base, Keyword::Rush));
    assert!(r.game.has_keyword(base, Keyword::Blocker));
}

#[test]
fn ex10_053_on_play_places_distinct_gammamons_and_deletes_opp_le_source_dp() {
    let mut r = setup();
    r.inject_trash(0, "GAMMA-A");
    r.inject_trash(0, "GAMMA-A2"); // duplicate name "Gammamon"
    r.inject_trash(0, "GAMMA-B");
    r.place_on_field(1, "OPP-10K", Some(0));
    r.place_on_field(1, "OPP-12K", Some(0));

    let me = r.place_on_field(0, "EX10-053", Some(0));
    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(me));
    r.game.drain_effect_queue();

    // Pick GAMMA-A, then GAMMA-B; GAMMA-A2 should be masked out by distinct_by: name.
    r.choose_prompt_card("GAMMA-A", None).expect("pick GAMMA-A");
    let candidates = r.prompt_card_candidates();
    assert!(
        !candidates.iter().any(|(_, id)| id == "GAMMA-A2"),
        "duplicate name Gammamon must not be offered"
    );
    r.choose_prompt_card("GAMMA-B", None).expect("pick GAMMA-B");
    if r.pending_selection().is_some()
        && r.pending_selection_view().expect("view").is_optional
    {
        r.decline_prompt().expect("finish multi-select");
    }

    // Mandatory delete of opponent Digimon with DP <= 10000 (only OPP-10K eligible).
    let v = r.pending_selection_view().expect("delete prompt");
    assert_eq!(v.valid_action_ids.len(), 1, "only OPP-10K <= 10000 DP");
    r.execute_action(v.selecting_player, v.valid_action_ids[0])
        .expect("delete OPP-10K");

    assert_eq!(
        r.game.players[0].battle_area[me.index as usize]
            .card_sources
            .len(),
        3,
        "2 distinct Gammamons tucked under Regulusmon"
    );
    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-12K"
    );
}

#[test]
fn ex10_053_eot_attacks_without_suspending_when_5_plus_sources_and_inherited_gains_memory() {
    let mut r = setup();
    let me = r.place_on_field(0, "EX10-053", Some(0));
    for _ in 0..5 {
        r.push_source(me, "PAD");
    }
    r.game.enqueue_triggered(
        EffectTiming::EndOfYourTurn,
        TriggerSource::Permanent(me),
    );
    r.game.drain_effect_queue();
    assert!(
        r.pending_selection().is_some(),
        "5+ sources offers End of Your Turn attack"
    );
    r.accept_optional_trigger().expect("accept EOT attack");
    let v = r.pending_selection_view().expect("attack target");
    r.execute_action(v.selecting_player, v.valid_action_ids[0])
        .expect("declare attack");
    r.auto_resolve().expect("finish attack");
    assert!(
        !r.game.players[0].battle_area[me.index as usize].is_suspended,
        "attacked without suspending"
    );

    // Inherited: [Your Turn][OPT] when opponent's Digimon deleted, gain 1 memory.
    r.place_stack(0, &["EX10-053", "CARRIER"]);
    let opp = r.place_on_field(1, "OPP-10K", Some(0));
    r.game.memory = 5;
    let mem_before = r.memory();
    r.game
        .delete_permanent_with_cause(opp, ReplacementCause::OwnEffect);
    assert_eq!(r.memory(), mem_before + 1);
}
