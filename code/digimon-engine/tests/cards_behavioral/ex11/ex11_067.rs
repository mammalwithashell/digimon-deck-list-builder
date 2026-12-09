//! EX11-067 Dokuson Aruba — Tamer, Purple/Yellow, Cost 5 (LIBERATOR).
//!
//! Printed:
//! - [Start of Your Turn] If you have 2 or less memory, set it to 3.
//! - [On Play] 1 of your Digimon with [Lucemon] in its text on the field may
//!   digivolve into a Digimon card with [Lucemon] in its name in the hand or
//!   trash without paying the cost.
//! - [Your Turn] When any of your Digimon digivolve into a Digimon card with
//!   [Lucemon] in its name, by suspending this Tamer, gain 1 memory.
//! - [Security] Play this card without paying the cost.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, PlaySource};
use digimon_engine::selection::{SelectionKind, TriggerSource};

const ID: &str = "EX11-067";

fn lucemon_host(id: &str) -> CardData {
    let mut c = make_test_card(id, "Lucemon");
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(3);
    c.dp = Some(10000);
    c.play_cost = 10;
    c.effect_text = "This Digimon has [Lucemon] in its text.".into();
    c
}

fn lucemon_evo(id: &str) -> CardData {
    let mut c = make_test_card(id, "Lucemon: Chaos Mode");
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(5);
    c.dp = Some(12000);
    c.play_cost = 12;
    c.evo_costs = vec![EvoCost {
        card_color: CardColor::Purple as u8,
        level: 3,
        memory_cost: 6,
    }];
    c
}

#[test]
fn ex11_067_on_play_digivolves_battle_area_lucemon_from_trash_free_and_triggers_memory_gain() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-067 YAML loads")
        .add_card(lucemon_host("LUCE3"))
        .add_card(lucemon_evo("LUCE5"))
        .hand(0, &[ID])
        .deck(0, &["LUCE3"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;

    let host = r.place_on_field(0, "LUCE3", Some(0));
    r.inject_trash(0, "LUCE5");

    r.play(0, 0).expect("Dokuson Aruba plays");
    let mem_after_play = r.memory();

    // 1. Choose battle area host.
    let v1 = r.pending_selection_view().expect("host pick");
    assert_eq!(v1.kind, SelectionKind::OwnField);
    let pick_host = *v1.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick_host).unwrap();

    // 2. Choose "From trash" (branch 1).
    let v2 = r.pending_selection_view().expect("hand/trash zone choice");
    assert_eq!(v2.kind, SelectionKind::EffectChoice);
    r.execute_branch(1).expect("choose From trash");

    // 3. Choose LUCE5 in trash.
    let v3 = r.pending_selection_view().expect("trash card pick");
    assert_eq!(v3.kind, SelectionKind::Trash);
    let pick_evo = *v3.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick_evo).unwrap();

    // Digivolved into Lucemon: Chaos Mode -> [Your Turn] observer triggers to suspend Dokuson for +1 memory!
    if r.pending_kind() == Some(SelectionKind::TriggerOrder) {
        r.accept_optional_trigger().unwrap();
    }

    assert_eq!(
        r.game.players[0].battle_area[host.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "LUCE5"
    );
    assert_eq!(r.memory(), mem_after_play + 1, "free digivolve + 1 memory from suspending Dokuson");
}

#[test]
fn ex11_067_on_play_can_digivolve_breeding_area_lucemon_from_hand_free() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-067 YAML loads")
        .add_card(lucemon_host("LUCE3"))
        .add_card(lucemon_evo("LUCE5"))
        .hand(0, &[ID, "LUCE5"])
        .deck(0, &["LUCE3"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;

    r.place_in_breeding(0, "LUCE3");
    r.play(0, 0).expect("Dokuson Aruba plays");

    // Only breeding host exists -> select_own_breeding_permanent parks.
    let v1 = r.pending_selection_view().expect("breeding host pick");
    let pick_breed = *v1.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick_breed).unwrap();

    // Choose "From hand" (branch 0).
    r.execute_branch(0).expect("choose From hand");

    // Choose LUCE5 in hand.
    let v3 = r.pending_selection_view().expect("hand evo pick");
    assert_eq!(v3.kind, SelectionKind::Hand);
    let pick_evo = *v3.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick_evo).unwrap();

    assert_eq!(
        r.game.players[0]
            .breeding_area
            .as_ref()
            .expect("breeding permanent exists")
            .top_card()
            .card_id(&r.game.card_data),
        "LUCE5",
        "breeding area Digimon with [Lucemon] in text digivolved free"
    );
}

#[test]
fn ex11_067_memory_setter_and_manual_digivolve_suspend_gain_1_memory() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-067 YAML loads")
        .add_card(lucemon_host("LUCE3"))
        .add_card(lucemon_evo("LUCE5"))
        .hand(0, &["LUCE5"])
        .deck(0, &["LUCE3"; 6])
        .memory(1)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;

    let doku = r.place_on_field(0, ID, Some(0));
    let host = r.place_on_field(0, "LUCE3", Some(0));

    r.game.enqueue_triggered(
        EffectTiming::StartOfYourTurn,
        TriggerSource::Permanent(doku),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 3);

    r.game.memory = 10;
    r.game.enter_main_phase();
    assert!(r.game.digivolve_from_hand(0, 0, host.index as usize, PlaySource::ByHand));
    if r.pending_kind() == Some(SelectionKind::TriggerOrder) {
        r.accept_optional_trigger().unwrap();
    }
    assert!(r.game.players[0].battle_area[doku.index as usize].is_suspended);
    assert_eq!(r.memory(), 10 - 6 + 1, "paid 6, gained 1 from suspending Dokuson");
}
