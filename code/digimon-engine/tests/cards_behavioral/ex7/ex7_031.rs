//! EX7-031 Pteromon — Digimon, Lv.3, Green, Cost 3, DP 1000, Bird Dragon/LIBERATOR.
//!
//! Printed text (data/card_bundles/EX7-031.md):
//!   [Your Turn] When this Digimon would digivolve into a Digimon card with
//!   [Avian] or [Bird] in any of its traits, reduce the digivolution cost by 1.
//!   Inherited Effect:
//!   [All Turns] [Once Per Turn] When this Digimon deletes your opponent's
//!   Digimon in battle, gain 1 memory.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

fn green_mon(id: &str, name: &str, level: u8, dp: i32, traits: &[&str], evo_cost: u16) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.level = Some(level);
    c.dp = Some(dp);
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    if level >= 4 {
        c.evo_costs = vec![EvoCost {
            card_color: 3, // Green
            level: level - 1,
            memory_cost: evo_cost,
        }];
    }
    c
}

#[test]
fn ex7_031_reduces_digivolution_cost_by_one_for_bird_or_avian_traits_only() {
    for (target_id, expected_paid) in [("BIRD-LV4", 1), ("AVIAN-LV4", 1), ("BEAST-LV4", 2)] {
        let mut r = DebugRunner::builder()
            .dsl_card("EX7-031")
            .expect("EX7-031 YAML loads")
            .add_card(green_mon("BIRD-LV4", "Galemon", 4, 4000, &["Bird Dragon"], 2))
            .add_card(green_mon("AVIAN-LV4", "AvianMon", 4, 4000, &["Avian"], 2))
            .add_card(green_mon("BEAST-LV4", "BeastMon", 4, 4000, &["Beast"], 2))
            .hand(0, &[target_id])
            .deck(0, &["BEAST-LV4"; 5])
            .deck(1, &["BEAST-LV4"; 5])
            .memory(5)
            .start();
        r.game.enter_main_phase();

        let ptero = r.place_on_field(0, "EX7-031", Some(0));
        let before = r.memory();
        r.game
            .decode_action(encode_digivolve(0, ptero.index as u16), 0);
        assert_eq!(
            before - r.memory(),
            expected_paid,
            "target {target_id} should pay {expected_paid}"
        );
    }
}

#[test]
fn ex7_031_inherited_gains_memory_on_all_turns_battle_deletion_once_per_turn() {
    for opp_turn in [false, true] {
        let mut r = DebugRunner::builder()
            .dsl_card("EX7-031")
            .expect("EX7-031 YAML loads")
            .add_card(green_mon("HERO", "Hero", 5, 10000, &["Bird Dragon"], 3))
            .add_card(green_mon("OPP", "Opp", 3, 2000, &["Beast"], 0))
            .deck(0, &["OPP"; 5])
            .deck(1, &["OPP"; 5])
            .memory(3)
            .start();
        r.game.enter_main_phase();

        let hero = r.place_stack(0, &["EX7-031", "HERO"]);
        let opp = r.place_field_stack(1, &["OPP"], !opp_turn, 0);
        if opp_turn {
            r.end_turn(); // P0 -> P1
        }
        let mem_before = r.memory();
        if opp_turn {
            let _ = r.battle_digimon(opp, hero);
            assert_eq!(
                r.memory(),
                mem_before - 1,
                "[All Turns] P0 gains 1 memory on P1's turn"
            );
        } else {
            let _ = r.battle_digimon(hero, opp);
            assert_eq!(r.memory(), mem_before + 1);
        }
    }
}
