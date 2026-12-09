//! EX7-068 Wonder Stomp — Option, Yellow, Cost 2, LIBERATOR.
//!
//! Printed text (data/card_bundles/EX7-068.md):
//!   [Main] <Draw 1>. Then, you may play 1 level 3 Digimon card with the
//!   [Puppet] trait from your hand without paying the cost.
//!   [Security] Activate this card's [Main] effects.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};
use digimon_engine::selection::{OptionPlayResult, SelectionKind};

fn mon(id: &str, name: &str, level: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Yellow];
    c.level = Some(level);
    c.dp = Some(2000);
    c.play_cost = 3;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

#[test]
fn ex7_068_main_draws_one_and_plays_lv3_puppet_free_or_declines() {
    for accept in [true, false] {
        let mut r = DebugRunner::builder()
            .dsl_card("EX7-068")
            .expect("EX7-068 YAML loads")
            .add_card(mon("PUP3", "Shoemon", 3, &["Puppet", "LIBERATOR"]))
            .add_card(mon("PUP4", "ShoeShoemon", 4, &["Puppet", "LIBERATOR"]))
            .add_card(mon("BEAST3", "BeastLv3", 3, &["Beast"]))
            .hand(0, &["EX7-068", "PUP3", "PUP4", "BEAST3"])
            .deck(0, &["BEAST3"; 5])
            .deck(1, &["BEAST3"; 5])
            .memory(5)
            .start();
        r.game.enter_main_phase();
        r.place_on_field(0, "BEAST3", Some(0)); // satisfies Yellow color requirement

        assert_eq!(
            r.game.play_option_from_hand(0, 0),
            OptionPlayResult::Pending
        );
        // Drew 1 before hand prompt: 4 - 1 (played Option) + 1 (Draw 1) = 4 cards in hand.
        assert_eq!(r.hand_size(0), 4);
        r.assert_prompt(SelectionKind::Hand, true, 0);
        let ids: Vec<String> = r
            .prompt_card_candidates()
            .into_iter()
            .map(|(_, id)| id)
            .collect();
        assert_eq!(ids, vec!["PUP3"]);

        if accept {
            r.choose_prompt_card("PUP3", None).unwrap();
            assert_eq!(r.memory(), 3, "paid 2 for Wonder Stomp, 0 for Shoemon");
            assert_eq!(r.battle_area_size(0), 2);
        } else {
            r.decline_prompt().unwrap();
            assert_eq!(r.battle_area_size(0), 1);
        }
        assert!(r.pending_selection().is_none());
    }
}

#[test]
fn ex7_068_security_activates_main_effects() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX7-068")
        .expect("EX7-068 YAML loads")
        .add_card(mon("PUP3", "Shoemon", 3, &["Puppet", "LIBERATOR"]))
        .add_card(mon("ATK", "Attacker", 4, &["Beast"]))
        .hand(1, &["PUP3"])
        .security(1, &["EX7-068"])
        .deck(0, &["ATK"; 5])
        .deck(1, &["ATK"; 5])
        .memory(5)
        .start();
    r.game.enter_main_phase();

    let atk = r.place_on_field(0, "ATK", Some(0));
    let _ = r.attack_player(atk, 1, false);
    // P1 drew 1 and is prompted to play Lv.3 Puppet from hand.
    assert_eq!(r.hand_size(1), 2);
    r.assert_prompt(SelectionKind::Hand, true, 1);
    r.choose_prompt_card("PUP3", None).unwrap();
    assert!(r.pending_selection().is_none());
    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "PUP3"));
}
