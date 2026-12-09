//! BT21-048 Mushroomon — Digimon, Lv.3, Green, Cost 3, DP 1000.
//! Traits: Vegetation, WG.
//!
//! [Digivolve] Lv.2 w/[WG] trait: Cost 0
//! [On Play] You may suspend 1 Digimon.
//! Inherited: <Piercing>

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_egg, DebugRunner};
use digimon_engine::enums::{CardColor, Keyword};
use digimon_engine::selection::SelectionKind;

fn make_blue_wg_egg(id: &str) -> CardData {
    let mut c = make_test_egg(id, id);
    c.colors = vec![CardColor::Blue];
    c.traits = vec!["WG".to_string()];
    c
}

fn make_plain(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.level = Some(4);
    c
}

#[test]
fn bt21_048_alt_digivolves_onto_any_color_lv2_wg_for_cost_0() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-048")
        .expect("BT21-048 registered")
        .add_card(make_blue_wg_egg("BLUE-WG-EGG"))
        .add_card(make_plain("FILLER"))
        .hand(0, &["BT21-048"])
        .deck(0, &["FILLER", "FILLER"])
        .memory(3)
        .start();

    let egg = r.place_on_field(0, "BLUE-WG-EGG", Some(0));
    let act = encode_digivolve(0, egg.index as u16);
    assert_eq!(build_action_mask(&r.game, 0)[act as usize], 1.0);
    r.game.decode_action(act, 0);
    assert_eq!(r.memory(), 3, "alt digivolve onto blue Lv.2 [WG] costs 0");
}

#[test]
fn bt21_048_on_play_may_suspend_own_or_opponent_digimon_or_decline() {
    // Positive: can suspend opponent Digimon (and own Digimon are also eligible).
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-048")
        .expect("BT21-048 registered")
        .add_card(make_plain("OPP-DIGI"))
        .hand(0, &["BT21-048"])
        .memory(5)
        .start();

    let opp = r.place_on_field(1, "OPP-DIGI", Some(0));
    r.play(0, 0).expect("play BT21-048");
    r.assert_prompt(SelectionKind::AnyField, true, 0);
    let offered: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert!(offered.contains(&"BT21-048".to_string()), "own Digimon selectable");
    assert!(offered.contains(&"OPP-DIGI".to_string()), "opponent Digimon selectable");

    r.choose_prompt_card("OPP-DIGI", None).unwrap();
    let _ = r.auto_resolve();
    assert!(r.game.players[1].battle_area[opp.index as usize].is_suspended);

    // Decline path: neither Digimon suspended.
    let mut r2 = DebugRunner::builder()
        .dsl_card("BT21-048")
        .expect("BT21-048 registered")
        .add_card(make_plain("OPP-DIGI"))
        .hand(0, &["BT21-048"])
        .memory(5)
        .start();

    let opp2 = r2.place_on_field(1, "OPP-DIGI", Some(0));
    r2.play(0, 0).expect("play BT21-048");
    r2.decline_prompt().unwrap();
    let _ = r2.auto_resolve();
    assert!(!r2.game.players[1].battle_area[opp2.index as usize].is_suspended);
}

#[test]
fn bt21_048_inherited_grants_piercing() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-048")
        .expect("BT21-048 registered")
        .add_card(make_plain("HOST"))
        .memory(5)
        .start();

    let host = r.place_stack(0, &["BT21-048", "HOST"]);
    assert!(r.game.has_keyword(host, Keyword::Piercing));
}
