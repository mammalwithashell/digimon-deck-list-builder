//! BT21-010 Gammamon — Digimon, Lv.3, Red/Purple, Cost 3, DP 1000.
//! Traits: Ceratopsian, Hero.
//!
//! [Digivolve] [Gurimon]/Lv.2 w/[Hero] trait: Cost 0
//! [Your Turn] While you have 2 or fewer security cards or 3 or more [Hero]
//! trait Tamers with different names, this Digimon may digivolve into
//! [Siriusmon] in the hand for a digivolution cost of 4, ignoring digivolution
//! requirements.
//! Inherited: [Your Turn] This Digimon gets +2000 DP.

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, make_test_egg, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

fn make_hero_egg(id: &str, name: &str, color: CardColor) -> CardData {
    let mut c = make_test_egg(id, name);
    c.colors = vec![color];
    c.traits = vec!["Hero".to_string()];
    c
}

fn make_gurimon(id: &str) -> CardData {
    let mut c = make_test_egg(id, "Gurimon");
    c.colors = vec![CardColor::Yellow];
    c.traits = vec!["Lesser".to_string()];
    c
}

fn make_siriusmon(id: &str) -> CardData {
    let mut c = make_test_card(id, "Siriusmon");
    c.colors = vec![CardColor::Red];
    c.level = Some(6);
    c.dp = Some(12000);
    c.evo_costs = vec![EvoCost {
        card_color: CardColor::Red as u8,
        level: 5,
        memory_cost: 4,
    }];
    c
}

fn make_hero_tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.traits = vec!["Hero".to_string()];
    c
}

fn make_plain_lv4(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.level = Some(4);
    c.dp = Some(5000);
    c
}

#[test]
fn bt21_010_alt_digivolves_onto_gurimon_or_any_color_lv2_hero_for_cost_0() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-010")
        .expect("BT21-010 registered")
        .add_card(make_gurimon("GURI"))
        .add_card(make_hero_egg("BLUE-HERO-EGG", "BlueHeroEgg", CardColor::Blue))
        .add_card(make_plain_lv4("FILLER"))
        .hand(0, &["BT21-010", "BT21-010"])
        .deck(0, &["FILLER", "FILLER", "FILLER"])
        .memory(5)
        .start();

    let guri = r.place_on_field(0, "GURI", Some(0));

    let act1 = encode_digivolve(0, guri.index as u16);
    assert_eq!(build_action_mask(&r.game, 0)[act1 as usize], 1.0, "can digivolve onto Gurimon");
    r.game.decode_action(act1, 0);
    assert_eq!(r.memory(), 5, "alt digivolve onto Gurimon costs 0");

    let hero_egg = r.place_on_field(0, "BLUE-HERO-EGG", Some(0));
    let act2 = encode_digivolve(0, hero_egg.index as u16);
    assert_eq!(build_action_mask(&r.game, 0)[act2 as usize], 1.0, "can digivolve onto blue Lv.2 Hero");
    r.game.decode_action(act2, 0);
    assert_eq!(r.memory(), 5, "alt digivolve onto Lv.2 Hero costs 0");
}

#[test]
fn bt21_010_warp_digivolves_into_siriusmon_with_2_or_fewer_security() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-010")
        .expect("BT21-010 registered")
        .add_card(make_siriusmon("SIRIUS"))
        .add_card(make_plain_lv4("FILLER"))
        .hand(0, &["SIRIUS"])
        .security(0, &["FILLER", "FILLER"])
        .deck(0, &["FILLER", "FILLER"])
        .memory(6)
        .start();

    let gamma = r.place_on_field(0, "BT21-010", Some(0));
    let act = encode_digivolve(0, gamma.index as u16);
    assert_eq!(build_action_mask(&r.game, 0)[act as usize], 1.0, "warp legal at <=2 security");
    r.game.decode_action(act, 0);
    assert_eq!(r.memory(), 2, "warp digivolve costs 4");
    assert_eq!(
        r.game.players[0].battle_area[gamma.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "SIRIUS"
    );
}

#[test]
fn bt21_010_warp_requires_3_distinct_hero_tamers_when_security_above_2() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-010")
        .expect("BT21-010 registered")
        .add_card(make_siriusmon("SIRIUS"))
        .add_card(make_hero_tamer("T1", "Hiro"))
        .add_card(make_hero_tamer("T2", "Taiki"))
        .add_card(make_hero_tamer("T3", "Davis"))
        .add_card(make_plain_lv4("FILLER"))
        .hand(0, &["SIRIUS"])
        .security(0, &["FILLER", "FILLER", "FILLER"])
        .deck(0, &["FILLER", "FILLER"])
        .memory(6)
        .start();

    let gamma = r.place_on_field(0, "BT21-010", Some(0));
    let act = encode_digivolve(0, gamma.index as u16);

    // 3 Hero Tamers but only 2 distinct names -> illegal.
    r.place_on_field(0, "T1", Some(0));
    r.place_on_field(0, "T1", Some(0));
    r.place_on_field(0, "T2", Some(0));
    assert_eq!(
        build_action_mask(&r.game, 0)[act as usize],
        0.0,
        "duplicate Hero Tamer names do not satisfy 3 different names"
    );

    // Adding a 3rd distinct Hero Tamer unlocks the warp.
    r.place_on_field(0, "T3", Some(0));
    assert_eq!(
        build_action_mask(&r.game, 0)[act as usize],
        1.0,
        "3 distinct Hero Tamers unlock Siriusmon warp"
    );
}

#[test]
fn bt21_010_inherited_grants_2000_dp_on_your_turn_only() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-010")
        .expect("BT21-010 registered")
        .add_card(make_plain_lv4("HOST"))
        .deck(0, &["HOST", "HOST"])
        .deck(1, &["HOST", "HOST"])
        .memory(5)
        .start();

    let host = r.place_stack(0, &["BT21-010", "HOST"]);
    assert_eq!(r.effective_dp(host), Some(7000), "+2000 DP on your turn");

    r.end_turn();
    assert_eq!(r.effective_dp(host), Some(5000), "no bonus on opponent's turn");
}
