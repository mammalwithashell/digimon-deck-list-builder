//! ST22-06 Sakuyamon: Maid Mode — Digimon, Lv.6, Yellow, DP 12000, Cost 11.
//!
//! Printed text (official Bandai DB — data/card_bundles/ST22-06.md):
//!   [Digivolve] [Sakuyamon]: Cost 1
//!   [On Play] [When Digivolving] You may use 1 Option card with the
//!   [Onmyōjutsu] or [Plug-In] trait from your hand or under your Tamers
//!   without paying the cost.
//!   [All Turns] [Once Per Turn] When you use Option cards or your security
//!   stack is removed from, by placing 1 of your opponent's Digimon with the
//!   lowest DP as the bottom security card, trash their top security card.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, ModifierType};
use digimon_engine::selection::TriggerSource;

fn digimon(id: &str, name: &str, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(4);
    c.play_cost = 5;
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
fn st22_06_when_digivolving_uses_plugin_and_all_turns_places_lowest_dp_to_trash_top_sec() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST22-06")
        .expect("ST22-06 YAML compiles")
        .dsl_card("ST22-09")
        .expect("ST22-09 Plug-In compiles")
        .add_card(tamer("RIKA"))
        .add_card(digimon("OPP-LOW", "OppLow", CardColor::Red, 3000))
        .add_card(digimon("OPP-HIGH", "OppHigh", CardColor::Red, 8000))
        .add_card(digimon("PAD", "Pad", CardColor::Yellow, 2000))
        .hand(0, &["ST22-09"])
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .security(1, &["PAD", "PAD"])
        .memory(0)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let maid = r.place_on_field(0, "ST22-06", Some(0));
    r.place_on_field(0, "RIKA", Some(0));
    r.place_on_field(1, "OPP-LOW", Some(0));
    let opp_high = r.place_on_field(1, "OPP-HIGH", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(maid));
    r.game.drain_effect_queue();

    // Accept [WD] to use ST22-09 from hand free.
    r.accept_optional_trigger().expect("accept [WD]");
    r.choose_prompt_card("ST22-09", None)
        .expect("use ST22-09 from hand");
    // Decline ST22-09 link, then pick opp_high to freeze.
    r.decline_prompt().expect("decline ST22-09 link");
    let freeze_sel = r.pending_selection_view().expect("pick opp to freeze");
    let high_action = freeze_sel
        .valid_action_ids
        .iter()
        .copied()
        .nth(1)
        .expect("OPP-HIGH action");
    r.execute_action(0, high_action).expect("freeze OPP-HIGH");
    assert!(r.modifiers().has(opp_high, ModifierType::CannotSuspend));

    // Using ST22-09 triggers ST22-06 [All Turns][OPT]: place opponent's lowest DP Digimon (OPP-LOW) as bottom security, then trash opponent's top security.
    let sec_sel = r
        .pending_selection_view()
        .expect("select lowest DP opponent Digimon to place in security");
    assert!(sec_sel.is_optional);
    assert_eq!(
        sec_sel.valid_action_ids.len(),
        1,
        "only OPP-LOW (3000 DP) is eligible"
    );
    r.execute_action(0, sec_sel.valid_action_ids[0])
        .expect("place OPP-LOW as bottom security");

    assert_eq!(r.battle_area_size(1), 1, "OPP-LOW left battle area");
    // Security started at 2, +1 (OPP-LOW at bottom), -1 (top trashed) = 2.
    assert_eq!(r.security_count(1), 2);
    assert_eq!(r.trash_size(1), 1, "opponent top security was trashed");
}
