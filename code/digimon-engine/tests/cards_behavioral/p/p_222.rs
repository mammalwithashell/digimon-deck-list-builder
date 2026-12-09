//! P-222 Rosemon behavioral tests (synthetic boards only).
//! - [Digivolve] Lv.5 w/[WG] trait: Cost 3
//! - When this card would be played, if you have a face-up [Wind Guardians]
//!   security card, reduce the play cost by 4.
//! - [On Play] [When Digivolving] You may suspend 1 Digimon.
//! - [All Turns] [Once Per Turn] When any Digimon suspend, you may delete 1 of
//!   your opponent's lowest DP Digimon.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::card_source::CardSource;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, PlaySource};

const ID: &str = "P-222";

fn mon(id: &str, level: u8, color: CardColor, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.colors = vec![color];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn wind_guardians() -> CardData {
    let mut c = make_test_card("WG-OPT", "Wind Guardians");
    c.card_kind = CardKind::Option;
    c.level = None;
    c.dp = None;
    c.play_cost = 2;
    c.colors = vec![CardColor::Green];
    c
}

fn base(hand: &[&str]) -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("P-222 loads")
        .add_card(wind_guardians())
        .add_card(mon("WG-BLUE-5", 5, CardColor::Blue, 7000, &["WG"]))
        .add_card(mon("OPP-LOW", 4, CardColor::Black, 3000, &[]))
        .add_card(mon("OPP-HIGH", 6, CardColor::Black, 10000, &[]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, hand)
        .memory(15)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r
}

fn push_security(r: &mut DebugRunner, card_id: &str, face_up: bool) {
    let idx = r
        .game
        .card_data
        .iter()
        .position(|d| d.card_id == card_id)
        .expect("card_data index");
    let next = r.game.next_card_index();
    let card = CardSource::new(idx, 0, next);
    let ci = card.card_index;
    r.game.players[0].security.push(card);
    if face_up {
        r.game.players[0].face_up_security.insert(ci);
    }
}

#[test]
fn p_222_play_cost_reduced_by_4_only_with_face_up_wind_guardians() {
    let mut r_up = base(&[ID]);
    push_security(&mut r_up, "WG-OPT", true);
    let mem = r_up.memory();
    r_up.play(0, 0).expect("play P-222");
    r_up.auto_resolve().unwrap();
    assert_eq!(mem - r_up.memory(), 7, "11 - 4 = 7 with face-up Wind Guardians");

    let mut r_down = base(&[ID]);
    push_security(&mut r_down, "WG-OPT", false);
    let mem_d = r_down.memory();
    r_down.play(0, 0).expect("play P-222");
    assert_eq!(
        mem_d - r_down.memory(),
        11,
        "face-down Wind Guardians must not reduce play cost"
    );
    r_down.auto_resolve().unwrap();
}

#[test]
fn p_222_alt_digivolve_suspends_digimon_and_all_turns_deletes_lowest_dp() {
    let mut r = base(&[ID]);
    let slot = r.place_on_field(0, "WG-BLUE-5", Some(0)).index as usize;
    r.place_on_field(1, "OPP-LOW", Some(0));
    r.place_on_field(1, "OPP-HIGH", Some(0));
    let mem = r.memory();

    assert!(r.game.digivolve_from_hand(0, 0, slot, PlaySource::ByHand));
    assert_eq!(mem - r.memory(), 3, "Lv.5 [WG] alt-digivolve costs 3");

    // [When Digivolving]: suspend 1 Digimon (either player's; 3 Digimon on field).
    let v_sus = r.pending_selection_view().expect("suspend prompt");
    let sus_picks: Vec<u16> = v_sus
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&a| a != PASS)
        .collect();
    assert_eq!(sus_picks.len(), 3, "either player's Digimon can be suspended");
    r.execute_action(0, sus_picks[0]).unwrap();

    // Suspending triggers [All Turns][OPT]: delete 1 of opponent's lowest DP Digimon (OPP-LOW only).
    let v_del = r.pending_selection_view().expect("lowest DP delete prompt");
    let del_picks: Vec<u16> = v_del
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&a| a != PASS)
        .collect();
    assert_eq!(
        del_picks.len(),
        1,
        "only OPP-LOW (3000 DP) is legal, not OPP-HIGH (10000 DP)"
    );
    r.execute_action(0, del_picks[0]).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-HIGH"
    );
}
