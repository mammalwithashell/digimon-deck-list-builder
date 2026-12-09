//! Behavioral tests for BT15-081 Leviamon (X Antibody).
//!
//! Printed text (data/cards.json & data/card_official.json):
//!   [Digivolve] [Leviamon]: Cost 2
//!   [Trash] [All Turns] When an effect plays an opponent's Digimon or Tamer,
//!     1 of your [Leviamon] or Digimon with [X Antibody] in their digivolution
//!     cards may digivolve into this card without paying the cost.
//!   ＜Security A. +2＞ (This Digimon checks 2 additional security cards.)
//!   [When Digivolving] If your opponent has as many or more total Digimon and
//!     Tamers as you, delete 1 of their Tamers. Then, delete 1 of your
//!     opponent's level 3, 1 of their level 5 and 1 of their level 7 Digimon.

#![allow(dead_code, unused_imports)]

use digimon_dsl::compiled::{CompiledClause, CompiledDeclarativeClause};
use digimon_engine::action::{build_action_mask, space::encode_digivolve};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::{SelectionKind, TriggerSource};

const CARD_ID: &str = "BT15-081";

const OPP_EFFECT_PLAY_OPT_YAML: &str = r#"
card: TEST-OPP-PLAY-OPT
name: "Test Effect Play"
kind: option
color: [red]
cost: 0
effects:
  - when: main_from_hand
    summary: "[Main] Play 1 Digimon from hand without paying the cost"
    process:
      - select_hand:
          of: you
          bind_as: picked
          optional: false
          filter: { kind: digimon }
          prompt: "Play 1 Digimon from hand"
      - play_from_hand_free: { of: you, hand_index: picked }
"#;

fn digi(id: &str, name: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = level as u16;
    c
}

fn tamer(id: &str, name: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![color];
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c
}

fn x_antibody_option() -> CardData {
    let mut c = make_test_card("X-ANTI", "X Antibody");
    c.card_kind = CardKind::Option;
    c.colors = vec![CardColor::White];
    c.level = None;
    c.dp = None;
    c.play_cost = 0;
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT15-081 YAML compiles")
        .from_dsl_yaml(OPP_EFFECT_PLAY_OPT_YAML)
        .expect("helper option compiles")
        .add_card(digi("LEVIAMON", "Leviamon", CardColor::Purple, 6, 13000))
        .add_card(digi("PURP-LV5", "Purple Lv5", CardColor::Purple, 5, 7000))
        .add_card(digi("RED-LV5", "Red Lv5", CardColor::Red, 5, 7000))
        .add_card(x_antibody_option())
        .add_card(digi("OPP-LV3", "Opp Lv3", CardColor::Red, 3, 2000))
        .add_card(digi("OPP-LV4", "Opp Lv4", CardColor::Red, 4, 5000))
        .add_card(digi("OPP-LV5", "Opp Lv5", CardColor::Red, 5, 8000))
        .add_card(digi("OPP-LV7", "Opp Lv7", CardColor::Red, 7, 15000))
        .add_card(tamer("OPP-TAMER", "Opp Tamer", CardColor::Red))
        .add_card(digi("PAD", "Pad", CardColor::Purple, 3, 2000))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .memory(10)
}

#[test]
fn bt15_081_has_security_attack_plus_2_and_alt_digivolve_onto_leviamon() {
    let mut r = builder().hand(0, &[CARD_ID]).memory(10).start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let card = r.compiled_card(CARD_ID).expect("compiled BT15-081");
    assert!(card.effects.iter().any(|c| matches!(
        c,
        CompiledClause::Declarative(CompiledDeclarativeClause::GrantKeyword {
            keyword,
            value,
            ..
        }) if keyword == "SecurityAttackPlus" && *value == Some(2)
    )));

    let levia = r.place_on_field(0, "LEVIAMON", Some(0));
    let action = encode_digivolve(0, levia.index as u16);
    assert!(
        build_action_mask(&r.game, 0)[action as usize] > 0.5,
        "BT15-081 must digivolve onto [Leviamon]"
    );
    r.game.decode_action(action, 0);
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), 8, "alt digivolve onto [Leviamon] costs 2");
    assert_eq!(
        r.game.players[0].battle_area[levia.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        CARD_ID
    );
}

#[test]
fn bt15_081_trash_trigger_fires_on_opp_effect_play_and_filters_hosts_strictly() {
    let mut r = builder()
        .hand(1, &["TEST-OPP-PLAY-OPT", "OPP-LV3"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(1);
    r.set_phase(GamePhase::Main);

    r.inject_trash(0, CARD_ID);
    let levia = r.place_on_field(0, "LEVIAMON", Some(0));
    let _purp_x = r.place_stack(0, &["X-ANTI", "PURP-LV5"]);
    let _red_x = r.place_stack(0, &["X-ANTI", "RED-LV5"]);
    let _plain_purp = r.place_on_field(0, "PURP-LV5", Some(0));
    // Red permanent on P1's field so P1 satisfies color requirement for TEST-OPP-PLAY-OPT.
    r.place_on_field(1, "OPP-TAMER", Some(0));

    let mem_before = r.memory();
    assert_ne!(r.game.play_option_from_hand(1, 0), digimon_engine::selection::OptionPlayResult::Invalid,
        "P1 plays effect-play option");
    // P1 picks OPP-LV3 from hand to play free by effect.
    r.choose_prompt_card("OPP-LV3", None).expect("P1 plays OPP-LV3 by effect");

    // BT15-081 in P0's trash must trigger for P0.
    if r.pending_selection()
        .is_some_and(|s| s.kind == SelectionKind::EffectChoice)
    {
        assert!(r.pending_is_optional());
        r.accept_optional_trigger().expect("accept BT15-081 trash trigger");
    }

    assert!(r.pending_is_optional(), "host pick must be optional");
    let candidates = r.prompt_card_candidates();
    assert!(
        candidates.iter().any(|(_, id)| id == "LEVIAMON"),
        "[Leviamon] must be eligible"
    );
    assert!(
        candidates.iter().any(|(_, id)| id == "PURP-LV5"),
        "Purple Lv.5 with [X Antibody] in sources must be eligible"
    );
    assert!(
        !candidates.iter().any(|(_, id)| id == "RED-LV5"),
        "Red Lv.5 with [X Antibody] fails BT15-081's Purple Lv.5 requirement"
    );
    // Plain PURP-LV5 (no X Antibody) must NOT be offered — only 2 eligible hosts total.
    assert_eq!(candidates.len(), 2, "only Leviamon and Purple Lv.5 w/ X Antibody qualify");

    r.choose_prompt_card("LEVIAMON", None)
        .expect("digivolve Leviamon into BT15-081 from trash");
    r.auto_resolve().unwrap();

    assert_eq!(
        r.game.players[0].battle_area[levia.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        CARD_ID
    );
    assert_eq!(r.memory(), mem_before, "trash digivolve is without paying the cost");
}

#[test]
fn bt15_081_trash_trigger_does_not_fire_on_normal_hard_play() {
    let mut r = builder().hand(1, &["OPP-LV3"]).memory(5).start();
    r.skip_mulligan();
    r.set_first_player(1);
    r.set_phase(GamePhase::Main);

    r.inject_trash(0, CARD_ID);
    r.place_on_field(0, "LEVIAMON", Some(0));

    r.play(1, 0).expect("P1 hard-plays OPP-LV3 from hand");
    assert!(
        r.pending_selection().is_none(),
        "normal non-effect play must NOT trigger BT15-081 in trash"
    );
}

#[test]
fn bt15_081_when_digivolving_deletes_tamer_when_opp_gte_then_lv3_lv5_lv7() {
    let mut r = builder().memory(5).start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    // P0 has 1 permanent; P1 has 5 permanents (Tamer + Lv3/Lv4/Lv5/Lv7).
    let levia_x = r.place_on_field(0, CARD_ID, Some(0));
    r.place_on_field(1, "OPP-TAMER", Some(0));
    r.place_on_field(1, "OPP-LV3", Some(0));
    r.place_on_field(1, "OPP-LV4", Some(0));
    r.place_on_field(1, "OPP-LV5", Some(0));
    r.place_on_field(1, "OPP-LV7", Some(0));

    r.game.enqueue_triggered(
        EffectTiming::WhenDigivolving,
        TriggerSource::Permanent(levia_x),
    );
    r.game.drain_effect_queue();

    r.choose_prompt_card("OPP-TAMER", None).expect("delete opp Tamer");
    r.choose_prompt_card("OPP-LV3", None).expect("delete opp Lv3");
    r.choose_prompt_card("OPP-LV5", None).expect("delete opp Lv5");
    r.choose_prompt_card("OPP-LV7", None).expect("delete opp Lv7");
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1, "only OPP-LV4 must remain");
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-LV4"
    );
}

#[test]
fn bt15_081_when_digivolving_skips_tamer_when_opp_has_fewer_permanents() {
    let mut r = builder().memory(5).start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    // P0 has 3 permanents; P1 has 2 permanents (Tamer + Lv3) -> Tamer must survive, Lv3 still deleted.
    let levia_x = r.place_on_field(0, CARD_ID, Some(0));
    r.place_on_field(0, "PAD", Some(0));
    r.place_on_field(0, "PAD", Some(0));
    r.place_on_field(1, "OPP-TAMER", Some(0));
    r.place_on_field(1, "OPP-LV3", Some(0));

    r.game.enqueue_triggered(
        EffectTiming::WhenDigivolving,
        TriggerSource::Permanent(levia_x),
    );
    r.game.drain_effect_queue();

    // Only Lv3 prompt should fire (no Tamer deletion prompt).
    let candidates = r.prompt_card_candidates();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].1, "OPP-LV3");
    r.choose_prompt_card("OPP-LV3", None).expect("delete opp Lv3");
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1, "OPP-TAMER must survive");
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-TAMER"
    );
}
