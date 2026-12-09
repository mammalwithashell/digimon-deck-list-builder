//! BT10-069 DarkKnightmon (X Antibody) — Digimon, Lv.6, Black/Purple, Cost 13, DP 12000.
//!
//! Printed text (data/card_bundles/BT10-069.md):
//!   [Digivolve] 4 from [DarkKnightmon]
//!   [When Digivolving] Return 1 black or purple Digimon card other than
//!   [DarkKnightmon (X Antibody)] from your trash to your hand. Then, if
//!   [DarkKnightmon] or [X Antibody] is in this Digimon's digivolution cards,
//!   delete 1 Tamer, and unsuspend this Digimon.
//!   [On Deletion] You may play 1 [DarkKnightmon] from your trash without
//!   paying its play cost.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::selection::SelectionKind;

fn mon(id: &str, name: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 6;
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Black];
    c.level = None;
    c.dp = None;
    c
}

#[test]
fn bt10_069_alt_digivolve_returns_trash_deletes_tamer_and_unsuspends() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT10-069")
        .expect("BT10-069 YAML loads")
        .add_card(mon("DK", "DarkKnightmon", CardColor::Black, 5, 7000))
        .add_card(mon("PURP", "PurpleMon", CardColor::Purple, 4, 4000))
        .add_card(mon("RED", "RedMon", CardColor::Red, 4, 4000))
        .add_card(tamer("OPP-TAMER", "OppTamer"))
        .hand(0, &["BT10-069"])
        .deck(0, &["PURP"; 5])
        .deck(1, &["PURP"; 5])
        .memory(10)
        .start();
    r.game.enter_main_phase();

    let base = r.place_field_stack(0, &["DK"], true, 0);
    r.place_on_field(1, "OPP-TAMER", Some(0));
    r.inject_trash(0, "BT10-069");
    r.inject_trash(0, "RED");
    r.inject_trash(0, "PURP");

    r.game.decode_action(encode_digivolve(0, base.index as u16), 0);
    if r.pending_kind() == Some(SelectionKind::EffectChoice) {
        let act = r.pending_selection_view().unwrap().valid_action_ids[0];
        r.execute_action(0, act).unwrap();
    }
    assert_eq!(r.memory(), 6, "alt digivolve from [DarkKnightmon] costs 4");

    // Trash return must exclude BT10-069 and non-black/purple cards.
    r.assert_prompt(SelectionKind::Trash, false, 0);
    let trash_ids: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(trash_ids, vec!["PURP"]);
    r.choose_prompt_card("PURP", None).unwrap();

    // [DarkKnightmon] is in digivolution cards -> delete 1 Tamer, then unsuspend.
    r.assert_prompt(SelectionKind::AnyField, false, 0);
    r.choose_prompt_card("OPP-TAMER", None).unwrap();
    assert!(r.pending_selection().is_none());
    assert_eq!(r.battle_area_size(1), 0, "Tamer deleted");
    assert!(
        !r.game.players[0].battle_area[base.index as usize].is_suspended,
        "DarkKnightmon (X Antibody) must unsuspend"
    );
}

#[test]
fn bt10_069_unsuspends_even_with_no_tamer_in_play_per_official_qa() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT10-069")
        .expect("BT10-069 YAML loads")
        .add_card(mon("DK", "DarkKnightmon", CardColor::Black, 5, 7000))
        .add_card(mon("PAD", "Pad", CardColor::Black, 3, 1000))
        .hand(0, &["BT10-069"])
        .deck(0, &["PAD"; 5])
        .deck(1, &["PAD"; 5])
        .memory(10)
        .start();
    r.game.enter_main_phase();

    let base = r.place_field_stack(0, &["DK"], true, 0);
    r.game.decode_action(encode_digivolve(0, base.index as u16), 0);
    if r.pending_kind() == Some(SelectionKind::EffectChoice) {
        let act = r.pending_selection_view().unwrap().valid_action_ids[0];
        r.execute_action(0, act).unwrap();
    }
    assert!(r.pending_selection().is_none());
    assert!(
        !r.game.players[0].battle_area[base.index as usize].is_suspended,
        "Official Q&A: still unsuspends when no Tamer is in play"
    );
}

#[test]
fn bt10_069_on_deletion_plays_darkknightmon_from_trash_free_and_may_decline() {
    for accept in [true, false] {
        let mut r = DebugRunner::builder()
            .dsl_card("BT10-069")
            .expect("BT10-069 YAML loads")
            .add_card(mon("DK", "DarkKnightmon", CardColor::Black, 5, 7000))
            .add_card(mon("BIG-OPP", "BigOpp", CardColor::Black, 7, 15000))
            .deck(0, &["DK"; 5])
            .deck(1, &["DK"; 5])
            .memory(5)
            .start();
        r.game.enter_main_phase();

        let dkx = r.place_on_field(0, "BT10-069", Some(0));
        let opp = r.place_on_field(1, "BIG-OPP", Some(0));
        r.inject_trash(0, "DK");

        let _ = r.battle_digimon(dkx, opp);
        r.assert_prompt(SelectionKind::Trash, true, 0);
        if accept {
            r.choose_prompt_card("DK", None).unwrap();
            assert_eq!(r.battle_area_size(0), 1);
            assert_eq!(r.memory(), 5);
        } else {
            r.decline_prompt().unwrap();
            assert_eq!(r.battle_area_size(0), 0);
        }
        assert!(r.pending_selection().is_none());
    }
}
