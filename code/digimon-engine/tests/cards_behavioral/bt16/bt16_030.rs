//! BT16-030 Salamon — behavioral tests.
//!
//! [Digivolve] [Nyaromon]: Cost 0.
//! [Start of Your Main Phase][On Play] If it's your turn, 1 of your Digimon
//!   may digivolve into a level 4 Digimon card with the [Holy Beast] or [Free]
//!   trait in the trash with the digivolution cost reduced by 1.
//! Inherited: [Your Turn] All of your opponent's Security Digimon get -3000 DP.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, ModifierType};

const ID: &str = "BT16-030";

fn mon(id: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![CardColor::Yellow];
    c.dp = Some(dp);
    c.play_cost = level as u16;
    c
}

#[test]
fn bt16_030_on_play_digivolves_from_trash_into_holy_beast_with_cost_minus_1() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT16-030 loads")
        .dsl_card("BT16-031")
        .expect("BT16-031 Gatomon (Lv.4 Holy Beast, [Digivolve] Salamon: 2) loads")
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    r.inject_trash(0, "BT16-031");
    let sala = r.place_on_field(0, ID, Some(0));
    r.fire_on_play(0, sala.index as usize);
    while let Some(v) = r.pending_selection_view() {
        let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
        r.execute_action(v.selecting_player, pick).unwrap();
    }

    assert_eq!(
        r.game.players[0].battle_area[0].top_card().card_id(&r.game.card_data),
        "BT16-031",
        "Salamon digivolved into Gatomon from trash"
    );
    assert_eq!(r.memory(), 2, "cost 2 reduced by 1 -> 1 paid (3 - 1 = 2)");
}

#[test]
fn bt16_030_inherited_your_turn_debuffs_opponent_security_digimon_by_3000() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("HOST", 4, 4000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let host = r.place_stack(0, &[ID, "HOST"]);
    r.game.tick_declarative_effects();
    assert_eq!(
        r.game.attacker_security_dp_adjustment(host),
        -3000,
        "opponent Security Digimon get -3000 DP during your turn"
    );

    // Opponent's turn: aura turns off.
    r.set_first_player(1);
    r.game.tick_declarative_effects();
    assert_eq!(
        r.game.attacker_security_dp_adjustment(host),
        0,
        "inactive on opponent's turn"
    );
}
