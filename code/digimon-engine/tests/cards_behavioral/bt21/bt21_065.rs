//! BT21-065 Ghostmon — Digimon, Lv.3, Purple, Cost 3, DP 1000.
//! Traits: Ghost, LIBERATOR.
//!
//! [Your Turn] When this Digimon would digivolve into a card with the [Ghost]
//! trait, reduce the digivolution cost by 1.
//! Inherited: [On Deletion] Gain 1 memory.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::CardColor;
use digimon_engine::replacement::ReplacementCause;

fn make_purple_lv4(id: &str, traits: &[&str], cost: u16) -> CardData {
    let mut c = make_test_card(id, id);
    c.colors = vec![CardColor::Purple];
    c.level = Some(4);
    c.dp = Some(5000);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c.evo_costs = vec![EvoCost {
        card_color: CardColor::Purple as u8,
        level: 3,
        memory_cost: cost,
    }];
    c
}

#[test]
fn bt21_065_reduces_digivolution_cost_by_1_into_ghost_only() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-065")
        .expect("BT21-065 registered")
        .add_card(make_purple_lv4("GHOST-LV4", &["Ghost"], 2))
        .add_card(make_purple_lv4("NON-GHOST-LV4", &["Undead"], 2))
        .hand(0, &["GHOST-LV4", "NON-GHOST-LV4"])
        .deck(0, &["GHOST-LV4", "GHOST-LV4", "GHOST-LV4"])
        .memory(5)
        .start();

    let g1 = r.place_on_field(0, "BT21-065", Some(0));
    let g2 = r.place_on_field(0, "BT21-065", Some(0));

    // Digivolving into [Ghost] costs 2 - 1 = 1.
    r.game.decode_action(encode_digivolve(0, g1.index as u16), 0);
    let _ = r.auto_resolve();
    assert_eq!(r.memory(), 4, "digivolve into [Ghost] reduced 2 -> 1");

    // Digivolving into non-[Ghost] pays full cost 2.
    r.game.decode_action(encode_digivolve(0, g2.index as u16), 0);
    let _ = r.auto_resolve();
    assert_eq!(r.memory(), 2, "digivolve into non-[Ghost] pays full 2");
}

#[test]
fn bt21_065_inherited_on_deletion_gains_1_memory() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-065")
        .expect("BT21-065 registered")
        .add_card(make_purple_lv4("HOST", &["Ghost"], 2))
        .memory(2)
        .start();

    let stack = r.place_stack(0, &["BT21-065", "HOST"]);
    r.game
        .delete_permanent_with_cause(stack, ReplacementCause::OpponentEffect);
    let _ = r.auto_resolve();
    assert_eq!(r.memory(), 3, "inherited [On Deletion] gained 1 memory");
}
