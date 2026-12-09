//! EX2-044 Beelzemon — Digimon, Lv.6, Purple, DP 11000, Cost 12.
//!
//! Printed text (official Bandai DB — data/card_bundles/EX2-044.md):
//!   When this card is trashed from your deck, you may play 1 [Impmon] from
//!   your trash without paying its memory cost.
//!   [When Digivolving] [When Attacking] You may trash the top 2 cards of your
//!   deck. Then, delete 1 of your opponent's level 3 or lower Digimon. For
//!   every 10 cards in your trash, add 1 to the maximum level of the Digimon
//!   you can choose with this effect.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::{SelectionKind, TriggerSource};

fn digimon(id: &str, name: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(level);
    c.play_cost = 4;
    c.dp = Some(dp);
    c
}

#[test]
fn ex2_044_when_digivolving_mills_2_and_scales_max_level_with_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX2-044")
        .expect("EX2-044 YAML compiles")
        .add_card(digimon("IMPMON", "Impmon", 3, 1000))
        .add_card(digimon("OPP-LV4", "OppLv4", 4, 5000))
        .add_card(digimon("OPP-LV5", "OppLv5", 5, 7000))
        .add_card(digimon("PAD", "Pad", 3, 2000))
        .deck(0, &["PAD", "PAD", "PAD", "PAD"])
        .deck(1, &["PAD"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    // Seed 8 cards in trash; milling 2 brings trash to 10 => max level 3 + 1 = 4.
    for _ in 0..8 {
        r.inject_trash(0, "PAD");
    }
    let beelze = r.place_on_field(0, "EX2-044", Some(0));
    r.place_on_field(1, "OPP-LV4", Some(0));
    r.place_on_field(1, "OPP-LV5", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(beelze));
    r.game.drain_effect_queue();

    // Accept mill 2.
    r.assert_prompt(SelectionKind::EffectChoice, false, 0);
    r.execute_branch(0).expect("choose to mill 2");
    assert_eq!(r.trash_size(0), 10);

    // Only Lv4 is eligible (max level = 3 + 10/10 = 4; Lv5 excluded).
    let sel = r.pending_selection_view().expect("delete Lv4- target");
    assert!(!sel.is_optional);
    assert_eq!(sel.valid_action_ids.len(), 1);
    r.execute_action(0, sel.valid_action_ids[0])
        .expect("delete OPP-LV4");

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-LV5"
    );
}

#[test]
fn ex2_044_trashed_from_deck_plays_impmon_from_trash_free() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX2-044")
        .expect("EX2-044 YAML compiles")
        .add_card(digimon("IMPMON", "Impmon", 3, 1000))
        .add_card(digimon("PAD", "Pad", 3, 2000))
        // Top of deck is last element: EX2-044 will be milled by another EX2-044's [WD].
        .deck(0, &["PAD", "PAD", "EX2-044", "PAD"])
        .deck(1, &["PAD"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    r.inject_trash(0, "IMPMON");
    let field_beelze = r.place_on_field(0, "EX2-044", Some(0));

    r.game.enqueue_triggered(
        EffectTiming::WhenDigivolving,
        TriggerSource::Permanent(field_beelze),
    );
    r.game.drain_effect_queue();

    // Mill top 2 cards (PAD + EX2-044). No opp Digimon so delete skips; milled EX2-044 triggers.
    r.execute_branch(0).expect("mill 2");

    let sel = r
        .pending_selection_view()
        .expect("milled EX2-044 must offer Impmon from trash");
    assert!(sel.is_optional);
    let pick = *sel
        .valid_action_ids
        .iter()
        .find(|&&a| a != PASS)
        .expect("Impmon candidate");
    r.execute_action(0, pick).expect("play Impmon free");

    assert_eq!(r.memory(), 5, "playing Impmon must cost 0 memory");
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "IMPMON"));
}
