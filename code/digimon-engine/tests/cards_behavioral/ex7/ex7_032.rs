//! EX7-032 Galemon — Digimon, Lv.4, Green, Cost 4, DP 4000, Bird Dragon/LIBERATOR.
//!
//! Printed text (data/card_bundles/EX7-032.md):
//!   [When Digivolving] If you have 1 or fewer Tamers, you may play 1 [Shoto Kazama]
//!   from your hand without paying the cost.
//!   Inherited Effect:
//!   [All Turns] [Once Per Turn] When this Digimon deletes your opponent's Digimon
//!   in battle, gain 1 memory.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::selection::SelectionKind;

fn green_mon(id: &str, name: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.level = Some(level);
    c.dp = Some(dp);
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Green];
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c
}

#[test]
fn ex7_032_when_digivolving_plays_shoto_free_with_one_or_fewer_tamers_and_gates_at_two() {
    for (existing_tamers, should_prompt) in [(0, true), (1, true), (2, false)] {
        let mut r = DebugRunner::builder()
            .dsl_card("EX7-032")
            .expect("EX7-032 YAML loads")
            .add_card(green_mon("BASE", "Pteromon", 3, 1000))
            .add_card(tamer("SHOTO", "Shoto Kazama"))
            .add_card(tamer("OTHER", "OtherTamer"))
            .hand(0, &["EX7-032", "SHOTO", "OTHER"])
            .deck(0, &["BASE"; 5])
            .deck(1, &["BASE"; 5])
            .memory(6)
            .start();
        r.game.enter_main_phase();

        let base = r.place_on_field(0, "BASE", Some(0));
        for _ in 0..existing_tamers {
            r.place_on_field(0, "OTHER", Some(0));
        }

        r.game
            .decode_action(encode_digivolve(0, base.index as u16), 0);
        if should_prompt {
            r.assert_prompt(SelectionKind::Hand, true, 0);
            let ids: Vec<String> = r
                .prompt_card_candidates()
                .into_iter()
                .map(|(_, id)| id)
                .collect();
            assert_eq!(ids, vec!["SHOTO"]);
            r.choose_prompt_card("SHOTO", None).unwrap();
            assert_eq!(r.memory(), 4, "paid 2 for Galemon, 0 for Shoto Kazama");
            assert_eq!(r.battle_area_size(0), 1 + existing_tamers + 1);
        } else {
            assert!(
                r.pending_selection().is_none(),
                "2 existing Tamers blocks [When Digivolving] Shoto play"
            );
        }
    }
}

#[test]
fn ex7_032_inherited_gains_memory_on_all_turns_battle_deletion() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX7-032")
        .expect("EX7-032 YAML loads")
        .add_card(green_mon("HERO", "Hero", 5, 10000))
        .add_card(green_mon("OPP", "Opp", 3, 2000))
        .deck(0, &["OPP"; 5])
        .deck(1, &["OPP"; 5])
        .memory(3)
        .start();
    r.game.enter_main_phase();

    let hero = r.place_stack(0, &["EX7-032", "HERO"]);
    let opp = r.place_field_stack(1, &["OPP"], true, 0);
    let _ = r.battle_digimon(hero, opp);
    assert_eq!(r.memory(), 4);
}
