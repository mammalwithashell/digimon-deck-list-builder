//! BT8-065 CatchMamemon — Digimon, Lv.5, Black, DP 7000, Cost 6.
//! Traits: Mutant. Form: Ultimate. Attribute: Data.
//!
//! Printed text (official Bandai DB):
//!   [When Digivolving] You may return up to 4 Digimon cards with [Mamemon] in
//!     their names from your hand and/or trash to the top of your deck in any
//!     order. If you return 3 or more cards with this effect, <De-Digivolve 1>
//!     1 of your opponent's Digimon.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT8-065";

fn mamemon(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(4);
    c.dp = Some(5000);
    c.colors = vec![CardColor::Black];
    c
}

fn opp_stack_card(id: &str, level: u8) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(i32::from(level) * 1000);
    c.colors = vec![CardColor::Red];
    c
}

#[test]
fn bt8_065_returning_3_mamemon_from_hand_and_trash_triggers_de_digivolve_1() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT8-065 YAML loads")
        .add_card(mamemon("MAME-1", "Mamemon"))
        .add_card(mamemon("MAME-2", "MetalMamemon"))
        .add_card(mamemon("MAME-3", "PrinceMamemon"))
        .add_card(mamemon("NON-MAME", "Agumon"))
        .add_card(opp_stack_card("OPP-LV3", 3))
        .add_card(opp_stack_card("OPP-LV4", 4))
        .hand(0, &["MAME-1", "NON-MAME"])
        .deck(0, &["NON-MAME"; 6])
        .deck(1, &["NON-MAME"; 6])
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let host = r.place_on_field(0, ID, Some(0));
    r.inject_trash(0, "MAME-2");
    r.inject_trash(0, "MAME-3");
    let opp = r.place_stack(1, &["OPP-LV3", "OPP-LV4"]);
    let deck_before = r.deck_size(0);

    r.game.enqueue_triggered(
        EffectTiming::WhenDigivolving,
        TriggerSource::Permanent(host),
    );
    r.game.drain_effect_queue();

    // Pick 3 Mamemon cards across hand + trash in specific order (MAME-1, MAME-2, MAME-3).
    r.choose_prompt_card("MAME-1", None).expect("pick 1");
    r.choose_prompt_card("MAME-2", None).expect("pick 2");
    r.choose_prompt_card("MAME-3", None).expect("pick 3");

    // Now mandatory <De-Digivolve 1> target selection (no 4th Mamemon remains).
    let view = r
        .pending_selection_view()
        .expect("De-Digivolve 1 prompt must appear after returning 3 cards");
    assert!(!view.is_optional);
    let pick = *view.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick).expect("de-digivolve opp");

    assert_eq!(r.deck_size(0), deck_before + 3, "3 cards returned to deck top");
    assert_eq!(
        r.game.players[0]
            .deck
            .last()
            .unwrap()
            .card_id(&r.game.card_data),
        "MAME-3",
        "last returned card sits on top of deck"
    );
    assert_eq!(
        r.game.players[1].battle_area[opp.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-LV3",
        "opponent Digimon was De-Digivolved 1"
    );
}

#[test]
fn bt8_065_returning_only_2_mamemon_does_not_de_digivolve() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT8-065 YAML loads")
        .add_card(mamemon("MAME-1", "Mamemon"))
        .add_card(mamemon("MAME-2", "MetalMamemon"))
        .add_card(mamemon("MAME-3", "PrinceMamemon"))
        .add_card(opp_stack_card("OPP-LV3", 3))
        .add_card(opp_stack_card("OPP-LV4", 4))
        .hand(0, &["MAME-1", "MAME-2", "MAME-3"])
        .deck(0, &["MAME-1"; 5])
        .deck(1, &["MAME-1"; 5])
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let host = r.place_on_field(0, ID, Some(0));
    let opp = r.place_stack(1, &["OPP-LV3", "OPP-LV4"]);

    r.game.enqueue_triggered(
        EffectTiming::WhenDigivolving,
        TriggerSource::Permanent(host),
    );
    r.game.drain_effect_queue();

    r.choose_prompt_card("MAME-1", None).expect("pick 1");
    r.choose_prompt_card("MAME-2", None).expect("pick 2");
    r.decline_prompt().expect("stop at 2 cards");

    assert!(r.pending_selection().is_none(), "no De-Digivolve with only 2 returned");
    assert_eq!(
        r.game.players[1].battle_area[opp.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-LV4",
        "opponent Digimon must remain unaffected"
    );
}
