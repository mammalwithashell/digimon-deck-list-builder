//! BT11-083 LadyDevimon — Digimon, Lv.5, Purple, DP 6000, Cost 7.
//! [When Digivolving] May trash 1 card in hand; if you do, may return 1
//!   [Mirei Mikagura] or [Angel]/[Archangel]/[Fallen Angel] card from trash to hand.
//! [Your Turn][OPT] When you play [Angewomon] or [Mirei Mikagura], gain 1 memory.
//! Inherited: [Opponent's Turn] While you have a yellow Digimon in play, all of
//!   your [Angel]/[Archangel]/[Fallen Angel] Digimon gain <Retaliation>.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, Keyword};
use digimon_engine::selection::TriggerSource;

fn digi(id: &str, name: &str, level: u8, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.colors = vec![color];
    c.traits = traits.iter().map(|s| (*s).to_string()).collect();
    c
}

fn mirei() -> CardData {
    let mut c = make_test_card("MIREI", "Mirei Mikagura");
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Purple, CardColor::Yellow];
    c.level = None;
    c.dp = None;
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card("BT11-083")
        .expect("BT11-083 YAML loads")
        .add_card(digi("ANGEWOMON", "Angewomon", 5, CardColor::Yellow, &["Archangel"]))
        .add_card(digi("MASTEMON", "Mastemon", 6, CardColor::Purple, &["Angel"]))
        .add_card(digi("NON-ANGEL", "Agumon", 3, CardColor::Red, &["Reptile"]))
        .add_card(mirei())
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .memory(5)
}

#[test]
fn bt11_083_when_digivolving_trashes_1_from_hand_and_recovers_mirei_from_trash() {
    let mut r = builder().hand(0, &["PAD"]).start();
    let lady = r.place_on_field(0, "BT11-083", Some(0));
    r.inject_trash(0, "MIREI");
    r.inject_trash(0, "NON-ANGEL");

    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(lady));
    r.game.drain_effect_queue();

    while let Some(view) = r.pending_selection_view() {
        let pick = view
            .valid_action_ids
            .iter()
            .copied()
            .find(|&a| a != PASS)
            .expect("trash hand card and pick Mirei");
        r.execute_action(view.selecting_player, pick).unwrap();
    }

    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "MIREI"));
}

#[test]
fn bt11_083_your_turn_opt_gains_1_memory_when_playing_angewomon_or_mirei() {
    let mut r = builder().start();
    r.set_first_player(0);
    r.place_on_field(0, "BT11-083", Some(0));
    let before = r.memory();

    let ange = r.place_on_field(0, "ANGEWOMON", Some(0));
    r.fire_play_event_triggers(0, ange.index as usize, false, true);
    assert_eq!(r.memory(), before + 1, "playing Angewomon gains 1 memory");

    // Second play same turn: OPT blocks it.
    let mirei = r.place_on_field(0, "MIREI", Some(0));
    r.fire_play_event_triggers(0, mirei.index as usize, false, true);
    assert_eq!(r.memory(), before + 1, "OPT blocks second memory gain");
}

#[test]
fn bt11_083_inherited_grants_retaliation_on_opp_turn_when_yellow_digimon_in_play() {
    let mut r = builder().start();
    r.set_first_player(0);
    let mastemon = r.place_stack(0, &["BT11-083", "MASTEMON"]);
    let non_angel = r.place_on_field(0, "NON-ANGEL", Some(0));

    r.end_turn();
    assert!(
        !r.game.has_keyword(mastemon, Keyword::Retaliation),
        "no yellow Digimon -> no Retaliation"
    );

    r.place_on_field(0, "ANGEWOMON", Some(0));
    r.game.tick_declarative_effects();
    assert!(
        r.game.has_keyword(mastemon, Keyword::Retaliation),
        "Angel Digimon gains Retaliation on opponent's turn with yellow Digimon"
    );
    assert!(
        !r.game.has_keyword(non_angel, Keyword::Retaliation),
        "non-Angel Digimon does not gain Retaliation"
    );
}
