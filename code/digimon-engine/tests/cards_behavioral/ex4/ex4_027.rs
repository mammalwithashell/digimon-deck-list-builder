//! EX4-027 GoldVeedramon — Digimon, Lv.4, Yellow/Blue, DP 6000, Cost 6.
//!
//! Printed text (official Bandai DB — data/card_bundles/EX4-027.md):
//!   [Digivolve] 2 from [Veemon]
//!   ＜Armor Purge＞
//!   [When Digivolving] 1 of your opponent's Digimon gets -2000 DP for the
//!   turn. If you have a blue or yellow Tamer in play, or if you have a card
//!   with the [Armor Form] trait in your trash, 1 of your opponent's Digimon
//!   with 6000 DP or less can't attack or block until the end of your
//!   opponent's turn.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword, ModifierType};
use digimon_engine::selection::TriggerSource;

fn digimon(id: &str, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Red];
    c.level = Some(5);
    c.play_cost = 6;
    c.dp = Some(dp);
    c
}

fn tamer(id: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![color];
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c
}

#[test]
fn ex4_027_has_armor_purge_and_wd_minus_2000_then_locks_6000_dp_or_less_with_tamer() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX4-027")
        .expect("EX4-027 YAML compiles")
        .add_card(digimon("OPP-8K", 8000))
        .add_card(digimon("OPP-9K", 9000))
        .add_card(tamer("BLUE-TAMER", CardColor::Blue))
        .add_card(digimon("PAD", 2000))
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let gv = r.place_on_field(0, "EX4-027", Some(0));
    assert!(r.game.has_keyword(gv, Keyword::ArmorPurge));
    r.place_on_field(0, "BLUE-TAMER", Some(0));
    let opp_8k = r.place_on_field(1, "OPP-8K", Some(0));
    r.place_on_field(1, "OPP-9K", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(gv));
    r.game.drain_effect_queue();

    // First pick: give OPP-8K -2000 DP -> drops to 6000 DP.
    let dp_sel = r.pending_selection_view().expect("pick -2000 DP target");
    r.execute_action(0, dp_sel.valid_action_ids[0])
        .expect("debuff OPP-8K");
    assert_eq!(r.effective_dp(opp_8k), Some(6000));

    // Second pick (blue Tamer in play): only OPP-8K (now 6000 DP) is <= 6000 DP.
    let lock_sel = r
        .pending_selection_view()
        .expect("pick <=6000 DP Digimon to lock");
    assert_eq!(lock_sel.valid_action_ids.len(), 1);
    r.execute_action(0, lock_sel.valid_action_ids[0])
        .expect("lock OPP-8K");

    assert!(r.modifiers().has(opp_8k, ModifierType::CannotAttack));
    assert!(r.modifiers().has(opp_8k, ModifierType::CannotBlock));
}

#[test]
fn ex4_027_wd_locks_with_armor_form_in_trash_even_without_tamer() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX4-027")
        .expect("EX4-027 YAML compiles")
        .add_card(digimon("OPP-5K", 5000))
        .add_card(digimon("PAD", 2000))
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    // Another EX4-027 in trash has Form: Armor Form.
    r.inject_trash(0, "EX4-027");
    let gv = r.place_on_field(0, "EX4-027", Some(0));
    let opp = r.place_on_field(1, "OPP-5K", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(gv));
    r.game.drain_effect_queue();

    let dp_sel = r.pending_selection_view().expect("pick -2000 DP target");
    r.execute_action(0, dp_sel.valid_action_ids[0])
        .expect("debuff OPP-5K");
    let lock_sel = r.pending_selection_view().expect("pick lock target");
    r.execute_action(0, lock_sel.valid_action_ids[0])
        .expect("lock OPP-5K");

    assert!(r.modifiers().has(opp, ModifierType::CannotAttack));
    assert!(r.modifiers().has(opp, ModifierType::CannotBlock));
}
