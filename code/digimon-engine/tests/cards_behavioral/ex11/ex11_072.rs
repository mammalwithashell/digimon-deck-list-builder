//! EX11-072 Unique Emblem: Guardian Vortex — Option, Green, Cost 3
//! (Vortex Warriors, LIBERATOR).
//!
//! Printed:
//! - [Main] You may play 1 [Pteromon], [Muchomon] or [Shoto Kazama] from your
//!   hand or trash without paying the cost. Then, place this card in the battle
//!   area.
//! - [Your Turn] When any of your [Shoto Kazama]s suspend, <Delay>.
//!   ・1 of your Digimon with [Avian] or [Bird] in any of its traits or the
//!     [Vortex Warriors] trait may digivolve into a [Bird Dragon] and [LIBERATOR]
//!     trait Digimon card in the hand with the digivolution cost reduced by 3.
//! - [Security] Activate this card's [Main] effects.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::selection::SelectionKind;

const ID: &str = "EX11-072";

fn digimon(id: &str, name: &str, level: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.level = Some(level);
    c.dp = Some(4000);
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
fn ex11_072_main_plays_pteromon_from_trash_free_and_places_self_in_battle_area() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-072 YAML loads")
        .add_card(digimon("PTERO", "Pteromon", 3, &["Bird Dragon", "LIBERATOR"]))
        .add_card(tamer("SHOTO", "Shoto Kazama"))
        .add_card(digimon("OTHER", "Other", 3, &["Beast"]))
        .hand(0, &[ID, "OTHER"])
        .deck(0, &["OTHER"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    // Green source on field so Green Option color requirement is satisfied.
    r.place_on_field(0, "SHOTO", Some(0));
    r.inject_trash(0, "PTERO");

    r.set_phase(digimon_engine::enums::GamePhase::Main);
    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid, "Guardian Vortex used");
    let v = r.pending_selection_view().expect("union hand/trash pick");
    assert!(v.is_optional);
    let picks: Vec<u16> = v.valid_action_ids.iter().copied().filter(|&a| a != PASS).collect();
    assert_eq!(picks.len(), 1, "only Pteromon in trash qualifies");
    r.execute_action(0, picks[0]).unwrap();

    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "PTERO"));
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == ID));
}

#[test]
fn ex11_072_delay_on_shoto_suspend_digivolves_bird_into_bird_dragon_liberator_at_minus_3() {
    let mut evo_both = digimon("GALE-BOTH", "Galemon", 4, &["Bird Dragon", "LIBERATOR"]);
    evo_both.evo_costs = vec![EvoCost {
        card_color: CardColor::Green as u8,
        level: 3,
        memory_cost: 4,
    }];
    let mut evo_only_bd = digimon("GALE-NO-LIB", "OldBird", 4, &["Bird Dragon"]);
    evo_only_bd.evo_costs = vec![EvoCost {
        card_color: CardColor::Green as u8,
        level: 3,
        memory_cost: 4,
    }];

    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-072 YAML loads")
        .add_card(digimon("PTERO", "Pteromon", 3, &["Bird Dragon", "LIBERATOR"]))
        .add_card(tamer("SHOTO", "Shoto Kazama"))
        .add_card(evo_both)
        .add_card(evo_only_bd)
        .hand(0, &[ID, "GALE-BOTH", "GALE-NO-LIB"])
        .deck(0, &["PTERO"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.set_phase(digimon_engine::enums::GamePhase::Main);

    let shoto = r.place_on_field(0, "SHOTO", Some(1));
    let ptero = r.place_on_field(0, "PTERO", Some(1));
    // Play Guardian Vortex on turn 1 so OptionState::Delayed is armed, then advance to turn 3.
    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid, "Guardian Vortex placed as Delay");
    r.game.turn_count = 3;
    r.game.memory = 10;
    let mem_before = r.memory();

    r.game.suspend_with_cause(shoto, true);

    if matches!(
        r.pending_kind(),
        Some(SelectionKind::TriggerOrder | SelectionKind::Replacement)
    ) {
        r.accept_optional_trigger().unwrap();
    }
    // Select Pteromon to digivolve.
    let v1 = r.pending_selection_view().expect("host pick");
    assert_eq!(v1.kind, SelectionKind::OwnField);
    let pick_host = *v1.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick_host).unwrap();

    // Only GALE-BOTH (both Bird Dragon AND LIBERATOR) is offered; GALE-NO-LIB excluded.
    let v2 = r.pending_selection_view().expect("hand evo pick");
    assert_eq!(v2.kind, SelectionKind::Hand);
    let evo_picks: Vec<u16> = v2.valid_action_ids.iter().copied().filter(|&a| a != PASS).collect();
    assert_eq!(evo_picks.len(), 1, "must require BOTH [Bird Dragon] and [LIBERATOR]");
    r.execute_action(0, evo_picks[0]).unwrap();

    let _ = ptero;
    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "GALE-BOTH"),
        "Pteromon digivolved into GALE-BOTH"
    );
    assert_eq!(mem_before - r.memory(), 1, "cost 4 reduced by 3 = 1");
}

#[test]
fn ex11_072_security_activates_main_and_places_self_in_battle_area() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-072 YAML loads")
        .add_card(digimon("ATK", "Attacker", 5, &["Beast"]))
        .add_card(tamer("SHOTO", "Shoto Kazama"))
        .hand(1, &["SHOTO"])
        .security(1, &[ID])
        .deck(1, &["ATK"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    let atk = r.place_on_field(0, "ATK", Some(0));
    r.attack_player(atk, 1, false);

    if let Some(v) = r.pending_selection_view() {
        let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
        r.execute_action(1, pick).unwrap();
    }

    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "SHOTO"));
    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == ID));
}
