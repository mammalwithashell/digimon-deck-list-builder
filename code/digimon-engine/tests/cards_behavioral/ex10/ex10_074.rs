//! EX10-074 Beelzemon (ACE) — Digimon, Lv.6, Purple/Black, 12000 DP, Cost 7.
//!
//! [Digivolve] While you have 20 or more cards in trash, Lv.3 w/[Impmon] in
//! name: Cost 4.
//! [Hand] [Counter] <Blast Digivolve>
//! [On Play] [When Digivolving] [When Attacking] Trash the top 2 cards of your
//! deck. Then, delete 1 of your opponent's play cost 6 or lower Digimon. For
//! every 10 cards in your trash, add 3 to the play cost maximum.
//! [On Play] [When Digivolving] If you have 10 or more cards in your trash, by
//! returning 2 non-Digi-Egg cards from your trash to the top of the deck,
//! <De-Digivolve 2> 1 of your opponent's Digimon.
//! Inherited: Ace Overflow <-4>.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_egg, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword, PlaySource};
use digimon_engine::selection::{SelectionKind, TriggerSource};

fn make_mon(id: &str, name: &str, level: u8, play_cost: u16, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(5000);
    c.play_cost = play_cost;
    c.colors = vec![color];
    c
}

fn setup() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-074")
        .expect("EX10-074 YAML compiles")
        .add_card(make_mon("IMPMON", "Impmon", 3, 3, CardColor::Red))
        .add_card(make_mon("OPP-C6", "OppCost6", 4, 6, CardColor::Blue))
        .add_card(make_mon("OPP-C9", "OppCost9", 5, 9, CardColor::Blue))
        .add_card(make_mon("OPP-C10", "OppCost10", 6, 10, CardColor::Blue))
        .add_card(make_mon("OPP-LV3", "OppLv3", 3, 3, CardColor::Blue))
        .add_card(make_mon("OPP-LV4", "OppLv4", 4, 5, CardColor::Blue))
        .add_card(make_mon("OPP-LV5", "OppLv5", 5, 7, CardColor::Blue))
        .add_card(make_mon("PAD", "Pad", 3, 3, CardColor::Purple))
        .add_card(make_test_egg("EGG", "TestEgg"))
        .deck(0, &["PAD"; 15])
        .deck(1, &["PAD"; 15])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);
    r
}

#[test]
fn ex10_074_ace_overflow_blast_digivolve_and_conditional_impmon_warp() {
    let mut r = setup();
    let card = r.compiled_card("EX10-074").expect("EX10-074 compiled");
    assert_eq!(card.ace_overflow, Some(-4));

    let imp = r.place_on_field(0, "IMPMON", Some(0));
    let idx = r.add_to_hand(0, "EX10-074");
    assert!(
        !r.game
            .digivolve_from_hand(0, idx, imp.index as usize, PlaySource::ByDigivolve),
        "cannot warp from Impmon with fewer than 20 cards in trash"
    );

    for _ in 0..20 {
        r.inject_trash(0, "PAD");
    }
    assert!(
        r.game
            .digivolve_from_hand(0, idx, imp.index as usize, PlaySource::ByDigivolve),
        "can warp from Lv.3 Impmon for cost 4 with 20+ cards in trash"
    );
    assert_eq!(r.memory(), 6);
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(imp, Keyword::BlastDigivolve));
}

#[test]
fn ex10_074_when_attacking_mills_2_and_scales_delete_play_cost_by_trash_per_10() {
    let mut r = setup();
    // Put 8 cards in trash; milling 2 raises trash to 10 -> cap becomes 6 + 3 = 9!
    for _ in 0..8 {
        r.inject_trash(0, "PAD");
    }
    r.place_on_field(1, "OPP-C9", Some(0));
    r.place_on_field(1, "OPP-C10", Some(0));
    let me = r.place_on_field(0, "EX10-074", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(me));
    r.game.drain_effect_queue();

    assert_eq!(r.trash_size(0), 10, "milled 2 -> 10 cards in trash");
    let v = r.pending_selection_view().expect("delete prompt");
    assert_eq!(
        v.valid_action_ids.len(),
        1,
        "at 10 trash cap is 9: OPP-C9 legal, OPP-C10 excluded"
    );
    r.execute_action(v.selecting_player, v.valid_action_ids[0])
        .expect("delete OPP-C9");

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-C10"
    );
}

#[test]
fn ex10_074_on_play_with_10_trash_returns_2_non_eggs_to_deck_top_and_de_digivolves_2() {
    let mut r = setup();
    // 10 cards in trash (including 2 Digi-Eggs that must be excluded from return).
    for _ in 0..8 {
        r.inject_trash(0, "PAD");
    }
    r.inject_trash(0, "EGG");
    r.inject_trash(0, "EGG");
    let opp = r.place_stack(1, &["OPP-LV3", "OPP-LV4", "OPP-LV5"]);
    let me = r.place_on_field(0, "EX10-074", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(me));
    r.game.drain_effect_queue();

    // Two OnPlay clauses fire; pick Clause 2 (De-Digivolve 2) or resolve in order.
    if matches!(r.pending_kind(), Some(SelectionKind::TriggerOrder)) {
        let v = r.pending_selection_view().expect("TriggerOrder");
        // Pick the second clause first so OPP-LV5 isn't deleted before De-Digivolve.
        r.execute_action(v.selecting_player, v.valid_action_ids[1])
            .expect("choose De-Digivolve clause first");
    }

    let candidates = r.prompt_card_candidates();
    assert!(
        !candidates.iter().any(|(_, id)| id == "EGG"),
        "Digi-Eggs must not be selectable to return to deck top"
    );
    let deck_before = r.deck_size(0);
    r.choose_prompt_card("PAD", Some(0)).expect("pick 1st card");
    r.choose_prompt_card("PAD", Some(0)).expect("pick 2nd card");
    if matches!(
        r.pending_kind(),
        Some(SelectionKind::Trash) | Some(SelectionKind::CountCappedMultiSelect { .. })
    ) {
        r.auto_resolve().expect("finish multi");
    }
    while matches!(r.pending_kind(), Some(SelectionKind::OrderedPermutation { .. })) {
        let v_ord = r.pending_selection_view().expect("deck top order");
        r.execute_action(v_ord.selecting_player, v_ord.valid_action_ids[0])
            .expect("order returned card");
    }
    // Pick opponent Digimon to De-Digivolve 2.
    let v_dd = r.pending_selection_view().expect("De-Digivolve 2 target");
    r.execute_action(v_dd.selecting_player, v_dd.valid_action_ids[0])
        .expect("De-Digivolve 2");
    assert_eq!(r.deck_size(0), deck_before + 2, "2 cards returned to deck top");
    // §16-12-1: declare count = 2 on the <De-Digivolve 2> EffectChoice prompt.
    // (Completing Clause 2 then drains Clause 1, which mills 2 and prompts for deletion.)
    if r.pending_kind() == Some(SelectionKind::EffectChoice) {
        let v_cnt = r.pending_selection_view().expect("De-Digivolve count choice");
        let max_act = *v_cnt.valid_action_ids.last().unwrap();
        r.execute_action(v_cnt.selecting_player, max_act)
            .expect("declare De-Digivolve 2");
    }

    assert_eq!(
        r.game.players[1].battle_area[opp.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-LV3",
        "de-digivolved 2 from Lv5 down to Lv3"
    );
}
