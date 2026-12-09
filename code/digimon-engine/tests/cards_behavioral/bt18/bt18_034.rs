//! BT18-034 Lucemon — Digimon, Lv.3, Yellow, DP 10000, Cost 10.
//! Alt-digivolve: [Cupimon]: Cost 5.
//! [Start of Your Main Phase][On Play] By trashing 1 card in hand, opponent may
//!   trash their top security card. If this effect didn't trash, <Recovery +1>.
//! [End of Your Turn][OPT] By placing 1 of your Lv.6 Digimon as top security,
//!   this Digimon may digivolve into [Lucemon: Chaos Mode] in trash free.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, EffectTiming};
use digimon_engine::selection::TriggerSource;

fn chaos_mode() -> CardData {
    let mut c = make_test_card_with_level("CHAOS", "Lucemon: Chaos Mode", 5);
    c.colors = vec![CardColor::Purple, CardColor::Yellow];
    c.evo_costs = vec![EvoCost {
        card_color: 2,
        level: 3,
        memory_cost: 6,
    }];
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    let mut lv6 = make_test_card_with_level("LV6", "Seraphimon", 6);
    lv6.colors = vec![CardColor::Yellow];

    DebugRunner::builder()
        .dsl_card("BT18-034")
        .expect("BT18-034 YAML loads")
        .add_card(chaos_mode())
        .add_card(lv6)
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .security(0, &["PAD"])
        .security(1, &["PAD", "PAD"])
        .memory(10)
}

#[test]
fn bt18_034_on_play_trash_hand_opponent_declines_security_triggers_recovery() {
    let mut r = builder().hand(0, &["BT18-034", "PAD"]).start();
    r.set_first_player(0);
    r.play(0, 0).expect("play Lucemon");

    // Player 0 trashes PAD from hand.
    let view = r.pending_selection_view().expect("trash 1 card in hand");
    let pick = view
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("select PAD");
    r.execute_action(0, pick).unwrap();

    // Opponent (player 1) chooses branch 1 ("Do not trash").
    let opp_view = r.pending_selection_view().expect("opponent security choice");
    assert_eq!(opp_view.selecting_player, 1);
    r.execute_branch(1).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.security_count(1), 2, "opponent kept security");
    assert_eq!(r.security_count(0), 2, "player 0 performed Recovery +1");
}

#[test]
fn bt18_034_on_play_opponent_trashes_security_prevents_recovery() {
    let mut r = builder().hand(0, &["BT18-034", "PAD"]).start();
    r.set_first_player(0);
    r.play(0, 0).expect("play Lucemon");

    let view = r.pending_selection_view().expect("trash 1 card in hand");
    let pick = view
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("select PAD");
    r.execute_action(0, pick).unwrap();

    // Opponent chooses branch 0 ("Trash top security card").
    r.execute_branch(0).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.security_count(1), 1, "opponent trashed top security");
    assert_eq!(r.security_count(0), 1, "no Recovery +1 when opponent trashed");
}

#[test]
fn bt18_034_end_of_your_turn_places_lv6_on_security_and_digivolves_from_trash() {
    let mut r = builder().start();
    r.set_first_player(0);
    let lucemon = r.place_on_field(0, "BT18-034", Some(0));
    r.place_on_field(0, "LV6", Some(0));
    r.inject_trash(0, "CHAOS");

    r.game
        .enqueue_triggered(EffectTiming::EndOfYourTurn, TriggerSource::Permanent(lucemon));
    r.game.drain_effect_queue();

    while let Some(view) = r.pending_selection_view() {
        let pick = view
            .valid_action_ids
            .iter()
            .copied()
            .find(|&a| a != PASS)
            .expect("place LV6 and digivolve into Lucemon: Chaos Mode");
        r.execute_action(view.selecting_player, pick).unwrap();
    }

    assert_eq!(r.security_count(0), 2, "LV6 placed on top of security");
    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "CHAOS",
        "Lucemon digivolved into Lucemon: Chaos Mode from trash free"
    );
    assert_eq!(r.memory(), 10);
}
