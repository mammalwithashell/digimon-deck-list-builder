//! P-030 Lobomon behavioral tests (synthetic boards only).
//! - [When Digivolving] This Digimon can digivolve into an [AncientGarurumon]
//!   in your hand for a memory cost of 1, ignoring its digivolution
//!   requirements. If it does, delete this Digimon at the end of the turn.
//! - Inherited: [Your Turn] When you would digivolve this Digimon into an
//!   [AncientGarurumon] in your hand, reduce its digivolution cost by 2.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, PlaySource};

const ID: &str = "P-030";

fn blue_mon(id: &str, name: &str, level: u8, dp: i32, evo_from_lv: Option<(u8, u16)>) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.colors = vec![CardColor::Blue];
    if let Some((lv, cost)) = evo_from_lv {
        c.evo_costs.push(EvoCost {
            card_color: CardColor::Blue as u8,
            level: lv,
            memory_cost: cost,
        });
    }
    c
}

fn base(hand: &[&str]) -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("P-030 loads")
        .add_card(blue_mon("LV3", "Gabumon", 3, 2000, None))
        .add_card(blue_mon("LV5", "Beowolfmon", 5, 7000, Some((4, 3))))
        .add_card(blue_mon("ANC", "AncientGarurumon", 6, 13000, Some((5, 5))))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, hand)
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r
}

#[test]
fn p_030_when_digivolving_warps_into_ancientgarurumon_for_1_and_deletes_at_eot() {
    let mut r = base(&[ID, "ANC"]);
    let slot = r.place_on_field(0, "LV3", Some(0)).index as usize;
    let mem_before = r.memory();

    assert!(r.game.digivolve_from_hand(0, 0, slot, PlaySource::ByHand));
    // P-030 costs 2 to digivolve over Blue Lv.3; its [When Digivolving] prompt offers [AncientGarurumon].
    let v = r.pending_selection_view().expect("warp prompt parked");
    let pick = v
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("AncientGarurumon offered");
    r.execute_action(0, pick).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(
        mem_before - r.memory(),
        3,
        "2 for Lobomon + 1 for AncientGarurumon warp"
    );
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "ANC",
        "Digimon digivolved into AncientGarurumon ignoring requirements"
    );

    // End of turn deletes this Digimon.
    r.end_turn();
    r.auto_resolve().unwrap();
    assert_eq!(
        r.battle_area_size(0),
        0,
        "AncientGarurumon must be deleted at end of turn"
    );
}

#[test]
fn p_030_declining_when_digivolving_warp_keeps_lobomon_alive_at_eot() {
    let mut r = base(&[ID, "ANC"]);
    let slot = r.place_on_field(0, "LV3", Some(0)).index as usize;

    assert!(r.game.digivolve_from_hand(0, 0, slot, PlaySource::ByHand));
    let v = r.pending_selection_view().expect("warp prompt parked");
    assert!(v.is_optional, "warp is optional");
    r.execute_action(0, PASS).unwrap();
    r.auto_resolve().unwrap();

    r.end_turn();
    r.auto_resolve().unwrap();
    assert_eq!(
        r.battle_area_size(0),
        1,
        "Lobomon stays on field when warp was declined"
    );
}

#[test]
fn p_030_inherited_reduces_ancientgarurumon_digivolve_cost_by_2_on_your_turn() {
    let mut r = base(&["ANC"]);
    let stack = r.place_stack(0, &[ID, "LV5"]);
    let mem_before = r.memory();

    assert!(r
        .game
        .digivolve_from_hand(0, 0, stack.index as usize, PlaySource::ByHand));
    r.auto_resolve().unwrap();

    assert_eq!(
        mem_before - r.memory(),
        3,
        "AncientGarurumon evo cost 5 reduced by 2 to 3"
    );
}
