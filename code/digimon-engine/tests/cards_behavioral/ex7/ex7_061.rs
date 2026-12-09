//! EX7-061 Lilithmon (X Antibody) — Digimon, Lv.6, Purple, Cost 12, DP 12000.
//!
//! Printed text (data/card_bundles/EX7-061.md):
//!   [Digivolve] [Lilithmon]: Cost 1
//!   [All Turns] [Once Per Turn] When this Digimon would leave the battle area
//!   other than in battle, if [Lilithmon] or [X Antibody] is in this Digimon's
//!   digivolution cards, by deleting 1 other Digimon, it doesn't leave.
//!   [All Turns] [Once Per Turn] When other Digimon are deleted, if it's your
//!   turn, you may play 1 level 4 or lower purple Digimon card from your trash
//!   without paying the cost. If it's your opponent's, trash their top security card.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::SelectionKind;

fn mon(id: &str, name: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 4;
    c
}

#[test]
fn ex7_061_alt_digivolve_from_lilithmon_costs_one_and_replacement_prevents_leave_by_deleting_other()
{
    let mut r = DebugRunner::builder()
        .dsl_card("EX7-061")
        .expect("EX7-061 YAML loads")
        .add_card(mon("LILITH", "Lilithmon", CardColor::Purple, 6, 11000))
        .add_card(mon("SAC", "Sacrifice", CardColor::Purple, 3, 2000))
        .hand(0, &["EX7-061"])
        .deck(0, &["SAC"; 5])
        .deck(1, &["SAC"; 5])
        .memory(6)
        .start();
    r.game.enter_main_phase();

    let base = r.place_on_field(0, "LILITH", Some(0));
    r.place_on_field(1, "SAC", Some(0));
    r.game
        .decode_action(encode_digivolve(0, base.index as u16), 0);
    assert_eq!(r.memory(), 5, "alt digivolve from [Lilithmon] costs 1");

    // Attempt effect deletion on Lilithmon (X Antibody) -> replacement offered.
    r.game
        .delete_permanent_with_cause(base, ReplacementCause::OpponentEffect);
    r.assert_prompt(SelectionKind::Replacement, true, 0);
    r.accept_optional_trigger().unwrap();
    r.assert_prompt(SelectionKind::AnyField, true, 0);
    let ids: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(ids, vec!["SAC"], "only other Digimon may be deleted");
    r.choose_prompt_card("SAC", None).unwrap();
    assert!(r.pending_selection().is_none());

    assert_eq!(r.battle_area_size(0), 1, "Lilithmon (X Antibody) stayed on field");
    assert_eq!(r.battle_area_size(1), 0, "the other Digimon was deleted");
}

#[test]
fn ex7_061_replacement_does_not_trigger_in_battle_or_without_source() {
    // No [Lilithmon] or [X Antibody] source -> leaves immediately.
    let mut r = DebugRunner::builder()
        .dsl_card("EX7-061")
        .expect("EX7-061 YAML loads")
        .add_card(mon("SAC", "Sacrifice", CardColor::Purple, 3, 2000))
        .deck(0, &["SAC"; 5])
        .deck(1, &["SAC"; 5])
        .start();
    r.game.enter_main_phase();

    let solo = r.place_on_field(0, "EX7-061", Some(0));
    r.place_on_field(1, "SAC", Some(0));
    r.game
        .delete_permanent_with_cause(solo, ReplacementCause::OpponentEffect);
    assert!(r.pending_selection().is_none());
    assert_eq!(r.battle_area_size(0), 0);
}

#[test]
fn ex7_061_on_other_deletion_plays_purple_lv4_from_trash_on_your_turn_and_trashes_security_on_opp_turn()
{
    // Your turn: play Lv.4- purple Digimon from trash free.
    {
        let mut r = DebugRunner::builder()
            .dsl_card("EX7-061")
            .expect("EX7-061 YAML loads")
            .add_card(mon("PURP4", "PurpleLv4", CardColor::Purple, 4, 4000))
            .add_card(mon("PURP5", "PurpleLv5", CardColor::Purple, 5, 7000))
            .add_card(mon("RED4", "RedLv4", CardColor::Red, 4, 4000))
            .add_card(mon("VICTIM", "Victim", CardColor::Purple, 3, 2000))
            .deck(0, &["VICTIM"; 5])
            .deck(1, &["VICTIM"; 5])
            .memory(5)
            .start();
        r.game.enter_main_phase();

        r.place_on_field(0, "EX7-061", Some(0));
        let victim = r.place_on_field(1, "VICTIM", Some(0));
        r.inject_trash(0, "PURP4");
        r.inject_trash(0, "PURP5");
        r.inject_trash(0, "RED4");

        r.game.delete_permanent_with_effects(victim);
        r.game.drain_effect_queue();
        r.assert_prompt(SelectionKind::Trash, true, 0);
        let ids: Vec<String> = r
            .prompt_card_candidates()
            .into_iter()
            .map(|(_, id)| id)
            .collect();
        assert_eq!(ids, vec!["PURP4"]);
        r.choose_prompt_card("PURP4", None).unwrap();
        assert!(r.pending_selection().is_none());
        assert_eq!(r.battle_area_size(0), 2);
    }

    // Opponent's turn: trash opponent's top security card.
    {
        let mut r = DebugRunner::builder()
            .dsl_card("EX7-061")
            .expect("EX7-061 YAML loads")
            .add_card(mon("VICTIM", "Victim", CardColor::Purple, 3, 2000))
            .security(1, &["VICTIM", "VICTIM"])
            .deck(0, &["VICTIM"; 5])
            .deck(1, &["VICTIM"; 5])
            .memory(5)
            .start();
        r.game.enter_main_phase();

        r.place_on_field(0, "EX7-061", Some(0));
        let victim = r.place_on_field(1, "VICTIM", Some(0));
        r.end_turn(); // P0 -> P1 (now opponent's turn)

        r.game.delete_permanent_with_effects(victim);
        r.game.drain_effect_queue();
        assert!(r.pending_selection().is_none());
        assert_eq!(r.security_count(1), 1, "trashed opponent's top security card");
    }
}
