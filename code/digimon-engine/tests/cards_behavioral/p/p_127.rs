//! P-127 Kari Kamiya behavioral tests (synthetic boards only).
//! - [Start of Your Main Phase] If you have fewer security cards than your
//!   opponent, gain 1 memory.
//! - [On Play] Activate 1 of the effects below:
//!   - You may play 1 [Salamon] from your hand without paying the cost.
//!   - 1 of your Digimon may digivolve into [Gatomon] in the hand without
//!     paying the cost.
//! - [Security] Play this card without paying the cost.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};

const ID: &str = "P-127";

fn mon(id: &str, name: &str, level: u8, evo_from_lv: Option<(u8, u16)>) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(3000);
    c.play_cost = 4;
    c.colors = vec![CardColor::Yellow];
    if let Some((lv, cost)) = evo_from_lv {
        c.evo_costs.push(EvoCost {
            card_color: CardColor::Yellow as u8,
            level: lv,
            memory_cost: cost,
        });
    }
    c
}

fn base(hand: &[&str], own_sec: usize, opp_sec: usize) -> DebugRunner {
    let own_s = vec!["FILLER"; own_sec];
    let opp_s = vec!["FILLER"; opp_sec];
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("P-127 loads")
        .add_card(mon("SALA", "Salamon", 3, None))
        .add_card(mon("GATO", "Gatomon", 4, Some((3, 2))))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(0, &own_s)
        .security(1, &opp_s)
        .hand(0, hand)
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r
}

#[test]
fn p_127_start_of_main_gains_1_memory_only_when_strictly_fewer_security() {
    let mut r = base(&[], 2, 3);
    r.place_on_field(0, ID, Some(0));
    let mem = r.memory();
    r.game.enter_main_phase();
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), mem + 1, "2 < 3 security -> +1 memory");

    let mut r_eq = base(&[], 3, 3);
    r_eq.place_on_field(0, ID, Some(0));
    let mem_eq = r_eq.memory();
    r_eq.game.enter_main_phase();
    r_eq.auto_resolve().unwrap();
    assert_eq!(r_eq.memory(), mem_eq, "3 == 3 security -> 0 memory");
}

#[test]
fn p_127_on_play_branch_0_plays_salamon_free() {
    let mut r = base(&[ID, "SALA"], 3, 3);
    let mem_before = r.memory();
    r.play(0, 0).expect("play P-127");
    r.execute_branch(0).expect("choose branch 0 (play Salamon)");
    let v = r.pending_selection_view().expect("select Salamon");
    let pick = v
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .unwrap();
    r.execute_action(0, pick).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(mem_before - r.memory(), 3, "only paid 3 for Kari");
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "SALA"));
}

#[test]
fn p_127_on_play_branch_1_digivolves_into_gatomon_free() {
    let mut r = base(&[ID, "GATO"], 3, 3);
    r.place_on_field(0, "SALA", Some(0));
    let mem_before = r.memory();
    r.play(0, 0).expect("play P-127");
    r.execute_branch(1)
        .expect("choose branch 1 (digivolve Gatomon)");
    while let Some(v) = r.pending_selection_view() {
        let pick = v
            .valid_action_ids
            .iter()
            .copied()
            .find(|&a| a != PASS)
            .unwrap();
        r.execute_action(0, pick).unwrap();
    }

    assert_eq!(mem_before - r.memory(), 3, "only paid 3 for Kari");
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "GATO"));
}
