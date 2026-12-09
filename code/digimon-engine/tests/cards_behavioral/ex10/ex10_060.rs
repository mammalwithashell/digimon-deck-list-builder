//! EX10-060 Lucemon: Satan Mode — Digimon, Lv.7, Purple, Cost 16, 16000 DP.
//! - [Digivolve] [Lucemon: Chaos Mode]: Cost 6 (standard: Purple Lv.6 / Cost 6).
//! - [On Play] [When Digivolving] By playing 1 [Lucemon: Larva] from your trash to
//!   your empty breeding area without paying the cost, delete all of your opponent's
//!   Digimon with the highest level.
//! - [When Digivolving] [When Attacking] [Once Per Turn] Your opponent may delete 1
//!   of their Digimon or Tamers. If this effect didn't delete, trash their top
//!   security card and this Digimon unsuspends.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, PlaySource};

const CARD_ID: &str = "EX10-060";

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 6;
    c
}

fn tamer(id: &str, name: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![color];
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c
}

fn setup() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX10-060 compiles")
        .add_card(digimon(
            "CHAOS",
            "Lucemon: Chaos Mode",
            CardColor::Yellow,
            5,
            13000,
        ))
        .add_card(digimon("LARVA", "Lucemon: Larva", CardColor::Purple, 6, 0))
        .add_card(digimon("OPP-LV4", "OppLv4", CardColor::Blue, 4, 5000))
        .add_card(digimon("OPP-LV6A", "OppLv6A", CardColor::Blue, 6, 11000))
        .add_card(digimon("OPP-LV6B", "OppLv6B", CardColor::Red, 6, 12000))
        .add_card(tamer("OPP-TAMER", "OppTamer", CardColor::Blue))
        .add_card(digimon("FILLER", "Filler", CardColor::Purple, 3, 2000))
        .deck(0, &["FILLER"; 12])
        .deck(1, &["FILLER"; 12])
        .security(1, &["FILLER"; 4])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);
    r
}

#[test]
fn ex10_060_alt_digivolve_from_lucemon_chaos_mode_costs_6() {
    let mut r = setup();
    let base = r.place_on_field(0, "CHAOS", Some(0));
    let idx = r.add_to_hand(0, CARD_ID);
    assert!(r
        .game
        .digivolve_from_hand(0, idx, base.index as usize, PlaySource::ByDigivolve));
    assert_eq!(r.memory(), 4, "[Digivolve] [Lucemon: Chaos Mode]: Cost 6");
    r.auto_resolve().unwrap();
}

#[test]
fn ex10_060_on_play_plays_larva_to_empty_breeding_and_deletes_all_highest_level() {
    let mut r = setup();
    r.inject_trash(0, "LARVA");
    r.place_on_field(1, "OPP-LV4", Some(0));
    r.place_on_field(1, "OPP-LV6A", Some(0));
    r.place_on_field(1, "OPP-LV6B", Some(0));

    let me = r.place_on_field(0, CARD_ID, Some(0));
    r.fire_on_play(0, me.index as usize);

    let v = r
        .pending_selection_view()
        .expect("select Lucemon: Larva from trash prompt");
    assert_eq!(v.selecting_player, 0);
    assert!(v.is_optional);
    let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick).unwrap();
    r.auto_resolve().unwrap();

    let breeding = r.game.players[0]
        .breeding_area
        .as_ref()
        .expect("Lucemon: Larva played into empty breeding area");
    assert_eq!(breeding.top_card().card_id(&r.game.card_data), "LARVA");
    assert_eq!(r.memory(), 10, "played without paying the cost");
    assert_eq!(
        r.battle_area_size(1),
        1,
        "both Lv.6 Digimon deleted; only Lv.4 remains"
    );
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-LV4"
    );
}

#[test]
fn ex10_060_on_play_does_not_activate_when_breeding_area_is_occupied() {
    let mut r = setup();
    r.inject_trash(0, "LARVA");
    r.place_in_breeding(0, "FILLER");
    r.place_on_field(1, "OPP-LV6A", Some(0));

    let me = r.place_on_field(0, CARD_ID, Some(0));
    r.fire_on_play(0, me.index as usize);

    assert!(
        r.pending_selection_view().is_none(),
        "occupied breeding area prevents playing Larva"
    );
    assert_eq!(r.battle_area_size(1), 1, "opponent Lv.6 Digimon untouched");
}

#[test]
fn ex10_060_wa_opt_opp_declines_trashes_sec_and_unsuspends() {
    let mut r = setup();
    r.place_on_field(1, "OPP-LV4", Some(0));
    let me = r.place_on_field(0, CARD_ID, Some(0));

    let _ = r.attack_player(me, 1, false);
    assert!(
        r.game.players[0].battle_area[me.index as usize].is_suspended,
        "suspended on attack declaration"
    );

    let v = r
        .pending_selection_view()
        .expect("opponent delete prompt on When Attacking");
    assert_eq!(v.selecting_player, 1);
    assert!(v.is_optional);
    r.execute_action(1, PASS).unwrap();
    r.auto_resolve().unwrap();

    assert!(
        !r.game.players[0].battle_area[me.index as usize].is_suspended,
        "opponent declined, so EX10-060 unsuspended"
    );
    assert_eq!(
        r.security_count(1),
        2,
        "1 security trashed by effect + 1 checked by attack (4 -> 2)"
    );
}

#[test]
fn ex10_060_wa_opt_opp_deletes_tamer_skips_sec_trash_and_unsuspend() {
    let mut r = setup();
    r.place_on_field(1, "OPP-TAMER", Some(0));
    let me = r.place_on_field(0, CARD_ID, Some(0));

    let _ = r.attack_player(me, 1, false);

    let v = r
        .pending_selection_view()
        .expect("opponent delete prompt on When Attacking");
    assert_eq!(v.selecting_player, 1);
    let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(1, pick).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 0, "opponent Tamer was deleted");
    assert!(
        r.game.players[0].battle_area[me.index as usize].is_suspended,
        "opponent deleted their Tamer, so EX10-060 stays suspended"
    );
    assert_eq!(
        r.security_count(1),
        3,
        "no security trashed by effect; only the 1 attack check (4 -> 3)"
    );
}
