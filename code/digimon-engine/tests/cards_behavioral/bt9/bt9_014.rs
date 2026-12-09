//! BT9-014 WarGrowlmon (X Antibody) — Digimon, Lv.5, Red, DP 8000, Cost 8.
//!
//! Printed:
//!   [Digivolve] [WarGrowlmon]: Cost 0
//!   [When Digivolving] Until the end of your opponent's turn, 2 of their
//!   Digimon gain "[On Deletion] Lose 1 memory." Then, if [WarGrowlmon] or
//!   [X Antibody] is in this Digimon's digivolution cards, you may choose any
//!   number of your opponent's Digimon whose total DP adds up to 6000 or less
//!   and delete them.

use digimon_engine::action::space::{encode_digivolve, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT9-014";

fn digimon(id: &str, name: &str, color: CardColor, lv: u8, dp: i32) -> CardData {
    let mut c = make_test_card_with_level(id, name, lv);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.dp = Some(dp);
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT9-014 compiles")
        .add_card(digimon("WG5", "WarGrowlmon", CardColor::Red, 5, 7000))
        .add_card(digimon("RED4", "Growlmon", CardColor::Red, 4, 5000))
        .add_card(digimon("OPP-3A", "Opp 3k A", CardColor::Blue, 3, 3000))
        .add_card(digimon("OPP-3B", "Opp 3k B", CardColor::Blue, 3, 3000))
        .add_card(digimon("OPP-7K", "Opp 7k", CardColor::Blue, 5, 7000))
        .add_card(digimon("FILL", "Filler", CardColor::Red, 3, 2000))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
}

#[test]
fn bt9_014_alt_digivolves_grants_on_deletion_lose_memory_and_deletes_up_to_6000_dp() {
    let mut r = base().hand(0, &[ID]).start();
    r.skip_mulligan();
    let host = r.place_on_field(0, "WG5", Some(0));
    r.place_on_field(1, "OPP-3A", None);
    r.place_on_field(1, "OPP-3B", None);
    r.place_on_field(1, "OPP-7K", None);
    let mem_before = r.memory();

    r.game.decode_action(encode_digivolve(0, host.index as u16), 0);
    // Pick 2 opponent Digimon to gain "[On Deletion] Lose 1 memory".
    r.choose_prompt_card("OPP-3A", None).unwrap();
    r.choose_prompt_card("OPP-3B", None).unwrap();
    // DP-budget multi-delete (total <= 6000): pick both 3000 DP Digimon.
    for _ in 0..2 {
        let v = r.pending_selection_view().expect("dp-budget delete pick");
        let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
        r.execute_action(0, pick).unwrap();
    }
    if r.pending_is_optional() {
        r.execute_action(0, PASS).unwrap();
    }
    r.auto_resolve().unwrap();

    // Only OPP-7K remains; opponent lost 1 memory per deleted cursed Digimon (+2 for P0).
    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(r.memory(), mem_before + 2);
}

#[test]
fn bt9_014_without_wargrowlmon_or_x_antibody_skips_dp_budget_delete() {
    let mut r = base().hand(0, &[ID]).start();
    r.skip_mulligan();
    let host = r.place_on_field(0, "RED4", Some(0));
    r.place_on_field(1, "OPP-3A", None);

    r.game.decode_action(encode_digivolve(0, host.index as u16), 0);
    r.choose_prompt_card("OPP-3A", None).unwrap();
    assert!(
        r.pending_selection().is_none(),
        "no WarGrowlmon or X Antibody in sources -> no DP delete prompt"
    );
    assert_eq!(r.battle_area_size(1), 1);
}
