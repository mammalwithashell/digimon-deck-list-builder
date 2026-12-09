//! BT23-081 Chitose Imai — Tamer, Yellow, Cost 4. Traits: Hudie, CS.
//! [Start of Your Main Phase] If you have a [CS] Digimon, gain 1 memory.
//! [On Play] May free-play 1 play cost <= 5 [Hudie] Digimon from hand.
//! [All Turns] When any of your [Hudie] Digimon suspend, by suspending this Tamer, 1 opp Digimon gets -3000 DP.
//! [Security] Play this card without paying the cost.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT23-081";

fn digimon(id: &str, dp: i32, cost: u16, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Yellow];
    c.level = Some(4);
    c.dp = Some(dp);
    c.play_cost = cost;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-081 loads")
        .add_card(digimon("HUDIE-5", 5000, 5, &["Hudie", "CS"]))
        .add_card(digimon("HUDIE-6", 7000, 6, &["Hudie", "CS"]))
        .add_card(digimon("OPP", 6000, 5, &[]))
        .add_card(digimon("FILL", 3000, 3, &[]))
}

#[test]
fn bt23_081_on_play_free_plays_hudie_and_suspend_debuffs_opponent_3000_dp() {
    let mut r = builder()
        .hand(0, &[ID, "HUDIE-5", "HUDIE-6"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(6)
        .start();

    let opp = r.place_on_field(1, "OPP", Some(0));

    assert!(r.play(0, 0).is_some());
    let cands: Vec<String> = r.prompt_card_candidates().into_iter().map(|(_, id)| id).collect();
    assert_eq!(cands, vec!["HUDIE-5".to_string()]);
    r.choose_prompt_card("HUDIE-5", None).expect("play HUDIE-5");
    let _ = r.auto_resolve();

    let chitose = r.perm_handle(0, 0);
    let hudie = r.perm_handle(0, 1);

    // Suspending our Hudie Digimon offers suspending Chitose to give -3000 DP.
    r.game.suspend(hudie);
    r.game.drain_effect_queue();
    r.accept_optional_trigger().expect("accept suspend Chitose");
    let _ = r.auto_resolve();

    assert!(r.game.players[0].battle_area[chitose.index as usize].is_suspended);
    assert_eq!(r.effective_dp(opp), Some(3000));
}

#[test]
fn bt23_081_start_of_main_gains_1_memory_with_cs_and_security_plays_self() {
    let mut r = builder()
        .security(1, &[ID])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(3)
        .start();

    // Security check plays Chitose for P1
    let atk = r.place_on_field(0, "OPP", Some(0));
    let _ = r.attack_player(atk, 1, false);
    let _ = r.auto_resolve();
    assert_eq!(r.battle_area_size(1), 1);

    // P1's Start of Main Phase with a CS Digimon gains 1 memory
    r.place_on_field(1, "HUDIE-5", Some(0));
    r.end_turn(); // P1's turn
    let mem_before = r.memory();
    r.game.enter_main_phase();
    assert_eq!(r.memory(), mem_before + 1);
}
