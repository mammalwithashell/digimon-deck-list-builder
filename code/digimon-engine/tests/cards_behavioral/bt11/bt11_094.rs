//! BT11-094 Mirei Mikagura — Tamer, Purple/Yellow, Cost 5.
//! [Start of Your Turn] Gain 1 memory.
//! [Your Turn] When one of your Digimon digivolves into [Angewomon] or
//!   [LadyDevimon], if you have 1 or fewer Digimon in play, by suspending this
//!   Tamer, you may play 1 [Angewomon] or [LadyDevimon] with a different name
//!   from your hand without paying the cost.
//! [Security] Play this card without paying its memory cost.

use digimon_engine::action::space::{encode_digivolve, PASS};
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, EffectTiming, GamePhase};
use digimon_engine::selection::TriggerSource;

fn digi(id: &str, name: &str, level: u8, color: CardColor, evo_color: u8) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.colors = vec![color];
    if level == 5 {
        c.evo_costs = vec![EvoCost {
            card_color: evo_color,
            level: 4,
            memory_cost: 3,
        }];
    }
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card("BT11-094")
        .expect("BT11-094 YAML loads")
        .add_card(digi("GATOMON", "Gatomon", 4, CardColor::Yellow, 2))
        .add_card(digi("ANGEWOMON", "Angewomon", 5, CardColor::Yellow, 2))
        .add_card(digi("LADYDEVIMON", "LadyDevimon", 5, CardColor::Purple, 6))
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .memory(10)
}

#[test]
fn bt11_094_start_of_turn_gains_1_memory() {
    let mut r = builder().start();
    r.set_first_player(0);
    let mirei = r.place_on_field(0, "BT11-094", Some(0));
    r.game.memory = 5;
    let before = r.memory();

    r.game.enqueue_triggered(
        EffectTiming::StartOfYourTurn,
        TriggerSource::Permanent(mirei),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), before + 1);
}

#[test]
fn bt11_094_digivolving_into_angewomon_suspends_mirei_to_play_ladydevimon_free() {
    let mut r = builder()
        .hand(0, &["ANGEWOMON", "LADYDEVIMON", "ANGEWOMON"])
        .start();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    let mirei = r.place_on_field(0, "BT11-094", Some(0));
    r.place_on_field(0, "GATOMON", Some(0));

    // Digivolve Gatomon (slot 1) into Angewomon (hand index 0) for cost 3.
    let action = encode_digivolve(0, 1);
    r.game.decode_action(action, 0);

    // Accept Mirei suspend and pick LadyDevimon (not the second Angewomon).
    while let Some(view) = r.pending_selection_view() {
        let pick = view
            .valid_action_ids
            .iter()
            .copied()
            .find(|&a| a != PASS)
            .expect("accept Mirei and choose LadyDevimon");
        r.execute_action(view.selecting_player, pick).unwrap();
    }

    assert!(r.game.players[0].battle_area[mirei.index as usize].is_suspended);
    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "LADYDEVIMON"),
        "LadyDevimon played free from hand"
    );
    assert_eq!(r.memory(), 7, "only digivolve cost 3 paid; LadyDevimon was free");
}

#[test]
fn bt11_094_does_not_trigger_when_2_or_more_digimon_in_play() {
    let mut r = builder()
        .hand(0, &["ANGEWOMON", "LADYDEVIMON"])
        .start();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.place_on_field(0, "BT11-094", Some(0));
    r.place_on_field(0, "GATOMON", Some(0));
    r.place_on_field(0, "GATOMON", Some(0));

    r.game.decode_action(encode_digivolve(0, 1), 0);
    assert!(
        r.pending_selection().is_none(),
        "2 Digimon in play prevents Mirei's play trigger"
    );
}
