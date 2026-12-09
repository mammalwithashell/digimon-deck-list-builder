//! EX10-055 Tactimon — Digimon, Lv.6, Purple/Black, DP 12000, Cost 12.
//! Traits: Wizard / Bagra Army. Attribute: Data.
//!
//! # Printed card text (data/card_bundles/EX10-055.md + data/cards.json)
//! `[On Play] [When Digivolving] You may choose 1 of your Digimon. Delete the`
//! `  chosen Digimon and 1 of your opponent's Digimon with as high or lower a`
//! `  level as it.`
//! `[All Turns] [Once Per Turn] When any of your [Bagra Army] trait Digimon`
//! `  would leave the battle area by effects, by trashing any 2 of this`
//! `  Digimon's digivolution cards, they don't leave.`
//! `DigiXros -2: 2 Digimon cards w/[Bagra Army] trait`

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::TriggerSource;

fn make_bagra(id: &str, name: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 5;
    c.colors = vec![CardColor::Purple];
    c.traits = vec!["Bagra Army".to_string()];
    c
}

fn make_plain(id: &str, name: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 5;
    c.colors = vec![CardColor::Red];
    c
}

#[test]
fn ex10_055_on_play_deletes_chosen_own_and_opp_digimon_with_lte_level() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-055")
        .expect("EX10-055 in pack")
        .add_card(make_bagra("OWN-LV4", "OwnLv4", 4, 5000))
        .add_card(make_plain("OPP-LV4", "OppLv4", 4, 5000))
        .add_card(make_plain("OPP-LV6", "OppLv6", 6, 12000))
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let tacti = r.place_on_field(0, "EX10-055", Some(0));
    let _own_lv4 = r.place_on_field(0, "OWN-LV4", Some(0));
    let _opp_lv4 = r.place_on_field(1, "OPP-LV4", Some(0));
    let _opp_lv6 = r.place_on_field(1, "OPP-LV6", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(tacti));
    r.game.drain_effect_queue();

    // Pick OWN-LV4 (field index 1 on P0).
    let v_own = r.pending_selection_view().expect("choose 1 own Digimon");
    let own_lv4_action = v_own
        .valid_action_ids
        .iter()
        .copied()
        .last()
        .expect("own lv4 action");
    r.execute_action(v_own.selecting_player, own_lv4_action)
        .expect("choose OWN-LV4");

    // Opponent selection must ONLY offer OPP-LV4 (Lv.4 <= Lv.4), NOT OPP-LV6!
    let v_opp = r
        .pending_selection_view()
        .expect("choose opponent Digimon with level <= 4");
    assert_eq!(
        v_opp.valid_action_ids.len(),
        1,
        "only Lv.4 opponent Digimon is eligible (Lv.6 excluded)"
    );
    r.execute_action(v_opp.selecting_player, v_opp.valid_action_ids[0])
        .expect("choose OPP-LV4");
    let _ = r.auto_resolve();

    assert_eq!(r.battle_area_size(0), 1, "OWN-LV4 deleted, Tactimon remains");
    assert_eq!(r.battle_area_size(1), 1, "OPP-LV4 deleted, OPP-LV6 remains");
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-LV6"
    );
}

#[test]
fn ex10_055_all_turns_opt_trashes_2_sources_to_prevent_multiple_bagra_army_leaves() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-055")
        .expect("EX10-055 in pack")
        .add_card(make_bagra("SRC-1", "Src1", 3, 2000))
        .add_card(make_bagra("SRC-2", "Src2", 4, 4000))
        .add_card(make_bagra("ALLY-BAGRA", "AllyBagra", 5, 7000))
        .add_card(make_plain("ALLY-OTHER", "AllyOther", 4, 5000))
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let tacti = r.place_stack(0, &["SRC-1", "SRC-2", "EX10-055"]);
    let ally_bagra = r.place_on_field(0, "ALLY-BAGRA", Some(0));
    let ally_other = r.place_on_field(0, "ALLY-OTHER", Some(0));

    // Board-wide opponent effect attempts to delete Tactimon, AllyBagra, and AllyOther at once.
    r.game.delete_permanents_batch(
        vec![tacti, ally_bagra, ally_other],
        ReplacementCause::OpponentEffect,
    );

    assert!(
        r.pending_is_optional(),
        "Tactimon's [All Turns][OPT] replacement must be offered"
    );
    r.accept_optional_trigger()
        .expect("accept Tactimon replacement");

    // Pick 2 sources from Tactimon to trash as cost.
    for _ in 0..2 {
        let v = r
            .pending_selection_view()
            .expect("select Tactimon digivolution card to trash");
        r.execute_action(v.selecting_player, v.valid_action_ids[0])
            .expect("pick source");
    }
    let _ = r.auto_resolve();

    // Both [Bagra Army] Digimon (Tactimon + AllyBagra) stay; non-Bagra AllyOther is deleted!
    assert_eq!(
        r.battle_area_size(0),
        2,
        "both [Bagra Army] Digimon prevented from leaving, non-[Bagra Army] deleted"
    );
    assert_eq!(
        r.game.players[0].battle_area[0].card_sources.len(),
        1,
        "Tactimon trashed 2 digivolution cards as cost"
    );
    assert!(
        r.game.players[0]
            .trash
            .iter()
            .any(|c| c.card_id(&r.game.card_data) == "ALLY-OTHER"),
        "non-[Bagra Army] Digimon still deleted"
    );
}

#[test]
fn ex10_055_replacement_does_not_fire_on_battle_or_with_fewer_than_2_sources() {
    // Case A: Battle deletion does NOT qualify ("by effects").
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-055")
        .expect("EX10-055 in pack")
        .add_card(make_bagra("SRC-1", "Src1", 3, 2000))
        .add_card(make_bagra("SRC-2", "Src2", 4, 4000))
        .memory(10)
        .start();
    let tacti = r.place_stack(0, &["SRC-1", "SRC-2", "EX10-055"]);

    r.game
        .delete_permanent_with_cause(tacti, ReplacementCause::Battle);
    assert!(
        r.pending_selection().is_none(),
        "battle deletion must NOT trigger 'by effects' replacement"
    );
    assert_eq!(r.battle_area_size(0), 0);

    // Case B: Only 1 digivolution card -> unpayable cost -> not offered.
    let mut r2 = DebugRunner::builder()
        .dsl_card("EX10-055")
        .expect("EX10-055 in pack")
        .add_card(make_bagra("SRC-1", "Src1", 3, 2000))
        .memory(10)
        .start();
    let tacti2 = r2.place_stack(0, &["SRC-1", "EX10-055"]);

    r2.game
        .delete_permanent_with_cause(tacti2, ReplacementCause::OpponentEffect);
    assert!(
        r2.pending_selection().is_none(),
        "fewer than 2 sources must NOT offer replacement"
    );
    assert_eq!(r2.battle_area_size(0), 0);
}
