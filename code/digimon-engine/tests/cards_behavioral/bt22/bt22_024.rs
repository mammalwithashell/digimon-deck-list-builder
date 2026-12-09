//! BT22-024 MarineBullmon — Digimon, Lv.5, Blue, DP 7000, Cost 7.
//! Traits: Mollusk, LIBERATOR, Aquatic (Rule).
//!
//! Printed text (official Bandai DB bundle data/card_bundles/BT22-024.md):
//!   [Hand] [Main] If you have [Yao Qinglan], by placing 1 [Shellmon] from
//!   your trash as any of your [Sangomon]'s bottom digivolution card, it
//!   digivolves into this card for a digivolution cost of 3, ignoring
//!   digivolution requirements.
//!   <Decode (Lv.4 w/[Aqua]/[Sea Animal] in any trait)>
//!   Inherited Effect: [End of Attack] [Once Per Turn] You may play 1 level 4
//!   or lower Digimon card with [Aqua] or [Sea Animal] in any of its traits
//!   from this Digimon's digivolution cards without paying the cost.

#![allow(dead_code, unused_imports, unused_variables, unused_mut)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT22-024";

fn digimon(id: &str, name: &str, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Blue];
    c.play_cost = 4;
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT22-024 YAML loads")
        .add_card(tamer("YAO", "Yao Qinglan"))
        .add_card(digimon("SANGO", "Sangomon", 3, 1000, &["Mollusk", "Aquatic"]))
        .add_card(digimon("SHELL", "Shellmon", 4, 5000, &["Mollusk", "Aquatic"]))
        .add_card(digimon("AQUA-LV4", "SeaDigi4", 4, 5000, &["Sea Animal"]))
        .add_card(digimon("TOP-LV6", "TopSix", 6, 11000, &["Aquatic"]))
        .add_card(digimon("OPP-DIGI", "OppDigi", 3, 2000, &["Beast"]))
        .add_card(digimon("FILL", "Filler", 3, 2000, &["Beast"]))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .security(1, &["FILL"; 3])
        .memory(10)
}

#[test]
fn bt22_024_hand_main_places_shellmon_under_sangomon_and_digivolves_for_cost_3() {
    let mut r = base().hand(0, &[ID]).start();
    r.place_on_field(0, "YAO", Some(0));
    let sango = r.place_on_field(0, "SANGO", Some(0));
    r.inject_trash(0, "SHELL");
    let mem_before = r.memory();

    assert!(r.game.activate_hand_main(0, 0), "[Hand][Main] must activate");
    r.auto_resolve().expect("resolve trash pick + sangomon pick + digivolve");

    let perm = &r.game.players[0].battle_area[sango.index as usize];
    assert_eq!(perm.top_card().card_id(&r.game.card_data), ID);
    assert_eq!(perm.card_sources[0].card_id(&r.game.card_data), "SHELL");
    assert_eq!(mem_before - r.memory(), 3, "digivolution cost must be 3");
}

#[test]
fn bt22_024_hand_main_blocked_without_yao_or_shellmon_in_trash() {
    // Missing Yao Qinglan.
    let mut r = base().hand(0, &[ID]).start();
    r.place_on_field(0, "SANGO", Some(0));
    r.inject_trash(0, "SHELL");
    assert!(!r.game.activate_hand_main(0, 0), "requires [Yao Qinglan]");

    // Missing Shellmon in trash.
    let mut r = base().hand(0, &[ID]).start();
    r.place_on_field(0, "YAO", Some(0));
    r.place_on_field(0, "SANGO", Some(0));
    assert!(!r.game.activate_hand_main(0, 0), "requires [Shellmon] in trash");
}

#[test]
fn bt22_024_decode_and_inherited_end_of_attack_play_aqua_source() {
    // Decode Lv.4 Aqua source on effect deletion.
    let mut r = base().start();
    let stack = r.place_stack(0, &["AQUA-LV4", ID]);
    r.game.delete_permanent_with_effects(stack);
    r.game.drain_effect_queue();
    assert!(r.pending_is_optional());
    r.accept_optional_trigger().unwrap();
    r.auto_resolve().unwrap();
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "AQUA-LV4"));

    // Inherited [End of Attack][OPT] plays Lv.4 or lower Aqua source.
    let mut r = base().start();
    r.game.turn_count = 1;
    let attacker = r.place_stack(0, &["AQUA-LV4", ID, "TOP-LV6"]);
    let opp = r.place_on_field(1, "OPP-DIGI", Some(0));
    r.attack_digimon(attacker, opp, false);
    assert!(r.pending_is_optional(), "End of Attack play is optional");
    r.accept_optional_trigger().unwrap();
    r.auto_resolve().unwrap();
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "AQUA-LV4"));
}
