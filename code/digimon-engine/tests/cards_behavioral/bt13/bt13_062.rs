//! BT13-062 Chuumon — behavioral tests.
//!
//! [On Play] By trashing 1 card with [Sukamon] or [Etemon] in its name in your
//!   hand, return 1 card with [Sukamon] in its name from your trash to the hand.
//! Inherited: [On Deletion] If this Digimon had [Sukamon] or [Etemon] in its
//!   name, you may play 1 [Chuumon] from your trash suspended without paying
//!   the cost.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT13-062";

fn mon(id: &str, name: &str, level: u8) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![CardColor::Black];
    c.dp = Some(i32::from(level) * 1000);
    c.play_cost = level as u16;
    c
}

#[test]
fn bt13_062_on_play_trashes_etemon_or_sukamon_to_recover_sukamon_from_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT13-062 loads")
        .add_card(mon("ETEMON", "Etemon", 5))
        .add_card(mon("SUKA", "Sukamon", 4))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["ETEMON"])
        .start();
    r.skip_mulligan();
    r.inject_trash(0, "SUKA");

    let chuu = r.place_on_field(0, ID, Some(0));
    r.fire_on_play(0, chuu.index as usize);
    while let Some(v) = r.pending_selection_view() {
        let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
        r.execute_action(v.selecting_player, pick).unwrap();
    }

    assert_eq!(r.hand_size(0), 1);
    assert_eq!(
        r.game.players[0].hand[0].card_id(&r.game.card_data),
        "SUKA",
        "recovered Sukamon from trash"
    );
    assert!(r.game.players[0]
        .trash
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "ETEMON"));
}

#[test]
fn bt13_062_inherited_on_deletion_plays_chuumon_suspended_only_under_sukamon_or_etemon() {
    // 1. Under Sukamon -> plays BT13-062 (Chuumon) from trash suspended free.
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("SUKA", "Sukamon", 4))
        .add_card(mon("OTHER", "Agumon", 3))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();

    let host = r.place_stack(0, &[ID, "SUKA"]);
    r.game.delete_permanent_with_effects(host);
    while let Some(v) = r.pending_selection_view() {
        let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
        r.execute_action(v.selecting_player, pick).unwrap();
    }
    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(
        r.game.players[0].battle_area[0].top_card().card_id(&r.game.card_data),
        ID
    );
    assert!(
        r.game.players[0].battle_area[0].is_suspended,
        "Chuumon must enter suspended"
    );
    assert_eq!(r.memory(), 3, "played free");

    // 2. Under non-Sukamon/non-Etemon -> does NOT trigger.
    let mut r2 = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("OTHER", "Agumon", 3))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .start();
    r2.skip_mulligan();
    let host2 = r2.place_stack(0, &[ID, "OTHER"]);
    r2.game.delete_permanent_with_effects(host2);
    assert!(r2.pending_selection_view().is_none(), "only triggers under Sukamon/Etemon");
    assert_eq!(r2.battle_area_size(0), 0);
}
