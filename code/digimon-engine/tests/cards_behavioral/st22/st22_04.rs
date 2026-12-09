//! ST22-04 Taomon — Digimon, Lv.5, Yellow, DP 7000, Cost 7.
//!
//! Printed text (official Bandai DB — data/card_bundles/ST22-04.md):
//!   [On Play] [When Digivolving] Until your opponent's turn ends, 1 of their
//!   Digimon can't activate [When Digivolving] effects and gets -3000 DP.
//!   [When Attacking] [Once Per Turn] You may use 1 Option card with the
//!   [Onmyōjutsu] or [Plug-In] trait from your hand or under your Tamers
//!   without paying the cost.
//!   Inherited Effect:
//!   [End of Attack] [Once Per Turn] By trashing your top security card, 1 of
//!   your Digimon with [Sakuyamon] in its name unsuspends.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, ModifierType};
use digimon_engine::selection::TriggerSource;

fn digimon(id: &str, name: &str, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(5);
    c.play_cost = 6;
    c.dp = Some(dp);
    c
}

fn tamer(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Yellow];
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c
}

#[test]
fn st22_04_on_play_applies_cannot_activate_wd_and_minus_3000_dp() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST22-04")
        .expect("ST22-04 YAML compiles")
        .add_card(digimon("OPP", "OppMon", CardColor::Red, 6000))
        .add_card(digimon("PAD", "Pad", CardColor::Yellow, 2000))
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let taomon = r.place_on_field(0, "ST22-04", Some(0));
    let opp = r.place_on_field(1, "OPP", Some(0));

    r.fire_on_play(0, taomon.index as usize);
    let sel = r.pending_selection_view().expect("target opp Digimon");
    r.execute_action(0, sel.valid_action_ids[0])
        .expect("select OPP");

    assert_eq!(r.effective_dp(opp), Some(3000));
    assert!(r
        .modifiers()
        .has(opp, ModifierType::CannotActivateWhenDigivolvingEffects));
}

#[test]
fn st22_04_when_attacking_uses_plugin_from_under_tamer_free() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST22-04")
        .expect("ST22-04 YAML compiles")
        .dsl_card("ST22-09")
        .expect("ST22-09 Plug-In compiles")
        .add_card(tamer("RIKA"))
        .add_card(digimon("OPP", "OppMon", CardColor::Red, 6000))
        .add_card(digimon("PAD", "Pad", CardColor::Yellow, 2000))
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .security(1, &["PAD"; 3])
        .memory(0)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let taomon = r.place_on_field(0, "ST22-04", Some(0));
    let rika = r.place_on_field(0, "RIKA", Some(0));
    r.push_source(rika, "ST22-09");
    let opp = r.place_on_field(1, "OPP", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(taomon));
    r.game.drain_effect_queue();

    r.accept_optional_trigger().expect("accept ST22-04 [WA]");
    // Only under-Tamer origin is legal -> collapses directly to source selection.
    let sel = r
        .pending_selection_view()
        .expect("select ST22-09 under Rika");
    r.execute_action(0, sel.valid_action_ids[0])
        .expect("pick ST22-09 under Tamer");
    // Choose "Play as a [Main] Option" on ST22-09 Plug-In mode choice.
    if r.pending_kind() == Some(digimon_engine::selection::SelectionKind::EffectChoice) {
        let mode_sel = r.pending_selection_view().expect("Plug-In mode choice");
        r.execute_action(0, mode_sel.valid_action_ids[0])
            .expect("play ST22-09 as [Main] Option");
    }
    // Decline ST22-09 free link, then pick opp Digimon for CannotSuspend.
    r.decline_prompt().expect("decline ST22-09 link");
    let lock_sel = r.pending_selection_view().expect("pick opp to freeze");
    r.execute_action(0, lock_sel.valid_action_ids[0])
        .expect("freeze OPP");

    assert_eq!(r.memory(), 0, "using Option under Tamer must cost 0");
    assert!(r.modifiers().has(opp, ModifierType::CannotSuspend));
}

#[test]
fn st22_04_inherited_end_of_attack_trashes_top_security_to_unsuspend_sakuyamon() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST22-04")
        .expect("ST22-04 YAML compiles")
        .add_card(digimon("SAKUYA", "Sakuyamon", CardColor::Yellow, 11000))
        .add_card(digimon("PAD", "Pad", CardColor::Yellow, 2000))
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .security(0, &["PAD", "PAD"])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let sakuya = r.place_field_stack(0, &["ST22-04", "SAKUYA"], true, 0);
    assert!(r.game.players[0].battle_area[sakuya.index as usize].is_suspended);

    r.game
        .enqueue_triggered(EffectTiming::EndOfAttack, TriggerSource::Permanent(sakuya));
    r.game.drain_effect_queue();

    r.accept_optional_trigger()
        .expect("accept trash top security");
    let sel = r.pending_selection_view().expect("select Sakuyamon");
    r.execute_action(0, sel.valid_action_ids[0])
        .expect("unsuspend Sakuyamon");

    assert_eq!(r.security_count(0), 1);
    assert!(!r.game.players[0].battle_area[sakuya.index as usize].is_suspended);
}
