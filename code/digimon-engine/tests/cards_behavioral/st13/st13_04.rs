//! ST13-04 Duramon — behavioral tests.
//!
//! Printed:
//!   [Your Turn] When this Digimon would digivolve into a card in your hand
//!     that's black or has the [Legend-Arms] trait, reduce the digivolution
//!     cost by 1.
//!   Inherited: [End of Your Turn] This Digimon and any of your other Digimon
//!     may DNA digivolve into a Digimon card in the hand.

use digimon_engine::action::space::{encode_digivolve, PASS};
use digimon_engine::build_action_mask;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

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
fn st13_04_reduces_digivolve_cost_into_black_or_legend_arms_from_hand() {
    let mut la6 = mon("LA-6", "LegendSix", 6, CardColor::Red, 11, 11000, &["Legend-Arms"]);
    la6.evo_costs.push(EvoCost {
        card_color: CardColor::Red as u8,
        level: 5,
        memory_cost: 3,
    });

    let mut r = DebugRunner::builder()
        .dsl_card("ST13-04")
        .expect("ST13-04 loads")
        .add_card(la6)
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["LA-6"])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let dura = r.place_on_field(0, "ST13-04", Some(0));
    let act = encode_digivolve(0, dura.index as u16);
    assert!(build_action_mask(&r.game, 0)[act as usize] > 0.5);
    r.game.decode_action(act, 0);

    // Base evo cost 3 reduced by 1 = 2 -> memory 3 - 2 = 1.
    assert_eq!(
        r.memory(),
        1,
        "Duramon must reduce digivolution cost into [Legend-Arms] card in hand by 1"
    );
}

#[test]
fn st13_04_inherited_end_of_your_turn_dna_digivolve() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST13-04")
        .expect("ST13-04 loads")
        .dsl_card("ST13-06")
        .expect("ST13-06 loads")
        .add_card(mon("RED-6", "RedSix", 6, CardColor::Red, 11, 11000, &["Legend-Arms"]))
        .add_card(mon("BLK-6", "BlackSix", 6, CardColor::Black, 11, 12000, &["Legend-Arms"]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["ST13-06"])
        .memory(0)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let red6 = r.place_stack(0, &["ST13-04", "RED-6"]);
    let _blk6 = r.place_on_field(0, "BLK-6", Some(0));

    r.game.enqueue_triggered(
        EffectTiming::EndOfYourTurn,
        TriggerSource::Permanent(red6),
    );
    r.game.drain_effect_queue();

    // Resolve the [End of Your Turn] DNA digivolve prompts by selecting the available DNA target/partner.
    let mut steps = 0;
    while let Some(sel) = r.pending_selection_view() {
        let act = *sel
            .valid_action_ids
            .iter()
            .find(|&&a| a != PASS)
            .unwrap_or(&sel.valid_action_ids[0]);
        r.execute_action(sel.selecting_player, act).unwrap();
        steps += 1;
        assert!(steps < 10, "DNA selection must terminate");
    }

    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "ST13-06"),
        "Duramon inherited [End of Your Turn] must DNA digivolve into RagnaLoardmon in hand"
    );
}
