//! BT10-073 ChuuChuumon — Digimon, Lv.3, Purple, Cost 4, DP 1000, Beast/Bagra Army.
//!
//! Printed text (data/card_bundles/BT10-073.md):
//!   [On Play] Reveal the top 4 cards of your deck. Add 1 Digimon card with
//!   [Bagra Army] in one of its traits and 1 [Yuu Amano] among them to your
//!   hand. Place the rest at the bottom of your deck in any order.
//!   [On Deletion] <Save> (You may place this card under one of your Tamers.)
//!   Inherited:
//!   [Opponent's Turn] When an effect trashes this digivolution card, gain 1 memory.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::effect_context::EffectContext;
use digimon_engine::enums::{CardColor, CardKind, Keyword};
use digimon_engine::selection::SelectionKind;

fn mon(id: &str, name: &str, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(4);
    c.dp = Some(4000);
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn tamer(id: &str, name: &str, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Purple];
    c.level = None;
    c.dp = None;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn bt10_073_on_play_reveals_four_and_adds_bagra_army_digimon_and_yuu_amano() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT10-073")
        .expect("BT10-073 YAML loads")
        .add_card(mon("BAGRA-MON", "MadLeomon", &["Undead", "Bagra Army"]))
        .add_card(tamer("YUU", "Yuu Amano", &["General", "Bagra Army"]))
        .add_card(mon("PAD1", "Pad1", &["Beast"]))
        .add_card(mon("PAD2", "Pad2", &["Beast"]))
        .hand(0, &["BT10-073"])
        .deck(0, &["PAD1", "BAGRA-MON", "YUU", "PAD2", "PAD1"])
        .deck(1, &["PAD1"; 5])
        .memory(6)
        .start();
    r.game.enter_main_phase();

    let _ = r.play(0, 0);
    // Bucket 0: Bagra Army Digimon (Yuu Amano is a Tamer so only BAGRA-MON qualifies).
    r.choose_prompt_card("BAGRA-MON", None).unwrap();
    // Bucket 1: Yuu Amano.
    r.choose_prompt_card("YUU", None).unwrap();
    // Order remaining 2 cards to bottom.
    while let Some(SelectionKind::OrderedPermutation { remaining }) = r.pending_kind() {
        if remaining == 0 {
            break;
        }
        let act = r.pending_selection_view().unwrap().valid_action_ids[0];
        r.execute_action(0, act).unwrap();
    }
    assert!(r.pending_selection().is_none());
    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "BAGRA-MON"));
    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "YUU"));
    assert_eq!(r.deck_size(0), 3);
}

#[test]
fn bt10_073_save_and_inherited_source_trash_memory_on_opponents_turn() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT10-073")
        .expect("BT10-073 YAML loads")
        .add_card(mon("HOST", "Host", &["Bagra Army"]))
        .deck(0, &["HOST"; 5])
        .deck(1, &["HOST"; 5])
        .memory(2)
        .start();
    r.game.enter_main_phase();

    let solo = r.place_on_field(0, "BT10-073", Some(0));
    assert!(r.game.has_keyword(solo, Keyword::Save));

    let host = r.place_on_field(0, "HOST", Some(0));
    let src = r.push_source(host, "BT10-073");
    r.end_turn(); // P0 -> P1
    let mem_before = r.memory();
    let top = r.top_card(host);
    {
        let mut ctx = EffectContext::new(&mut r.game, top, Some(host), 1);
        ctx.trash_card_source(host, src);
    }
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), mem_before - 1);
}
