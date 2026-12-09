//! BT10-066 DarkKnightmon — Digimon, Lv.5, Black, DP 7000, Cost 8.
//!
//! Printed text (data/card_bundles/BT10-066.md):
//!   Standard digivolve: Black Lv.4 / cost 4; Black Lv.5 / cost 4.
//!   DigiXros -2: [SkullKnightmon] × [DeadlyAxemon]
//!   [On Play] <De-Digivolve 1> 1 of your opponent's Digimon. Then, if
//!     DigiXrosing with 2 cards, delete 1 of your opponent's Digimon with a
//!     play cost of 5 or less.
//!   [All Turns] When this Digimon would be deleted, by returning 1 level 4 or
//!     lower black Digimon card from this Digimon's digivolution cards to its
//!     owner's hand, you may play 1 [SkullKnightmon] or [DeadlyAxemon] from
//!     this Digimon's digivolution cards without paying its play cost.

#![allow(dead_code, unused_imports)]

use digimon_dsl::compiled::CompiledAltPathKind;
use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner};
use digimon_engine::enums::CardColor;

const CARD_ID: &str = "BT10-066";

fn black_mon(id: &str, name: &str, level: u8, play_cost: u16, dp: i32) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.colors = vec![CardColor::Black];
    c.play_cost = play_cost;
    c.dp = Some(dp);
    c
}

fn red_mon(id: &str, name: &str, level: u8, play_cost: u16, dp: i32) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.colors = vec![CardColor::Red];
    c.play_cost = play_cost;
    c.dp = Some(dp);
    c
}

fn base_runner() -> DebugRunner {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT10-066 YAML loads")
        .add_card(black_mon("SKULL", "SkullKnightmon", 4, 5, 5000))
        .add_card(black_mon("DEADLY", "DeadlyAxemon", 4, 5, 5000))
        .add_card(red_mon("RED4", "RedFour", 4, 5, 5000))
        .add_card(red_mon("OPP-LV4-C5", "OppFour", 4, 5, 5000))
        .add_card(red_mon("OPP-LV5-C8", "OppFive", 5, 8, 8000))
        .add_card(red_mon("OPP-LV3-C3", "OppThree", 3, 3, 2000))
        .add_card(black_mon("FILL", "Filler", 3, 3, 2000))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(15)
        .start()
}

#[test]
fn bt10_066_declares_digivolve_circles_and_digixros_recipe() {
    let r = base_runner();
    let card = r
        .compiled_card(CARD_ID)
        .expect("BT10-066 compiled card present");

    assert_eq!(card.name, "DarkKnightmon");
    assert_eq!(card.level, Some(5));
    assert_eq!(card.cost, Some(8));
    assert_eq!(card.dp, Some(7000));

    let digivolve_levels: Vec<Option<u8>> = card
        .alt_paths
        .iter()
        .filter(|p| p.kind == CompiledAltPathKind::Digivolve)
        .map(|p| p.from.as_ref().and_then(|f| f.level_eq))
        .collect();
    assert!(digivolve_levels.contains(&Some(4)));
    assert!(digivolve_levels.contains(&Some(5)));

    let digixros = card
        .alt_paths
        .iter()
        .find(|p| p.kind == CompiledAltPathKind::DigiXros)
        .expect("BT10-066 must declare DigiXros alt path");
    assert_eq!(digixros.materials.len(), 2);
    for required in ["SkullKnightmon", "DeadlyAxemon"] {
        assert!(digixros
            .materials
            .iter()
            .any(|m| m.filter.name_is.as_deref() == Some(required)));
    }
}

#[test]
fn bt10_066_on_play_digixros_2_de_digivolves_then_deletes_cost_5_or_less() {
    let mut r = base_runner();
    r.add_to_hand(0, CARD_ID);
    r.place_on_field(0, "SKULL", Some(0));
    r.place_on_field(0, "DEADLY", Some(0));
    // Opponent has a Lv.5 (cost 8) stacked over a Lv.4 (cost 5).
    // <De-Digivolve 1> exposes the cost-5 Lv.4, which DigiXros-2 then deletes.
    r.place_stack(1, &["OPP-LV4-C5", "OPP-LV5-C8"]);

    let mem_before = r.memory();
    let _ = r.play(0, 0);

    // Pick both DigiXros materials from the field.
    r.choose_prompt_card("SKULL", None).expect("pick SkullKnightmon");
    r.choose_prompt_card("DEADLY", None).expect("pick DeadlyAxemon");

    assert_eq!(
        mem_before - r.memory(),
        4,
        "play cost 8 reduced by two DigiXros -2 materials = 4"
    );

    // <De-Digivolve 1> target pick, then cost <= 5 delete pick.
    r.choose_prompt_card("OPP-LV5-C8", None)
        .expect("select opponent Lv.5 for <De-Digivolve 1>");
    r.choose_prompt_card("OPP-LV4-C5", None)
        .expect("delete the now-exposed cost-5 opponent Digimon");
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 0, "opponent Digimon deleted after de-digivolve");
    assert_eq!(r.battle_area_size(0), 1);
    let dk = &r.game.players[0].battle_area[0];
    assert_eq!(dk.top_card().card_id(&r.game.card_data), CARD_ID);
    assert_eq!(dk.card_sources.len(), 3, "2 DigiXros materials + DarkKnightmon");
}

#[test]
fn bt10_066_on_play_with_only_1_digixros_material_de_digivolves_without_deleting() {
    let mut r = base_runner();
    r.add_to_hand(0, CARD_ID);
    r.place_on_field(0, "SKULL", Some(0));
    r.place_stack(1, &["OPP-LV4-C5", "OPP-LV5-C8"]);

    let mem_before = r.memory();
    let _ = r.play(0, 0);
    r.choose_prompt_card("SKULL", None).expect("pick 1 DigiXros material");
    if r.pending_selection().is_some() && r.pending_is_optional() {
        r.execute_action(0, PASS).expect("stop DigiXros with 1 card");
    }

    assert_eq!(mem_before - r.memory(), 6, "play cost 8 - 2 = 6");
    r.choose_prompt_card("OPP-LV5-C8", None)
        .expect("select opponent Lv.5 for <De-Digivolve 1>");
    r.auto_resolve().unwrap();

    assert_eq!(
        r.battle_area_size(1),
        1,
        "without 2 DigiXros materials, the cost-5 Digimon must NOT be deleted"
    );
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-LV4-C5",
        "<De-Digivolve 1> still ran"
    );
}

#[test]
fn bt10_066_when_would_be_deleted_returns_black_lv4_and_plays_skullknightmon_while_still_deleted() {
    let mut r = base_runner();
    let dk = r.place_stack(0, &["SKULL", "DEADLY", CARD_ID]);

    r.game.delete_permanent_with_effects(dk);
    r.game.drain_effect_queue();

    assert!(r.pending_is_optional(), "would-be-deleted trigger is optional");
    r.accept_optional_trigger().expect("accept DarkKnightmon trigger");

    // Step 1: return 1 Lv.4 or lower black Digimon source to hand.
    r.choose_prompt_card("DEADLY", None)
        .expect("return DeadlyAxemon to hand");

    // Step 2: optionally play 1 [SkullKnightmon] or [DeadlyAxemon] from remaining sources free.
    assert!(r.pending_is_optional());
    r.choose_prompt_card("SKULL", None)
        .expect("play SkullKnightmon from digivolution cards");
    r.auto_resolve().unwrap();

    // DeadlyAxemon returned to hand.
    assert!(
        r.game.players[0]
            .hand
            .iter()
            .any(|c| c.card_id(&r.game.card_data) == "DEADLY"),
        "returned source must be in owner's hand"
    );
    // SkullKnightmon played to battle area.
    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "SKULL",
        "SkullKnightmon played from digivolution cards"
    );
    // DarkKnightmon itself was STILL deleted (not prevented).
    assert!(
        r.game.players[0]
            .trash
            .iter()
            .any(|c| c.card_id(&r.game.card_data) == CARD_ID),
        "DarkKnightmon's deletion is NOT prevented"
    );
}

#[test]
fn bt10_066_when_would_be_deleted_without_black_lv4_source_does_not_prompt() {
    let mut r = base_runner();
    let dk = r.place_stack(0, &["RED4", CARD_ID]);

    r.game.delete_permanent_with_effects(dk);
    r.game.drain_effect_queue();

    assert!(
        r.pending_selection().is_none(),
        "no black Lv.4- Digimon source => trigger must not be offered"
    );
    assert_eq!(r.battle_area_size(0), 0);
}
