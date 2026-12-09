//! P-126 Yolei Inoue behavioral tests (synthetic boards only).
//! - [Start of Your Main Phase] If you have a Digimon with the [Free] trait,
//!   gain 1 memory.
//! - [On Play] Activate 1 of the effects below:
//!   - You may play 1 [Hawkmon] from your hand without paying the cost.
//!   - 1 of your Digimon may digivolve into [Aquilamon] in the hand without
//!     paying the cost.
//! - [Security] Play this card without paying the cost.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};

const ID: &str = "P-126";

fn mon(
    id: &str,
    name: &str,
    level: u8,
    traits: &[&str],
    evo_from_lv: Option<(u8, u16)>,
) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(3000);
    c.play_cost = 4;
    c.colors = vec![CardColor::Red];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    if let Some((lv, cost)) = evo_from_lv {
        c.evo_costs.push(EvoCost {
            card_color: CardColor::Red as u8,
            level: lv,
            memory_cost: cost,
        });
    }
    c
}

fn base(hand: &[&str]) -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("P-126 loads")
        .add_card(mon("HAWK", "Hawkmon", 3, &["Avian", "Free"], None))
        .add_card(mon(
            "AQUILA",
            "Aquilamon",
            4,
            &["Giant Bird", "Free"],
            Some((3, 2)),
        ))
        .add_card(mon("VACC", "Agumon", 3, &["Reptile", "Vaccine"], None))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, hand)
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r
}

#[test]
fn p_126_start_of_main_gains_1_memory_only_with_free_digimon() {
    let mut r = base(&[]);
    r.place_on_field(0, ID, Some(0));
    r.place_on_field(0, "HAWK", Some(0));
    let mem = r.memory();
    r.game.enter_main_phase();
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), mem + 1, "Free Digimon grants +1 memory");

    let mut r_no = base(&[]);
    r_no.place_on_field(0, ID, Some(0));
    r_no.place_on_field(0, "VACC", Some(0));
    let mem_no = r_no.memory();
    r_no.game.enter_main_phase();
    r_no.auto_resolve().unwrap();
    assert_eq!(r_no.memory(), mem_no, "non-Free Digimon grants 0 memory");
}

#[test]
fn p_126_on_play_branch_0_plays_hawkmon_free() {
    let mut r = base(&[ID, "HAWK"]);
    let mem_before = r.memory();
    r.play(0, 0).expect("play P-126");
    r.execute_branch(0).expect("choose branch 0 (play Hawkmon)");
    let v = r.pending_selection_view().expect("select Hawkmon");
    let pick = v
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .unwrap();
    r.execute_action(0, pick).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(mem_before - r.memory(), 3, "only paid 3 for Yolei");
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "HAWK"));
}

#[test]
fn p_126_on_play_branch_1_digivolves_into_aquilamon_free() {
    let mut r = base(&[ID, "AQUILA"]);
    r.place_on_field(0, "HAWK", Some(0));
    let mem_before = r.memory();
    r.play(0, 0).expect("play P-126");
    r.execute_branch(1)
        .expect("choose branch 1 (digivolve Aquilamon)");
    while let Some(v) = r.pending_selection_view() {
        let pick = v
            .valid_action_ids
            .iter()
            .copied()
            .find(|&a| a != PASS)
            .unwrap();
        r.execute_action(0, pick).unwrap();
    }

    assert_eq!(mem_before - r.memory(), 3, "only paid 3 for Yolei");
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "AQUILA"));
}
