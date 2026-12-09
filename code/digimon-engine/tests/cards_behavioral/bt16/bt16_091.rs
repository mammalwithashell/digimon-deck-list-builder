//! BT16-091 Beastly Storm Dance of Affection — behavioral tests.
//!
//! [Main] You may play 1 [Aquilamon] or [Gatomon] from your hand without
//!   paying the cost. Then, 2 of your Digimon may DNA digivolve into a Digimon
//!   card in your hand. The Digimon this effect DNA digivolved may gain
//!   <Security A. +1> for the turn and attack a player.
//! [Security] You may play 1 [Hawkmon] or [Salamon] from your hand or trash
//!   without paying the cost. Then, add this card to the hand.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};

const ID: &str = "BT16-091";

fn mon(id: &str, name: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = level as u16;
    c
}

#[test]
fn bt16_091_main_plays_aquilamon_free_and_dna_digivolves_silphymon_to_attack_with_sa_plus_1() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT16-091 loads")
        .dsl_card("BT16-012")
        .expect("BT16-012 Silphymon loads")
        .add_card(mon("AQUI", "Aquilamon", CardColor::Red, 4, 4000))
        .add_card(mon("GATO", "Gatomon", CardColor::Yellow, 4, 4000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(1, &["FILLER"; 4])
        .hand(0, &[ID, "AQUI", "BT16-012"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    // Red + Yellow on field satisfies BT16-091's 2-color option requirement; Gatomon is the Yellow Lv.4 DNA partner.
    r.place_on_field(0, "AQUI", Some(0));
    r.place_on_field(0, "GATO", Some(0));
    r.game.current_phase = GamePhase::Main;

    let opt_idx = r.game.players[0]
        .hand
        .iter()
        .position(|c| c.card_id(&r.game.card_data) == ID)
        .unwrap();
    r.game.decode_action(opt_idx as u16, 0);

    // 1. Play [Aquilamon] from hand free.
    let v1 = r
        .pending_selection_view()
        .expect("BT16-091 [Main] must offer [Aquilamon] from hand");
    let pick1 = *v1.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick1).unwrap();
    assert_eq!(r.battle_area_size(0), 3, "played Aquilamon free");

    // Resolve DNA digivolve into Silphymon + choose branch 0 (gain SA+1 and attack player).
    while let Some(v) = r.pending_selection_view() {
        let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
        r.execute_action(v.selecting_player, pick).unwrap();
    }

    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "BT16-012"),
        "Silphymon DNA digivolved onto the field"
    );
    assert!(
        r.security_count(1) <= 2,
        "Silphymon gained <Security A. +1> and attacked player (checked 2 security)"
    );
}

#[test]
fn bt16_091_security_plays_hawkmon_from_trash_and_adds_self_to_hand() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("HAWK", "Hawkmon", CardColor::Red, 3, 2000))
        .add_card(mon("OPP", "Greymon", CardColor::Red, 4, 5000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(0, &[ID])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(1);
    r.inject_trash(0, "HAWK");

    let atk = r.place_on_field(1, "OPP", Some(0));
    r.attack_player(atk, 0, false);
    while let Some(v) = r.pending_selection_view() {
        let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
        r.execute_action(v.selecting_player, pick).unwrap();
    }

    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "HAWK"));
    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == ID));
}
