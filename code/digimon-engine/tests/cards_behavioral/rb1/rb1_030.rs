//! RB1-030 Regulusmon — Digimon, Lv.5, Purple, DP 9000, Cost 9.
//! Traits: Evil Dragon. Form: Ultimate. Attribute: Virus.
//! Digivolve: Purple Lv.4 / cost 4; [Digivolve] 3 from Lv.4 w/[Gammamon] in name.
//!
//! Printed text (official Bandai DB — data/card_official.json):
//!   [When Digivolving][When Attacking][Once Per Turn] By trashing 1 card with
//!   [Gammamon] in its text in your hand, 1 of your Digimon gains "[On Deletion]
//!   Delete 1 of your opponent's Digimon with the lowest level" until the end of
//!   your opponent's turn.
//!   [All Turns] This Digimon gains all effects of cards with [Gammamon] in
//!   their names in this Digimon's digivolution cards.
//!   Inherited:
//!   [All Turns] This Digimon gains all effects of cards with [Gammamon] in
//!   their names in this Digimon's digivolution cards.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword, PlaySource};

const CARD_ID: &str = "RB1-030";

const GAMMAMON_DRAW_YAML: &str = r#"
card: T-GAMMA-DRAW
name: Gammamon
kind: digimon
level: 3
color: [red]
cost: 3
dp: 2000
traits: [Ceratopsian]
effects:
  - when: when_attacking
    summary: "[When Attacking] Draw 1"
    process:
      - draw: { of: you, count: 1 }
"#;

const GULUS_BLOCKER_YAML: &str = r#"
card: T-GULUS-BLK
name: GulusGammamon
kind: digimon
level: 4
color: [purple]
cost: 6
dp: 6000
traits: [Dragonkin]
effects:
  - kind: grant_keyword
    keyword: Blocker
  - kind: aura
    target: {}
    dp_modifier: 1000
    summary: "+1000 DP"
"#;

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.play_cost = 5;
    c.dp = Some(dp);
    c
}

fn digimon_with_text(id: &str, name: &str, text: &str) -> CardData {
    let mut c = digimon(id, name, CardColor::Red, 3, 2000);
    c.effect_text = text.to_string();
    c
}

fn setup() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("RB1-030 YAML compiles")
        .from_dsl_yaml(GAMMAMON_DRAW_YAML)
        .expect("T-GAMMA-DRAW compiles")
        .from_dsl_yaml(GULUS_BLOCKER_YAML)
        .expect("T-GULUS-BLK compiles")
        .add_card(digimon("PURP4", "Devimon", CardColor::Purple, 4, 5000))
        .add_card(digimon("BETEL4", "BetelGammamon", CardColor::Red, 4, 5000))
        .add_card(digimon("BLUE4", "Garurumon", CardColor::Blue, 4, 5000))
        .add_card(digimon("ALLY", "AllyMon", CardColor::Purple, 3, 2000))
        .add_card(digimon("OPP-LV3", "OppLow", CardColor::Blue, 3, 3000))
        .add_card(digimon("OPP-LV5", "OppHigh", CardColor::Blue, 5, 8000))
        .add_card(digimon("LV6-HOST", "Arcturusmon", CardColor::Purple, 6, 12000))
        .add_card(digimon("SEC-1K", "SecWeak", CardColor::Blue, 3, 1000))
        .add_card(digimon_with_text(
            "GAMMA-TEXT",
            "HiroSupport",
            "[On Play] Reveal 3 cards and add 1 [Gammamon] to hand.",
        ))
        .add_card(digimon("NON-GAMMA", "Agumon", CardColor::Red, 3, 2000))
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 8])
        .deck(1, &["PAD"; 8])
        .security(1, &["SEC-1K", "SEC-1K"])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);
    r
}

#[test]
fn rb1_030_alt_digivolves_from_lv4_gammamon_for_3_and_purple_lv4_for_4() {
    // Alt path: Red Lv.4 with [Gammamon] in name costs 3.
    let mut r_alt = setup();
    let betel = r_alt.place_on_field(0, "BETEL4", Some(0));
    let idx = r_alt.add_to_hand(0, CARD_ID);
    assert!(r_alt
        .game
        .digivolve_from_hand(0, idx, betel.index as usize, PlaySource::ByDigivolve));
    assert_eq!(
        r_alt.memory(),
        7,
        "alt-digivolve from Lv.4 [Gammamon]-name costs 3"
    );

    // Standard path: Purple Lv.4 costs 4.
    let mut r_std = setup();
    let purp4 = r_std.place_on_field(0, "PURP4", Some(0));
    let idx = r_std.add_to_hand(0, CARD_ID);
    assert!(r_std
        .game
        .digivolve_from_hand(0, idx, purp4.index as usize, PlaySource::ByDigivolve));
    assert_eq!(r_std.memory(), 6, "standard Purple Lv.4 digivolve costs 4");

    // Negative: Blue non-Gammamon Lv.4 cannot digivolve into RB1-030.
    let mut r_bad = setup();
    let blue4 = r_bad.place_on_field(0, "BLUE4", Some(0));
    let idx = r_bad.add_to_hand(0, CARD_ID);
    assert!(!r_bad
        .game
        .digivolve_from_hand(0, idx, blue4.index as usize, PlaySource::ByDigivolve));
}

#[test]
fn rb1_030_when_digivolving_trashes_gammamon_text_and_grants_on_deletion_lowest_level() {
    let mut r = setup();
    let base = r.place_on_field(0, "PURP4", Some(0));
    let ally = r.place_on_field(0, "ALLY", Some(0));
    r.place_on_field(1, "OPP-LV3", Some(0));
    r.place_on_field(1, "OPP-LV5", Some(0));
    r.add_to_hand(0, "GAMMA-TEXT");
    r.add_to_hand(0, "NON-GAMMA");
    let evo_idx = r.add_to_hand(0, CARD_ID);

    assert!(r
        .game
        .digivolve_from_hand(0, evo_idx, base.index as usize, PlaySource::ByDigivolve));

    // Optional [When Digivolving] trigger collapses directly into hand pick.
    assert!(r.pending_is_optional());

    // Hand pick: only GAMMA-TEXT (not NON-GAMMA) is eligible.
    r.choose_prompt_card("GAMMA-TEXT", None)
        .expect("trash [Gammamon]-text card from hand");

    // Pick ally Digimon to gain [On Deletion].
    r.choose_prompt_card("ALLY", None)
        .expect("grant [On Deletion] to ALLY");
    r.auto_resolve().unwrap();

    // Shared [Once Per Turn]: attacking this same turn must NOT re-trigger.
    r.add_to_hand(0, "GAMMA-TEXT");
    r.attack_player(base, 1, false);
    assert!(
        r.pending_selection().is_none(),
        "[Once Per Turn] is shared between [When Digivolving] and [When Attacking]"
    );

    // Delete ALLY -> granted [On Deletion] prompts to delete ONLY OPP-LV3 (lowest level).
    r.game.delete_permanent_with_effects(ally);
    r.game.drain_effect_queue();
    let sel = r
        .pending_selection_view()
        .expect("granted [On Deletion] must prompt for opponent's lowest-level Digimon");
    assert!(!sel.is_optional);
    assert_eq!(
        sel.valid_action_ids.len(),
        1,
        "only OPP-LV3 (lowest level) is eligible, not OPP-LV5"
    );
    r.execute_action(0, sel.valid_action_ids[0])
        .expect("delete OPP-LV3");
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-LV5",
        "OPP-LV3 deleted; OPP-LV5 survives"
    );
}

#[test]
fn rb1_030_face_up_and_inherited_succession_adopt_all_matching_gammamon_sources() {
    // Face-up Regulusmon adopts ALL [Gammamon]-name digivolution cards.
    let mut r = setup();
    let reg = r.place_stack(0, &["T-GAMMA-DRAW", "T-GULUS-BLK", CARD_ID]);
    assert!(r.game.has_keyword(reg, Keyword::Blocker));
    assert_eq!(r.effective_dp(reg), Some(10000));
    let hand_before = r.hand_size(0);
    r.attack_player(reg, 1, false);
    let _ = r.auto_resolve();
    assert_eq!(
        r.hand_size(0),
        hand_before + 1,
        "face-up Regulusmon adopts both GulusGammamon and Gammamon effects"
    );

    // Inherited Regulusmon grants ALL [Gammamon]-name digivolution cards to Lv.6 host.
    let mut r2 = setup();
    let host = r2.place_stack(0, &["T-GAMMA-DRAW", "T-GULUS-BLK", CARD_ID, "LV6-HOST"]);
    assert!(r2.game.has_keyword(host, Keyword::Blocker));
    assert_eq!(r2.effective_dp(host), Some(13000));
    let hand_before2 = r2.hand_size(0);
    r2.attack_player(host, 1, false);
    let _ = r2.auto_resolve();
    assert_eq!(
        r2.hand_size(0),
        hand_before2 + 1,
        "inherited Regulusmon adopts both GulusGammamon and Gammamon effects"
    );
}
