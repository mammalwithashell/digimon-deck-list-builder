//! EX10-012 MetalSeadramon — Digimon, Lv.6, Blue, DP 11000, Cost 11.
//! Traits: Cyborg / Dark Masters. Attribute: Data.
//!
//! # Printed card text (data/card_bundles/EX10-012.md + data/cards.json)
//! `[Hand] [Main] If you don't have any Digimon other than Digimon with`
//! `  [Dark Masters] in their texts, you may play this card with the play`
//! `  cost reduced by 5. At turn end, delete the Digimon this effect played.`
//! `[On Play] [When Attacking] 1 of your opponent's Digimon and 1 of their`
//! `  Tamers can't suspend until their turn ends.`
//! `[All Turns] This Digimon can only digivolve into [Apocalymon].`
//! `[On Deletion] If you have no blue face-up security cards, place this`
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
use digimon_engine::enums::ModifierType;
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
    let mut c = make_digimon(id, "MegaSeadramon", 5, 7000, CardColor::Blue);
    c.effect_text = "Mentions [Dark Masters] in text.".to_string();
    c
}

fn make_tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c.colors = vec![CardColor::Blue];
    c
}

fn evo_blue_lv6() -> EvoCost {
    EvoCost {
        card_color: CardColor::Blue as u8,
        level: 6,
        memory_cost: 5,
    }
}

fn apocalymon() -> CardData {
    let mut c = make_digimon("APOC", "Apocalymon", 7, 15000, CardColor::White);
    c.evo_costs = vec![evo_blue_lv6()];
    c
}

fn non_apocalymon_lv7() -> CardData {
    let mut c = make_digimon("OTHER-LV7", "Omnimon", 7, 15000, CardColor::Blue);
    c.evo_costs = vec![evo_blue_lv6()];
    c
}

#[test]
fn ex10_012_hand_main_plays_for_cost_6_and_deletes_at_turn_end() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-012")
        .expect("EX10-012 in pack")
        .add_card(make_digimon("FILLER", "Filler", 3, 2000, CardColor::Blue))
        .deck(0, &["FILLER"; 5])
        .deck(1, &["FILLER"; 5])
        .security(0, &["FILLER"])
        .hand(0, &["EX10-012"])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let mask = build_action_mask(&r.game, 0);
    assert_eq!(
        mask[HAND_EFFECT_START as usize], 1.0,
        "[Hand][Main] must be legal on empty board"
    );

    r.game.decode_action(HAND_EFFECT_START, 0);
    let _ = r.auto_resolve();

    assert_eq!(r.battle_area_size(0), 1, "MetalSeadramon played to field");
    assert_eq!(
        r.memory(),
        4,
        "play cost reduced by 5 (11 - 5 = 6 paid from 10 memory)"
    );

    // At turn end, MetalSeadramon is deleted (and its [On Deletion] places it
    // face-up as bottom security since there is no blue face-up security).
    r.end_turn();
    let _ = r.auto_resolve();

    assert_eq!(
        r.battle_area_size(0),
        0,
        "MetalSeadramon must be deleted at turn end"
    );
    assert_eq!(
        r.game.players[0].security[0].card_id(&r.game.card_data),
        "EX10-012",
        "deleted MetalSeadramon placed face-up as bottom security"
    );
    assert!(
        r.game.players[0]
            .face_up_security
            .contains(&r.game.players[0].security[0].card_index),
        "placed security card must be face-up"
    );
}

#[test]
fn ex10_012_hand_main_blocked_by_non_dark_masters_digimon_allowed_with_dm_text() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-012")
        .expect("EX10-012 in pack")
        .add_card(make_digimon("PLAIN", "Agumon", 3, 2000, CardColor::Red))
        .add_card(make_dm_text_lv5("DM-LV5"))
        .hand(0, &["EX10-012"])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    // With only a [Dark Masters]-text Digimon on field, [Hand][Main] stays legal.
    r.place_on_field(0, "DM-LV5", Some(0));
    let mask_ok = build_action_mask(&r.game, 0);
    assert_eq!(
        mask_ok[HAND_EFFECT_START as usize], 1.0,
        "Digimon with [Dark Masters] in text must NOT block [Hand][Main]"
    );

    // Adding a plain non-[Dark Masters] Digimon blocks [Hand][Main].
    r.place_on_field(0, "PLAIN", Some(0));
    let mask_blocked = build_action_mask(&r.game, 0);
    assert_eq!(
        mask_blocked[HAND_EFFECT_START as usize], 0.0,
        "non-[Dark Masters] Digimon on own field must block [Hand][Main]"
    );
}

#[test]
fn ex10_012_on_play_locks_opponent_digimon_and_tamer_from_suspending() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-012")
        .expect("EX10-012 in pack")
        .add_card(make_digimon("OPP-DIGI", "OppDigi", 4, 5000, CardColor::Red))
        .add_card(make_tamer("OPP-TAMER", "OppTamer"))
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let metal = r.place_on_field(0, "EX10-012", Some(0));
    let opp_digi = r.place_on_field(1, "OPP-DIGI", Some(0));
    let opp_tamer = r.place_on_field(1, "OPP-TAMER", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(metal));
    r.game.drain_effect_queue();
    let _ = r.auto_resolve();

    assert!(
        r.modifiers().has(opp_digi, ModifierType::CannotSuspend),
        "opponent Digimon must receive CannotSuspend"
    );
    assert!(
        r.modifiers().has(opp_tamer, ModifierType::CannotSuspend),
        "opponent Tamer must receive CannotSuspend"
    );
}

#[test]
fn ex10_012_all_turns_can_only_digivolve_into_apocalymon() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-012")
        .expect("EX10-012 in pack")
        .add_card(apocalymon())
        .add_card(non_apocalymon_lv7())
        .hand(0, &["OTHER-LV7", "APOC"])
        .memory(20)
        .start();
    r.skip_mulligan();
    let metal = r.place_on_field(0, "EX10-012", Some(0));
    r.game.tick_declarative_effects();
    r.set_phase(GamePhase::Main);

    assert!(
        !r.game
            .digivolve_from_hand(0, 0, metal.index as usize, PlaySource::ByHand),
        "non-[Apocalymon] digivolve must be blocked"
    );
    assert!(
        r.game
            .digivolve_from_hand(0, 1, metal.index as usize, PlaySource::ByHand),
        "[Apocalymon] digivolve must be allowed"
    );
}

#[test]
fn ex10_012_on_deletion_skipped_when_blue_face_up_security_exists() {
    let mut blue_sec = make_test_card("BLUESEC", "Blue Sec");
    blue_sec.colors = vec![CardColor::Blue];
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-012")
        .expect("EX10-012 in pack")
        .add_card(blue_sec)
        .security(0, &["BLUESEC"])
        .memory(10)
        .start();
    let key = r.game.players[0].security[0].card_index;
    r.game.players[0].face_up_security.insert(key);

    let metal = r.place_on_field(0, "EX10-012", Some(0));
    r.game
        .delete_permanent_with_cause(metal, ReplacementCause::OpponentEffect);
    let _ = r.auto_resolve();

    assert_eq!(
        r.security_count(0),
        1,
        "blue face-up security already present -> MetalSeadramon is not placed in security"
    );
    assert_eq!(r.trash_size(0), 1, "MetalSeadramon stays in trash");
}

#[test]
fn ex10_012_security_plays_lv5_dm_only_when_checked_face_up() {
    // Part A: checked face-up -> plays Lv.5 [Dark Masters]-text Digimon from trash free.
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-012")
        .expect("EX10-012 in pack")
        .add_card(make_dm_text_lv5("DM-LV5"))
        .add_card(make_digimon("OPP-ATK", "OppAtk", 6, 15000, CardColor::Red))
        .deck(0, &["DM-LV5"; 5])
        .deck(1, &["OPP-ATK"; 5])
        .security(0, &["EX10-012"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let key = r.game.players[0].security[0].card_index;
    r.game.players[0].face_up_security.insert(key);
    r.inject_trash(0, "DM-LV5");
    let atk = r.place_on_field(1, "OPP-ATK", Some(0));

    r.end_turn();
    r.attack_player(atk, 0, false);

    let v = r
        .pending_selection_view()
        .expect("face-up EX10-012 security must prompt play from hand/trash");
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

    // Part B: checked face-down -> security effect must NOT fire.
    let mut r2 = DebugRunner::builder()
        .dsl_card("EX10-012")
        .expect("EX10-012 in pack")
        .add_card(make_dm_text_lv5("DM-LV5"))
        .add_card(make_digimon("OPP-ATK", "OppAtk", 6, 15000, CardColor::Red))
        .deck(0, &["DM-LV5"; 5])
        .deck(1, &["OPP-ATK"; 5])
        .security(0, &["EX10-012"])
        .memory(5)
        .start();
    r2.skip_mulligan();
    r2.set_first_player(0);
    r2.set_phase(GamePhase::Main);
    r2.set_turn(3);

    r2.inject_trash(0, "DM-LV5");
    let atk2 = r2.place_on_field(1, "OPP-ATK", Some(0));

    r2.end_turn();
    r2.attack_player(atk2, 0, false);
    assert!(
        r2.pending_selection().is_none(),
        "face-down EX10-012 security must NOT prompt"
    );
    assert_eq!(r2.battle_area_size(0), 0);
}
