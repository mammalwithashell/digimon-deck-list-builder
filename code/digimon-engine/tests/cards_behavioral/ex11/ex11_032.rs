//! EX11-032 GrandGalemon — Digimon, Lv.5, Green, DP 8000, Cost 8
//! (Bird Dragon, Vortex Warriors, LIBERATOR).
//!
//! Printed:
//! - Standard digivolve: Green Lv.4 / Cost 3.
//! - {Hand} [Main] If you have [Shoto Kazama], by placing 1 [Galemon] from your
//!   trash as your [Pteromon]'s bottom digivolution card, it digivolves into
//!   this card for a digivolution cost of 3, ignoring digivolution requirements.
//! - [When Digivolving] You may suspend 1 Digimon. Then, you may play 1 3000 DP
//!   or lower green Digimon card with [Avian] or [Bird] in any of its traits
//!   from your hand without paying the cost. For each suspended Digimon, add
//!   1000 to this effect's DP maximum.
//! - Inherited: [Your Turn] [Once Per Turn] When this Digimon wins a battle,
//!   this [Vortex Warriors] trait Digimon may unsuspend.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, PlaySource};
use digimon_engine::selection::SelectionKind;

const ID: &str = "EX11-032";

fn digimon(id: &str, name: &str, level: u8, dp: i32, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Green];
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c
}

#[test]
fn ex11_032_hand_main_places_galemon_under_pteromon_and_digivolves_for_3() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-032 YAML loads")
        .add_card(tamer("SHOTO", "Shoto Kazama"))
        .add_card(digimon("PTERO", "Pteromon", 3, 1000, CardColor::Green, &["Bird Dragon"]))
        .add_card(digimon("GALE", "Galemon", 4, 4000, CardColor::Green, &["Bird Dragon"]))
        .add_card(digimon("F", "Filler", 3, 2000, CardColor::Green, &["Beast"]))
        .hand(0, &[ID])
        .deck(0, &["F"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.place_on_field(0, "SHOTO", Some(0));
    let ptero = r.place_on_field(0, "PTERO", Some(0));
    r.inject_trash(0, "GALE");
    r.game.enter_main_phase();

    let mem_before = r.memory();
    assert!(r.game.activate_hand_main(0, 0), "[Hand][Main] activates");

    // Step 1: pick Galemon from trash.
    let v1 = r.pending_selection_view().expect("trash pick");
    assert_eq!(v1.kind, SelectionKind::Trash);
    r.execute_action(0, v1.valid_action_ids[0]).unwrap();

    // Step 2: pick Pteromon on field.
    let v2 = r.pending_selection_view().expect("Pteromon pick");
    assert_eq!(v2.kind, SelectionKind::OwnField);
    r.execute_action(0, v2.valid_action_ids[0]).unwrap();

    // Decline When Digivolving suspend if parked.
    if r.pending_selection().is_some() {
        r.execute_action(0, PASS).unwrap();
    }

    let perm = &r.game.players[0].battle_area[ptero.index as usize];
    assert_eq!(perm.top_card().card_id(&r.game.card_data), ID);
    assert_eq!(perm.card_sources[0].card_id(&r.game.card_data), "GALE");
    assert_eq!(mem_before - r.memory(), 3, "paid digivolution cost 3");
}

#[test]
fn ex11_032_when_digivolving_scales_dp_max_by_suspended_digimon() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-032 YAML loads")
        .add_card(digimon("BASE4", "Green Lv4", 4, 4000, CardColor::Green, &["Beast"]))
        .add_card(digimon("BIRD4K", "Bird 4k", 4, 4000, CardColor::Green, &["Bird Dragon"]))
        .add_card(digimon("BIRD6K", "Bird 6k", 4, 6000, CardColor::Green, &["Bird Dragon"]))
        .add_card(digimon("RED3K", "Red Bird", 3, 3000, CardColor::Red, &["Bird Dragon"]))
        .add_card(digimon("F", "Filler", 3, 2000, CardColor::Green, &["Beast"]))
        .hand(0, &[ID, "BIRD4K", "BIRD6K", "RED3K"])
        .deck(0, &["F"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    let base = r.place_on_field(0, "BASE4", Some(0));
    r.game.enter_main_phase();

    assert!(r.game.digivolve_from_hand(0, 0, base.index as usize, PlaySource::ByHand));

    // Suspend our own GrandGalemon -> 1 suspended Digimon -> max DP = 3000 + 1000 = 4000.
    let susp_view = r.pending_selection_view().expect("suspend prompt");
    let pick_self = *susp_view.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick_self).unwrap();

    // Only BIRD4K (green Bird, 4000 DP <= 4000) is offered; BIRD6K (6000) and RED3K (red) excluded.
    let play_view = r.pending_selection_view().expect("hand play prompt");
    assert_eq!(play_view.kind, SelectionKind::Hand);
    let picks: Vec<u16> = play_view
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&a| a != PASS)
        .collect();
    assert_eq!(picks.len(), 1, "only BIRD4K qualifies at 4000 DP cap");
    r.execute_action(0, picks[0]).unwrap();
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "BIRD4K"));
}

#[test]
fn ex11_032_inherited_unsuspends_vortex_warriors_on_battle_win() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-032 YAML loads")
        .add_card(digimon("VW6", "Zeph", 6, 12000, CardColor::Green, &["Vortex Warriors"]))
        .add_card(digimon("NONVW6", "Other", 6, 12000, CardColor::Green, &["Beast"]))
        .add_card(digimon("OPP", "Opp", 4, 3000, CardColor::Green, &["Beast"]))
        .add_card(digimon("F", "Filler", 3, 2000, CardColor::Green, &["Beast"]))
        .deck(0, &["F"; 8])
        .deck(1, &["F"; 8])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;

    let vw = r.place_stack(0, &[ID, "VW6"]);
    let opp = r.place_on_field(1, "OPP", Some(0));
    r.game.players[1].battle_area[opp.index as usize].is_suspended = true;

    r.battle_digimon(vw, opp);
    if r.pending_selection().is_some() {
        r.accept_optional_trigger().expect("accept unsuspend");
    }
    assert!(
        !r.game.players[0].battle_area[vw.index as usize].is_suspended,
        "[Vortex Warriors] host must unsuspend after winning battle"
    );
}
