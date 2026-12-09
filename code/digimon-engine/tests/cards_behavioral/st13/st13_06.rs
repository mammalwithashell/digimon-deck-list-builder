//! ST13-06 RagnaLoardmon — behavioral tests.
//!
//! Printed:
//!   [DNA Digivolve] Red Lv.6 + Black Lv.6 : Cost 0
//!   [When Digivolving] <Blitz> When DNA digivolving, for every 4 cards in
//!     this Digimon's digivolution cards, delete 1 of your opponent's Digimon
//!     with a play cost of 20 or less and trash the top card of your opponent's
//!     security stack.
//!   [All Turns] [Once Per Turn] When a card is removed from a player's
//!     security stack, unsuspend this Digimon.

use digimon_engine::action::space::{DNA_DIGIVOLVE_START, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

fn mon(id: &str, level: u8, color: CardColor, cost: u16, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.play_cost = cost;
    c.dp = Some(dp);
    c
}

#[test]
fn st13_06_dna_digivolve_deletes_and_trashes_security_per_4_sources_and_unsuspends_on_sec_loss() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST13-06")
        .expect("ST13-06 loads")
        .add_card(mon("SRC-3", 3, CardColor::Red, 3, 2000))
        .add_card(mon("SRC-4", 4, CardColor::Red, 4, 4000))
        .add_card(mon("SRC-5", 5, CardColor::Red, 7, 7000))
        .add_card(mon("RED-6", 6, CardColor::Red, 11, 11000))
        .add_card(mon("BLK-6", 6, CardColor::Black, 11, 12000))
        .add_card(mon("OPP-A", 4, CardColor::Blue, 5, 5000))
        .add_card(mon("OPP-B", 5, CardColor::Blue, 7, 7000))
        .add_card(mon("SEC-CARD", 3, CardColor::Blue, 3, 1000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(1, &["SEC-CARD"; 4])
        .hand(0, &["ST13-06"])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    // Two 4-card stacks -> DNA produces 8 digivolution cards under RagnaLoardmon (floor(8/4) = 2).
    let _red_stack = r.place_stack(0, &["SRC-3", "SRC-4", "SRC-5", "RED-6"]);
    let _blk_stack = r.place_stack(0, &["SRC-3", "SRC-4", "SRC-5", "BLK-6"]);
    r.place_on_field(1, "OPP-A", Some(0));
    r.place_on_field(1, "OPP-B", Some(0));

    // DNA digivolve ST13-06 from hand index 0.
    r.game.decode_action(DNA_DIGIVOLVE_START, 0);

    // Pick DNA materials, then pick 2 opponent Digimon to delete.
    let mut steps = 0;
    while let Some(sel) = r.pending_selection_view() {
        let act = *sel
            .valid_action_ids
            .iter()
            .find(|&&a| a != PASS)
            .unwrap_or(&sel.valid_action_ids[0]);
        r.execute_action(sel.selecting_player, act).unwrap();
        steps += 1;
        assert!(steps < 12, "DNA digivolve and [When Digivolving] must finish");
    }

    assert_eq!(r.battle_area_size(1), 0, "8 sources => floor(8/4)=2 deletions");
    assert_eq!(
        r.security_count(1),
        2,
        "8 sources => floor(8/4)=2 opponent security trashed (4 -> 2)"
    );
}

#[test]
fn st13_06_all_turns_opt_unsuspends_when_security_is_removed() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST13-06")
        .expect("ST13-06 loads")
        .add_card(mon("SEC-CARD", 3, CardColor::Blue, 3, 1000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(1, &["SEC-CARD"; 3])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.game.turn_count = 2;

    let ragna = r.place_on_field(0, "ST13-06", Some(0));
    // Attacking opponent suspends RagnaLoardmon, removes 1 opponent security card,
    // and triggers [All Turns][OPT] to unsuspend RagnaLoardmon!
    let _ = r.attack_player(ragna, 1, false);
    assert_eq!(r.security_count(1), 2, "security check removed 1 opponent security");
    assert!(
        !r.game.players[0].battle_area[ragna.index as usize].is_suspended,
        "RagnaLoardmon must unsuspend when a card is removed from a security stack"
    );
}
