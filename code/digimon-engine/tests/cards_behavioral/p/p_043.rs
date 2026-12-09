//! P-043 Kudamon behavioral tests (synthetic boards only).
//! - [On Play] You may return 1 [Kentaurosmon] from your trash to the bottom
//!   of your deck to trigger <Recovery +1 (Deck)>.
//! - Inherited: [On Deletion] 1 of your opponent's Digimon gets -1000 DP for
//!   the turn.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};
use digimon_engine::replacement::ReplacementCause;

const ID: &str = "P-043";

fn mon(id: &str, name: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.colors = vec![CardColor::Yellow];
    c
}

fn base(hand: &[&str]) -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("P-043 loads")
        .add_card(mon("KENT", "Kentaurosmon", 6, 11000))
        .add_card(mon("HOST", "Reppamon", 4, 5000))
        .add_card(mon("OPP", "OppMon", 4, 4000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(0, &["FILLER", "FILLER"])
        .hand(0, hand)
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r
}

#[test]
fn p_043_on_play_returns_kentaurosmon_from_trash_to_deck_bottom_and_recovers_1() {
    let mut r = base(&[ID]);
    r.inject_trash(0, "KENT");
    let sec_before = r.security_count(0);
    let deck_before = r.deck_size(0);

    r.play(0, 0).expect("play P-043");
    let v = r.pending_selection_view().expect("trash pick parked");
    assert!(v.is_optional);
    let pick = v
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("Kentaurosmon offered");
    r.execute_action(0, pick).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.trash_size(0), 0, "Kentaurosmon left trash");
    assert_eq!(r.security_count(0), sec_before + 1, "Recovery +1 triggered");
    assert_eq!(
        r.deck_size(0),
        deck_before,
        "+1 returned to bottom, -1 moved to security"
    );
}

#[test]
fn p_043_on_play_declining_return_does_not_recover() {
    let mut r = base(&[ID]);
    r.inject_trash(0, "KENT");
    let sec_before = r.security_count(0);

    r.play(0, 0).expect("play P-043");
    let v = r.pending_selection_view().expect("trash pick parked");
    r.execute_action(0, PASS).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.trash_size(0), 1, "Kentaurosmon stayed in trash");
    assert_eq!(r.security_count(0), sec_before, "no recovery on decline");
}

#[test]
fn p_043_inherited_on_deletion_gives_opponent_digimon_minus_1000_dp() {
    let mut r = base(&[]);
    let stack = r.place_stack(0, &[ID, "HOST"]);
    let opp = r.place_on_field(1, "OPP", Some(0));

    r.game
        .delete_permanent_with_cause(stack, ReplacementCause::OpponentEffect);
    let v = r.pending_selection_view().expect("select opponent Digimon");
    r.execute_action(0, v.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.effective_dp(opp), Some(3000), "4000 - 1000 = 3000 DP");
}
