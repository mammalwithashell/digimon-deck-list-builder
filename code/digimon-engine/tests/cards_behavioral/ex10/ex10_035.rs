//! EX10-035 Machinedramon — Digimon, Lv.6, Black, DP 11000, Cost 11.
//! Traits: Machine / Dark Masters. Attribute: Virus.
//!
//! # Printed card text (data/card_bundles/EX10-035.md + data/cards.json)
//! `[Hand] [Main] If you don't have any Digimon other than Digimon with`
//! `  [Dark Masters] in their texts, you may play this card with the play`
//! `  cost reduced by 5. At turn end, delete the Digimon this effect played.`
//! `[On Play] [When Attacking] <De-Digivolve 2> 2 of your opponent's Digimon.`
//! `[All Turns] This Digimon can only digivolve into [Apocalymon].`
//! `[On Deletion] If you have no black face-up security cards, place this`
//! `  Digimon face up as the bottom security card.`
//! `[Security] If this card was face-up, you may play 1 level 5 or lower`
//! `  card with [Dark Masters] in its text from your hand or trash without`
//! `  paying the cost.`

#![allow(dead_code, unused_imports)]

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::HAND_EFFECT_START;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, PlaySource};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::TriggerSource;

fn make_digimon(id: &str, name: &str, level: u8, dp: i32, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 5;
    c.colors = vec![color];
    c
}

fn make_dm_text_lv5(id: &str) -> CardData {
    let mut c = make_digimon(id, "Megadramon", 5, 7000, CardColor::Black);
    c.effect_text = "Mentions [Dark Masters] in text.".to_string();
    c
}

fn evo_black_lv6() -> EvoCost {
    EvoCost {
        card_color: CardColor::Black as u8,
        level: 6,
        memory_cost: 5,
    }
}

fn apocalymon() -> CardData {
    let mut c = make_digimon("APOC", "Apocalymon", 7, 15000, CardColor::White);
    c.evo_costs = vec![evo_black_lv6()];
    c
}

fn non_apocalymon_lv7() -> CardData {
    let mut c = make_digimon("OTHER-LV7", "Chaosdramon", 7, 15000, CardColor::Black);
    c.evo_costs = vec![evo_black_lv6()];
    c
}

#[test]
fn ex10_035_hand_main_plays_for_cost_6_and_deletes_at_turn_end() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-035")
        .expect("EX10-035 in pack")
        .add_card(make_digimon("FILLER", "Filler", 3, 2000, CardColor::Black))
        .deck(0, &["FILLER"; 5])
        .deck(1, &["FILLER"; 5])
        .security(0, &["FILLER"])
        .hand(0, &["EX10-035"])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    assert_eq!(
        build_action_mask(&r.game, 0)[HAND_EFFECT_START as usize],
        1.0
    );

    r.game.decode_action(HAND_EFFECT_START, 0);
    let _ = r.auto_resolve();

    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(r.memory(), 4, "cost reduced by 5 (11 - 5 = 6 paid)");

    r.end_turn();
    let _ = r.auto_resolve();

    assert_eq!(r.battle_area_size(0), 0, "deleted at turn end");
    assert_eq!(
        r.game.players[0].security[0].card_id(&r.game.card_data),
        "EX10-035",
        "[On Deletion] placed face-up as bottom security"
    );
    assert!(r.game.players[0]
        .face_up_security
        .contains(&r.game.players[0].security[0].card_index));
}

#[test]
fn ex10_035_on_play_de_digivolves_2_on_two_opponent_digimon() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-035")
        .expect("EX10-035 in pack")
        .add_card(make_digimon("LV3", "Lv3", 3, 2000, CardColor::Red))
        .add_card(make_digimon("LV4", "Lv4", 4, 4000, CardColor::Red))
        .add_card(make_digimon("LV5", "Lv5", 5, 7000, CardColor::Red))
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let machinedra = r.place_on_field(0, "EX10-035", Some(0));
    let opp1 = r.place_stack(1, &["LV3", "LV4", "LV5"]);
    let opp2 = r.place_stack(1, &["LV3", "LV4", "LV5"]);

    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(machinedra));
    r.game.drain_effect_queue();
    r.auto_resolve_declaring_max()
        .expect("select both Digimon and declare max De-Digivolve 2");

    assert_eq!(
        r.game.players[1].battle_area[opp1.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "LV3",
        "first opponent Digimon de-digivolved 2 down to Lv.3"
    );
    assert_eq!(
        r.game.players[1].battle_area[opp2.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "LV3",
        "second opponent Digimon de-digivolved 2 down to Lv.3"
    );
    assert_eq!(r.trash_size(1), 4, "4 top cards trashed total (2 per target)");
}

#[test]
fn ex10_035_all_turns_can_only_digivolve_into_apocalymon() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-035")
        .expect("EX10-035 in pack")
        .add_card(apocalymon())
        .add_card(non_apocalymon_lv7())
        .hand(0, &["OTHER-LV7", "APOC"])
        .memory(20)
        .start();
    r.skip_mulligan();
    let machinedra = r.place_on_field(0, "EX10-035", Some(0));
    r.game.tick_declarative_effects();
    r.set_phase(GamePhase::Main);

    assert!(!r
        .game
        .digivolve_from_hand(0, 0, machinedra.index as usize, PlaySource::ByHand));
    assert!(r
        .game
        .digivolve_from_hand(0, 1, machinedra.index as usize, PlaySource::ByHand));
}

#[test]
fn ex10_035_on_deletion_skipped_when_black_face_up_security_exists() {
    let mut black_sec = make_test_card("BLACKSEC", "Black Sec");
    black_sec.colors = vec![CardColor::Black];
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-035")
        .expect("EX10-035 in pack")
        .add_card(black_sec)
        .security(0, &["BLACKSEC"])
        .memory(10)
        .start();
    let key = r.game.players[0].security[0].card_index;
    r.game.players[0].face_up_security.insert(key);

    let machinedra = r.place_on_field(0, "EX10-035", Some(0));
    r.game
        .delete_permanent_with_cause(machinedra, ReplacementCause::OpponentEffect);
    let _ = r.auto_resolve();

    assert_eq!(r.security_count(0), 1);
    assert_eq!(r.trash_size(0), 1);
}

#[test]
fn ex10_035_security_plays_lv5_dm_only_when_checked_face_up() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-035")
        .expect("EX10-035 in pack")
        .add_card(make_dm_text_lv5("DM-LV5"))
        .add_card(make_digimon("OPP-ATK", "OppAtk", 6, 15000, CardColor::Red))
        .deck(0, &["DM-LV5"; 5])
        .deck(1, &["OPP-ATK"; 5])
        .security(0, &["EX10-035"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let key = r.game.players[0].security[0].card_index;
    r.game.players[0].face_up_security.insert(key);
    r.add_to_hand(0, "DM-LV5");
    let atk = r.place_on_field(1, "OPP-ATK", Some(0));

    r.end_turn();
    r.attack_player(atk, 0, false);

    let v = r
        .pending_selection_view()
        .expect("face-up EX10-035 security must prompt play from hand/trash");
    r.execute_action(v.selecting_player, v.valid_action_ids[0])
        .expect("play Lv.5 Dark Masters-text Digimon");
    let _ = r.auto_resolve();

    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "DM-LV5"
    );

    // Face-down must not trigger.
    let mut r2 = DebugRunner::builder()
        .dsl_card("EX10-035")
        .expect("EX10-035 in pack")
        .add_card(make_dm_text_lv5("DM-LV5"))
        .add_card(make_digimon("OPP-ATK", "OppAtk", 6, 15000, CardColor::Red))
        .deck(0, &["DM-LV5"; 5])
        .deck(1, &["OPP-ATK"; 5])
        .security(0, &["EX10-035"])
        .memory(5)
        .start();
    r2.skip_mulligan();
    r2.set_first_player(0);
    r2.set_phase(GamePhase::Main);
    r2.set_turn(3);

    r2.add_to_hand(0, "DM-LV5");
    let atk2 = r2.place_on_field(1, "OPP-ATK", Some(0));

    r2.end_turn();
    r2.attack_player(atk2, 0, false);
    assert!(r2.pending_selection().is_none());
    assert_eq!(r2.battle_area_size(0), 0);
}
