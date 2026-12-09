//! BT23-004 DemiMeramon — Digi-Egg, Lv.2, Purple. Traits: Flame, LIBERATOR.
//! Inherited: [On Deletion] 1 of your [Ghost] trait Digimon gains <Blocker> and
//! <Retaliation> until your opponent's turn ends.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const ID: &str = "BT23-004";

fn digimon(id: &str, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(4);
    c.dp = Some(4000);
    c.play_cost = 4;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn bt23_004_inherited_on_deletion_grants_blocker_and_retaliation_to_ghost_until_opp_turn_end() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-004 loads")
        .add_card(digimon("CARRIER", &["Ghost"]))
        .add_card(digimon("ALLY-GHOST", &["Ghost"]))
        .add_card(digimon("ALLY-PLAIN", &["Demon"]))
        .add_card(digimon("FILL", &[]))
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(5)
        .start();

    let ally_ghost = r.place_on_field(0, "ALLY-GHOST", Some(0));
    let _ally_plain = r.place_on_field(0, "ALLY-PLAIN", Some(0));
    let carrier = r.place_stack(0, &[ID, "CARRIER"]);

    r.game.delete_permanent_with_effects(carrier);
    r.game.drain_effect_queue();
    let _ = r.auto_resolve();

    assert!(r.game.has_keyword(ally_ghost, Keyword::Blocker));
    assert!(r.game.has_keyword(ally_ghost, Keyword::Retaliation));

    // Persists through opponent's turn, expires when opponent's turn ends.
    r.end_turn(); // P1's turn
    assert!(r.game.has_keyword(ally_ghost, Keyword::Blocker));
    assert!(r.game.has_keyword(ally_ghost, Keyword::Retaliation));
    r.end_turn(); // back to P0
    assert!(!r.game.has_keyword(ally_ghost, Keyword::Blocker));
    assert!(!r.game.has_keyword(ally_ghost, Keyword::Retaliation));
}

#[test]
fn bt23_004_inherited_on_deletion_ignores_non_ghost_allies() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-004 loads")
        .add_card(digimon("CARRIER", &["Ghost"]))
        .add_card(digimon("ALLY-PLAIN", &["Demon"]))
        .add_card(digimon("FILL", &[]))
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(5)
        .start();

    let plain = r.place_on_field(0, "ALLY-PLAIN", Some(0));
    let carrier = r.place_stack(0, &[ID, "CARRIER"]);

    r.game.delete_permanent_with_effects(carrier);
    r.game.drain_effect_queue();
    let _ = r.auto_resolve();

    assert!(!r.game.has_keyword(plain, Keyword::Blocker));
    assert!(!r.game.has_keyword(plain, Keyword::Retaliation));
}
