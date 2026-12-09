//! BT14-097 Suka's Curse — Black/Yellow Option, Cost 3.
//!
//! Printed:
//! - [Main] 1 of your non-white Digimon may digivolve into a Digimon card with
//!   [Sukamon] in its name in your hand without paying the cost, ignoring its
//!   digivolution requirements.
//! - (Rule) Name: Also treated as having [Sukamon].
//! - [Security] Until the end of your turn, change 1 of your opponent's Digimon
//!   into being white and having 3000 DP and an original name of [Sukamon].

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT14-097";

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
fn bt14_097_main_digivolves_non_white_digimon_into_sukamon_free_ignoring_requirements() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT14-097 loads")
        .add_card(mon("BLK", "Chuumon", 3, CardColor::Black, 2000))
        .add_card(mon("YEL", "Patamon", 3, CardColor::Yellow, 2000))
        .add_card(mon("WHT", "Sistermon", 3, CardColor::White, 3000))
        .add_card(mon("KSUKA", "KingSukamon", 5, CardColor::Yellow, 7000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &[ID, "KSUKA"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    // P0 has Black + Yellow (color requirement for Suka's Curse) and a White Digimon (ineligible).
    let blk = r.place_on_field(0, "BLK", Some(0));
    let _yel = r.place_on_field(0, "YEL", Some(0));
    let _wht = r.place_on_field(0, "WHT", Some(0));

    r.game.decode_action(0, 0);
    // Select permanent: only the 2 non-white Digimon + PASS should be offered.
    let v = r
        .pending_selection_view()
        .expect("must offer non-white Digimon");
    assert!(v.is_optional);
    let non_pass: Vec<u16> = v
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&a| a != PASS)
        .collect();
    assert_eq!(non_pass.len(), 2, "white Digimon must be excluded");
    r.execute_action(0, non_pass[0]).unwrap();

    // Select KingSukamon from hand.
    let v2 = r
        .pending_selection_view()
        .expect("must offer [Sukamon] Digimon in hand");
    let pick = *v2.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick).unwrap();
    let _ = r.auto_resolve();

    assert_eq!(r.memory(), 2, "Option cost 3 (5 -> 2), digivolve was free");
    assert_eq!(
        r.game.players[0].battle_area[blk.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "KSUKA",
        "Lv.3 Chuumon digivolved directly into Lv.5 KingSukamon ignoring requirements"
    );
}

#[test]
fn bt14_097_security_changes_opponent_digimon_to_white_3000_dp_sukamon_until_end_of_your_turn() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT14-097 loads")
        .add_card(mon("ATK", "WarGreymon", 6, CardColor::Red, 12000))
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

    let id = r.game.players[0].battle_area[atk.index as usize].synth_identity(
        &r.game.card_data,
        &r.game.modifiers,
        atk,
    );
    assert_eq!(id.card_name, "Sukamon");
    assert_eq!(id.colors, vec![CardColor::White]);
    assert_eq!(r.effective_dp(atk), Some(3000));

    // P0 ends turn -> now P1's turn ("your turn" for the defender): still active!
    r.pass_turn();
    assert_eq!(r.effective_dp(atk), Some(3000));

    // P1 ends turn -> expires at the end of P1's turn!
    r.pass_turn();
    assert_eq!(r.effective_dp(atk), Some(12000));
}
