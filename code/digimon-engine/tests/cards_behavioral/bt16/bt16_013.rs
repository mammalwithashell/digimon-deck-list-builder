//! BT16-013 Valkyrimon — behavioral tests.
//!
//! {Hand} [Counter] <Blast Digivolve>, <Overflow (-4)>.
//! [On Play][When Digivolving] All of your opponent's Digimon get -5000 DP
//!   for the turn.
//! [All Turns][Once Per Turn] When a card is removed from a security stack,
//!   delete 1 of your opponent's 8000 DP or lower Digimon. If this effect
//!   didn't delete, this Digimon gains <Security A. +1> until the end of your
//!   turn.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::effect_context::EffectContext;
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const ID: &str = "BT16-013";

fn mon(id: &str, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(5);
    c.colors = vec![CardColor::Blue];
    c.dp = Some(dp);
    c.play_cost = 7;
    c
}

#[test]
fn bt16_013_on_play_debuffs_all_opp_digimon_5000_and_overflow_is_minus_4() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT16-013 loads")
        .add_card(mon("OPP-A", 8000))
        .add_card(mon("OPP-B", 10000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let compiled = r.compiled_card(ID).expect("compiled");
    assert_eq!(compiled.ace_overflow, Some(-4));

    let valk = r.place_on_field(0, ID, Some(0));
    let a = r.place_on_field(1, "OPP-A", Some(0));
    let b = r.place_on_field(1, "OPP-B", Some(0));

    r.fire_on_play(0, valk.index as usize);
    assert_eq!(r.effective_dp(a), Some(3000));
    assert_eq!(r.effective_dp(b), Some(5000));
}

#[test]
fn bt16_013_on_security_removed_deletes_8000_or_less_or_gains_sa_plus_1_opt() {
    // Case 1: opponent has an 8000 DP Digimon -> deletes it, does NOT gain SA+1.
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("OPP-8K", 8000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(0, &["FILLER"; 3])
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let valk = r.place_on_field(0, ID, Some(0));
    r.place_on_field(1, "OPP-8K", Some(0));
    let src = r.top_card(valk);
    {
        let mut ctx = EffectContext::new(&mut r.game, src, Some(valk), 0);
        assert!(ctx.trash_top_security(0));
    }
    while let Some(v) = r.pending_selection_view() {
        r.execute_action(v.selecting_player, v.valid_action_ids[0]).unwrap();
    }
    assert_eq!(r.battle_area_size(1), 0, "8000 DP Digimon deleted");
    assert_eq!(
        r.game.modifiers.granted_security_attack_keyword_bonus(valk),
        0,
        "did delete -> no SA+1"
    );

    // Case 2: opponent has only 9000 DP Digimon -> did NOT delete -> gains SA+1 until end of your turn!
    let mut r2 = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("OPP-9K", 9000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(1, &["FILLER"; 3])
        .start();
    r2.skip_mulligan();
    r2.set_first_player(0);

    let valk2 = r2.place_on_field(0, ID, Some(0));
    r2.place_on_field(1, "OPP-9K", Some(0));
    let src2 = r2.top_card(valk2);
    {
        let mut ctx = EffectContext::new(&mut r2.game, src2, Some(valk2), 0);
        assert!(ctx.trash_top_security(1));
    }
    assert!(r2.pending_selection_view().is_none());
    assert_eq!(r2.battle_area_size(1), 1, "9000 DP survives");
    assert!(
        r2.game.has_keyword(valk2, Keyword::SecurityAttackPlus(1))
            || r2.game.modifiers.granted_security_attack_keyword_bonus(valk2) >= 1,
        "didn't delete -> gains <Security A. +1>"
    );
}
