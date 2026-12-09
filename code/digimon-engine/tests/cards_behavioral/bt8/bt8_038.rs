//! BT8-038 Magnamon — Digimon, Lv.4, Yellow/Blue, DP 7000, Cost 7.
//! Traits: Holy Warrior, Royal Knight. Form: Armor Form. Attribute: Free.
//!
//! Printed text (official Bandai DB):
//!   [Digivolve] 3 from [Veemon]
//!   <Blocker>
//!   <Armor Purge>
//!   [When Digivolving] Unsuspend this Digimon, and it gets +2000 DP until the
//!     end of your opponent's next turn for each card with [Armor Form] in its
//!     traits in your trash.

use crate::alt_digivolve_support::*;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword, PlaySource};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT8-038";

fn armor_card(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(4);
    c.dp = Some(5000);
    c.colors = vec![CardColor::Yellow];
    c.traits = vec!["Armor Form".to_string()];
    c
}

#[test]
fn bt8_038_alt_digivolve_routes_from_yellow_blue_lv3_and_veemon() {
    assert_single_route(ID, base("Y3", "Yellow Rookie", 3, &[CardColor::Yellow], &[]), 4);
    assert_single_route(ID, base("B3", "Blue Rookie", 3, &[CardColor::Blue], &[]), 4);
    assert_single_route(ID, base("V3R", "Veemon", 3, &[CardColor::Red], &[]), 3);
    assert_cost_choice(ID, base("V3B", "Veemon", 3, &[CardColor::Blue], &[]), 3, 4);
    assert_not_offered(ID, base("R3", "Red Rookie", 3, &[CardColor::Red], &[]));
}

#[test]
fn bt8_038_has_blocker_and_armor_purge_and_wd_unsuspends_and_gains_dp_per_armor_in_trash() {
    let mut base_veemon = make_test_card("VEEMON", "Veemon");
    base_veemon.card_kind = CardKind::Digimon;
    base_veemon.level = Some(3);
    base_veemon.dp = Some(2000);
    base_veemon.colors = vec![CardColor::Red];

    let mut non_armor = make_test_card("NON-ARMOR", "NonArmor");
    non_armor.card_kind = CardKind::Digimon;
    non_armor.level = Some(3);
    non_armor.dp = Some(3000);

    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT8-038 YAML loads")
        .add_card(base_veemon)
        .add_card(armor_card("ARMOR-1"))
        .add_card(armor_card("ARMOR-2"))
        .add_card(non_armor)
        .hand(0, &[ID])
        .deck(0, &["NON-ARMOR"; 10])
        .deck(1, &["NON-ARMOR"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let host = r.place_field_stack(0, &["VEEMON"], true, 0);
    r.inject_trash(0, "ARMOR-1");
    r.inject_trash(0, "ARMOR-2");
    r.inject_trash(0, "NON-ARMOR");

    r.game
        .digivolve_from_hand(0, 0, host.index as usize, PlaySource::ByHand);

    assert!(r.game.has_keyword(host, Keyword::Blocker), "BT8-038 has Blocker");
    assert!(
        r.game.has_keyword(host, Keyword::ArmorPurge),
        "BT8-038 has Armor Purge"
    );
    assert!(
        !r.game.players[0].battle_area[host.index as usize].is_suspended,
        "[When Digivolving] must unsuspend this Digimon"
    );
    // Base 7000 + 2 * 2000 = 11000 DP.
    assert_eq!(
        r.effective_dp(host),
        Some(11000),
        "+2000 DP for each [Armor Form] card in trash (2 cards = +4000)"
    );

    // Persists through opponent's turn and expires after opponent's turn ends.
    r.end_turn(); // P1's turn
    assert_eq!(
        r.effective_dp(host),
        Some(11000),
        "DP boost persists during opponent's turn"
    );
    r.end_turn(); // Back to P0's turn
    assert_eq!(
        r.effective_dp(host),
        Some(7000),
        "DP boost expires at end of opponent's next turn"
    );
}

#[test]
fn bt8_038_wd_zero_armor_in_trash_still_unsuspends_with_zero_dp_gain() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT8-038 YAML loads")
        .start();
    r.skip_mulligan();
    let host = r.place_field_stack(0, &[ID], true, 0);

    r.game.enqueue_triggered(
        EffectTiming::WhenDigivolving,
        TriggerSource::Permanent(host),
    );
    r.game.drain_effect_queue();

    assert!(!r.game.players[0].battle_area[host.index as usize].is_suspended);
    assert_eq!(r.effective_dp(host), Some(7000));
}
