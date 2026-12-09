//! BT12-095 Tai Kamiya — Black Tamer, Cost 3.
//!
//! Printed:
//! - [Start of Your Main Phase] [On Play] 1 of your Digimon with [Agumon] or
//!   [Greymon] in its name gains <Blocker> and +1000 DP until your opponent's
//!   turn ends.
//! - [Your Turn] When any of your Digimon digivolve into a Digimon with
//!   [Greymon] or [Omnimon] in its name, by suspending this Tamer, gain 1
//!   memory.
//! - [Security] Play this card without paying the cost.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const ID: &str = "BT12-095";

fn mon(id: &str, name: &str, level: u8, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = 4;
    c
}

#[test]
fn bt12_095_on_play_grants_blocker_and_1000_dp_to_agumon_until_opponents_turn_ends() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT12-095 loads")
        .add_card(mon("AGU", "Agumon", 3, CardColor::Black, 2000))
        .add_card(mon("GABU", "Gabumon", 3, CardColor::Blue, 2000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let agu = r.place_on_field(0, "AGU", Some(0));
    let _gabu = r.place_on_field(0, "GABU", Some(0));

    r.game.decode_action(0, 0);
    let v = r
        .pending_selection_view()
        .expect("[On Play] must prompt for [Agumon]/[Greymon]");
    assert_eq!(v.valid_action_ids.len(), 1, "only Agumon qualifies");
    r.execute_action(0, v.valid_action_ids[0]).unwrap();

    assert_eq!(r.memory(), 2, "Tai costs 3 (5 -> 2)");
    assert_eq!(r.effective_dp(agu), Some(3000));
    assert!(r.game.has_keyword(agu, Keyword::Blocker));

    // Persists during opponent's turn, expires after opponent's turn ends.
    r.pass_turn();
    assert_eq!(r.effective_dp(agu), Some(3000));
    assert!(r.game.has_keyword(agu, Keyword::Blocker));
    r.pass_turn();
    assert_eq!(r.effective_dp(agu), Some(2000));
    assert!(!r.game.has_keyword(agu, Keyword::Blocker));
}

#[test]
fn bt12_095_suspends_on_digivolve_into_greymon_to_gain_1_memory() {
    let mut grey = mon("GREY", "Greymon", 4, CardColor::Black, 5000);
    grey.evo_costs = vec![EvoCost {
        card_color: 5, // Black
        level: 3,
        memory_cost: 2,
    }];

    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT12-095 loads")
        .add_card(mon("AGU", "Agumon", 3, CardColor::Black, 2000))
        .add_card(grey)
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["GREY"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let tai = r.place_on_field(0, ID, Some(0));
    let agu = r.place_on_field(0, "AGU", Some(0));

    let act = encode_digivolve(0, agu.index as u16);
    r.game.decode_action(act, 0);
    r.accept_optional_trigger().unwrap();
    let _ = r.auto_resolve();

    assert!(r.game.players[0].battle_area[tai.index as usize].is_suspended);
    // Digivolve cost 2 (5 -> 3), then Tai suspends for +1 memory (3 -> 4).
    assert_eq!(r.memory(), 4);
}

#[test]
fn bt12_095_security_plays_self_free() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT12-095 loads")
        .add_card(mon("ATK", "Attacker", 4, CardColor::Red, 6000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(1, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let atk = r.place_on_field(0, "ATK", Some(0));
    r.attack_player(atk, 1, false);
    r.auto_resolve().unwrap();

    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == ID));
}
