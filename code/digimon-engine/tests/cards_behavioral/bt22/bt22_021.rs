//! BT22-021 Shellmon — Digimon, Lv.4, Blue, DP 5000, Cost 5.
//! Traits: Mollusk, LIBERATOR, Aquatic (Rule).
//!
//! Printed text (official Bandai DB bundle data/card_bundles/BT22-021.md):
//!   <Decode (Lv.3 w/[Aqua]/[Sea Animal] in any trait)>
//!   [On Play] [When Digivolving] You may place 1 level 5 or lower Digimon card
//!   with [Aqua] or [Sea Animal] in any of its traits from your hand as any of
//!   your Digimon's bottom digivolution card. (Rule) Trait: Has [Aquatic] Type.
//!   Inherited Effect: <Jamming>

#![allow(dead_code, unused_imports, unused_variables, unused_mut)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const ID: &str = "BT22-021";

fn digimon(id: &str, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT22-021 YAML loads")
        .add_card(digimon("AQUA-LV3", 3, 2000, &["Aquatic"]))
        .add_card(digimon("SEA-LV5", 5, 7000, &["Sea Animal"]))
        .add_card(digimon("AQUA-LV6", 6, 11000, &["Aquatic"]))
        .add_card(digimon("PLAIN-LV3", 3, 2000, &["Beast"]))
        .add_card(digimon("FILL", 3, 2000, &["Beast"]))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
}

#[test]
fn bt22_021_on_play_places_lv5_or_lower_aqua_card_from_hand_under_own_digimon() {
    let mut r = base().hand(0, &[ID, "SEA-LV5", "AQUA-LV6", "PLAIN-LV3"]).start();
    r.play(0, 0).expect("play Shellmon");

    assert!(r.pending_is_optional());
    r.accept_optional_trigger().expect("accept optional placement");
    // Only SEA-LV5 qualifies (AQUA-LV6 > Lv.5; PLAIN-LV3 lacks Aqua/Sea Animal).
    let v = r.pending_selection_view().expect("hand pick");
    assert_eq!(v.valid_action_ids.len(), 1);
    r.execute_action(0, v.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    let shellmon = &r.game.players[0].battle_area[0];
    assert_eq!(shellmon.card_sources[0].card_id(&r.game.card_data), "SEA-LV5");
}

#[test]
fn bt22_021_decode_plays_lv3_aqua_source_when_leaving_outside_battle() {
    let mut r = base().start();
    let stack = r.place_stack(0, &["AQUA-LV3", ID]);

    // Effect deletion is non-battle -> Decode triggers.
    r.game.delete_permanent_with_effects(stack);
    r.game.drain_effect_queue();
    assert!(r.pending_is_optional(), "Decode is optional");
    r.accept_optional_trigger().expect("accept Decode");
    r.auto_resolve().unwrap();

    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "AQUA-LV3"),
        "Decode must play the Lv.3 Aqua source without paying the cost"
    );
}

#[test]
fn bt22_021_inherited_jamming_and_aquatic_rule_trait() {
    let mut r = base().start();
    let card = r.compiled_card(ID).expect("compiled");
    assert!(card.traits.iter().any(|t| t == "Aquatic"));
    let host = r.place_stack(0, &[ID, "SEA-LV5"]);
    assert!(r.game.has_keyword(host, Keyword::Jamming));
}
