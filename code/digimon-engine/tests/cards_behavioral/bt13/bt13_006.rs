//! BT13-006 Kapurimon — behavioral tests.
//!
//! Inherited: [On Deletion] By trashing 1 card in your hand, delete 1 of your
//! opponent's level 3 Digimon.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT13-006";

fn mon(id: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![CardColor::Purple];
    c.dp = Some(dp);
    c.play_cost = level as u16;
    c
}

#[test]
fn bt13_006_inherited_trashes_1_hand_to_delete_opp_lv3_and_skips_lv4() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT13-006 loads")
        .add_card(mon("HOST", 3, 2000))
        .add_card(mon("OPP-LV3", 3, 2000))
        .add_card(mon("OPP-LV4", 4, 5000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["FILLER"])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let host = r.place_stack(0, &[ID, "HOST"]);
    r.place_on_field(1, "OPP-LV3", Some(0));
    r.place_on_field(1, "OPP-LV4", Some(0));

    r.game.delete_permanent_with_effects(host);
    // Accept optional trigger / select hand card to trash, then select Lv.3 target.
    while let Some(v) = r.pending_selection_view() {
        let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
        r.execute_action(v.selecting_player, pick).unwrap();
    }

    assert_eq!(r.hand_size(0), 0, "1 hand card trashed as cost");
    assert_eq!(r.battle_area_size(1), 1, "only Lv.3 deleted; Lv.4 survives");
    assert_eq!(
        r.game.players[1].battle_area[0].top_card().card_id(&r.game.card_data),
        "OPP-LV4"
    );
}

#[test]
fn bt13_006_inherited_decline_and_empty_hand_and_no_lv3_target() {
    // 1. Declining does not trash hand or delete opponent's Lv.3.
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("HOST", 3, 2000))
        .add_card(mon("OPP-LV3", 3, 2000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["FILLER"])
        .start();
    r.skip_mulligan();
    let host = r.place_stack(0, &[ID, "HOST"]);
    r.place_on_field(1, "OPP-LV3", Some(0));
    r.game.delete_permanent_with_effects(host);
    r.execute_action(0, PASS).unwrap();
    assert!(r.pending_selection_view().is_none());
    assert_eq!(r.hand_size(0), 1);
    assert_eq!(r.battle_area_size(1), 1);

    // 2. Empty hand suppresses activation completely.
    let mut r2 = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("HOST", 3, 2000))
        .add_card(mon("OPP-LV3", 3, 2000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .start();
    r2.skip_mulligan();
    let host2 = r2.place_stack(0, &[ID, "HOST"]);
    r2.place_on_field(1, "OPP-LV3", Some(0));
    r2.game.delete_permanent_with_effects(host2);
    assert!(r2.pending_selection_view().is_none(), "no prompt with empty hand");
    assert_eq!(r2.battle_area_size(1), 1);

    // 3. Official Q&A: cost is still payable when opponent has no Lv.3 Digimon.
    let mut r3 = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("HOST", 3, 2000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["FILLER"])
        .start();
    r3.skip_mulligan();
    let host3 = r3.place_stack(0, &[ID, "HOST"]);
    r3.game.delete_permanent_with_effects(host3);
    assert!(r3.pending_selection_view().is_some(), "Q&A: can still pay hand trash");
    while let Some(v) = r3.pending_selection_view() {
        let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
        r3.execute_action(v.selecting_player, pick).unwrap();
    }
    assert_eq!(r3.hand_size(0), 0);
}
