//! BT10-018 Gaossmon — Digimon, Lv.3, Blue, Cost 3, DP 1000, Reptile/Blue Flare.
//!
//! Printed text (data/card_bundles/BT10-018.md):
//!   [On Deletion] You may play 1 level 4 Digimon card with [Blue Flare] in its
//!   traits from your hand suspended without paying its play cost.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::selection::SelectionKind;

fn make_mon(id: &str, name: &str, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn bt10_018_on_deletion_plays_lv4_blue_flare_suspended_free_and_filters_ineligible() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT10-018")
        .expect("BT10-018 YAML loads")
        .add_card(make_mon("BF-LV4", "Greymon", 4, 4000, &["Dinosaur", "Blue Flare"]))
        .add_card(make_mon("BF-LV5", "MetalGreymon", 5, 7000, &["Cyborg", "Blue Flare"]))
        .add_card(make_mon("PLAIN-LV4", "Plain", 4, 4000, &["Beast"]))
        .add_card(make_mon("BIG-OPP", "BigOpp", 6, 12000, &["Beast"]))
        .hand(0, &["BF-LV4", "BF-LV5", "PLAIN-LV4"])
        .deck(0, &["PLAIN-LV4"; 10])
        .deck(1, &["PLAIN-LV4"; 10])
        .memory(5)
        .start();
    r.game.enter_main_phase();

    let gaoss = r.place_on_field(0, "BT10-018", Some(0));
    let opp = r.place_on_field(1, "BIG-OPP", Some(0));
    let mem_before = r.memory();

    let _ = r.battle_digimon(gaoss, opp);
    r.assert_prompt(SelectionKind::Hand, true, 0);
    let ids: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(ids, vec!["BF-LV4"]);

    r.choose_prompt_card("BF-LV4", None).unwrap();
    assert!(r.pending_selection().is_none());
    assert_eq!(r.memory(), mem_before, "played without paying play cost");
    let played = r.game.players[0]
        .battle_area
        .iter()
        .find(|p| p.top_card().card_id(&r.game.card_data) == "BF-LV4")
        .expect("BF-LV4 entered play");
    assert!(played.is_suspended, "must enter play suspended");
}

#[test]
fn bt10_018_on_deletion_may_decline() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT10-018")
        .expect("BT10-018 YAML loads")
        .add_card(make_mon("BF-LV4", "Greymon", 4, 4000, &["Dinosaur", "Blue Flare"]))
        .add_card(make_mon("BIG-OPP", "BigOpp", 6, 12000, &["Beast"]))
        .hand(0, &["BF-LV4"])
        .deck(0, &["BF-LV4"; 10])
        .deck(1, &["BF-LV4"; 10])
        .memory(5)
        .start();
    r.game.enter_main_phase();

    let gaoss = r.place_on_field(0, "BT10-018", Some(0));
    let opp = r.place_on_field(1, "BIG-OPP", Some(0));
    let _ = r.battle_digimon(gaoss, opp);

    r.assert_prompt(SelectionKind::Hand, true, 0);
    r.decline_prompt().unwrap();
    assert!(r.pending_selection().is_none());
    assert_eq!(r.battle_area_size(0), 0);
    assert_eq!(r.hand_size(0), 1);
}
