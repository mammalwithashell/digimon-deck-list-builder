//! RB1-014 Thetismon — Digimon, Lv.5, Blue, DP 7000, Cost 7.
//!
//! Printed:
//!   [When Digivolving] You may trash up to 2 blue cards in your hand. For each
//!   one, you may trash any 1 card under your opponent's Digimon or Tamers.
//!   Then, until the end of your opponent's turn, 1 of their Digimon or Tamers
//!   without cards under it can't suspend.
//!   Inherited: [End of Attack] [Once Per Turn] By returning 3 cards with
//!   [Jellymon] in their texts from your trash to the bottom of the deck in any
//!   order, unsuspend this Digimon.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, ModifierType};
use digimon_engine::selection::TriggerSource;

const ID: &str = "RB1-014";

fn digimon(id: &str, name: &str, color: CardColor, lv: u8, text: &str) -> CardData {
    let mut c = make_test_card_with_level(id, name, lv);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.dp = Some(5000);
    c.effect_text = text.to_string();
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card_with_level(id, name, 0);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Blue];
    c.level = None;
    c.dp = None;
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("RB1-014 compiles")
        .add_card(digimon("BLUE4", "TeslaJellymon", CardColor::Blue, 4, "[Jellymon]"))
        .add_card(digimon("BLUE6", "Amphimon", CardColor::Blue, 6, "[Jellymon]"))
        .add_card(digimon("BLUE-H1", "Blue A", CardColor::Blue, 3, "[Jellymon]"))
        .add_card(digimon("BLUE-H2", "Blue B", CardColor::Blue, 3, "[Jellymon]"))
        .add_card(digimon("RED-H", "Red Card", CardColor::Red, 3, ""))
        .add_card(digimon("OPP-SRC", "Opp Src", CardColor::Red, 3, ""))
        .add_card(digimon("OPP-DIGI", "Opp Digi", CardColor::Red, 4, ""))
        .add_card(tamer("OPP-TAMER", "Opp Tamer"))
        .deck(0, &["RED-H"; 6])
        .deck(1, &["RED-H"; 6])
        .memory(10)
}

#[test]
fn rb1_014_wd_trashes_blue_hand_strips_tamer_source_and_locks_suspend() {
    let mut r = base().hand(0, &[ID, "BLUE-H1", "RED-H"]).start();
    r.skip_mulligan();
    let host = r.place_on_field(0, "BLUE4", Some(0));
    let opp_tamer = r.place_stack(1, &["OPP-SRC", "OPP-TAMER"]);

    r.game.decode_action(encode_digivolve(0, host.index as u16), 0);
    // Trash 1 blue card (RED-H is excluded; deck top RED-H drawn for digivolve is red).
    r.choose_prompt_card("BLUE-H1", None).unwrap();
    // Choose opponent's Tamer to strip its tucked source.
    r.choose_prompt_card("OPP-TAMER", None).unwrap();
    r.choose_prompt_card("OPP-SRC", None).unwrap();
    // Now opp_tamer has 0 cards under it -> mandatory CannotSuspend target.
    r.choose_prompt_card("OPP-TAMER", None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.game.players[1].battle_area[opp_tamer.index as usize].card_sources.len(), 1);
    assert!(
        r.modifiers().has(opp_tamer, ModifierType::CannotSuspend),
        "opponent Tamer without cards under it must receive CannotSuspend"
    );
}

#[test]
fn rb1_014_inherited_end_of_attack_returns_3_jellymon_text_to_unsuspend() {
    let mut r = base().start();
    r.skip_mulligan();
    let host = r.place_stack(0, &[ID, "BLUE6"]);
    r.game.players[0].battle_area[host.index as usize].is_suspended = true;
    r.inject_trash(0, "BLUE4");
    r.inject_trash(0, "BLUE-H1");
    r.inject_trash(0, "BLUE-H2");
    let deck_before = r.deck_size(0);

    r.game
        .enqueue_triggered(EffectTiming::EndOfAttack, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();
    assert!(r.pending_is_optional());
    r.accept_optional_trigger().unwrap();
    r.choose_prompt_card("BLUE4", None).unwrap();
    r.choose_prompt_card("BLUE-H1", None).unwrap();
    r.choose_prompt_card("BLUE-H2", None).unwrap();
    r.auto_resolve().unwrap();

    assert!(!r.game.players[0].battle_area[host.index as usize].is_suspended);
    assert_eq!(r.trash_size(0), 0);
    assert_eq!(r.deck_size(0), deck_before + 3);
}
