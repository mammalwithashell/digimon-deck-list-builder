//! P-246 Motimon behavioral tests (synthetic boards only).
//! - Inherited: [Your Turn] [Once Per Turn] When any of your other Digimon
//!   with [Sukamon] or [Mamemon] in their names are deleted, this Digimon may
//!   digivolve into a Digimon card with [Sukamon], [Etemon] or [Mamemon] in
//!   its name in the hand with the cost reduced by 2.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};
use digimon_engine::replacement::ReplacementCause;

const ID: &str = "P-246";

fn mon(id: &str, name: &str, level: u8, evo_from_lv: Option<(u8, u16)>) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(4000);
    c.colors = vec![CardColor::Black];
    if let Some((lv, cost)) = evo_from_lv {
        c.evo_costs.push(EvoCost {
            card_color: CardColor::Black as u8,
            level: lv,
            memory_cost: cost,
        });
    }
    c
}

fn base(hand: &[&str]) -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("P-246 loads")
        .add_card(mon("HOST-3", "Chuumon", 3, None))
        .add_card(mon("SUKA", "Sukamon", 4, Some((3, 3))))
        .add_card(mon("MAME", "Mamemon", 5, None))
        .add_card(mon("ETEMON", "Etemon", 4, Some((3, 3))))
        .add_card(mon("OTHER", "Hagurumon", 3, None))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, hand)
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r
}

#[test]
fn p_246_inherited_digivolves_for_cost_minus_2_when_other_sukamon_deleted() {
    let mut r = base(&["ETEMON"]);
    let host = r.place_stack(0, &[ID, "HOST-3"]);
    let suka = r.place_on_field(0, "SUKA", Some(0));
    let mem_before = r.memory();

    r.game
        .delete_permanent_with_cause(suka, ReplacementCause::OpponentEffect);
    let v = r.pending_selection_view().expect("hand evo prompt");
    let pick = v
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .unwrap();
    r.execute_action(0, pick).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(
        mem_before - r.memory(),
        1,
        "Etemon evo cost 3 reduced by 2 to 1"
    );
    assert_eq!(
        r.game.players[0].battle_area[host.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "ETEMON"
    );
}

#[test]
fn p_246_does_not_trigger_for_non_sukamon_mamemon_and_declining_refunds_opt() {
    let mut r = base(&["ETEMON"]);
    let _host = r.place_stack(0, &[ID, "HOST-3"]);
    let other = r.place_on_field(0, "OTHER", Some(0));
    let mame1 = r.place_on_field(0, "MAME", Some(0));
    let mame2 = r.place_on_field(0, "MAME", Some(0));

    // Deleting non-Sukamon/Mamemon must not trigger.
    r.game
        .delete_permanent_with_cause(other, ReplacementCause::OpponentEffect);
    assert!(
        r.pending_selection_view().is_none(),
        "deleting Hagurumon must not trigger P-246"
    );

    // Deleting MAME1 triggers, decline -> OPT must be refunded.
    let mame1_live = r.perm_handle(0, mame1.index as usize - 1);
    let _ = mame2;
    r.game
        .delete_permanent_with_cause(mame1_live, ReplacementCause::OpponentEffect);
    let v1 = r.pending_selection_view().expect("first MAME trigger");
    assert!(v1.is_optional);
    r.execute_action(0, PASS).unwrap();
    r.auto_resolve().unwrap();

    // Deleting MAME2 same turn must still offer the prompt (OPT refunded on decline).
    let mame2_live = r.perm_handle(0, 1);
    r.game
        .delete_permanent_with_cause(mame2_live, ReplacementCause::OpponentEffect);
    assert!(
        r.pending_selection_view().is_some(),
        "OPT must be refunded after declining the first prompt"
    );
}
