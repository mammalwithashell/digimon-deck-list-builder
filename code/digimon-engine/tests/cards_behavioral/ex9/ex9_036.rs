//! EX9-036 Pomumon — behavioral tests.
//!
//! Printed:
//!   [Digivolve] Lv.2 w/[WG] trait: Cost 0
//!   [Your Turn] When this Digimon would digivolve into a Digimon card with
//!     the [WG] trait, reduce the digivolution cost by 1.
//!   Inherited: [All Turns] This Digimon gets +1000 DP.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::build_action_mask;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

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
fn ex9_036_reduces_wg_digivolve_cost_by_1_and_grants_inherited_1000_dp() {
    let mut wg4 = mon("WG-4", "WGFour", 4, CardColor::Green, 5, 5000, &["WG"]);
    wg4.evo_costs.push(digimon_engine::card_data::EvoCost {
        card_color: CardColor::Green as u8,
        level: 3,
        memory_cost: 2,
    });

    let mut r = DebugRunner::builder()
        .dsl_card("EX9-036")
        .expect("EX9-036 loads")
        .add_card(wg4)
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["WG-4"])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let pomu = r.place_on_field(0, "EX9-036", Some(0));
    let act = encode_digivolve(0, pomu.index as u16);
    assert!(build_action_mask(&r.game, 0)[act as usize] > 0.5);
    r.game.decode_action(act, 0);

    // Base evo cost 2 reduced by 1 = 1 -> memory 3 - 1 = 2.
    assert_eq!(
        r.memory(),
        2,
        "Pomumon must reduce digivolution cost into [WG] Digimon by 1"
    );
    // Inherited [All Turns] +1000 DP: 5000 + 1000 = 6000.
    assert_eq!(
        r.effective_dp(pomu),
        Some(6000),
        "Pomumon inherited must grant +1000 DP"
    );
}
