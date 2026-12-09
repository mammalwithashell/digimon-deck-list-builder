//! Behavioral tests for BT13-097 Thomas H. Norstein (official Bandai DB bundle `data/card_bundles/BT13-097.md`).
//!
//! [Start of Your Turn] If you have 2 or fewer memory, set it to 3.
//! [Your Turn] When one of your Digimon with [Gaomon] or [GaoGamon] in its name attacks,
//! by suspending this Tamer, both players draw 1 card from their decks.
//! [Security] Play this card without paying the cost.

use digimon_engine::action::space::{encode_attack, PASS, SECURITY_TARGET};
use digimon_engine::build_action_mask;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::CardColor;
use digimon_engine::permanent::PermanentHandle;

const ID: &str = "BT13-097";

fn attack_sec(r: &mut DebugRunner, atk: PermanentHandle) {
    let a = encode_attack(atk.index as u16, SECURITY_TARGET);
    assert!(build_action_mask(&r.game, 0)[a as usize] > 0.5, "security attack should be legal");
    r.game.decode_action(a, 0);
}

fn runner_with_sec(memory: i16, opp_sec: &[&str]) -> DebugRunner {
    let mut gaomon = make_test_card("GAOMON", "Gaomon");
    gaomon.level = Some(3);
    gaomon.dp = Some(2000);
    gaomon.colors = vec![CardColor::Blue];

    let mut mirage = make_test_card("MIRAGE", "MirageGaogamon");
    mirage.level = Some(6);
    mirage.dp = Some(11000);
    mirage.colors = vec![CardColor::Blue];

    let mut plain = make_test_card("PLAIN", "Agumon");
    plain.level = Some(3);
    plain.dp = Some(2000);
    plain.colors = vec![CardColor::Red];

    let fill = make_test_card("FILL", "Fill");

    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(gaomon)
        .add_card(mirage)
        .add_card(plain)
        .add_card(fill)
        .deck(0, &["FILL"; 20])
        .deck(1, &["FILL"; 20])
        .security(1, opp_sec)
        .memory(memory)
        .start();
    r.skip_mulligan();
    r
}

fn runner(memory: i16) -> DebugRunner {
    runner_with_sec(memory, &["FILL"; 3])
}

#[test]
fn start_of_your_turn_sets_memory_to_3_when_2_or_less() {
    for (before, after) in [(1, 3), (2, 3), (5, 5)] {
        let mut r = runner(before);
        r.place_on_field(0, ID, Some(0));
        r.game.memory = before;
        r.end_turn();
        r.end_turn();
        assert_eq!(r.memory(), after, "from {before}");
    }
}

#[test]
fn ally_gaomon_or_gaogamon_attack_suspends_tamer_for_both_players_draw_1() {
    for attacker_id in ["GAOMON", "MIRAGE"] {
        let mut r = runner(5);
        let tamer = r.place_on_field(0, ID, Some(0));
        let atk = r.place_on_field(0, attacker_id, Some(0));
        let (h0, h1) = (r.hand_size(0), r.hand_size(1));

        attack_sec(&mut r, atk);
        let v = r.pending_selection_view().expect("optional suspend trigger");
        assert!(v.is_optional);
        let accept = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
        r.execute_action(0, accept).unwrap();

        assert!(r.game.players[0].battle_area[tamer.index as usize].is_suspended);
        assert_eq!(r.hand_size(0), h0 + 1, "{attacker_id} should draw 1 for you");
        assert_eq!(r.hand_size(1), h1 + 1, "{attacker_id} should draw 1 for opponent");
    }
}

#[test]
fn attack_trigger_can_be_declined_and_ignores_non_matching_or_suspended() {
    // Decline keeps Thomas unsuspended and draws 0.
    let mut r = runner(5);
    let tamer = r.place_on_field(0, ID, Some(0));
    let atk = r.place_on_field(0, "GAOMON", Some(0));
    let (h0, h1) = (r.hand_size(0), r.hand_size(1));
    attack_sec(&mut r, atk);
    r.decline_prompt().unwrap();
    assert!(!r.game.players[0].battle_area[tamer.index as usize].is_suspended);
    assert_eq!(r.hand_size(0), h0);
    assert_eq!(r.hand_size(1), h1);

    // Already suspended Thomas does not offer a prompt.
    let mut r = runner(5);
    let tamer = r.place_on_field(0, ID, Some(0));
    r.game.players[0].battle_area[tamer.index as usize].is_suspended = true;
    let atk = r.place_on_field(0, "GAOMON", Some(0));
    attack_sec(&mut r, atk);
    assert!(r.pending_selection().is_none(), "suspended Thomas cannot pay suspend cost");

    // Non-Gaomon/Gaogamon attacker does not trigger Thomas.
    let mut r = runner(5);
    r.place_on_field(0, ID, Some(0));
    let atk = r.place_on_field(0, "PLAIN", Some(0));
    attack_sec(&mut r, atk);
    assert!(r.pending_selection().is_none(), "Agumon must not trigger BT13-097");
}

#[test]
fn security_plays_thomas_without_paying_cost() {
    let mut r = runner_with_sec(5, &[ID]);
    let atk = r.place_on_field(0, "MIRAGE", Some(0));
    let mem_before = r.memory();

    attack_sec(&mut r, atk);
    assert!(r.pending_selection().is_none());
    assert_eq!(r.memory(), mem_before, "playing from security must not cost memory");
    assert!(
        r.game.players[1]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == ID),
        "BT13-097 must be played onto defender's battle area from security"
    );
}
