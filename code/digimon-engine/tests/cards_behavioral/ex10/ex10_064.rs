//! EX10-064 Yuu Amano & Nene Amano — Tamer, Purple/Black, Cost 4.
//!
//! (Rule) Name: Also treated as [Yuu Amano]/[Nene Amano].
//! [Start of Your Main Phase] By placing 1 [Bagra Army] or [Twilight] trait
//! Digimon card from your hand or trash under this Tamer, <Draw 1>.
//! [All Turns] When any of your [Bagra Army] or [Twilight] trait Digimon cards
//! with DigiXros requirements would be played, by suspending this Tamer, 1 card
//! from under your Tamers and 1 card in your trash can also be placed for their
//! DigiXros.
//! [Security] Play this card without paying the cost.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::TriggerSource;

fn make_mon(id: &str, name: &str, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(4);
    c.dp = Some(4000);
    c.play_cost = 4;
    c.colors = vec![CardColor::Purple];
    c.traits = traits.iter().map(|s| (*s).to_string()).collect();
    c
}

fn setup() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-064")
        .expect("EX10-064 YAML compiles")
        .add_card(make_mon("BAGRA-MON", "BagraMon", &["Bagra Army"]))
        .add_card(make_mon("TWILIGHT-MON", "TwilightMon", &["Twilight"]))
        .add_card(make_mon("PLAIN-MON", "PlainMon", &["Beast"]))
        .add_card(make_mon("ATK-OPP", "OppAtk", &["Dragon"]))
        .deck(0, &["PLAIN-MON"; 12])
        .deck(1, &["PLAIN-MON"; 12])
        .security(0, &["EX10-064"])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);
    r
}

#[test]
fn ex10_064_also_treated_as_yuu_amano_and_nene_amano() {
    let r = setup();
    let card = r.compiled_card("EX10-064").expect("EX10-064 compiled");
    assert!(card.also_treated_as.iter().any(|n| n == "Yuu Amano"));
    assert!(card.also_treated_as.iter().any(|n| n == "Nene Amano"));
}

#[test]
fn ex10_064_start_of_main_places_bagra_from_hand_under_tamer_and_draws_1() {
    let mut r = setup();
    let tamer = r.place_on_field(0, "EX10-064", Some(0));
    r.add_to_hand(0, "BAGRA-MON");
    let hand_before = r.hand_size(0);

    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(tamer),
    );
    r.game.drain_effect_queue();

    r.accept_optional_trigger().expect("accept outer prompt");
    // Only hand has a candidate so zone choice auto-selects hand; pick BAGRA-MON.
    let v = r.pending_selection_view().expect("hand pick");
    r.execute_action(v.selecting_player, v.valid_action_ids[0])
        .expect("tuck BAGRA-MON");

    assert!(r.pending_selection().is_none());
    assert_eq!(
        r.game.players[0].battle_area[tamer.index as usize]
            .card_sources
            .len(),
        2,
        "BAGRA-MON placed under EX10-064"
    );
    assert_eq!(r.hand_size(0), hand_before, "placed 1 from hand then drew 1");
}

#[test]
fn ex10_064_start_of_main_places_twilight_from_trash_under_tamer_and_draws_1() {
    let mut r = setup();
    let tamer = r.place_on_field(0, "EX10-064", Some(0));
    r.inject_trash(0, "TWILIGHT-MON");
    let hand_before = r.hand_size(0);

    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(tamer),
    );
    r.game.drain_effect_queue();

    r.accept_optional_trigger().expect("accept outer prompt");
    let v = r.pending_selection_view().expect("trash pick");
    r.execute_action(v.selecting_player, v.valid_action_ids[0])
        .expect("tuck TWILIGHT-MON from trash");

    assert_eq!(r.trash_size(0), 0);
    assert_eq!(
        r.game.players[0].battle_area[tamer.index as usize]
            .card_sources
            .len(),
        2
    );
    assert_eq!(r.hand_size(0), hand_before + 1);
}

#[test]
fn ex10_064_security_plays_self_free() {
    let mut r = setup();
    let atk = r.place_on_field(1, "ATK-OPP", Some(0));
    r.end_turn(); // P1's turn
    r.attack_player(atk, 0, false);
    r.auto_resolve().expect("resolve security check");

    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "EX10-064"
    );
}
