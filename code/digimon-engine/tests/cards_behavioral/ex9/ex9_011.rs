//! EX9-011 MetalGreymon — behavioral tests.
//!
//! Printed:
//!   [Digivolve] Lv.4 w/[Greymon] in name or w/[DM] trait: Cost 3
//!   When this card would be played, by trashing 1 [Cyborg] or [Ver.1] trait
//!     card from your hand, reduce the play cost by 2.
//!   [On Play] [When Digivolving] By placing 1 Digimon card from your trash
//!     face down as this Digimon's bottom digivolution card, delete up to
//!     5000 DP total worth of your opponent's Digimon. For each of this
//!     Digimon's face-down digivolution cards, add 2000 to this effect's DP
//!     maximum.
//!   Inherited: <Security A. +1>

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
fn ex9_011_alt_digivolve_and_cost_reduction_from_hand() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX9-011")
        .expect("EX9-011 loads")
        .add_card(mon("GREY-4", "Greymon", 4, CardColor::Blue, 5, 5000, &[]))
        .add_card(mon("CYBORG-CARD", "CyborgCard", 4, CardColor::Black, 4, 4000, &["Cyborg"]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["EX9-011", "CYBORG-CARD"])
        .memory(6)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    // Alt digivolve over Blue Lv.4 [Greymon] for cost 3.
    let base = r.place_on_field(0, "GREY-4", Some(0));
    let digi_act = encode_digivolve(0, base.index as u16);
    assert!(
        build_action_mask(&r.game, 0)[digi_act as usize] > 0.5,
        "EX9-011 must allow alt-digivolve over Lv.4 [Greymon]"
    );

    // Playing EX9-011 from hand offers play-cost reduction by trashing [Cyborg] card (7 -> 5).
    let play_act = PLAY_HAND_START;
    assert!(build_action_mask(&r.game, 0)[play_act as usize] > 0.5);
    r.game.decode_action(play_act, 0);

    let gate = r
        .pending_selection_view()
        .expect("cost reduction must offer optional accept/decline gate");
    let accept_act = *gate
        .valid_action_ids
        .iter()
        .find(|&&a| a != PASS)
        .expect("accept cost reduction");
    r.execute_action(0, accept_act).unwrap();

    let sel = r
        .pending_selection_view()
        .expect("cost reduction must prompt to trash 1 [Cyborg] or [Ver.1] card");
    let discard_act = *sel
        .valid_action_ids
        .iter()
        .find(|&&a| a != PASS)
        .expect("Cyborg card must be selectable to discard");
    r.execute_action(0, discard_act).unwrap();

    // After trashing CYBORG-CARD to trash, [On Play] prompts to place 1 Digimon from trash face-down.
    // Decline it so play completes cleanly.
    if let Some(op_sel) = r.pending_selection_view() {
        assert!(op_sel.is_optional);
        r.execute_action(0, PASS).unwrap();
    }

    assert_eq!(r.memory(), 1, "play cost 7 reduced by 2 = 5 (6 - 5 = 1)");
    assert_eq!(r.trash_size(0), 1, "trashed [Cyborg] card stays in trash");
}

#[test]
fn ex9_011_on_play_face_down_placement_scales_dp_budget_and_inherited_sa_plus_1() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX9-011")
        .expect("EX9-011 loads")
        .add_card(mon("TRASH-MON", "TrashMon", 3, CardColor::Red, 3, 2000, &[]))
        .add_card(mon("OPP-4K", "Opp4K", 4, CardColor::Blue, 4, 4000, &[]))
        .add_card(mon("OPP-3K", "Opp3K", 3, CardColor::Blue, 3, 3000, &[]))
        .add_card(mon("HOST-6", "Host6", 6, CardColor::Red, 12, 12000, &[]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let mg = r.place_on_field(0, "EX9-011", Some(0));
    r.inject_trash(0, "TRASH-MON");
    r.place_on_field(1, "OPP-4K", Some(0));
    r.place_on_field(1, "OPP-3K", Some(0));

    // Fire [On Play]: placing 1 Digimon face down gives 1 face-down source -> 5000 + 2000 = 7000 DP budget.
    // Both 4000 DP and 3000 DP (sum = 7000) can be deleted together!
    r.fire_on_play(0, mg.index as usize);
    let trash_sel = r
        .pending_selection_view()
        .expect("must prompt to place 1 Digimon from trash face down");
    let pick_trash = *trash_sel
        .valid_action_ids
        .iter()
        .find(|&&a| a != PASS)
        .unwrap();
    r.execute_action(0, pick_trash).unwrap();

    // Pick first target in DP budget selection.
    let dp_sel_1 = r
        .pending_selection_view()
        .expect("must open DP-budget opponent Digimon selection");
    let first_target = *dp_sel_1
        .valid_action_ids
        .iter()
        .find(|&&a| a != PASS)
        .unwrap();
    r.execute_action(0, first_target).unwrap();

    // Pick second target (remaining budget = 3000 or 4000, exact fit!).
    let dp_sel_2 = r
        .pending_selection_view()
        .expect("must allow picking the second target within 7000 DP total");
    let second_target = *dp_sel_2
        .valid_action_ids
        .iter()
        .find(|&&a| a != PASS)
        .unwrap();
    r.execute_action(0, second_target).unwrap();

    // Confirm if selection stays open waiting for PASS.
    if r.pending_selection_view().is_some() {
        r.execute_action(0, PASS).unwrap();
    }

    assert_eq!(
        r.battle_area_size(1),
        0,
        "7000 DP total budget (5000 + 2000*1) deletes both 4000 DP and 3000 DP opponent Digimon"
    );

    // Inherited <Security A. +1>.
    let host = r.place_stack(0, &["EX9-011", "HOST-6"]);
    assert!(
        r.game.has_keyword(host, Keyword::SecurityAttackPlus(1)),
        "EX9-011 must grant inherited <Security A. +1>"
    );
}
