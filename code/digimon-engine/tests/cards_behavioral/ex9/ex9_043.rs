//! EX9-043 MetalTyrannomon — behavioral tests.
//!
//! Printed:
//!   [Digivolve] Lv.4 w/[Tyrannomon] in name or w/[DM] trait: Cost 3
//!   When this card would be played, by trashing 1 [Cyborg] or [Ver.5] trait
//!     card from your hand, reduce the play cost by 2.
//!   [On Play] [When Digivolving] By placing 1 Digimon card from your trash
//!     face down as this Digimon's bottom digivolution card, to 1 of your
//!     opponent's Digimon, <De-Digivolve 1> for each of this Digimon's
//!     face-down digivolution cards. Then, delete 1 of your opponent's 3000 DP
//!     or lower Digimon.
//!   Inherited: <Piercing>

use digimon_engine::action::space::{encode_digivolve, PASS, PLAY_HAND_START};
use digimon_engine::build_action_mask;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

fn mon(
    id: &str,
    name: &str,
    level: u8,
    color: CardColor,
    cost: u16,
    dp: i32,
    traits: &[&str],
) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.play_cost = cost;
    c.dp = Some(dp);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn ex9_043_alt_digivolve_and_cost_reduction() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX9-043")
        .expect("EX9-043 loads")
        .add_card(mon("TYR-4", "Tyrannomon", 4, CardColor::Red, 5, 5000, &[]))
        .add_card(mon("VER5-CARD", "Ver5Card", 4, CardColor::Black, 4, 4000, &["Ver.5"]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["EX9-043", "VER5-CARD"])
        .memory(6)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let base = r.place_on_field(0, "TYR-4", Some(0));
    let digi_act = encode_digivolve(0, base.index as u16);
    assert!(
        build_action_mask(&r.game, 0)[digi_act as usize] > 0.5,
        "EX9-043 must allow alt-digivolve over Lv.4 [Tyrannomon]"
    );

    r.game.decode_action(PLAY_HAND_START, 0);
    let gate = r.pending_selection_view().expect("cost reduction gate prompt");
    let accept_act = *gate.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, accept_act).unwrap();
    let sel = r.pending_selection_view().expect("cost reduction discard prompt");
    let discard_act = *sel.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, discard_act).unwrap();
    if let Some(op_sel) = r.pending_selection_view() {
        assert!(op_sel.is_optional);
        r.execute_action(0, PASS).unwrap();
    }
    assert_eq!(r.memory(), 1, "play cost 7 - 2 = 5 (6 - 5 = 1)");
}

#[test]
fn ex9_043_on_play_dedigivolve_then_delete_3k_and_inherited_piercing() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX9-043")
        .expect("EX9-043 loads")
        .add_card(mon("TRASH-MON", "TrashMon", 3, CardColor::Green, 3, 2000, &[]))
        .add_card(mon("OPP-3", "Opp3", 3, CardColor::Blue, 3, 2000, &[]))
        .add_card(mon("OPP-4", "Opp4", 4, CardColor::Blue, 5, 5000, &[]))
        .add_card(mon("HOST-6", "Host6", 6, CardColor::Green, 12, 12000, &[]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let mt = r.place_on_field(0, "EX9-043", Some(0));
    r.inject_trash(0, "TRASH-MON");
    let _opp_stack = r.place_stack(1, &["OPP-3", "OPP-4"]);

    // Fire [On Play]: place 1 face-down -> <De-Digivolve 1> strips OPP-4 leaving OPP-3 (2000 DP),
    // then "Then, delete 1 of your opponent's 3000 DP or lower Digimon" deletes OPP-3!
    r.fire_on_play(0, mt.index as usize);
    let trash_sel = r.pending_selection_view().expect("trash pick");
    let pick_trash = *trash_sel.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick_trash).unwrap();

    let dedigi_sel = r.pending_selection_view().expect("de-digivolve target prompt");
    let pick_dedigi = *dedigi_sel.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick_dedigi).unwrap();

    let del_sel = r.pending_selection_view().expect("delete 3000 DP or lower target prompt");
    let pick_del = *del_sel.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick_del).unwrap();

    assert_eq!(
        r.battle_area_size(1),
        0,
        "opponent stack de-digivolved to 2000 DP then deleted by 3000 DP or lower clause"
    );

    let host = r.place_stack(0, &["EX9-043", "HOST-6"]);
    assert!(
        r.game.has_keyword(host, Keyword::Piercing),
        "EX9-043 must grant inherited <Piercing>"
    );
}
