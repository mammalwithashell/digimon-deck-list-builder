//! EX6-006 Gate of Deadly Sins — Digi-Egg, Purple, Cost 0.
//! - [Breeding] [Start of Your Main Phase] Place the top card of your Digi-Egg
//!   deck as this Digimon's bottom digivolution card and delete all of your
//!   Digimon. If this effect deleted, place 1 card with the [Seven Great Demon
//!   Lords] trait from your trash as this Digimon's bottom digivolution card.
//! - [Breeding] [End of Opponent's Turn] By deleting this Digimon with 7 or
//!   more cards with different names in its digivolution cards, you may play 1
//!   [Ogudomon] from your trash without paying the cost.
//! - Inherited: [Breeding] [Your Turn] [Once Per Turn] When one of your
//!   Digimon with the [Seven Great Demon Lords] trait would be played, you may
//!   reduce the play cost by 3. If this Digimon has 5 or more cards with
//!   different names in its digivolution cards, you may reduce the play cost
//!   by 4 instead.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::card_source::CardSource;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "EX6-006";

fn sgdl_digimon(id: &str, name: &str, play_cost: u16) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(6);
    c.dp = Some(12000);
    c.play_cost = play_cost;
    c.traits = vec!["Demon Lord".to_string(), "Seven Great Demon Lords".to_string()];
    c
}

fn plain_digimon(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(3);
    c.dp = Some(2000);
    c.play_cost = 3;
    c
}

fn ogudomon() -> CardData {
    let mut c = make_test_card("OGUDO", "Ogudomon");
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(7);
    c.dp = Some(16000);
    c.play_cost = 16;
    c.traits = vec!["Avatar".to_string()];
    c
}

fn add_breeding_source(runner: &mut DebugRunner, player: u8, card_id: &str) {
    let data_idx = runner
        .game
        .card_data
        .iter()
        .position(|c| c.card_id == card_id)
        .unwrap_or_else(|| panic!("unknown card_id {card_id}"));
    let card_index = runner.game.next_card_index();
    let source = CardSource::new(data_idx, player, card_index);
    let breeding = runner.game.players[player as usize]
        .breeding_area
        .as_mut()
        .expect("breeding permanent exists");
    breeding.card_sources.insert(0, source);
}

#[test]
fn ex6_006_start_main_tucks_egg_deletes_own_digimon_and_tucks_sgdl_from_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-006 compiles")
        .add_card(plain_digimon("OWN-1", "Impmon"))
        .add_card(plain_digimon("OPP-1", "Agumon"))
        .add_card(sgdl_digimon("SGDL-T", "Beelzemon", 12))
        .digitama(0, &[CARD_ID])
        .start();

    r.place_in_breeding(0, CARD_ID);
    r.place_on_field(0, "OWN-1", Some(0));
    r.place_on_field(1, "OPP-1", Some(0));
    r.inject_trash(0, "SGDL-T");

    r.game.enter_main_phase();
    r.auto_resolve().expect("start main resolves");

    assert_eq!(r.battle_area_size(0), 0, "all own Digimon deleted");
    assert_eq!(r.battle_area_size(1), 1, "opponent Digimon untouched");
    assert!(
        r.game.player(0).digitama_deck.is_empty(),
        "top Digi-Egg placed under Gate of Deadly Sins"
    );

    let breeding = r
        .game
        .player(0)
        .breeding_area
        .as_ref()
        .expect("Gate stays in breeding");
    let stack_ids: Vec<&str> = breeding
        .card_sources
        .iter()
        .map(|c| c.card_id(&r.game.card_data))
        .collect();
    assert_eq!(
        stack_ids,
        vec!["SGDL-T", CARD_ID, CARD_ID],
        "SGDL card from trash placed as bottom source after deleting own Digimon"
    );
}

#[test]
fn ex6_006_start_main_without_deletion_does_not_tuck_sgdl_from_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-006 compiles")
        .add_card(sgdl_digimon("SGDL-T", "Daemon", 12))
        .digitama(0, &[CARD_ID])
        .start();

    r.place_in_breeding(0, CARD_ID);
    r.inject_trash(0, "SGDL-T");

    r.game.enter_main_phase();
    r.auto_resolve().expect("start main resolves");

    let breeding = r
        .game
        .player(0)
        .breeding_area
        .as_ref()
        .expect("Gate stays in breeding");
    let stack_ids: Vec<&str> = breeding
        .card_sources
        .iter()
        .map(|c| c.card_id(&r.game.card_data))
        .collect();
    assert_eq!(
        stack_ids,
        vec![CARD_ID, CARD_ID],
        "without deleting any own Digimon, only the top Digi-Egg is tucked (trash SGDL untouched)"
    );
    assert_eq!(r.trash_size(0), 1);
}

#[test]
fn ex6_006_inherited_cost_reduction_3_and_4_at_5_distinct_names() {
    fn play_sgdl_with_sources(sources: &[&str], expected_reduction: i16) {
        let mut rules = digimon_engine::rules::Rules::standard();
        rules.memory_range = (-20, 20);
        let mut r = DebugRunner::builder()
            .with_rules(rules)
            .dsl_card(CARD_ID)
            .expect("EX6-006 compiles")
            .add_card(sgdl_digimon("PLAY-SGDL", "Barbamon", 12))
            .add_card(sgdl_digimon("S1", "Leviamon", 12))
            .add_card(sgdl_digimon("S2", "Belphemon", 12))
            .add_card(sgdl_digimon("S3", "Lilithmon", 12))
            .add_card(sgdl_digimon("S4", "Daemon", 12))
            .add_card(sgdl_digimon("S5", "Beelzemon", 12))
            .hand(0, &["PLAY-SGDL"])
            .memory(20)
            .start();
        r.skip_mulligan();
        r.set_first_player(0);
        r.set_phase(GamePhase::Main);

        // Top EX6-006 + inherited EX6-006 underneath (so inherited effect is live), plus test sources.
        r.place_in_breeding(0, CARD_ID);
        add_breeding_source(&mut r, 0, CARD_ID);
        for &src in sources {
            add_breeding_source(&mut r, 0, src);
        }

        let played = r.play(0, 0);
        assert!(played.is_none(), "parks on optional cost reducer");
        r.execute_branch(0).expect("accept EX6-006 cost reduction");
        r.auto_resolve().unwrap();

        let paid = 20 - r.memory();
        assert_eq!(
            paid,
            12 - expected_reduction,
            "sources={sources:?}: expected reduction {expected_reduction}, paid {paid}"
        );
    }

    // 2 distinct source names (EX6-006 + S1) -> reduce by 3.
    play_sgdl_with_sources(&["S1"], 3);
    // 5 total sources but only 4 distinct names (EX6-006, S1, S1, S2, S3) -> still reduce by 3.
    play_sgdl_with_sources(&["S1", "S1", "S2", "S3"], 3);
    // 5 distinct source names (EX6-006, S1, S2, S3, S4) -> reduce by 4 instead!
    play_sgdl_with_sources(&["S1", "S2", "S3", "S4"], 4);
}

#[test]
fn ex6_006_end_of_opponents_turn_requires_7_distinct_names_deletes_self_and_plays_ogudomon_free() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-006 compiles")
        .add_card(sgdl_digimon("D1", "Leviamon", 12))
        .add_card(sgdl_digimon("D2", "Belphemon", 12))
        .add_card(sgdl_digimon("D3", "Lilithmon", 12))
        .add_card(sgdl_digimon("D4", "Daemon", 12))
        .add_card(sgdl_digimon("D5", "Beelzemon", 12))
        .add_card(sgdl_digimon("D6", "Barbamon", 12))
        .add_card(sgdl_digimon("D7", "Lucemon", 12))
        .add_card(ogudomon())
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(1);
    r.set_phase(GamePhase::Main);

    r.place_in_breeding(0, CARD_ID);
    for id in ["D1", "D2", "D3", "D4", "D5", "D6"] {
        add_breeding_source(&mut r, 0, id);
    }
    r.inject_trash(0, "OGUDO");

    // Only 6 distinct source names: must NOT trigger.
    r.game.enqueue_triggered(
        EffectTiming::EndOfOpponentsTurn,
        TriggerSource::PlayerBreedingArea(0),
    );
    r.game.drain_effect_queue();
    assert!(
        r.pending_selection_view().is_none(),
        "6 distinct source names must not trigger [End of Opponent's Turn]"
    );

    // Add 7th distinct source name: now triggers, deletes breeding Gate, plays Ogudomon free.
    add_breeding_source(&mut r, 0, "D7");
    r.game.enqueue_triggered(
        EffectTiming::EndOfOpponentsTurn,
        TriggerSource::PlayerBreedingArea(0),
    );
    r.game.drain_effect_queue();
    assert!(
        r.pending_is_optional(),
        "7 distinct source names must offer [End of Opponent's Turn] effect"
    );
    r.accept_optional_trigger().expect("accept delete self to play Ogudomon");

    let v_play = r
        .pending_selection_view()
        .expect("select Ogudomon from trash");
    let ogudo_pick = v_play
        .valid_action_ids
        .iter()
        .copied()
        .find(|&id| id != PASS)
        .expect("Ogudomon candidate in trash");
    r.execute_action(v_play.selecting_player, ogudo_pick)
        .expect("play Ogudomon free");
    r.auto_resolve().unwrap();

    assert!(
        r.game.players[0].breeding_area.is_none(),
        "Gate of Deadly Sins deleted from breeding area"
    );
    assert_eq!(r.battle_area_size(0), 1, "Ogudomon played to battle area");
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OGUDO"
    );
    assert_eq!(r.memory(), 3, "Ogudomon played without paying the cost");
}
