//! BT23-065 Phantomon — Digimon, Lv.5, Purple, DP 7000, Cost 7.
//! Traits: Ghost, LIBERATOR.
//! [Hand][Main] If you have [Violet Inboots], place 1 [Bakemon] from trash under your [Ghostmon]
//!   and digivolve it into this card for cost 3 ignoring digivolution requirements.
//! [On Deletion] May free-play 1 Lv.4 or lower [Ghost] Digimon from trash.
//! Inherited: [On Deletion] May free-play 1 Lv.4 or lower [Ghost] Digimon from trash.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT23-065";

fn digimon(id: &str, name: &str, lv: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(lv);
    c.dp = Some(1000 * lv as i32);
    c.play_cost = lv as u16;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Purple];
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-065 loads")
        .add_card(tamer("VIOLET", "Violet Inboots"))
        .add_card(digimon("GHOSTMON", "Ghostmon", 3, &["Ghost", "LIBERATOR"]))
        .add_card(digimon("BAKEMON", "Bakemon", 4, &["Ghost", "LIBERATOR"]))
        .add_card(digimon("GHOST-LV5", "BigGhost", 5, &["Ghost"]))
        .add_card(digimon("DEMON-LV4", "Devimon", 4, &["Demon"]))
        .add_card(digimon("TOP-LV6", "Necromon", 6, &["Ghost"]))
        .add_card(digimon("FILL", "Filler", 3, &[]))
}

#[test]
fn bt23_065_hand_main_places_bakemon_under_ghostmon_and_digivolves_for_3() {
    let mut r = builder()
        .hand(0, &[ID])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(6)
        .start();

    r.place_on_field(0, "VIOLET", Some(0));
    let ghost = r.place_on_field(0, "GHOSTMON", Some(0));
    r.inject_trash(0, "BAKEMON");

    let mem_before = r.memory();
    assert!(r.game.activate_hand_main(0, 0));
    let _ = r.auto_resolve();

    // Paid cost 3; Ghostmon became Phantomon with [BAKEMON, GHOSTMON, BT23-065].
    assert_eq!(r.memory(), mem_before - 3);
    let stack: Vec<&str> = r.game.players[0].battle_area[ghost.index as usize]
        .card_sources
        .iter()
        .map(|c| c.card_id(&r.game.card_data))
        .collect();
    assert_eq!(stack, vec!["BAKEMON", "GHOSTMON", ID]);
}

#[test]
fn bt23_065_hand_main_blocked_without_violet_inboots() {
    let mut r = builder()
        .hand(0, &[ID])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(6)
        .start();

    r.place_on_field(0, "GHOSTMON", Some(0));
    r.inject_trash(0, "BAKEMON");
    assert!(!r.game.activate_hand_main(0, 0), "requires Violet Inboots");
}

#[test]
fn bt23_065_on_deletion_and_inherited_on_deletion_play_lv4_or_lower_ghost_from_trash() {
    let mut r = builder()
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(5)
        .start();

    r.inject_trash(0, "BAKEMON");
    r.inject_trash(0, "GHOST-LV5");
    r.inject_trash(0, "DEMON-LV4");

    let p = r.place_on_field(0, ID, Some(0));
    r.game.delete_permanent_with_effects(p);
    r.game.drain_effect_queue();

    // Only BAKEMON (Lv.4 Ghost) is offered; GHOST-LV5 (>4) and DEMON-LV4 (non-Ghost) excluded.
    let cands: Vec<String> = r.prompt_card_candidates().into_iter().map(|(_, id)| id).collect();
    assert_eq!(cands, vec!["BAKEMON".to_string()]);
    r.choose_prompt_card("BAKEMON", None).expect("play BAKEMON");
    let _ = r.auto_resolve();
    assert_eq!(r.battle_area_size(0), 1);

    // Inherited On Deletion also plays Lv.4 or lower Ghost from trash.
    r.inject_trash(0, "GHOSTMON");
    let stacked = r.place_stack(0, &[ID, "TOP-LV6"]);
    r.game.delete_permanent_with_effects(stacked);
    r.game.drain_effect_queue();
    r.choose_prompt_card("GHOSTMON", None).expect("inherited play GHOSTMON");
    let _ = r.auto_resolve();
    assert_eq!(r.battle_area_size(0), 2);
}
