//! RB1-031 Arcturusmon — Digimon, Lv.6, Purple, DP 13000, Cost 13.
//!
//! Printed:
//!   [Digivolve] Lv.5 w/[Gammamon] in text: Cost 4
//!   [When Digivolving] You may place 1 Digimon card with [Gammamon] in its
//!   text from your trash as this Digimon's bottom digivolution card. Then, you
//!   may delete 1 Digimon whose level is less than or equal to the number of
//!   cards in this Digimon's digivolution cards.
//!   [On Deletion] You may return 1 Digimon Card from your trash to your hand.
//!   Then, by trashing 1 [Siriusmon] from your hand, you may play 1
//!   [Proximamon] from your hand without paying its cost.
//!   Inherited: [Your Turn] [Once Per Turn] When an opponent's Digimon is
//!   deleted, if this Digimon has [Gammamon] in its text, trash the top card of
//!   your opponent's security stack.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "RB1-031";

fn digimon(id: &str, name: &str, color: CardColor, lv: u8, text: &str) -> CardData {
    let mut c = make_test_card_with_level(id, name, lv);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.dp = Some(6000);
    c.effect_text = text.to_string();
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("RB1-031 compiles")
        .add_card(digimon("GAMMA5", "Canoweissmon", CardColor::Red, 5, "[Gammamon]"))
        .add_card(digimon("GAMMA3", "Gammamon", CardColor::Red, 3, ""))
        .add_card(digimon("SIRIUS", "Siriusmon", CardColor::Red, 6, "[Gammamon]"))
        .add_card(digimon("PROXIMA", "Proximamon", CardColor::Purple, 7, "[Gammamon]"))
        .add_card(digimon("OPP-LV3", "Opp Lv3", CardColor::Blue, 3, ""))
        .add_card(digimon("OPP-LV4", "Opp Lv4", CardColor::Blue, 4, ""))
        .add_card(digimon("FILL", "Filler", CardColor::Green, 3, ""))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .security(1, &["FILL", "FILL"])
        .memory(10)
}

#[test]
fn rb1_031_alt_digivolves_places_trash_bottom_and_deletes_level_lte_source_count() {
    let mut r = base().hand(0, &[ID]).start();
    r.skip_mulligan();
    // 2 sources before digivolving -> 3 sources after placing 1 from trash (can delete Lv.3, not Lv.4).
    let host = r.place_stack(0, &["GAMMA3", "GAMMA5"]);
    r.inject_trash(0, "GAMMA3");
    r.place_on_field(1, "OPP-LV3", None);
    r.place_on_field(1, "OPP-LV4", None);
    let before = r.memory();

    r.game.decode_action(encode_digivolve(0, host.index as u16), 0);
    assert_eq!(before - r.memory(), 4, "alt digivolve cost 4");
    r.choose_prompt_card("GAMMA3", None).unwrap();
    let cands: Vec<String> = r.prompt_card_candidates().into_iter().map(|(_, id)| id).collect();
    assert!(cands.contains(&"OPP-LV3".to_string()));
    assert!(!cands.contains(&"OPP-LV4".to_string()));
    r.choose_prompt_card("OPP-LV3", None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1);
}

#[test]
fn rb1_031_on_deletion_returns_digimon_trashes_siriusmon_and_plays_proximamon_free() {
    let mut r = base().hand(0, &["SIRIUS", "PROXIMA"]).start();
    r.skip_mulligan();
    let arcturus = r.place_on_field(0, ID, Some(0));
    r.inject_trash(0, "GAMMA3");

    r.game.delete_permanent_with_effects(arcturus);
    r.choose_prompt_card("GAMMA3", None).unwrap();
    r.choose_prompt_card("SIRIUS", None).unwrap();
    r.choose_prompt_card("PROXIMA", None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(0), 1, "Proximamon played free");
    let top_id = r.game.players[0].battle_area[0]
        .top_card()
        .card_id(&r.game.card_data);
    assert_eq!(top_id, "PROXIMA");
}

#[test]
fn rb1_031_inherited_trashes_opponent_top_security_when_opp_digimon_deleted() {
    let mut r = base().start();
    r.skip_mulligan();
    r.place_stack(0, &[ID, "PROXIMA"]);
    let opp = r.place_on_field(1, "OPP-LV3", None);
    assert_eq!(r.security_count(1), 2);

    r.game.delete_permanent_with_effects(opp);
    r.auto_resolve().unwrap();

    assert_eq!(r.security_count(1), 1, "opponent top security trashed");
}
