//! ST18-12 Zephagamon — behavioral tests.
//!
//! Printed:
//!   <Vortex>
//!   [When Digivolving] Suspend 1 Digimon. Then, unsuspend 1 Digimon.
//!   [All Turns] [Once Per Turn] When any Digimon unsuspend, for the turn,
//!     this Digimon isn't affected by the effects of your opponent's Digimon
//!     and gets +3000 DP.

use digimon_engine::action::space::{encode_digivolve, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword, ModifierType};

fn mon(id: &str, level: u8, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.dp = Some(dp);
    c
}

#[test]
fn st18_12_vortex_when_digivolving_suspend_then_unsuspend_triggers_immunity_and_dp() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST18-12")
        .expect("ST18-12 loads")
        .add_card(mon("GRN-5", 5, CardColor::Green, 7000))
        .add_card(mon("OPP-MON", 4, CardColor::Blue, 5000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["ST18-12"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let base = r.place_on_field(0, "GRN-5", Some(0));
    let _opp = r.place_on_field(1, "OPP-MON", Some(0));

    let digi_act = encode_digivolve(0, base.index as u16);
    r.game.decode_action(digi_act, 0);

    // [When Digivolving] step 1: suspend 1 Digimon (pick Zephagamon itself or opp).
    let s1 = r.pending_selection_view().expect("suspend 1 Digimon prompt");
    let pick1 = *s1.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick1).unwrap();

    // [When Digivolving] step 2: unsuspend 1 Digimon (unsuspend the just-suspended Digimon).
    let s2 = r.pending_selection_view().expect("unsuspend 1 Digimon prompt");
    let pick2 = *s2.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick2).unwrap();

    assert!(r.game.has_keyword(base, Keyword::Vortex), "Zephagamon must have <Vortex>");
    // Unsuspending a Digimon triggers [All Turns][OPT]: +3000 DP (11000 -> 14000) and Digimon effect immunity!
    assert_eq!(
        r.effective_dp(base),
        Some(14000),
        "11000 + 3000 DP after any Digimon unsuspends"
    );
    assert!(
        r.game.modifiers.has(base, ModifierType::CannotBeAffected),
        "Zephagamon must gain CannotBeAffected (opponent's Digimon effects) for the turn"
    );
}
