//! BT21-077 Regulusmon — Digimon, Lv.5, Purple/Red, Cost 7, DP 7000.
//! Traits: Evil Dragon.
//!
//! [Digivolve] Lv.4 w/[Gammamon] in text: Cost 3
//! [On Play] [When Digivolving] By trashing 1 card with [Gammamon] in its text
//! from your hand, give 1 of your opponent's Digimon <Collision> and
//! "[Start of Your Main Phase] This Digimon attacks." until their turn ends.
//! [On Deletion] You may play 1 [Canoweissmon] or 1 level 4 or lower Digimon
//! card with [Gammamon] in its text from your trash without paying the cost.
//! Inherited: [On Deletion] You may play 1 level 4 or lower Digimon card with
//! [Gammamon] in its text from your trash without paying the cost.

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, Keyword};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::SelectionKind;

fn make_gammamon_card(id: &str, name: &str, level: u8, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(5000);
    c.effect_text = "Has [Gammamon] in its text.".to_string();
    c
}

fn make_plain_digimon(id: &str, name: &str, level: u8) -> CardData {
    let mut c = make_test_card(id, name);
    c.colors = vec![CardColor::Blue];
    c.level = Some(level);
    c.dp = Some(6000);
    c
}

#[test]
fn bt21_077_alt_digivolves_onto_any_color_lv4_gammamon_text_for_cost_3() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-077")
        .expect("BT21-077 registered")
        .add_card(make_gammamon_card("BLUE-LV4", "KausTest", 4, CardColor::Blue))
        .add_card(make_plain_digimon("FILLER", "Filler", 4))
        .hand(0, &["BT21-077"])
        .deck(0, &["FILLER", "FILLER"])
        .memory(5)
        .start();

    let base = r.place_on_field(0, "BLUE-LV4", Some(0));
    let act = encode_digivolve(0, base.index as u16);
    assert_eq!(build_action_mask(&r.game, 0)[act as usize], 1.0);
    r.game.decode_action(act, 0);
    assert_eq!(r.memory(), 2, "alt digivolve costs 3");
}

#[test]
fn bt21_077_on_play_trashes_gammamon_text_card_grants_collision_and_forced_attack_until_opp_turn_end() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-077")
        .expect("BT21-077 registered")
        .add_card(make_gammamon_card("GAMMA-HAND", "Gammamon", 3, CardColor::Red))
        .add_card(make_plain_digimon("OPP-DIGI", "OppDigi", 4))
        .hand(0, &["BT21-077", "GAMMA-HAND"])
        .security(0, &["OPP-DIGI", "OPP-DIGI"])
        .deck(0, &["OPP-DIGI", "OPP-DIGI"])
        .deck(1, &["OPP-DIGI", "OPP-DIGI"])
        .memory(10)
        .start();

    let opp = r.place_on_field(1, "OPP-DIGI", Some(0));

    r.play(0, 0).expect("play BT21-077");
    r.assert_prompt(SelectionKind::Hand, true, 0);
    r.choose_prompt_card("GAMMA-HAND", None).unwrap();

    r.assert_prompt(SelectionKind::OppField, false, 0);
    r.choose_prompt_card("OPP-DIGI", None).unwrap();
    let _ = r.auto_resolve();

    assert_eq!(r.trash_size(0), 1, "trashed GAMMA-HAND as cost");
    assert!(
        r.game.has_keyword(opp, Keyword::Collision),
        "opponent Digimon gained <Collision>"
    );

    // Advance to opponent's turn -> [Start of Your Main Phase] forces opp to attack,
    // and <Collision> is still active during opponent's turn.
    r.end_turn();
    assert!(
        r.game.has_keyword(opp, Keyword::Collision),
        "<Collision> persists through opponent's turn (until their turn ends)"
    );
    assert!(
        r.pending_selection().is_some(),
        "[Start of Your Main Phase] forced-attack prompt installed for opponent"
    );
}

#[test]
fn bt21_077_on_deletion_plays_canoweissmon_or_lv4_gammamon_text_from_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-077")
        .expect("BT21-077 registered")
        .add_card(make_plain_digimon("CANOWEISS", "Canoweissmon", 5))
        .add_card(make_gammamon_card("GAMMA-LV4", "BetelTest", 4, CardColor::Red))
        .add_card(make_gammamon_card("GAMMA-LV5", "RegulusOther", 5, CardColor::Purple))
        .memory(5)
        .start();

    r.inject_trash(0, "CANOWEISS");
    r.inject_trash(0, "GAMMA-LV4");
    r.inject_trash(0, "GAMMA-LV5");

    let reg = r.place_on_field(0, "BT21-077", Some(0));
    r.game
        .delete_permanent_with_cause(reg, ReplacementCause::OpponentEffect);

    r.assert_prompt(SelectionKind::Trash, true, 0);
    let offered: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert!(offered.contains(&"CANOWEISS".to_string()));
    assert!(offered.contains(&"GAMMA-LV4".to_string()));
    assert!(!offered.contains(&"GAMMA-LV5".to_string()), "Lv.5 non-Canoweissmon excluded");

    r.choose_prompt_card("CANOWEISS", None).unwrap();
    let _ = r.auto_resolve();
    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "CANOWEISS"
    );
}

#[test]
fn bt21_077_inherited_on_deletion_plays_only_lv4_or_lower_gammamon_text_not_canoweissmon() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-077")
        .expect("BT21-077 registered")
        .add_card(make_plain_digimon("LV6-HOST", "Arcturusmon", 6))
        .add_card(make_plain_digimon("CANOWEISS", "Canoweissmon", 5))
        .add_card(make_gammamon_card("GAMMA-LV4", "BetelTest", 4, CardColor::Red))
        .memory(5)
        .start();

    r.inject_trash(0, "CANOWEISS");
    r.inject_trash(0, "GAMMA-LV4");

    let stack = r.place_stack(0, &["BT21-077", "LV6-HOST"]);
    r.game
        .delete_permanent_with_cause(stack, ReplacementCause::OpponentEffect);

    r.assert_prompt(SelectionKind::Trash, true, 0);
    let offered: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(
        offered,
        vec!["GAMMA-LV4".to_string()],
        "inherited On Deletion excludes Lv.5 Canoweissmon and offers only Lv.4- Gammamon-text Digimon"
    );

    r.choose_prompt_card("GAMMA-LV4", None).unwrap();
    let _ = r.auto_resolve();
    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "GAMMA-LV4"
    );
}
