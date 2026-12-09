//! BT21-038 Deramon — Digimon, Lv.5, Blue, Cost 6, DP 7000.
//! Traits: Avian, WG.
//!
//! [Digivolve] Lv.4 w/[WG] trait: Cost 3
//! <Evade>
//! [On Play] [When Digivolving] 1 of your Digimon with the [WG] trait may
//! unsuspend.
//! Inherited: [Your Turn] This Digimon's attack target can't change.

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, Keyword, ModifierType};
use digimon_engine::selection::SelectionKind;

fn make_wg_digimon(id: &str, level: u8, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.colors = vec![color];
    c.level = Some(level);
    c.traits = vec!["WG".to_string()];
    c
}

fn make_plain(id: &str, level: u8) -> CardData {
    let mut c = make_test_card(id, id);
    c.level = Some(level);
    c
}

#[test]
fn bt21_038_alt_digivolves_has_evade_and_unsuspends_wg_digimon() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-038")
        .expect("BT21-038 registered")
        .add_card(make_wg_digimon("WG-LV4", 4, CardColor::Green))
        .add_card(make_wg_digimon("WG-ALLY", 3, CardColor::Blue))
        .add_card(make_plain("NON-WG", 3))
        .hand(0, &["BT21-038"])
        .deck(0, &["NON-WG", "NON-WG"])
        .memory(5)
        .start();

    let base = r.place_on_field(0, "WG-LV4", Some(0));
    let wg_ally = r.place_on_field(0, "WG-ALLY", Some(0));
    let non_wg = r.place_on_field(0, "NON-WG", Some(0));
    r.game.players[0].battle_area[wg_ally.index as usize].is_suspended = true;
    r.game.players[0].battle_area[non_wg.index as usize].is_suspended = true;

    let act = encode_digivolve(0, base.index as u16);
    assert_eq!(build_action_mask(&r.game, 0)[act as usize], 1.0);
    r.game.decode_action(act, 0);

    r.assert_prompt(SelectionKind::OwnField, true, 0);
    let offered: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert!(offered.contains(&"WG-ALLY".to_string()));
    assert!(!offered.contains(&"NON-WG".to_string()));

    r.choose_prompt_card("WG-ALLY", None).unwrap();
    let _ = r.auto_resolve();

    assert_eq!(r.memory(), 2, "alt digivolve costs 3");
    assert!(r.game.has_keyword(base, Keyword::Evade));
    assert!(!r.game.players[0].battle_area[wg_ally.index as usize].is_suspended);
}

#[test]
fn bt21_038_inherited_grants_cannot_switch_attack_target_on_your_turn_only() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-038")
        .expect("BT21-038 registered")
        .add_card(make_plain("LV6-HOST", 6))
        .deck(0, &["LV6-HOST", "LV6-HOST"])
        .deck(1, &["LV6-HOST", "LV6-HOST"])
        .memory(5)
        .start();

    r.set_first_player(0);
    let host = r.place_stack(0, &["BT21-038", "LV6-HOST"]);
    r.game.tick_declarative_effects();
    assert!(
        r.game
            .modifiers
            .has(host, ModifierType::CannotSwitchAttackTarget),
        "CannotSwitchAttackTarget active on your turn"
    );

    r.end_turn();
    r.game.tick_declarative_effects();
    assert!(
        !r.game
            .modifiers
            .has(host, ModifierType::CannotSwitchAttackTarget),
        "CannotSwitchAttackTarget inactive on opponent's turn"
    );
}
