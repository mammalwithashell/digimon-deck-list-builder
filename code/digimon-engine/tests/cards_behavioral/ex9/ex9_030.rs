//! EX9-030 Andromon — behavioral tests.
//!
//! Printed:
//!   [Digivolve] Lv.4 w/[Machine]/[DM] trait: Cost 3
//!   When this card would be played, by trashing 1 [Cyborg] or [Ver.3] trait
//!     card from your hand, reduce the play cost by 2.
//!   [On Play] [When Digivolving] By placing 1 Digimon card from your trash
//!     face down as this Digimon's bottom digivolution card, 1 of your
//!     opponent's Digimon gets -3000 DP until their turn ends. It further
//!     gets -2000 DP for each of this Digimon's face-down digivolution cards.
//!   Inherited: <Blocker>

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
fn ex9_030_alt_digivolve_and_play_cost_reduction() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX9-030")
        .expect("EX9-030 loads")
        .add_card(mon("MACH-4", "Mach4", 4, CardColor::Red, 5, 5000, &["Machine"]))
        .add_card(mon("VER3-CARD", "Ver3Card", 4, CardColor::Black, 4, 4000, &["Ver.3"]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["EX9-030", "VER3-CARD"])
        .memory(6)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let base = r.place_on_field(0, "MACH-4", Some(0));
    let digi_act = encode_digivolve(0, base.index as u16);
    assert!(
        build_action_mask(&r.game, 0)[digi_act as usize] > 0.5,
        "EX9-030 must allow alt-digivolve over Lv.4 [Machine]"
    );

    r.game.decode_action(PLAY_HAND_START, 0);
    let gate = r
        .pending_selection_view()
        .expect("must offer optional cost -2 gate");
    let accept_act = *gate.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, accept_act).unwrap();

    let sel = r
        .pending_selection_view()
        .expect("must prompt to trash [Cyborg]/[Ver.3] card for cost -2");
    let discard_act = *sel.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, discard_act).unwrap();

    if r.pending_selection_view().is_some() {
        r.execute_action(0, PASS).unwrap();
    }
    assert_eq!(r.memory(), 1, "play cost 7 - 2 = 5 (6 - 5 = 1)");
}

#[test]
fn ex9_030_on_play_dp_minus_scales_with_face_down_sources_and_inherited_blocker() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX9-030")
        .expect("EX9-030 loads")
        .add_card(mon("TRASH-MON", "TrashMon", 3, CardColor::Black, 3, 2000, &[]))
        .add_card(mon("OPP-10K", "Opp10K", 6, CardColor::Blue, 11, 10000, &[]))
        .add_card(mon("HOST-6", "Host6", 6, CardColor::Black, 12, 12000, &[]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let andro = r.place_on_field(0, "EX9-030", Some(0));
    r.inject_trash(0, "TRASH-MON");
    let opp = r.place_on_field(1, "OPP-10K", Some(0));

    // Fire [On Play]: place 1 Digimon face down -> 1 face-down source -> -3000 - 2000*1 = -5000 DP.
    r.fire_on_play(0, andro.index as usize);
    let trash_sel = r.pending_selection_view().expect("trash pick");
    let pick_trash = *trash_sel.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick_trash).unwrap();

    let opp_sel = r.pending_selection_view().expect("opponent Digimon pick for DP minus");
    let pick_opp = *opp_sel.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick_opp).unwrap();

    assert_eq!(
        r.effective_dp(opp),
        Some(5000),
        "10000 DP - 3000 - 2000*1 = 5000 DP"
    );

    // Inherited <Blocker>.
    let host = r.place_stack(0, &["EX9-030", "HOST-6"]);
    assert!(
        r.game.has_keyword(host, Keyword::Blocker),
        "EX9-030 must grant inherited <Blocker>"
    );
}
