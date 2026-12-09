//! BT23-067 LadyDevimon — Digimon, Lv.5, Purple, DP 6000, Cost 7.
//! Traits: Fallen Angel, CS.
//! When played from hand, if you have [Angewomon] or [Mirei Mikagura], reduce play cost by 3.
//! <Blocker>
//! [On Play][When Digivolving] Delete 1 opponent Lv.4 or lower Digimon.
//! Inherited: <Scapegoat>.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const ID: &str = "BT23-067";

fn digimon(id: &str, name: &str, lv: u8) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(lv);
    c.dp = Some(1000 * lv as i32);
    c.play_cost = lv as u16;
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-067 loads")
        .add_card(digimon("ANGE", "Angewomon", 5))
        .add_card(digimon("OPP-LV4", "OppLv4", 4))
        .add_card(digimon("OPP-LV5", "OppLv5", 5))
        .add_card(digimon("TOP-LV6", "Mastemon", 6))
        .add_card(digimon("FILL", "Filler", 3))
}

#[test]
fn bt23_067_cost_reduction_with_angewomon_blocker_and_on_play_deletes_lv4_not_lv5() {
    let mut r = builder()
        .hand(0, &[ID])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
        .start();

    r.place_on_field(0, "ANGE", Some(0));
    r.place_on_field(1, "OPP-LV4", Some(0));
    r.place_on_field(1, "OPP-LV5", Some(0));

    let mem_before = r.memory();
    assert!(r.play(0, 0).is_some());
    let _ = r.auto_resolve();

    // Cost 7 - 3 = 4
    assert_eq!(r.memory(), mem_before - 4);
    let lady = r.perm_handle(0, 1);
    assert!(r.game.has_keyword(lady, Keyword::Blocker));

    // OPP-LV4 deleted; OPP-LV5 survives.
    let opp_ids: Vec<&str> = r.game.players[1]
        .battle_area
        .iter()
        .map(|p| p.top_card().card_id(&r.game.card_data))
        .collect();
    assert_eq!(opp_ids, vec!["OPP-LV5"]);
}

#[test]
fn bt23_067_full_cost_without_angewomon_or_mirei_and_inherited_scapegoat() {
    let mut r = builder()
        .hand(0, &[ID])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
        .start();

    let mem_before = r.memory();
    assert!(r.play(0, 0).is_some());
    let _ = r.auto_resolve();
    assert_eq!(r.memory(), mem_before - 7);

    let stacked = r.place_stack(0, &[ID, "TOP-LV6"]);
    assert!(r.game.has_keyword(stacked, Keyword::Scapegoat));
}
