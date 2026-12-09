//! BT20-088 Violet Inboots — Tamer, Purple, Cost 3 (LIBERATOR).
//!
//! - [Start of Your Main Phase] If your opponent has a Digimon, gain 1 memory.
//! - [Your Turn] When any of your [Ghost] trait Digimon are deleted, by
//!   suspending this Tamer, 1 of your Digimon may digivolve into a Digimon card
//!   with the [Ghost] trait in the hand with the digivolution cost reduced by 2.
//! - [Security] Play this card without paying the cost.

use digimon_engine::action::space::ATTACK_START;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT20-088";

fn digi(id: &str, name: &str, lv: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(lv);
    c.dp = Some(4000);
    c.colors = vec![CardColor::Purple];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn evo_ghost(id: &str, name: &str, lv: u8, from_lv: u8, cost: u16) -> CardData {
    let mut c = digi(id, name, lv, &["Ghost"]);
    c.evo_costs = vec![EvoCost {
        card_color: CardColor::Purple as u8,
        level: from_lv,
        memory_cost: cost,
    }];
    c
}

#[test]
fn bt20_088_start_of_main_gains_1_memory_only_if_opponent_has_digimon() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-088 production YAML")
        .add_card(digi("OPP", "Opp", 3, &[]))
        .add_card(digi("FILL", "Filler", 3, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(2)
        .start();
    r.skip_mulligan();
    let t = r.place_on_field(0, ID, Some(0));

    // No opponent Digimon -> no memory gain.
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(t),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 2);

    // Opponent has a Digimon -> +1 memory.
    r.place_on_field(1, "OPP", Some(0));
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(t),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 3);
}

#[test]
fn bt20_088_your_turn_ghost_deletion_suspends_tamer_and_digivolves_for_2_less() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-088 production YAML")
        .add_card(digi("DOOMED", "Ghostmon", 3, &["Ghost"]))
        .add_card(digi("BASE", "Ghostmon 2", 3, &["Ghost"]))
        .add_card(evo_ghost("EVO-GHOST", "Bakemon", 4, 3, 3))
        .add_card(digi("FILL", "Filler", 3, &[]))
        .hand(0, &["EVO-GHOST"])
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let t = r.place_on_field(0, ID, Some(0));
    let doomed = r.place_on_field(0, "DOOMED", Some(0));
    let _base = r.place_on_field(0, "BASE", Some(0));

    r.game
        .delete_permanent_with_cause(doomed, ReplacementCause::OwnEffect);
    r.game.drain_effect_queue();

    r.accept_optional_trigger().expect("suspend Violet Inboots");
    assert!(r.game.players[0].battle_area[t.index as usize].is_suspended);

    // BASE shifted to index 1 after DOOMED was deleted.
    let base_idx = r.game.players[0]
        .battle_area
        .iter()
        .position(|p| p.top_card().card_id(&r.game.card_data) == "BASE")
        .expect("BASE on field");
    r.execute_action(0, ATTACK_START + base_idx as u16)
        .expect("choose BASE to digivolve");
    r.choose_prompt_card("EVO-GHOST", None)
        .expect("choose Ghost evo");
    r.auto_resolve().expect("finish");

    // Printed evo cost 3 - 2 = 1 -> memory 5 - 1 = 4.
    assert_eq!(r.memory(), 4);
    assert_eq!(
        r.game.players[0].battle_area[base_idx]
            .top_card()
            .card_id(&r.game.card_data),
        "EVO-GHOST"
    );
}

#[test]
fn bt20_088_security_plays_self_free() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT20-088 production YAML")
        .add_card(digi("ATK", "Attacker", 4, &[]))
        .add_card(digi("FILL", "Filler", 3, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .security(1, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 2;
    r.game.current_phase = GamePhase::Main;

    let atk = r.place_on_field(0, "ATK", Some(1));
    let _ = r.attack_player(atk, 1, false);
    r.auto_resolve().expect("finish");
    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == ID));
}
