//! P-192 Bakemon behavioral tests (synthetic boards only).
//! - [On Play] [When Digivolving] By trashing 1 card in your hand, delete 1 of
//!   your opponent's level 4 or lower Digimon.
//! - Inherited: <Retaliation>

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword};

const ID: &str = "P-192";

fn mon(id: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.colors = vec![CardColor::Purple];
    c
}

fn base(hand: &[&str]) -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("P-192 loads")
        .add_card(mon("HOST", 5, 7000))
        .add_card(mon("OPP-4", 4, 4000))
        .add_card(mon("OPP-5", 5, 6000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, hand)
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r
}

#[test]
fn p_192_on_play_trashes_1_hand_card_to_delete_lv4_or_lower() {
    let mut r = base(&[ID, "FILLER"]);
    r.place_on_field(1, "OPP-4", Some(0));
    r.place_on_field(1, "OPP-5", Some(0));

    r.play(0, 0).expect("play P-192");
    let v1 = r.pending_selection_view().expect("hand discard prompt");
    assert!(v1.is_optional);
    let discard = v1
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .unwrap();
    r.execute_action(0, discard).unwrap();

    let v2 = r.pending_selection_view().expect("delete target prompt");
    assert_eq!(
        v2.valid_action_ids.len(),
        1,
        "only OPP-4 (Lv.4) is legal, not OPP-5 (Lv.5)"
    );
    r.execute_action(0, v2.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.trash_size(0), 1);
    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-5"
    );
}

#[test]
fn p_192_declining_hand_trash_deletes_nothing() {
    let mut r = base(&[ID, "FILLER"]);
    r.place_on_field(1, "OPP-4", Some(0));

    r.play(0, 0).expect("play P-192");
    let v = r.pending_selection_view().expect("hand discard prompt");
    assert!(v.is_optional);
    r.execute_action(0, PASS).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.trash_size(0), 0);
    assert_eq!(r.battle_area_size(1), 1);
}

#[test]
fn p_192_inherited_grants_retaliation() {
    let mut r = base(&[]);
    let h = r.place_stack(0, &[ID, "HOST"]);
    assert!(
        r.game.has_keyword(h, Keyword::Retaliation),
        "inherited <Retaliation> must apply to host"
    );
}
