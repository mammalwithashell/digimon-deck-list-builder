//! ST13-05 Durandamon — behavioral tests.
//!
//! Printed:
//!   [Your Turn] [Once Per Turn] When one of your effects places a
//!     digivolution card under this Digimon, this Digimon gets +3000 DP and
//!     gains <Security A. +1> for the turn.
//!   [When Attacking] Reveal the top 3 cards of your deck. You may play 1
//!     Digimon card with the [Legend-Arms] trait and a play cost of 7 or less
//!     among them without paying its memory cost. Place the rest at the bottom
//!     of your deck in any order.
//!   Inherited: [Your Turn] While this Digimon is [RagnaLoardmon], it doesn't
//!     activate [Security] effects on Option cards it checks.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword, ModifierType};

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
fn st13_05_source_added_buff_when_attacking_play_and_inherited_option_sec_lock() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST13-05")
        .expect("ST13-05 loads")
        .dsl_card("ST13-09")
        .expect("ST13-09 loads")
        .add_card(mon("LA-PLAY", "LaPlay", 4, CardColor::Red, 5, 5000, &["Legend-Arms"]))
        .add_card(mon("MISS-1", "Miss1", 3, CardColor::Blue, 3, 2000, &[]))
        .add_card(mon("MISS-2", "Miss2", 3, CardColor::Blue, 3, 2000, &[]))
        .add_card(mon("RAGNA", "RagnaLoardmon", 7, CardColor::Red, 15, 15000, &["Legend-Arms"]))
        .add_card(mon("SEC-1K", "Sec1K", 3, CardColor::Blue, 3, 1000, &[]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER", "FILLER", "FILLER", "MISS-2", "LA-PLAY", "MISS-1"])
        .deck(1, &["FILLER"; 10])
        .security(1, &["SEC-1K"; 3])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.game.turn_count = 2;

    // 1) Placing Ludomon under Durandamon via effect triggers +3000 DP and <Security A. +1>.
    let duranda = r.place_on_field(0, "ST13-05", Some(0));
    let ludo = r.place_on_field(0, "ST13-09", Some(0));
    r.fire_on_play(0, ludo.index as usize);

    // Ludomon picks Durandamon as host (top card MISS-1 goes to hand).
    let host_sel = r.pending_selection_view().expect("Ludomon host prompt");
    let pick_host = *host_sel.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick_host).unwrap();

    while let Some(sel) = r.pending_selection_view() {
        let act = if sel.is_optional {
            PASS
        } else {
            sel.valid_action_ids[0]
        };
        r.execute_action(sel.selecting_player, act).unwrap();
    }

    assert_eq!(
        r.effective_dp(duranda),
        Some(14000),
        "Durandamon must gain +3000 DP (11000 -> 14000) when effect places a source under it"
    );
    assert!(
        r.game.has_keyword(duranda, Keyword::SecurityAttackPlus(1)),
        "Durandamon must gain <Security A. +1> for the turn"
    );

    // 2) [When Attacking] reveals top 3 (LA-PLAY, MISS-2, FILLER) and plays LA-PLAY free.
    let _ = r.attack_player(duranda, 1, false);
    while let Some(sel) = r.pending_selection_view() {
        let act = *sel
            .valid_action_ids
            .iter()
            .find(|&&a| a != PASS)
            .unwrap_or(&sel.valid_action_ids[0]);
        r.execute_action(sel.selecting_player, act).unwrap();
    }
    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "LA-PLAY"),
        "Durandamon [When Attacking] must play revealed [Legend-Arms] Digimon cost <= 7 free"
    );

    // 3) Inherited [Your Turn] while [RagnaLoardmon] -> DoesNotActivateOptionSecurityEffects.
    let ragna = r.place_stack(0, &["ST13-05", "RAGNA"]);
    r.game.tick_declarative_effects();
    assert!(
        r.game
            .modifiers
            .has(ragna, ModifierType::DoesNotActivateOptionSecurityEffects),
        "Durandamon inherited must grant DoesNotActivateOptionSecurityEffects while host is RagnaLoardmon"
    );
}
