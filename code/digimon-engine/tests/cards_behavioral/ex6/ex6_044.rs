//! EX6-044 BryweLudramon — Digimon, Lv.6, Black, Cost 12, 12000 DP, Armor/Legend-Arms.
//! - Digivolve: Black Lv.5 / Cost 4; [Digivolve] Lv.5 w/[Legend-Arms] trait: Cost 4.
//! - {Hand} [Main] By paying 3 cost and placing this card as 1 of your [Legend-Arms]
//!   trait or 1 of your level 6 Digimon's bottom digivolution card, <De-Digivolve 1>
//!   all of your opponent's Digimon with as much or less DP as that Digimon.
//! - <Blocker> <Reboot>
//! - [When Digivolving] Until the end of your opponent's turn, 1 of your Digimon
//!   isn't affected by the effects of your opponent's Digimon.
//! - Inherited: <Blocker>; [Opponent's Turn] While this Digimon is [RagnaLoardmon],
//!   this Digimon can't leave the battle area other than by your effects or deletion.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{
    CardColor, CardKind, EffectSourceKind, EffectTiming, GamePhase, Keyword, PlaySource,
};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "EX6-044";

fn digimon(
    id: &str,
    name: &str,
    color: CardColor,
    level: u8,
    dp: i32,
    traits: &[&str],
) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 6;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn ex6_044_alt_digivolve_and_keywords() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-044 compiles")
        .add_card(digimon("LA-5", "Duramon", CardColor::Red, 5, 7000, &["Legend-Arms"]))
        .add_card(digimon("RAGNA", "RagnaLoardmon", CardColor::Red, 7, 15000, &["Legend-Arms"]))
        .add_card(digimon("FILLER", "Filler", CardColor::Black, 3, 2000, &[]))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(8)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    // Alt-digivolve over Red Lv.5 [Legend-Arms] costs 4 memory.
    let base = r.place_on_field(0, "LA-5", Some(0));
    let hand_idx = r.add_to_hand(0, CARD_ID);
    assert!(r
        .game
        .digivolve_from_hand(0, hand_idx, base.index as usize, PlaySource::ByDigivolve));
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), 4, "[Digivolve] Lv.5 w/[Legend-Arms]: Cost 4");

    assert!(r.game.has_keyword(base, Keyword::Blocker), "has <Blocker>");
    assert!(r.game.has_keyword(base, Keyword::Reboot), "has <Reboot>");

    // Inherited <Blocker> under a Lv.7 host.
    let host = r.place_stack(0, &[CARD_ID, "RAGNA"]);
    assert!(
        r.game.has_keyword(host, Keyword::Blocker),
        "grants inherited <Blocker>"
    );
}

#[test]
fn ex6_044_hand_main_tucks_and_de_digivolves_opp_digimon_with_dp_lte_host() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-044 compiles")
        .add_card(digimon("LA-5", "RaijiLudomon", CardColor::Black, 5, 8000, &["Legend-Arms"]))
        .add_card(digimon("PLAIN-4", "Plain4", CardColor::Blue, 4, 4000, &["Beast"]))
        .add_card(digimon("OPP-3", "Opp3", CardColor::Blue, 3, 2000, &[]))
        .add_card(digimon("OPP-4-8K", "Opp4", CardColor::Blue, 4, 8000, &[]))
        .add_card(digimon("OPP-5-10K", "Opp5", CardColor::Blue, 5, 10000, &[]))
        .add_card(digimon("FILLER", "Filler", CardColor::Black, 3, 2000, &[]))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(6)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    // Negative gate: non-Legend-Arms Lv.4 cannot be targeted by {Hand} [Main].
    r.place_on_field(0, "PLAIN-4", Some(0));
    let hand_idx = r.add_to_hand(0, CARD_ID);
    assert!(
        !r.game.activate_hand_main(0, hand_idx),
        "cannot activate without Lv.6 or [Legend-Arms] Digimon"
    );

    // Positive: place 8000 DP [Legend-Arms] host; opponent has 8000 DP stack and 10000 DP stack.
    let host = r.place_on_field(0, "LA-5", Some(0));
    let opp_small = r.place_stack(1, &["OPP-3", "OPP-4-8K"]);
    let opp_big = r.place_stack(1, &["OPP-3", "OPP-5-10K"]);

    assert!(r.game.activate_hand_main(0, hand_idx));
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), 3, "paid 3 cost");
    assert_eq!(
        r.game.players[0].battle_area[host.index as usize]
            .card_sources
            .len(),
        2,
        "EX6-044 placed as bottom digivolution card under host"
    );
    assert_eq!(
        r.game.players[1].battle_area[opp_small.index as usize]
            .card_sources
            .len(),
        1,
        "opponent Digimon with DP <= host (8000 <= 8000) was <De-Digivolve 1>'d"
    );
    assert_eq!(
        r.game.players[1].battle_area[opp_big.index as usize]
            .card_sources
            .len(),
        2,
        "opponent Digimon with DP > host (10000 > 8000) was NOT de-digivolved"
    );
}

#[test]
fn ex6_044_when_digivolving_grants_opponent_digimon_effect_immunity_until_opp_turn_end() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-044 compiles")
        .add_card(digimon("ALLY", "Ally", CardColor::Black, 4, 5000, &[]))
        .add_card(digimon("FILLER", "Filler", CardColor::Black, 3, 2000, &[]))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let brywe = r.place_on_field(0, CARD_ID, Some(0));
    r.game.enqueue_triggered(
        EffectTiming::WhenDigivolving,
        TriggerSource::Permanent(brywe),
    );
    r.game.drain_effect_queue();
    r.auto_resolve().unwrap();

    assert!(
        r.game
            .permanent_is_unaffected_by_effect(brywe, 1, EffectSourceKind::Digimon),
        "protected Digimon is unaffected by opponent's Digimon effects"
    );
    assert!(
        !r.game
            .permanent_is_unaffected_by_effect(brywe, 1, EffectSourceKind::Option),
        "immunity is opponent's Digimon effects only, not Options"
    );
    assert!(
        !r.game
            .permanent_is_unaffected_by_effect(brywe, 1, EffectSourceKind::Tamer),
        "immunity is opponent's Digimon effects only, not Tamers"
    );
    assert!(
        !r.game
            .permanent_is_unaffected_by_effect(brywe, 0, EffectSourceKind::Digimon),
        "own Digimon effects still affect it"
    );

    // Persists through opponent's turn, expires at end of opponent's turn.
    r.end_turn();
    assert!(
        r.game
            .permanent_is_unaffected_by_effect(brywe, 1, EffectSourceKind::Digimon),
        "immunity persists on opponent's turn"
    );
    r.end_turn();
    assert!(
        !r.game
            .permanent_is_unaffected_by_effect(brywe, 1, EffectSourceKind::Digimon),
        "immunity expires after opponent's turn ends"
    );
}

#[test]
fn ex6_044_inherited_ragnaloardmon_cannot_leave_except_own_effect_or_deletion() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-044 compiles")
        .add_card(digimon(
            "RAGNA",
            "RagnaLoardmon",
            CardColor::Red,
            7,
            15000,
            &["Unique", "Legend-Arms"],
        ))
        .add_card(digimon("OTHER-7", "OtherLv7", CardColor::Black, 7, 14000, &[]))
        .add_card(digimon("FILLER", "Filler", CardColor::Black, 3, 2000, &[]))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    // On Your Turn (player 0's turn), [Opponent's Turn] protection is inactive.
    let ragna_yt = r.place_stack(0, &[CARD_ID, "RAGNA"]);
    r.game.materialize_declaratives_full();
    assert!(
        r.game.return_to_hand_from_effect(ragna_yt, 1),
        "protection must NOT apply on your own turn"
    );
    assert_eq!(r.battle_area_size(0), 0);

    // Switch to Opponent's Turn (player 1's turn).
    r.end_turn();
    let ragna = r.place_stack(0, &[CARD_ID, "RAGNA"]);
    let other = r.place_stack(0, &[CARD_ID, "OTHER-7"]);
    r.game.materialize_declaratives_full();

    // Opponent bounce to hand / deck is blocked for [RagnaLoardmon].
    assert!(
        !r.game.return_to_hand_from_effect(ragna, 1),
        "[RagnaLoardmon] cannot be returned to hand by opponent's effect on opponent's turn"
    );
    assert!(
        !r.game.return_to_deck_from_effect(ragna, 1),
        "[RagnaLoardmon] cannot be returned to deck by opponent's effect on opponent's turn"
    );
    assert_eq!(r.battle_area_size(0), 2);

    // Non-[RagnaLoardmon] host is NOT protected.
    assert!(
        r.game.return_to_hand_from_effect(other, 1),
        "non-[RagnaLoardmon] Digimon can still leave via opponent's effect"
    );
    assert_eq!(r.battle_area_size(0), 1);

    // Own effect CAN make [RagnaLoardmon] leave ("other than by your effects").
    let ragna_idx = r.perm_handle(0, 0);
    assert!(
        r.game.return_to_hand_from_effect(ragna_idx, 0),
        "controller's own effect can still remove [RagnaLoardmon]"
    );
    assert_eq!(r.battle_area_size(0), 0);

    // Deletion CAN still delete [RagnaLoardmon] ("or deletion").
    let ragna_del = r.place_stack(0, &[CARD_ID, "RAGNA"]);
    r.game.materialize_declaratives_full();
    r.game
        .delete_permanent_with_cause(ragna_del, ReplacementCause::OpponentEffect);
    assert_eq!(
        r.battle_area_size(0),
        0,
        "deletion is NOT blocked by CannotLeaveBattleAreaExceptDeletion"
    );
}
