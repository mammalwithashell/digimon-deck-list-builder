//! P-111 Knightmon behavioral tests (synthetic boards only).
//! - <Blocker>
//! - [On Play] [When Digivolving] 1 of your opponent's Digimon gets -3000 DP
//!   for the turn for each of your Digimon.
//! - Inherited: [All Turns] [Once Per Turn] When another Digimon attacks, you
//!   may play 1 yellow or black level 3 Digimon card from your hand without
//!   paying the cost.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword};

const ID: &str = "P-111";

fn mon(id: &str, level: u8, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.colors = vec![color];
    c
}

fn base(hand: &[&str]) -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("P-111 loads")
        .add_card(mon("ALLY", 4, CardColor::Yellow, 4000))
        .add_card(mon("HOST", 6, CardColor::Black, 11000))
        .add_card(mon("YEL-3", 3, CardColor::Yellow, 2000))
        .add_card(mon("BLK-3", 3, CardColor::Black, 2000))
        .add_card(mon("RED-3", 3, CardColor::Red, 2000))
        .add_card(mon("OPP-BIG", 6, CardColor::Red, 12000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(0, &["FILLER"; 3])
        .security(1, &["FILLER"; 3])
        .hand(0, hand)
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r
}

#[test]
fn p_111_has_blocker_and_on_play_minus_3000_per_own_digimon() {
    let mut r = base(&[ID]);
    r.place_on_field(0, "ALLY", Some(0));
    let opp = r.place_on_field(1, "OPP-BIG", Some(0));

    let slot = r.play(0, 0).expect("play P-111");
    let v = r.pending_selection_view().expect("select opponent Digimon");
    r.execute_action(0, v.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    let knight = r.perm_handle(0, slot);
    assert!(r.game.has_keyword(knight, Keyword::Blocker));
    assert_eq!(
        r.effective_dp(opp),
        Some(6000),
        "2 own Digimon -> -6000 DP (12000 -> 6000)"
    );
}

#[test]
fn p_111_inherited_plays_yellow_or_black_lv3_when_another_digimon_attacks() {
    let mut r = base(&["YEL-3", "RED-3"]);
    let _host = r.place_stack(0, &[ID, "HOST"]);
    let ally = r.place_on_field(0, "ALLY", Some(0));

    let _ = r.attack_player(ally, 1, false);
    let v = r.pending_selection_view().expect("hand play prompt");
    let picks: Vec<u16> = v
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&a| a != PASS)
        .collect();
    assert_eq!(
        picks.len(),
        1,
        "only YEL-3 is legal (RED-3 must be filtered out)"
    );
    r.execute_action(0, picks[0]).unwrap();
    r.auto_resolve().unwrap();

    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "YEL-3"),
        "YEL-3 played free"
    );
}

#[test]
fn p_111_inherited_does_not_trigger_when_host_itself_attacks() {
    let mut r = base(&["BLK-3"]);
    let host = r.place_stack(0, &[ID, "HOST"]);

    let _ = r.attack_player(host, 1, false);
    assert!(
        r.pending_selection_view().is_none(),
        "host attacking must not trigger 'When another Digimon attacks'"
    );
}
