//! BT23-030 Etemon — Digimon, Lv.5, Yellow/Black, DP 7000, Cost 7.
//! Traits: Puppet, CS.
//! <Alliance>
//! [Main][OPT] By paying 1 cost, may free-play 1 cost <= 3 [Chuumon]/[Sukamon] name or [CS] trait card from hand;
//!   then 1 of your Lv.3+ Digimon gains <Reboot> and <Blocker> until opponent's turn ends.
//! Inherited: <Alliance>.

use digimon_engine::action::space::ATTACK_START;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const ID: &str = "BT23-030";

fn digimon(id: &str, name: &str, lv: u8, cost: u16, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Yellow];
    c.level = Some(lv);
    c.dp = Some(3000);
    c.play_cost = cost;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-030 loads")
        .add_card(digimon("CHUU", "Chuumon", 3, 3, &[]))
        .add_card(digimon("SUKA-BIG", "KingSukamon", 5, 5, &[]))
        .add_card(digimon("CS-3", "CSMon", 3, 3, &["CS"]))
        .add_card(digimon("TOP-6", "TopLv6", 6, 11, &[]))
        .add_card(digimon("FILL", "Filler", 3, 3, &[]))
}

#[test]
fn bt23_030_main_pays_1_plays_chuumon_and_grants_reboot_blocker_until_opp_eot() {
    let mut r = builder()
        .hand(0, &["CHUU", "SUKA-BIG"])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start();

    let etemon = r.place_on_field(0, ID, Some(0));
    assert!(r.game.has_keyword(etemon, Keyword::Alliance));

    let mem_before = r.memory();
    assert!(r.game.activate_field_main(0, etemon.index as usize));
    // Paid 1 cost
    assert_eq!(r.memory(), mem_before - 1);

    // Only CHUU (cost 3) offered, SUKA-BIG (cost 5) excluded
    let cands: Vec<String> = r.prompt_card_candidates().into_iter().map(|(_, id)| id).collect();
    assert_eq!(cands, vec!["CHUU".to_string()]);
    r.choose_prompt_card("CHUU", None).expect("play CHUU");

    // Pick Etemon (slot 0) to gain Reboot & Blocker
    r.execute_action(0, ATTACK_START + etemon.index as u16)
        .expect("grant to Etemon");
    let _ = r.auto_resolve();

    assert_eq!(r.battle_area_size(0), 2);
    assert!(r.game.has_keyword(etemon, Keyword::Reboot));
    assert!(r.game.has_keyword(etemon, Keyword::Blocker));

    // OPT blocks a second activation on the same turn
    assert!(!r.game.activate_field_main(0, etemon.index as usize));

    // Keywords last through opponent's turn and expire when opponent's turn ends
    r.end_turn();
    assert!(r.game.has_keyword(etemon, Keyword::Reboot));
    assert!(r.game.has_keyword(etemon, Keyword::Blocker));
    r.end_turn();
    assert!(!r.game.has_keyword(etemon, Keyword::Reboot));
    assert!(!r.game.has_keyword(etemon, Keyword::Blocker));
}

#[test]
fn bt23_030_main_declining_play_still_grants_reboot_and_blocker_and_inherited_alliance() {
    let mut r = builder()
        .hand(0, &["CS-3"])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start();

    let etemon = r.place_on_field(0, ID, Some(0));
    assert!(r.game.activate_field_main(0, etemon.index as usize));
    r.decline_prompt().expect("decline optional play");
    let _ = r.auto_resolve();
    assert!(r.game.has_keyword(etemon, Keyword::Reboot));
    assert!(r.game.has_keyword(etemon, Keyword::Blocker));

    // Inherited Alliance
    let stacked = r.place_stack(0, &[ID, "TOP-6"]);
    assert!(r.game.has_keyword(stacked, Keyword::Alliance));
}
