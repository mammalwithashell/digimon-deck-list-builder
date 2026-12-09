//! BT11-092 Analogman — Tamer, Black, Cost 4.
//! [Start of Your Main Phase] By trashing 1 Lv.5 [Cyborg] card from hand,
//!   <Draw 1> and gain 1 memory.
//! [Opponent's Turn] When opponent's Digimon attacks a player, by suspending
//!   this Tamer, change attack target to 1 of your Lv.6 [Machine] Digimon.
//! [Security] Play this card without paying the cost.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, EffectTiming};
use digimon_engine::selection::TriggerSource;

fn digi(id: &str, name: &str, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.colors = vec![CardColor::Black];
    c.dp = Some(dp);
    c.traits = traits.iter().map(|s| (*s).to_string()).collect();
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card("BT11-092")
        .expect("BT11-092 YAML loads")
        .add_card(digi("CYBORG5", "Andromon", 5, 7000, &["Cyborg"]))
        .add_card(digi("MACHINE6", "Machinedramon", 6, 11000, &["Machine"]))
        .add_card(digi("OPP-ATK", "Attacker", 5, 8000, &[]))
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .security(0, &["PAD", "PAD"])
        .memory(3)
}

#[test]
fn bt11_092_start_of_main_trashes_lv5_cyborg_to_draw_and_gain_1_memory() {
    let mut r = builder().hand(0, &["CYBORG5", "PAD"]).start();
    r.set_first_player(0);
    let tamer = r.place_on_field(0, "BT11-092", Some(0));
    let before_mem = r.memory();
    let before_hand = r.hand_size(0);

    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(tamer),
    );
    r.game.drain_effect_queue();

    let view = r.pending_selection_view().expect("optional discard Lv.5 Cyborg");
    let pick = view
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("select CYBORG5");
    r.execute_action(0, pick).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), before_mem + 1, "gains 1 memory");
    assert_eq!(r.hand_size(0), before_hand, "trashed 1 and drew 1");
}

#[test]
fn bt11_092_suspends_to_redirect_player_attack_to_lv6_machine() {
    let mut r = builder().start();
    r.set_first_player(1);
    let tamer = r.place_on_field(0, "BT11-092", Some(0));
    r.place_on_field(0, "MACHINE6", Some(0));
    let opp = r.place_on_field(1, "OPP-ATK", Some(0));

    let _ = r.attack_player(opp, 0, false);
    while let Some(view) = r.pending_selection_view() {
        let pick = view
            .valid_action_ids
            .iter()
            .copied()
            .find(|&a| a != PASS)
            .expect("accept redirect and pick Lv.6 Machine");
        r.execute_action(view.selecting_player, pick).unwrap();
    }

    assert!(
        r.game.players[0].battle_area[tamer.index as usize].is_suspended,
        "Analogman suspended as cost"
    );
    assert_eq!(r.security_count(0), 2, "player 0 security protected by redirect");
    assert_eq!(r.battle_area_size(1), 0, "8000 DP attacker lost to 11000 DP Machinedramon");
}
