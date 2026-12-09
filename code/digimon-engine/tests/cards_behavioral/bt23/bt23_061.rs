//! BT23-061 Ghostmon — Digimon, Lv.3, Purple, DP 1000, Cost 3.
//! Traits: Ghost, LIBERATOR.
//! [On Play][On Deletion] 1 of your [Ghost] trait Digimon gains <Blocker> until opponent's turn ends.
//! Inherited: [On Deletion] Gain 1 memory.

use digimon_engine::action::space::ATTACK_START;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const ID: &str = "BT23-061";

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

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-061 loads")
        .add_card(digimon("GHOST-ALLY", &["Ghost"]))
        .add_card(digimon("PLAIN-ALLY", &["Demon"]))
        .add_card(digimon("FILL", &[]))
}

#[test]
fn bt23_061_on_play_grants_blocker_to_ghost_until_opp_turn_end() {
    let mut r = builder()
        .hand(0, &[ID])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start();

    let ally = r.place_on_field(0, "GHOST-ALLY", Some(0));
    let _plain = r.place_on_field(0, "PLAIN-ALLY", Some(0));

    assert!(r.play(0, 0).is_some());
    // Choose GHOST-ALLY (slot 0); Ghostmon itself is also Ghost (slot 2), PLAIN-ALLY is not offered.
    r.execute_action(0, ATTACK_START + ally.index as u16)
        .expect("pick GHOST-ALLY");
    let _ = r.auto_resolve();

    assert!(r.game.has_keyword(ally, Keyword::Blocker));
    r.end_turn(); // P1's turn
    assert!(r.game.has_keyword(ally, Keyword::Blocker));
    r.end_turn(); // P0's turn
    assert!(!r.game.has_keyword(ally, Keyword::Blocker));
}

#[test]
fn bt23_061_on_deletion_grants_blocker_and_inherited_gains_1_memory() {
    let mut r = builder()
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(3)
        .start();

    let ally = r.place_on_field(0, "GHOST-ALLY", Some(0));
    let ghost = r.place_on_field(0, ID, Some(0));
    r.game.delete_permanent_with_effects(ghost);
    r.game.drain_effect_queue();
    let _ = r.auto_resolve();
    assert!(r.game.has_keyword(ally, Keyword::Blocker));

    // Inherited [On Deletion] gains 1 memory
    let mem_before = r.memory();
    let stacked = r.place_stack(0, &[ID, "PLAIN-ALLY"]);
    r.game.delete_permanent_with_effects(stacked);
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), mem_before + 1);
}
