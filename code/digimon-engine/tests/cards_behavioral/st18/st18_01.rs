//! ST18-01 Fluffymon — behavioral tests.
//!
//! Printed:
//!   Inherited: [When Attacking] [Once Per Turn] You may suspend 1 other
//!     Digimon with DP less than or equal to this Digimon.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

fn mon(id: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![CardColor::Green];
    c.dp = Some(dp);
    c
}

#[test]
fn st18_01_inherited_when_attacking_suspends_other_digimon_with_dp_lte_self() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST18-01")
        .expect("ST18-01 loads")
        .add_card(mon("ATK-5K", 4, 5000))
        .add_card(mon("OPP-5K", 4, 5000))
        .add_card(mon("OPP-8K", 5, 8000))
        .add_card(mon("SEC-1K", 3, 1000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(1, &["SEC-1K"; 2])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.game.turn_count = 2;

    let attacker = r.place_stack(0, &["ST18-01", "ATK-5K"]);
    let opp_5k = r.place_on_field(1, "OPP-5K", Some(0));
    let opp_8k = r.place_on_field(1, "OPP-8K", Some(0));

    let _ = r.attack_player(attacker, 1, false);
    let sel = r
        .pending_selection_view()
        .expect("Fluffymon inherited [When Attacking] must offer suspend target");
    assert!(sel.is_optional);
    let non_pass: Vec<u16> = sel
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&a| a != PASS)
        .collect();
    assert_eq!(
        non_pass.len(),
        1,
        "only OPP-5K (DP <= 5000, not self, not OPP-8K) must be selectable"
    );
    r.execute_action(0, non_pass[0]).unwrap();

    assert!(r.game.players[1].battle_area[opp_5k.index as usize].is_suspended);
    assert!(!r.game.players[1].battle_area[opp_8k.index as usize].is_suspended);
}
