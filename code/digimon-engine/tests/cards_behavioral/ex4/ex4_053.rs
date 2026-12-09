//! EX4-053 Falcomon — Digimon, Lv.3, Purple, DP 1000, Cost 3.
//!
//! Printed text (official Bandai DB — data/card_bundles/EX4-053.md):
//!   [On Play] Reveal the top 3 cards of your deck. Add 1 purple Digimon card
//!   with [Ravemon] in its name or [Bird] or [Avian] in one of its traits and
//!   1 [Keenan Crier] among them to your hand. Place the rest at the bottom of
//!   your deck in any order.
//!   Inherited Effect:
//!   [On Deletion] If deleted outside of a battle, your opponent trashes 1
//!   card in their hand.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};
use digimon_engine::selection::OptionPlayResult;

fn digimon(id: &str, name: &str, color: CardColor, traits: &[&str], dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(4);
    c.play_cost = 4;
    c.dp = Some(dp);
    c.traits = traits.iter().map(|t| (*t).to_string()).collect();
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

#[test]
fn ex4_053_on_play_reveals_3_adds_purple_bird_and_keenan_crier() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX4-053")
        .expect("EX4-053 YAML compiles")
        .add_card(digimon("PECK", "Peckmon", CardColor::Purple, &["Bird"], 4000))
        .add_card(tamer("KEENAN", "Keenan Crier"))
        .add_card(digimon("MISS", "Agumon", CardColor::Red, &["Reptile"], 2000))
        .deck(0, &["MISS", "MISS", "PECK", "KEENAN"])
        .deck(1, &["MISS"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let falco = r.place_on_field(0, "EX4-053", Some(0));
    r.fire_on_play(0, falco.index as usize);

    r.choose_prompt_card("PECK", None)
        .expect("add purple Bird Digimon");
    r.choose_prompt_card("KEENAN", None)
        .expect("add Keenan Crier");
    let _ = r.auto_resolve();

    let hand_ids: Vec<String> = r.game.players[0]
        .hand
        .iter()
        .map(|c| c.card_id(&r.game.card_data).to_string())
        .collect();
    assert!(hand_ids.contains(&"PECK".to_string()));
    assert!(hand_ids.contains(&"KEENAN".to_string()));
    assert_eq!(r.deck_size(0), 2, "remaining card returned to bottom");
}

#[test]
fn ex4_053_inherited_on_deletion_outside_battle_makes_opponent_trash_1() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX4-053")
        .expect("EX4-053 YAML compiles")
        .dsl_card("EX2-067")
        .expect("EX2-067 Fire Ball (effect deletion driver) compiles")
        .add_card(digimon("HOST", "Peckmon", CardColor::Purple, &["Bird"], 3000))
        .add_card(digimon("RED-ALLY", "Agumon", CardColor::Red, &["Reptile"], 3000))
        .add_card(digimon("OPP-CARD", "OppCard", CardColor::Red, &["Reptile"], 2000))
        .hand(1, &["EX2-067", "OPP-CARD"])
        .deck(0, &["OPP-CARD"; 6])
        .deck(1, &["OPP-CARD"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(1);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    // P0 has stack [EX4-053, HOST] (3000 DP); P1 plays Fire Ball to delete it by effect.
    r.place_stack(0, &["EX4-053", "HOST"]);
    r.place_on_field(1, "RED-ALLY", Some(0));

    assert_eq!(r.game.play_option_from_hand(1, 0), OptionPlayResult::Pending);
    let del_sel = r.pending_selection_view().expect("Fire Ball target");
    r.execute_action(1, del_sel.valid_action_ids[0])
        .expect("delete P0 host by effect");

    // EX4-053 inherited triggers (not deleted by battle) -> P1 must trash 1 card from hand.
    let discard_sel = r
        .pending_selection_view()
        .expect("P1 must trash 1 card from hand");
    assert_eq!(discard_sel.selecting_player, 1);
    r.execute_action(1, discard_sel.valid_action_ids[0])
        .expect("P1 trashes OPP-CARD");
    assert_eq!(r.hand_size(1), 0);
}

#[test]
fn ex4_053_inherited_on_deletion_by_battle_does_not_trash_opponent_hand() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX4-053")
        .expect("EX4-053 YAML compiles")
        .add_card(digimon("HOST", "Peckmon", CardColor::Purple, &["Bird"], 3000))
        .add_card(digimon("BIG-OPP", "BigOpp", CardColor::Red, &["Dragon"], 9000))
        .add_card(digimon("OPP-CARD", "OppCard", CardColor::Red, &["Reptile"], 2000))
        .hand(1, &["OPP-CARD"])
        .deck(0, &["OPP-CARD"; 6])
        .deck(1, &["OPP-CARD"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let host = r.place_stack(0, &["EX4-053", "HOST"]);
    let big = r.place_field_stack(1, &["BIG-OPP"], true, 0);

    r.battle_digimon(host, big);
    let _ = r.auto_resolve();

    assert_eq!(
        r.hand_size(1),
        1,
        "deleted by battle must NOT make opponent trash from hand"
    );
}
