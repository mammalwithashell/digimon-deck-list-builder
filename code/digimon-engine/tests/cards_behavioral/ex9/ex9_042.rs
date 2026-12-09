//! EX9-042 Toropiamon — behavioral tests.
//!
//! Printed:
//!   [Digivolve] Lv.4 w/[WG] trait: Cost 3
//!   [On Play] [When Digivolving] Suspend 1 of your opponent's Digimon. Then,
//!     1 of their Digimon can't unsuspend until their turn ends.
//!   [All Turns] [Once Per Turn] When effects suspend any of your [WG] trait
//!     Digimon, this Digimon may digivolve into a [WG] trait Digimon card in
//!     the hand without paying the cost.
//!   Inherited: [End of Your Turn] [Once Per Turn] 1 of your Digimon with the
//!     [WG] trait may unsuspend.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, ModifierType};
use digimon_engine::selection::TriggerSource;

fn mon(
    id: &str,
    name: &str,
    level: u8,
    color: CardColor,
    cost: u16,
    dp: i32,
    traits: &[&str],
) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.play_cost = cost;
    c.dp = Some(dp);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn ex9_042_on_play_suspends_and_freezes_and_effect_suspend_digivolves_free() {
    let mut wg6 = mon("WG-6", "WGSix", 6, CardColor::Green, 11, 11000, &["WG"]);
    wg6.evo_costs.push(EvoCost {
        card_color: CardColor::Green as u8,
        level: 5,
        memory_cost: 3,
    });

    let mut r = DebugRunner::builder()
        .dsl_card("EX9-042")
        .expect("EX9-042 loads")
        .add_card(wg6)
        .add_card(mon("WG-ALLY", "WGAlly", 3, CardColor::Green, 3, 2000, &["WG"]))
        .add_card(mon("OPP-MON", "OppMon", 4, CardColor::Blue, 5, 5000, &[]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["WG-6"])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let toro = r.place_on_field(0, "EX9-042", Some(0));
    let ally = r.place_on_field(0, "WG-ALLY", Some(0));
    let opp = r.place_on_field(1, "OPP-MON", Some(0));

    // [On Play]: suspend 1 opponent Digimon, then 1 of their Digimon can't unsuspend.
    r.fire_on_play(0, toro.index as usize);
    let s1 = r.pending_selection_view().expect("suspend target prompt");
    r.execute_action(0, s1.valid_action_ids[0]).unwrap();
    let s2 = r.pending_selection_view().expect("cannot-unsuspend target prompt");
    r.execute_action(0, s2.valid_action_ids[0]).unwrap();

    assert!(r.game.players[1].battle_area[opp.index as usize].is_suspended);
    assert!(r.game.modifiers.has(opp, ModifierType::CannotUnsuspend));

    // [All Turns][OPT] when an EFFECT suspends a [WG] ally -> Toropiamon may free-digivolve into WG-6.
    r.game.suspend_with_cause(ally, true);
    let digi_sel = r
        .pending_selection_view()
        .expect("effect-suspend of [WG] ally must offer free digivolve into [WG] hand card");
    let pick_wg6 = *digi_sel.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick_wg6).unwrap();

    assert_eq!(
        r.game.players[0].battle_area[toro.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "WG-6",
        "Toropiamon must digivolve into WG-6"
    );
    assert_eq!(r.memory(), 3, "digivolution must be without paying the cost");

    // Inherited [End of Your Turn][OPT]: 1 of your [WG] Digimon may unsuspend.
    r.game.enqueue_triggered(
        EffectTiming::EndOfYourTurn,
        TriggerSource::Permanent(toro),
    );
    r.game.drain_effect_queue();
    let eot_sel = r
        .pending_selection_view()
        .expect("inherited [EoT] must prompt to unsuspend 1 [WG] Digimon");
    let pick_ally = *eot_sel
        .valid_action_ids
        .iter()
        .find(|&&a| a != PASS)
        .unwrap();
    r.execute_action(0, pick_ally).unwrap();
    // After picking ally (or toro), at least one [WG] Digimon unsuspended without error.
    assert!(r.pending_selection_view().is_none());
}
