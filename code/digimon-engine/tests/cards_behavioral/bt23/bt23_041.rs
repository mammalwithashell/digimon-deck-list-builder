//! BT23-041 Kabuterimon — Digimon, Lv.4, Green/Yellow, DP 5000, Cost 5.
//! Traits: Insectoid, Hudie, CS.
//! <Alliance>
//! [All Turns][OPT] When this Digimon suspends, 1 of your Digimon gains <Piercing> and +3000 DP for the turn.

use digimon_engine::action::space::ATTACK_START;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const ID: &str = "BT23-041";

fn digimon(id: &str, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.level = Some(4);
    c.dp = Some(dp);
    c.play_cost = 4;
    c
}

#[test]
fn bt23_041_has_alliance_and_suspend_grants_piercing_and_3000_dp_for_turn_opt() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-041 loads")
        .add_card(digimon("ALLY", 4000))
        .add_card(digimon("FILL", 3000))
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(5)
        .start();

    let kabu = r.place_on_field(0, ID, Some(0));
    let ally = r.place_on_field(0, "ALLY", Some(0));
    assert!(r.game.has_keyword(kabu, Keyword::Alliance));

    // Suspending another Digimon does not trigger Kabuterimon.
    r.game.suspend(ally);
    r.game.drain_effect_queue();
    assert_eq!(r.effective_dp(ally), Some(4000));

    // Suspending Kabuterimon grants Piercing and +3000 DP to chosen own Digimon.
    r.game.suspend(kabu);
    r.game.drain_effect_queue();
    r.execute_action(0, ATTACK_START + ally.index as u16)
        .expect("pick ALLY");
    let _ = r.auto_resolve();

    assert!(r.game.has_keyword(ally, Keyword::Piercing));
    assert_eq!(r.effective_dp(ally), Some(7000));

    // Second suspend on same turn is blocked by OPT.
    r.game.players[0].battle_area[kabu.index as usize].is_suspended = false;
    r.game.suspend(kabu);
    r.game.drain_effect_queue();
    assert!(r.pending_selection().is_none(), "OPT prevents second trigger");
    assert_eq!(r.effective_dp(ally), Some(7000));

    // Buff expires at end of turn.
    r.end_turn();
    assert!(!r.game.has_keyword(ally, Keyword::Piercing));
    assert_eq!(r.effective_dp(ally), Some(4000));
}
