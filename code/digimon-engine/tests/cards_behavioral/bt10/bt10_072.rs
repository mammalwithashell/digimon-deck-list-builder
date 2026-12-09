//! BT10-072 Soundbirdmon — Digimon, Lv.3, Purple, Cost 3, DP 1000, Avian.
//!
//! Printed text (data/card_bundles/BT10-072.md):
//!   [When Attacking] By placing 1 purple Digimon card from your hand under one
//!   of your Tamers, <Draw 1>. (Draw 1 card from your deck.)
//!   [On Deletion] <Save> (You may place this card under one of your Tamers.)
//!   Inherited:
//!   [Opponent's Turn] When an effect trashes this digivolution card, gain 1 memory.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::effect_context::EffectContext;
use digimon_engine::enums::{CardColor, CardKind, Keyword};
use digimon_engine::selection::SelectionKind;

fn mon(id: &str, name: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Purple];
    c.level = None;
    c.dp = None;
    c
}

#[test]
fn bt10_072_when_attacking_places_purple_digimon_under_tamer_to_draw_and_may_decline() {
    for accept in [true, false] {
        let mut r = DebugRunner::builder()
            .dsl_card("BT10-072")
            .expect("BT10-072 YAML loads")
            .add_card(tamer("TAMER", "Yuu Amano"))
            .add_card(mon("PURP", "PurpleMon", CardColor::Purple, 3, 2000))
            .add_card(mon("RED", "RedMon", CardColor::Red, 3, 2000))
            .add_card(mon("SEC", "WeakSec", CardColor::Red, 3, 500))
            .hand(0, &["PURP", "RED"])
            .deck(0, &["PURP"; 5])
            .deck(1, &["PURP"; 5])
            .security(1, &["SEC"; 3])
            .memory(5)
            .start();
        r.game.enter_main_phase();

        let bird = r.place_on_field(0, "BT10-072", Some(0));
        let t = r.place_on_field(0, "TAMER", Some(0));
        assert!(r.game.has_keyword(bird, Keyword::Save));

        let _ = r.attack_player(bird, 1, false);
        r.assert_prompt(SelectionKind::Hand, true, 0);
        let ids: Vec<String> = r
            .prompt_card_candidates()
            .into_iter()
            .map(|(_, id)| id)
            .collect();
        assert_eq!(ids, vec!["PURP"]);

        if accept {
            r.choose_prompt_card("PURP", None).unwrap();
            r.assert_prompt(SelectionKind::OwnField, true, 0);
            r.choose_prompt_card("TAMER", None).unwrap();
            assert_eq!(
                r.game.players[0].battle_area[t.index as usize]
                    .card_sources
                    .len(),
                2,
                "purple Digimon placed under Tamer"
            );
            assert_eq!(r.hand_size(0), 2, "spent 1 from hand and drew 1");
        } else {
            r.decline_prompt().unwrap();
            assert_eq!(
                r.game.players[0].battle_area[t.index as usize]
                    .card_sources
                    .len(),
                1
            );
            assert_eq!(r.hand_size(0), 2, "no tuck, no draw");
        }
        assert!(r.pending_selection().is_none());
    }
}

#[test]
fn bt10_072_inherited_gains_memory_only_on_opponents_turn_when_trashed_from_sources() {
    for opp_turn in [false, true] {
        let mut r = DebugRunner::builder()
            .dsl_card("BT10-072")
            .expect("BT10-072 YAML loads")
            .add_card(mon("HOST", "Host", CardColor::Purple, 5, 7000))
            .deck(0, &["HOST"; 5])
            .deck(1, &["HOST"; 5])
            .memory(2)
            .start();
        r.game.enter_main_phase();

        let host = r.place_on_field(0, "HOST", Some(0));
        let src = r.push_source(host, "BT10-072");
        if opp_turn {
            r.end_turn(); // P0 -> P1 (now P0's opponent's turn)
        }
        let mem_before = r.memory();
        let top = r.top_card(host);
        {
            let mut ctx = EffectContext::new(&mut r.game, top, Some(host), 1);
            ctx.trash_card_source(host, src);
        }
        r.game.drain_effect_queue();
        if opp_turn {
            // Memory is relative to turn player (P1), so P0 gaining 1 memory decrements memory by 1.
            assert_eq!(r.memory(), mem_before - 1);
        } else {
            assert_eq!(r.memory(), mem_before);
        }
    }
}
