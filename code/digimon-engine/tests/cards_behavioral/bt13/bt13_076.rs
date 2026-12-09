//! BT13-076 KingEtemon — behavioral tests.
//!
//! [Digivolve] 4 from Lv.5 w/[Etemon] or [Sukamon] in name.
//! [All Turns][Once Per Turn] When another Digimon with [Etemon] or [Sukamon]
//!   in its name is deleted, 1 of your opponent's Digimon gets -3000 DP and
//!   gains <Security Attack -1> until the end of your opponent's turn.
//! [Opponent's Turn] All of your Digimon with [Etemon] or [Sukamon] in their
//!   names gain <Blocker> and can't be returned to hands or decks.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword, ModifierType};

const ID: &str = "BT13-076";

fn mon(id: &str, name: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![CardColor::Black];
    c.dp = Some(dp);
    c.play_cost = level as u16;
    c
}

#[test]
fn bt13_076_on_other_etemon_or_sukamon_deletion_debuffs_dp_and_sa_opt() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT13-076 loads")
        .add_card(mon("SUKA", "Sukamon", 4, 4000))
        .add_card(mon("OTHER", "Agumon", 3, 2000))
        .add_card(mon("OPP", "Greymon", 4, 8000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let _king = r.place_on_field(0, ID, Some(0));
    let other = r.place_on_field(0, "OTHER", Some(0));
    let suka1 = r.place_on_field(0, "SUKA", Some(0));
    let suka2 = r.place_on_field(0, "SUKA", Some(0));
    let opp = r.place_on_field(1, "OPP", Some(0));

    // Deleting a non-Etemon/non-Sukamon Digimon must NOT trigger.
    r.game.delete_permanent_with_effects(other);
    assert!(r.pending_selection_view().is_none());
    assert_eq!(r.effective_dp(opp), Some(8000));

    // Deleting Sukamon triggers -3000 DP and Security A. -1 until end of opponent's turn.
    r.game.delete_permanent_with_effects(suka1);
    while let Some(v) = r.pending_selection_view() {
        r.execute_action(v.selecting_player, v.valid_action_ids[0]).unwrap();
    }
    assert_eq!(r.effective_dp(opp), Some(5000));
    assert_eq!(r.game.modifiers.sum(opp, ModifierType::SecurityAttackChange), -1);

    // OPT: second Sukamon deletion on same turn does NOT trigger again.
    let _ = suka2;
    let suka2_live = r.perm_handle(0, 1);
    r.game.delete_permanent_with_effects(suka2_live);
    assert!(r.pending_selection_view().is_none(), "OPT limits to once per turn");
    assert_eq!(r.effective_dp(opp), Some(5000));
}

#[test]
fn bt13_076_opponents_turn_aura_grants_blocker_and_return_immunity_to_etemon_and_sukamon() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("SUKA", "Sukamon", 4, 4000))
        .add_card(mon("OTHER", "Agumon", 3, 2000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .start();
    r.skip_mulligan();

    let king = r.place_on_field(0, ID, Some(0));
    let suka = r.place_on_field(0, "SUKA", Some(0));
    let other = r.place_on_field(0, "OTHER", Some(0));

    // Own turn: aura is inactive.
    r.set_first_player(0);
    r.game.tick_declarative_effects();
    assert!(!r.game.has_keyword(king, Keyword::Blocker));
    assert!(!r.game.has_keyword(suka, Keyword::Blocker));
    assert!(!r.game.modifiers.has(suka, ModifierType::CannotBeReturnedToHand));
    assert!(!r.game.modifiers.has(suka, ModifierType::CannotBeReturnedToDeck));

    // Opponent's turn: aura applies to KingEtemon itself and Sukamon, NOT Agumon.
    r.set_first_player(1);
    r.game.tick_declarative_effects();
    for h in [king, suka] {
        assert!(r.game.has_keyword(h, Keyword::Blocker));
        assert!(r.game.modifiers.has(h, ModifierType::CannotBeReturnedToHand));
        assert!(r.game.modifiers.has(h, ModifierType::CannotBeReturnedToDeck));
    }
    assert!(!r.game.has_keyword(other, Keyword::Blocker));
    assert!(!r.game.modifiers.has(other, ModifierType::CannotBeReturnedToHand));
    assert!(!r.game.modifiers.has(other, ModifierType::CannotBeReturnedToDeck));
}
