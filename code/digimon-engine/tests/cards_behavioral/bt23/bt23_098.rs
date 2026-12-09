//! BT23-098 Unique Emblem: Soul Banquet — Option, Purple, Cost 3. Traits: LIBERATOR.
//! [Main] May free-play 1 [Ghostmon] or [Violet Inboots] from hand or trash; then place in battle area.
//! [Your Turn] When any of your [Violet Inboots] suspend, <Delay>:
//!   1 [Ghost] Digimon may digivolve into a [Ghost]+[LIBERATOR] Digimon in hand, cost -3.
//! [Security] Activate this card's [Main] effects.

use digimon_engine::action::space::REPLACEMENT_ACCEPT;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT23-098";

fn digimon(id: &str, name: &str, lv: u8, traits: &[&str], evo_cost: u16) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(lv);
    c.dp = Some(1000 * lv as i32);
    c.play_cost = lv as u16;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    if evo_cost > 0 {
        c.evo_costs = vec![EvoCost {
            card_color: 6, // Purple
            level: lv - 1,
            memory_cost: evo_cost,
        }];
    }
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
        .expect("BT23-098 loads")
        .add_card(digimon("GHOSTMON", "Ghostmon", 3, &["Ghost", "LIBERATOR"], 0))
        .add_card(digimon("BAKEMON", "Bakemon", 4, &["Ghost", "LIBERATOR"], 4))
        .add_card(digimon("NON-LIB-GHOST", "OldGhost", 4, &["Ghost"], 3))
        .add_card(tamer("VIOLET", "Violet Inboots"))
        .add_card(digimon("FILL", "Filler", 3, &[], 0))
}

#[test]
fn bt23_098_main_plays_ghostmon_places_delay_and_violet_suspend_triggers_reduced_digivolve() {
    let mut r = builder()
        .hand(0, &[ID, "BAKEMON", "NON-LIB-GHOST"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(10)
        .start();

    let violet = r.place_on_field(0, "VIOLET", Some(0));
    r.inject_trash(0, "GHOSTMON");

    // Use Soul Banquet from hand -> play Ghostmon from trash -> placed in battle area.
    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid);
    r.choose_prompt_card("GHOSTMON", None).expect("play Ghostmon from trash");
    let _ = r.auto_resolve();

    let field_ids: Vec<&str> = r.game.players[0]
        .battle_area
        .iter()
        .map(|p| p.top_card().card_id(&r.game.card_data))
        .collect();
    assert!(field_ids.contains(&"GHOSTMON"));
    assert!(field_ids.contains(&ID));

    // Advance to next own turn so <Delay> is eligible (after placing turn).
    r.end_turn();
    r.end_turn();
    r.game.memory = 5;

    // Suspend Violet Inboots -> <Delay> offered -> Ghostmon digivolves into BAKEMON for 4 - 3 = 1.
    let mem_before = r.memory();
    r.game.suspend(violet);
    r.game.drain_effect_queue();
    r.execute_action(0, REPLACEMENT_ACCEPT).expect("accept Delay");
    // Auto-select Ghostmon (only Ghost Digimon), then pick BAKEMON (NON-LIB-GHOST excluded)
    let _ = r.auto_resolve();

    assert_eq!(r.memory(), mem_before - 1, "evo cost 4 reduced by 3 = 1");
    let field_after: Vec<&str> = r.game.players[0]
        .battle_area
        .iter()
        .map(|p| p.top_card().card_id(&r.game.card_data))
        .collect();
    assert!(field_after.contains(&"BAKEMON"));
    assert!(!field_after.contains(&ID), "Delay trashed Soul Banquet");
}

#[test]
fn bt23_098_security_activates_main_plays_violet_and_places_in_battle_area() {
    let mut r = builder()
        .security(1, &[ID])
        .hand(1, &["VIOLET"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(3)
        .start();

    let atk = r.place_on_field(0, "GHOSTMON", Some(0));
    let _ = r.attack_player(atk, 1, false);
    r.choose_prompt_card("VIOLET", None).expect("play Violet from hand");
    let _ = r.auto_resolve();

    let p1_field: Vec<&str> = r.game.players[1]
        .battle_area
        .iter()
        .map(|p| p.top_card().card_id(&r.game.card_data))
        .collect();
    assert!(p1_field.contains(&"VIOLET"));
    assert!(p1_field.contains(&ID));
}
