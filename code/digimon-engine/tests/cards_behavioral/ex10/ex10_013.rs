//! EX10-013 Lucemon — Digimon, Lv.3, Yellow, Cost 10, 10000 DP, Angel.
//! - [Digivolve] [Cupimon]: Cost 5
//! - <Blocker>
//! - [Breeding] [When Digivolving] This Digimon may move.
//! - [End of Your Turn] By returning 5 cards with [Lucemon] in their texts
//!   from your trash to the bottom of the deck, this Digimon may digivolve
//!   into [Lucemon: Chaos Mode] in the trash without paying the cost.
//! - Inherited: <Blocker>

#![allow(dead_code, unused_imports)]

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword, PlaySource};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "EX10-013";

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
    c.play_cost = 5;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn cupimon() -> CardData {
    let mut c = make_test_card("CUPI", "Cupimon");
    c.card_kind = CardKind::DigiEgg;
    c.colors = vec![CardColor::Yellow];
    c.level = Some(2);
    c.dp = None;
    c
}

fn lucemon_text_card(id: &str) -> CardData {
    let mut c = digimon(id, "Lucemon Support", CardColor::Purple, 3, 2000, &["Angel"]);
    c.effect_text = "References [Lucemon] in its text.".to_string();
    c
}

fn chaos_mode() -> CardData {
    let mut c = digimon(
        "CHAOS",
        "Lucemon: Chaos Mode",
        CardColor::Purple,
        5,
        13000,
        &["Demon Lord", "Seven Great Demon Lords"],
    );
    c.evo_costs.push(EvoCost {
        card_color: CardColor::Yellow as u8,
        level: 3,
        memory_cost: 6,
    });
    c
}

#[test]
fn ex10_013_alt_digivolve_over_cupimon_and_blocker_keywords() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX10-013 compiles")
        .add_card(digimon("CUPI-FIELD", "Cupimon", CardColor::Yellow, 2, 1000, &[]))
        .add_card(chaos_mode())
        .add_card(digimon("FILLER", "Filler", CardColor::Yellow, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(8)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    // Alt-digivolve over [Cupimon] costs 5 memory.
    let base = r.place_on_field(0, "CUPI-FIELD", Some(0));
    let hand_idx = r.add_to_hand(0, CARD_ID);
    assert!(r
        .game
        .digivolve_from_hand(0, hand_idx, base.index as usize, PlaySource::ByDigivolve));
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), 3, "[Digivolve] [Cupimon]: Cost 5 (8 - 5 = 3)");
    assert!(
        r.game.has_keyword(base, Keyword::Blocker),
        "EX10-013 has <Blocker>"
    );

    // Inherited <Blocker> under a host stack.
    let host = r.place_stack(0, &[CARD_ID, "CHAOS"]);
    assert!(
        r.game.has_keyword(host, Keyword::Blocker),
        "EX10-013 grants inherited <Blocker>"
    );
}

#[test]
fn ex10_013_breeding_when_digivolving_may_move_accept_and_decline() {
    // Accept moving from breeding to battle area.
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX10-013 compiles")
        .add_card(cupimon())
        .add_card(digimon("FILLER", "Filler", CardColor::Yellow, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(8)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    r.place_in_breeding(0, "CUPI");
    let h = r.add_to_hand(0, CARD_ID);
    assert!(
        r.game
            .digivolve_from_hand_onto_breeding(0, h, PlaySource::ByDigivolve),
        "Lucemon digivolves onto Cupimon in breeding"
    );
    assert!(
        r.pending_is_optional(),
        "[Breeding][When Digivolving] must surface optional move prompt"
    );
    r.accept_optional_trigger().expect("accept move from breeding");
    r.auto_resolve().unwrap();

    assert!(
        r.game.players[0].breeding_area.is_none(),
        "breeding area emptied after moving"
    );
    assert_eq!(r.battle_area_size(0), 1, "Lucemon moved to battle area");
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        CARD_ID
    );

    // Decline moving: stays in breeding area.
    let mut r2 = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX10-013 compiles")
        .add_card(cupimon())
        .add_card(digimon("FILLER", "Filler", CardColor::Yellow, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(8)
        .start();
    r2.skip_mulligan();
    r2.set_first_player(0);
    r2.set_phase(GamePhase::Main);

    r2.place_in_breeding(0, "CUPI");
    let h2 = r2.add_to_hand(0, CARD_ID);
    assert!(r2
        .game
        .digivolve_from_hand_onto_breeding(0, h2, PlaySource::ByDigivolve));
    assert!(r2.pending_is_optional());
    r2.decline_optional_trigger().expect("decline move from breeding");
    r2.auto_resolve().unwrap();

    assert!(
        r2.game.players[0].breeding_area.is_some(),
        "declining keeps Lucemon in breeding"
    );
    assert_eq!(r2.battle_area_size(0), 0);
}

#[test]
fn ex10_013_eot_returns_5_lucemon_text_cards_and_digivolves_into_chaos_mode_free() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX10-013 compiles")
        .add_card(lucemon_text_card("LT-1"))
        .add_card(lucemon_text_card("LT-2"))
        .add_card(lucemon_text_card("LT-3"))
        .add_card(lucemon_text_card("LT-4"))
        .add_card(lucemon_text_card("LT-5"))
        .add_card(chaos_mode())
        .add_card(digimon("FILLER", "Filler", CardColor::Yellow, 3, 1000, &[]))
        .deck(0, &["FILLER"; 5])
        .deck(1, &["FILLER"; 5])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let luce = r.place_on_field(0, CARD_ID, Some(0));
    for id in ["LT-1", "LT-2", "LT-3", "LT-4", "LT-5", "CHAOS"] {
        r.inject_trash(0, id);
    }

    r.game
        .enqueue_triggered(EffectTiming::EndOfYourTurn, TriggerSource::Permanent(luce));
    r.game.drain_effect_queue();
    assert!(
        r.pending_is_optional(),
        "[End of Your Turn] offers optional activation with 5 [Lucemon]-text cards in trash"
    );
    r.accept_optional_trigger().expect("accept EOT effect");

    // Pick 5 [Lucemon]-text cards to return to bottom of deck (pick the LT-* cards, leaving CHAOS in trash).
    for _ in 0..5 {
        let v = r
            .pending_selection_view()
            .expect("select [Lucemon]-text card from trash");
        r.execute_action(v.selecting_player, v.valid_action_ids[0])
            .expect("pick LT card");
    }

    // Pick [Lucemon: Chaos Mode] from trash to digivolve free.
    let v_chaos = r
        .pending_selection_view()
        .expect("select [Lucemon: Chaos Mode] from trash");
    let chaos_pick = v_chaos
        .valid_action_ids
        .iter()
        .copied()
        .find(|&id| id != PASS)
        .expect("Chaos Mode candidate in trash");
    r.execute_action(v_chaos.selecting_player, chaos_pick)
        .expect("digivolve into Chaos Mode");
    r.auto_resolve().unwrap();

    assert_eq!(
        r.deck_size(0),
        9,
        "5 initial deck + 5 returned to bottom - 1 digivolve draw = 9"
    );
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "CHAOS",
        "Lucemon digivolved into Lucemon: Chaos Mode from trash"
    );
    assert_eq!(r.memory(), 3, "digivolved without paying the cost");
}

#[test]
fn ex10_013_eot_does_not_trigger_with_fewer_than_5_lucemon_text_cards() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX10-013 compiles")
        .add_card(lucemon_text_card("LT-1"))
        .add_card(lucemon_text_card("LT-2"))
        .add_card(lucemon_text_card("LT-3"))
        .add_card(lucemon_text_card("LT-4"))
        .add_card(digimon("PLAIN", "Plain", CardColor::Yellow, 3, 1000, &[]))
        .deck(0, &["PLAIN"; 5])
        .deck(1, &["PLAIN"; 5])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let luce = r.place_on_field(0, CARD_ID, Some(0));
    for id in ["LT-1", "LT-2", "LT-3", "LT-4", "PLAIN"] {
        r.inject_trash(0, id);
    }

    r.game
        .enqueue_triggered(EffectTiming::EndOfYourTurn, TriggerSource::Permanent(luce));
    r.game.drain_effect_queue();
    assert!(
        r.pending_selection_view().is_none(),
        "4 [Lucemon]-text cards in trash must not trigger [End of Your Turn]"
    );
}
