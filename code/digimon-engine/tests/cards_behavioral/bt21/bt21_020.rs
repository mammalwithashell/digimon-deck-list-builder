//! BT21-020 Aldamon — Digimon, Lv.5, Red, Cost 8, DP 8000.
//! Form: Hybrid. Traits: Wizard. Attribute: Variable.
//!
//! When any of your Digimon with [Agunimon] or [BurningGreymon] in their
//! digivolution cards would digivolve into this card in the hand, reduce the
//! digivolution cost by 1.
//! <Security A. +1>
//! [On Deletion] You may play 1 red Tamer card with inherited effects from
//! your hand or trash without paying the cost.
//! Inherited: [On Deletion] You may play 1 red Tamer card with inherited
//! effects from your hand or trash without paying the cost.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};
use digimon_engine::replacement::ReplacementCause;

fn make_red_lv4(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.colors = vec![CardColor::Red];
    c.level = Some(4);
    c.dp = Some(5000);
    c
}

fn make_red_lv6(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.colors = vec![CardColor::Red];
    c.level = Some(6);
    c.dp = Some(11000);
    c
}

fn make_red_ess_tamer(id: &str) -> CardData {
    let mut c = make_test_card(id, "Takuya");
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Red];
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c.inherited_text = "[Your Turn] +2000 DP.".to_string();
    c
}

fn make_red_plain_tamer(id: &str) -> CardData {
    let mut c = make_test_card(id, "Plain");
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Red];
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c
}

#[test]
fn bt21_020_reduces_digivolve_cost_by_1_with_agunimon_or_burninggreymon_in_sources() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-020")
        .expect("BT21-020 registered")
        .add_card(make_red_lv4("AGUNI", "Agunimon"))
        .add_card(make_red_lv4("BURNING", "BurningGreymon"))
        .add_card(make_red_lv4("OTHER", "OtherLv4"))
        .hand(0, &["BT21-020", "BT21-020"])
        .deck(0, &["OTHER", "OTHER", "OTHER"])
        .memory(10)
        .start();

    let with_source = r.place_stack(0, &["AGUNI", "BURNING"]);
    let without_source = r.place_stack(0, &["OTHER", "OTHER"]);

    // With Agunimon in digivolution cards: cost 4 - 1 = 3.
    r.game.decode_action(encode_digivolve(0, with_source.index as u16), 0);
    let _ = r.auto_resolve();
    assert_eq!(r.memory(), 7, "reduced cost 4 -> 3");
    assert!(
        r.game.has_keyword(with_source, Keyword::SecurityAttackPlus(1)),
        "Aldamon has <Security A. +1>"
    );

    // Without Agunimon/BurningGreymon in sources: full cost 4.
    r.game.decode_action(encode_digivolve(0, without_source.index as u16), 0);
    let _ = r.auto_resolve();
    assert_eq!(r.memory(), 3, "full cost 4 without matching source");
}

#[test]
fn bt21_020_on_deletion_plays_red_ess_tamer_from_hand_or_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-020")
        .expect("BT21-020 registered")
        .add_card(make_red_ess_tamer("TAKUYA-HAND"))
        .add_card(make_red_ess_tamer("TAKUYA-TRASH"))
        .add_card(make_red_plain_tamer("PLAIN-RED"))
        .hand(0, &["TAKUYA-HAND", "PLAIN-RED"])
        .memory(5)
        .start();

    r.inject_trash(0, "TAKUYA-TRASH");
    let aldamon = r.place_on_field(0, "BT21-020", Some(0));

    r.game.delete_permanent_with_cause(aldamon, ReplacementCause::OpponentEffect);
    assert!(r.pending_selection().is_some(), "On Deletion offers hand/trash red ESS Tamer");

    let offered: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert!(offered.contains(&"TAKUYA-HAND".to_string()));
    assert!(offered.contains(&"TAKUYA-TRASH".to_string()));
    assert!(!offered.contains(&"PLAIN-RED".to_string()));

    r.choose_prompt_card("TAKUYA-TRASH", None).unwrap();
    let _ = r.auto_resolve();
    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "TAKUYA-TRASH"
    );
}

#[test]
fn bt21_020_inherited_on_deletion_plays_red_ess_tamer_from_hand_or_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-020")
        .expect("BT21-020 registered")
        .add_card(make_red_lv6("EMPEROR"))
        .add_card(make_red_ess_tamer("TAKUYA-HAND"))
        .hand(0, &["TAKUYA-HAND"])
        .memory(5)
        .start();

    let stack = r.place_stack(0, &["BT21-020", "EMPEROR"]);
    r.game.delete_permanent_with_cause(stack, ReplacementCause::OpponentEffect);
    assert!(r.pending_selection().is_some(), "Inherited On Deletion fires");

    r.choose_prompt_card("TAKUYA-HAND", None).unwrap();
    let _ = r.auto_resolve();
    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "TAKUYA-HAND"
    );
}
