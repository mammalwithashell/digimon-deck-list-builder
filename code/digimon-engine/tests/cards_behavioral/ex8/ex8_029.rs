//! EX8-029 Aegisdramon — Digimon, Blue/Black/Yellow, Lv.7, cost 15, 15000 DP.
//! Traits: Cyborg, DS, Aquatic ((Rule) Trait: Has [Aquatic] Type).
//! Form: Mega. Attribute: Vaccine.
//!
//! # Card text (official Bandai DB — data/card_bundles/EX8-029.md)
//! [Digivolve] Blue Lv.6: Cost 5; Black Lv.6: Cost 5; Yellow Lv.6: Cost 5
//! [DNA Digivolve] Blue/purple Lv.6 + black/yellow Lv.6: Cost 0
//! [DNA Digivolve] [Plesiomon] + Lv.5 w/[Seadramon] in name: Cost 0
//! [When Digivolving] Return up to 14 play cost's total worth of your
//!   opponent's Digimon to the bottom of the deck. If DNA digivolving, you may
//!   play up to 12 play cost's total worth of [DS] trait cards from this
//!   Digimon's digivolution cards without paying the costs.
//! [All Turns] While you have 1 or more memory, none of your [DS] trait Digimon
//!   are affected by your opponent's Digimon's effects. While you have 1 or
//!   less, none of your opponent's Digimon can activate [On Play] effects.
//! (Rule) Trait: Has [Aquatic] Type.

#![allow(dead_code, unused_imports)]

use digimon_dsl::compiled::{CompiledAltPathKind, CompiledColor};
use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::{encode_attack, encode_digivolve, DNA_DIGIVOLVE_START, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{
    CardColor, CardKind, EffectSourceKind, EffectTiming, GamePhase, PlaySource,
};
use digimon_engine::permanent::PermanentHandle;
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "EX8-029";

const DS_ONPLAY_DRAW_YAML: &str = r#"
card: T-DS-5-DRAW
name: DsFiveDraw
kind: digimon
level: 4
color: [blue]
cost: 5
dp: 5000
traits: [DS]
effects:
  - when: on_play
    summary: "[On Play] <Draw 1>"
    process:
      - draw: { of: you, count: 1 }
"#;

const OPP_ONPLAY_DRAW_YAML: &str = r#"
card: T-OPP-ONPLAY
name: OppOnPlayDraw
kind: digimon
level: 4
color: [red]
cost: 4
dp: 4000
traits: [Dragon]
effects:
  - when: on_play
    summary: "[On Play] <Draw 1>"
    process:
      - draw: { of: you, count: 1 }
"#;

fn digimon(
    id: &str,
    name: &str,
    level: u8,
    play_cost: u16,
    dp: i32,
    color: CardColor,
    traits: &[&str],
) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.play_cost = play_cost;
    c.dp = Some(dp);
    c.colors = vec![color];
    c.traits = traits.iter().map(|t| (*t).to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX8-029 YAML loads")
        .from_dsl_yaml(DS_ONPLAY_DRAW_YAML)
        .expect("T-DS-5-DRAW YAML loads")
        .from_dsl_yaml(OPP_ONPLAY_DRAW_YAML)
        .expect("T-OPP-ONPLAY YAML loads")
        .add_card(make_test_card("FILL", "Filler"))
        // Standard digivolve & color DNA bases
        .add_card(digimon("LV6-BLUE", "BlueSix", 6, 11, 11000, CardColor::Blue, &["DS"]))
        .add_card(digimon("LV6-PURPLE", "PurpleSix", 6, 11, 11000, CardColor::Purple, &["DS"]))
        .add_card(digimon("LV6-BLACK", "BlackSix", 6, 11, 11000, CardColor::Black, &["DS"]))
        .add_card(digimon("LV6-YELLOW", "YellowSix", 6, 11, 11000, CardColor::Yellow, &["DS"]))
        .add_card(digimon("LV6-RED", "RedSix", 6, 11, 11000, CardColor::Red, &[]))
        // Named DNA bases: [Plesiomon] + Lv.5 w/[Seadramon] in name
        .add_card(digimon("PLESIO", "Plesiomon", 6, 11, 11000, CardColor::Blue, &["DS"]))
        .add_card(digimon("MEGASEA", "MegaSeadramon", 5, 7, 7000, CardColor::Blue, &["DS"]))
        .add_card(digimon("SEADRA-LV4", "Seadramon", 4, 5, 5000, CardColor::Blue, &["DS"]))
        // Source-play candidates under Aegisdramon
        .add_card(digimon("DS-7", "DsSeven", 5, 7, 7000, CardColor::Blue, &["DS"]))
        .add_card(digimon("DS-4", "DsFour", 4, 4, 4000, CardColor::Blue, &["DS"]))
        .add_card(digimon("NON-DS-3", "PlainThree", 3, 3, 3000, CardColor::Blue, &["Beast"]))
        // Opponent Digimon for 14 play-cost budget bounce
        .add_card(digimon("OPP-6", "OppSix", 4, 6, 6000, CardColor::Red, &[]))
        .add_card(digimon("OPP-7", "OppSeven", 5, 7, 7000, CardColor::Red, &[]))
        .add_card(digimon("OPP-8", "OppEight", 5, 8, 8000, CardColor::Red, &[]))
        .add_card(digimon("OPP-15", "OppFifteen", 7, 15, 15000, CardColor::Red, &[]))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .security(1, &["FILL"; 3])
        .memory(10)
}

fn field_ids(r: &DebugRunner, player: u8) -> Vec<String> {
    r.game.players[player as usize]
        .battle_area
        .iter()
        .map(|p| p.top_card().card_id(&r.game.card_data).to_string())
        .collect()
}

fn opp_action(r: &DebugRunner, id: &str) -> u16 {
    let idx = field_ids(r, 1)
        .iter()
        .position(|x| x == id)
        .unwrap_or_else(|| panic!("{id} not on P1 battle area"));
    encode_attack(0, idx as u16)
}

fn fire_when_digivolving(r: &mut DebugRunner, me: PermanentHandle, dna: bool) {
    let card = r.game.players[0].battle_area[me.index as usize]
        .top_card()
        .handle();
    r.game.enqueue_triggered(
        EffectTiming::WhenDigivolving,
        TriggerSource::Digivolved {
            player: 0,
            permanent: me,
            card,
            effect_initiated: false,
            dna_origin: dna,
        },
    );
    r.game.drain_effect_queue();
}

// ─── Digivolution & DNA routes ───────────────────────────────────────────────

#[test]
fn ex8_029_standard_digivolve_blue_black_yellow_lv6_cost_5_and_rule_trait_aquatic() {
    let r = builder().start();
    let card = r.compiled_card(CARD_ID).expect("EX8-029 compiled");
    assert!(
        card.traits.iter().any(|t| t == "Aquatic"),
        "(Rule) Trait: Has [Aquatic] Type"
    );
    assert!(card.traits.iter().any(|t| t == "DS"));

    for (base, expected) in [
        ("LV6-BLUE", true),
        ("LV6-BLACK", true),
        ("LV6-YELLOW", true),
        ("LV6-RED", false),
    ] {
        let mut r = builder().hand(0, &[CARD_ID]).start();
        r.game.turn_count = 1;
        r.game.current_phase = GamePhase::Main;
        let slot = r.place_on_field(0, base, Some(0)).index as usize;
        let legal = build_action_mask(&r.game, 0)[encode_digivolve(0, slot as u16) as usize] > 0.5;
        assert_eq!(legal, expected, "{base}");
        if expected {
            let mem = r.memory();
            assert!(r.game.digivolve_from_hand(0, 0, slot, PlaySource::ByHand));
            assert_eq!(mem - r.memory(), 5, "{base} digivolve costs 5");
        }
    }
}

#[test]
fn ex8_029_dna_digivolve_blue_purple_lv6_plus_black_yellow_lv6_cost_0_unsuspended() {
    let mut r = builder().hand(0, &[CARD_ID]).start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let a = r.place_on_field(0, "LV6-PURPLE", Some(0));
    let b = r.place_on_field(0, "LV6-YELLOW", Some(0));
    r.game.players[0].battle_area[a.index as usize].is_suspended = true;
    r.game.players[0].battle_area[b.index as usize].is_suspended = true;

    assert!(
        build_action_mask(&r.game, 0)[DNA_DIGIVOLVE_START as usize] > 0.5,
        "Purple Lv.6 + Yellow Lv.6 must unlock DNA digivolve"
    );
    let mem_before = r.memory();
    r.game.decode_action(DNA_DIGIVOLVE_START, 0);
    let first = r.pending_selection_view().expect("first DNA material");
    assert_eq!(first.valid_action_ids, vec![0, 1]);
    r.execute_action(0, 0).unwrap();
    let second = r.pending_selection_view().expect("second DNA material");
    assert_eq!(second.valid_action_ids, vec![1]);
    r.execute_action(0, 1).unwrap();
    // Optional DNA source-play prompt opens because both Lv.6 materials are [DS] cost 11 <= 12.
    r.execute_action(0, PASS).unwrap();
    let _ = r.auto_resolve();

    assert_eq!(r.memory(), mem_before, "DNA digivolve costs 0");
    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(field_ids(&r, 0), vec![CARD_ID]);
    assert!(
        !r.game.players[0].battle_area[0].is_suspended,
        "DNA digivolve stacks unsuspended"
    );

    // Negative: two Blue Lv.6 cannot DNA digivolve into EX8-029.
    let mut r_bad = builder().hand(0, &[CARD_ID]).start();
    r_bad.skip_mulligan();
    r_bad.game.turn_count = 1;
    r_bad.game.current_phase = GamePhase::Main;
    r_bad.place_on_field(0, "LV6-BLUE", Some(0));
    r_bad.place_on_field(0, "LV6-BLUE", Some(0));
    assert!(
        build_action_mask(&r_bad.game, 0)[DNA_DIGIVOLVE_START as usize] < 0.5,
        "two Blue Lv.6 do not satisfy Blue/Purple + Black/Yellow"
    );
}

#[test]
fn ex8_029_dna_digivolve_plesiomon_plus_lv5_seadramon_in_name_cost_0() {
    let mut r = builder().hand(0, &[CARD_ID]).start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.current_phase = GamePhase::Main;

    let plesio = r.place_on_field(0, "PLESIO", Some(0));
    let megasea = r.place_on_field(0, "MEGASEA", Some(0));
    r.game.players[0].battle_area[plesio.index as usize].is_suspended = true;
    r.game.players[0].battle_area[megasea.index as usize].is_suspended = true;

    assert!(
        build_action_mask(&r.game, 0)[DNA_DIGIVOLVE_START as usize] > 0.5,
        "[Plesiomon] + Lv.5 [MegaSeadramon] must unlock DNA digivolve"
    );
    let mem_before = r.memory();
    r.game.decode_action(DNA_DIGIVOLVE_START, 0);
    r.execute_action(0, 0).unwrap();
    r.execute_action(0, 1).unwrap();
    r.execute_action(0, PASS).unwrap();
    let _ = r.auto_resolve();

    assert_eq!(r.memory(), mem_before, "DNA digivolve costs 0");
    assert_eq!(field_ids(&r, 0), vec![CARD_ID]);
    assert!(!r.game.players[0].battle_area[0].is_suspended);

    // Negative: Lv.4 Seadramon does not satisfy "Lv.5 w/[Seadramon] in name".
    let mut r_bad = builder().hand(0, &[CARD_ID]).start();
    r_bad.skip_mulligan();
    r_bad.game.turn_count = 1;
    r_bad.game.current_phase = GamePhase::Main;
    r_bad.place_on_field(0, "PLESIO", Some(0));
    r_bad.place_on_field(0, "SEADRA-LV4", Some(0));
    assert!(
        build_action_mask(&r_bad.game, 0)[DNA_DIGIVOLVE_START as usize] < 0.5,
        "Lv.4 Seadramon must not satisfy Lv.5 w/[Seadramon] in name"
    );
}

// ─── [When Digivolving] 14-cost bounce + DNA 12-cost [DS] play from sources ──

#[test]
fn ex8_029_when_digivolving_returns_up_to_14_total_play_cost_to_deck_bottom() {
    let mut r = builder().start();
    let me = r.place_stack(0, &["DS-7", "T-DS-5-DRAW", CARD_ID]);
    r.place_on_field(1, "OPP-7", Some(0));
    r.place_on_field(1, "OPP-6", Some(0));
    r.place_on_field(1, "OPP-8", Some(0));
    let deck_before = r.game.players[1].deck.len();

    // Non-DNA digivolve: bounce runs, DNA source-play does NOT run.
    fire_when_digivolving(&mut r, me, false);
    let view = r.pending_selection_view().expect("mandatory 14-cost bounce pick");
    assert!(!view.valid_action_ids.contains(&PASS), "min_picks: 1");

    // Pick OPP-7 (remaining budget 7): OPP-6 fits (6 <= 7), OPP-8 does not (8 > 7).
    let a7 = opp_action(&r, "OPP-7");
    let a6 = opp_action(&r, "OPP-6");
    let a8 = opp_action(&r, "OPP-8");
    r.execute_action(0, a7).unwrap();

    let view2 = r.pending_selection_view().expect("second bounce pick or pass");
    assert!(view2.valid_action_ids.contains(&a6), "7 + 6 = 13 <= 14");
    assert!(!view2.valid_action_ids.contains(&a8), "7 + 8 = 15 > 14");
    assert!(view2.valid_action_ids.contains(&PASS), "may stop after 1 pick");

    // Pick OPP-6 -> budget left = 1, no remaining target fits -> resolves simultaneously.
    r.execute_action(0, a6).unwrap();
    let _ = r.auto_resolve();

    assert_eq!(field_ids(&r, 1), vec!["OPP-8"], "OPP-7 and OPP-6 bounced");
    assert_eq!(r.game.players[1].deck.len(), deck_before + 2);
    let bottom_two: Vec<String> = r.game.players[1].deck[0..2]
        .iter()
        .map(|c| c.card_id(&r.game.card_data).to_string())
        .collect();
    assert!(
        bottom_two.contains(&"OPP-7".to_string()) && bottom_two.contains(&"OPP-6".to_string()),
        "both returned to bottom of opponent's deck: {bottom_two:?}"
    );
    assert_eq!(
        r.battle_area_size(0),
        1,
        "non-DNA digivolve must not offer playing [DS] sources"
    );
}

#[test]
fn ex8_029_when_digivolving_dna_plays_up_to_12_cost_ds_cards_from_sources_free() {
    let mut r = builder().start();
    // Digivolution cards under Aegisdramon: DS-7 (7), T-DS-5-DRAW (5), DS-4 (4), NON-DS-3 (3).
    let me = r.place_stack(0, &["DS-7", "T-DS-5-DRAW", "DS-4", "NON-DS-3", CARD_ID]);
    // Opponent only has a cost-15 Digimon (> 14 budget), so the bounce skips cleanly
    // and the DNA source-play still runs.
    r.place_on_field(1, "OPP-15", Some(0));
    let mem_before = r.memory();
    let hand_before = r.hand_size(0);

    fire_when_digivolving(&mut r, me, true);
    let view = r
        .pending_selection_view()
        .expect("optional 12-cost [DS] source play");
    assert!(view.valid_action_ids.contains(&PASS), "optional_zero: true");
    let cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert!(cands.contains(&"DS-7".to_string()), "{cands:?}");
    assert!(cands.contains(&"T-DS-5-DRAW".to_string()), "{cands:?}");
    assert!(cands.contains(&"DS-4".to_string()), "{cands:?}");
    assert!(
        !cands.contains(&"NON-DS-3".to_string()),
        "non-[DS] card must not be offered: {cands:?}"
    );

    // Pick DS-7 (7) + T-DS-5-DRAW (5) = 12 total play cost.
    r.choose_prompt_card("DS-7", None).unwrap();
    let cands2: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert!(cands2.contains(&"T-DS-5-DRAW".to_string()), "7 + 5 = 12 fits");
    assert!(cands2.contains(&"DS-4".to_string()), "7 + 4 = 11 fits");
    r.choose_prompt_card("T-DS-5-DRAW", None).unwrap();
    let _ = r.auto_resolve();

    assert_eq!(r.memory(), mem_before, "played without paying the costs");
    let p0_field = field_ids(&r, 0);
    assert!(p0_field.contains(&"DS-7".to_string()), "{p0_field:?}");
    assert!(p0_field.contains(&"T-DS-5-DRAW".to_string()), "{p0_field:?}");
    assert!(!p0_field.contains(&"DS-4".to_string()), "budget exhausted");
    assert_eq!(
        r.game.players[0].battle_area[me.index as usize]
            .card_sources
            .len(),
        3,
        "Aegisdramon + remaining DS-4 & NON-DS-3 stay in stack"
    );
    assert_eq!(
        r.hand_size(0),
        hand_before + 1,
        "played [DS] Digimon's [On Play] <Draw 1> triggered"
    );
}

#[test]
fn ex8_029_when_digivolving_dna_source_play_can_be_declined_with_zero_picks() {
    let mut r = builder().start();
    let me = r.place_stack(0, &["DS-7", "DS-4", CARD_ID]);
    fire_when_digivolving(&mut r, me, true);
    let view = r.pending_selection_view().expect("optional source play");
    assert!(view.valid_action_ids.contains(&PASS));
    r.execute_action(0, PASS).unwrap();
    let _ = r.auto_resolve();
    assert_eq!(r.battle_area_size(0), 1, "declining plays nothing");
    assert_eq!(r.game.players[0].battle_area[0].card_sources.len(), 3);
}

// ─── [All Turns] memory >= 1 [DS] Digimon immunity & memory <= 1 On Play lock ─

#[test]
fn ex8_029_all_turns_memory_gte_1_grants_ds_digimon_opp_digimon_effect_immunity() {
    let mut r = builder().start();
    r.set_first_player(0);
    let aegis = r.place_on_field(0, CARD_ID, Some(0));
    let ds_ally = r.place_on_field(0, "DS-7", Some(0));
    let plain_ally = r.place_on_field(0, "NON-DS-3", Some(0));

    // Own memory == 1 (boundary): immunity ON for all own [DS] Digimon (self + allies).
    r.game.set_memory(1);
    r.game.tick_declarative_effects();
    for h in [aegis, ds_ally] {
        assert!(
            r.game
                .permanent_is_unaffected_by_effect(h, 1, EffectSourceKind::Digimon),
            "[DS] Digimon must be unaffected by opponent Digimon effects at memory >= 1"
        );
        assert!(
            !r.game
                .permanent_is_unaffected_by_effect(h, 1, EffectSourceKind::Option),
            "immunity is scoped to opponent Digimon effects, not Options"
        );
        assert!(
            !r.game
                .permanent_is_unaffected_by_effect(h, 1, EffectSourceKind::Tamer),
            "immunity is scoped to opponent Digimon effects, not Tamers"
        );
        assert!(
            !r.game
                .permanent_is_unaffected_by_effect(h, 0, EffectSourceKind::Digimon),
            "own Digimon effects still affect own [DS] Digimon"
        );
    }
    assert!(
        !r.game
            .permanent_is_unaffected_by_effect(plain_ally, 1, EffectSourceKind::Digimon),
        "non-[DS] ally is not protected"
    );

    // Opponent's turn at gauge -1 => P0 has +1 memory ([All Turns]): still ON.
    r.set_first_player(1);
    r.game.set_memory(-1);
    r.game.tick_declarative_effects();
    assert!(
        r.game
            .permanent_is_unaffected_by_effect(ds_ally, 1, EffectSourceKind::Digimon),
        "[All Turns] holds on opponent's turn while controller has >= 1 memory"
    );

    // Own memory == 0: immunity OFF.
    r.game.set_memory(0);
    r.game.tick_declarative_effects();
    assert!(
        !r.game
            .permanent_is_unaffected_by_effect(aegis, 1, EffectSourceKind::Digimon),
        "memory 0 turns immunity off on self"
    );
    assert!(
        !r.game
            .permanent_is_unaffected_by_effect(ds_ally, 1, EffectSourceKind::Digimon),
        "memory 0 turns immunity off on ally"
    );
}

#[test]
fn ex8_029_all_turns_memory_lte_1_blocks_opponent_digimon_on_play_effects() {
    // Case 1: At exactly 1 memory on P0's turn, BOTH clauses are active:
    // opponent playing a Digimon by effect cannot activate its [On Play].
    let mut r = builder().start();
    r.set_first_player(0);
    let aegis = r.place_on_field(0, CARD_ID, Some(0));
    r.game.set_memory(1);
    r.game.tick_declarative_effects();
    assert!(
        r.game
            .permanent_is_unaffected_by_effect(aegis, 1, EffectSourceKind::Digimon),
        "at memory 1, immunity is also active"
    );
    let p1_hand_before = r.hand_size(1);
    let opp = r.place_on_field(1, "T-OPP-ONPLAY", Some(0));
    r.fire_play_event_triggers(1, opp.index as usize, true, false);
    assert_eq!(
        r.hand_size(1),
        p1_hand_before,
        "at own memory == 1 (<= 1), opponent's [On Play] is blocked"
    );

    // Case 2: On P1's turn with P1 at 3 memory (P0 at -3), P1 plays cost-4 T-OPP-ONPLAY
    // -> P1 goes to -1 memory (P0 at +1 <= 1): [On Play] MUST stay blocked.
    let mut r_block = builder().hand(1, &["T-OPP-ONPLAY"]).start();
    r_block.skip_mulligan();
    r_block.set_first_player(1);
    r_block.game.turn_count = 1;
    r_block.game.current_phase = GamePhase::Main;
    r_block.place_on_field(0, CARD_ID, Some(0));
    r_block.game.set_memory(3);
    r_block.game.tick_declarative_effects();
    let deck_before = r_block.game.players[1].deck.len();
    assert!(r_block.game.play_from_hand(1, 0).is_some());
    assert_eq!(r_block.memory(), -1, "P1 paid 4 from 3 -> -1 (P0 has +1)");
    assert_eq!(
        r_block.game.players[1].deck.len(),
        deck_before,
        "post-payment P0 memory is +1 (<= 1), so opponent [On Play] cannot activate"
    );

    // Case 3: On P1's turn with P1 at 2 memory (P0 at -2), P1 plays cost-4 T-OPP-ONPLAY
    // -> P1 goes to -2 memory (P0 at +2 > 1): [On Play] MUST activate!
    let mut r_allow = builder().hand(1, &["T-OPP-ONPLAY"]).start();
    r_allow.skip_mulligan();
    r_allow.set_first_player(1);
    r_allow.game.turn_count = 1;
    r_allow.game.current_phase = GamePhase::Main;
    r_allow.place_on_field(0, CARD_ID, Some(0));
    r_allow.game.set_memory(2);
    r_allow.game.tick_declarative_effects();
    let deck_before = r_allow.game.players[1].deck.len();
    assert!(r_allow.game.play_from_hand(1, 0).is_some());
    assert_eq!(r_allow.memory(), -2, "P1 paid 4 from 2 -> -2 (P0 has +2)");
    assert_eq!(
        r_allow.game.players[1].deck.len(),
        deck_before - 1,
        "post-payment P0 memory is +2 (> 1), so opponent [On Play] activates and draws 1"
    );
}
