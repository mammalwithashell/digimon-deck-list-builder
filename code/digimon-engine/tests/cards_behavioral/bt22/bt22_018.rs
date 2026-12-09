//! BT22-018 Sangomon — Digimon, Lv.3, Blue, DP 1000, Cost 3.
//! Traits: Mollusk, LIBERATOR, Aquatic (Rule).
//!
//! Printed text (official Bandai DB bundle data/card_bundles/BT22-018.md):
//!   [On Play] By placing this Digimon as the bottom digivolution card of any
//!   of your other Digimon with [Aqua] or [Sea Animal] in any of their traits,
//!   until your opponent's turn ends, that Digimon gains <Blocker> and can't
//!   be deleted in battle. (Rule) Trait: Has [Aquatic] Type.
//!   Inherited Effect: <Jamming>

#![allow(dead_code, unused_imports, unused_variables, unused_mut)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword, ModifierType};

const ID: &str = "BT22-018";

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
        .expect("BT22-018 YAML loads")
        .add_card(digimon("AQUA-HOST", 4, 5000, &["Aquatic"]))
        .add_card(digimon("SEA-HOST", 4, 5000, &["Sea Animal"]))
        .add_card(digimon("PLAIN-HOST", 4, 5000, &["Beast"]))
        .add_card(digimon("FILL", 3, 2000, &["Beast"]))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
}

#[test]
fn bt22_018_has_aquatic_rule_trait_and_inherited_jamming() {
    let mut r = base().start();
    let card = r.compiled_card(ID).expect("compiled");
    assert!(card.traits.iter().any(|t| t == "Aquatic"), "(Rule) Aquatic trait");

    let host = r.place_stack(0, &[ID, "PLAIN-HOST"]);
    assert!(
        r.game.has_keyword(host, Keyword::Jamming),
        "inherited <Jamming> must be active while Sangomon is a source"
    );
}

#[test]
fn bt22_018_on_play_tucks_self_under_other_aqua_digimon_and_grants_blocker_and_battle_protection() {
    let mut r = base().hand(0, &[ID]).start();
    // Place host AFTER another permanent or verify compaction works cleanly.
    let _host = r.place_on_field(0, "AQUA-HOST", Some(0));
    r.play(0, 0).expect("play Sangomon");

    assert!(r.pending_is_optional(), "'By placing' is opt-in");
    r.accept_optional_trigger().expect("accept tuck");
    r.auto_resolve().expect("resolve target pick");

    // Sangomon left the field and became the bottom source of AQUA-HOST.
    assert_eq!(r.battle_area_size(0), 1);
    let surviving = r.perm_handle(0, 0);
    let perm = &r.game.players[0].battle_area[0];
    assert_eq!(perm.top_card().card_id(&r.game.card_data), "AQUA-HOST");
    assert_eq!(perm.card_sources[0].card_id(&r.game.card_data), ID);
    assert!(r.game.has_keyword(surviving, Keyword::Blocker));
    assert!(r.modifiers().has(surviving, ModifierType::CannotBeDestroyedByBattle));
}

#[test]
fn bt22_018_on_play_decline_or_no_other_aqua_host_leaves_sangomon_on_field() {
    // Decline keeps Sangomon on field and grants nothing.
    let mut r = base().hand(0, &[ID]).start();
    let host = r.place_on_field(0, "SEA-HOST", Some(0));
    r.play(0, 0).expect("play Sangomon");
    assert!(r.pending_is_optional());
    r.decline_optional_trigger().expect("decline");
    r.auto_resolve().unwrap();
    assert_eq!(r.battle_area_size(0), 2);
    assert!(!r.game.has_keyword(host, Keyword::Blocker));
    assert!(!r.modifiers().has(host, ModifierType::CannotBeDestroyedByBattle));

    // Only non-Aqua/Sea Animal ally on field -> no prompt offered (cannot target self or plain host).
    let mut r = base().hand(0, &[ID]).start();
    r.place_on_field(0, "PLAIN-HOST", Some(0));
    r.play(0, 0).expect("play Sangomon");
    assert!(
        r.pending_selection().is_none(),
        "must not offer prompt when no OTHER [Aqua]/[Sea Animal] Digimon exists"
    );
    assert_eq!(r.battle_area_size(0), 2);
}
