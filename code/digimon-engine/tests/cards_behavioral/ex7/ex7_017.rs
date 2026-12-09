//! EX7-017 SnowAgumon — Digimon, Lv.3, Blue, Cost 3, DP 2000, Dinosaur/Ice-Snow.
//!
//! Printed text (data/card_bundles/EX7-017.md):
//!   <Iceclad> (Other than against Security Digimon, compare the number of
//!   digivolution cards instead of DP in this Digimon's battles.)
//!   (Rule) Trait: Has [Ice-Snow] Type.
//!   Inherited Effect:
//!   [When Attacking] [Once Per Turn] Trash the top digivolution card of 1 of
//!   your opponent's Digimon.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};
use digimon_engine::selection::SelectionKind;

fn mon(id: &str, name: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.level = Some(level);
    c.dp = Some(dp);
    c
}

#[test]
fn ex7_017_has_iceclad_and_ice_snow_rule_trait() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX7-017")
        .expect("EX7-017 YAML loads")
        .add_card(mon("PAD", "Pad", 3, 1000))
        .deck(0, &["PAD"; 5])
        .deck(1, &["PAD"; 5])
        .start();
    r.game.enter_main_phase();

    let snow = r.place_on_field(0, "EX7-017", Some(0));
    assert!(r.game.has_keyword(snow, Keyword::Iceclad));
    let compiled = r.compiled_card("EX7-017").unwrap();
    assert!(compiled.traits.contains(&"Ice-Snow".to_string()));
}

#[test]
fn ex7_017_inherited_trashes_top_digivolution_card_once_per_turn() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX7-017")
        .expect("EX7-017 YAML loads")
        .add_card(mon("ATK", "Attacker", 4, 8000))
        .add_card(mon("S1", "Source1", 2, 1000))
        .add_card(mon("S2", "Source2", 3, 2000))
        .add_card(mon("OPP-TOP", "OppTop", 4, 5000))
        .deck(0, &["S1"; 5])
        .deck(1, &["S1"; 5])
        .security(1, &["S1"; 3])
        .memory(5)
        .start();
    r.game.enter_main_phase();

    let attacker = r.place_stack(0, &["EX7-017", "ATK"]);
    let opp = r.place_stack(1, &["S1", "S2", "OPP-TOP"]);

    let _ = r.attack_player(attacker, 1, false);
    r.assert_prompt(SelectionKind::OppField, false, 0);
    r.choose_prompt_card("OPP-TOP", None).unwrap();
    assert!(r.pending_selection().is_none());

    // Top digivolution card (S2, directly below OPP-TOP) was trashed; S1 + OPP-TOP remain.
    let stack = &r.game.players[1].battle_area[opp.index as usize].card_sources;
    assert_eq!(stack.len(), 2);
    assert_eq!(stack[0].card_id(&r.game.card_data), "S1");
    assert_eq!(stack[1].card_id(&r.game.card_data), "OPP-TOP");

    // Second attack on the same turn -> Once Per Turn prevents a second trash.
    r.game.players[0].battle_area[attacker.index as usize].is_suspended = false;
    let _ = r.attack_player(attacker, 1, false);
    assert!(r.pending_selection().is_none());
    assert_eq!(
        r.game.players[1].battle_area[opp.index as usize]
            .card_sources
            .len(),
        2
    );
}
