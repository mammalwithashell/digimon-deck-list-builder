//! EX10-061 Apocalymon — Digimon, Lv.7, White, Cost 17, 16000 DP.
//! Traits: Unidentified. Form: Mega. Attribute: Unknown.
//!
//! # Printed card text (data/card_bundles/EX10-061.md + data/card_official.json + data/cards.json)
//! `[Digivolve] Lv.6 w/[Dark Masters] trait: Cost 5`
//! `When this card would be played, by placing 1 of each face-up [Dark Masters]`
//! `  trait card with different names from your security stack under this card,`
//! `  reduce the play cost by 4 for each card placed.`
//! `[On Play] [When Digivolving] You may play 1 of each [Dark Masters] trait`
//! `  card with different names from this Digimon's digivolution cards without`
//! `  paying the costs. Then, all of your [Dark Masters] trait Digimon gain`
//! `  <Rush> for the turn. At turn end, delete the Digimon this effect played.`

#![allow(dead_code, unused_imports)]

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::{encode_source_select, PASS, PLAY_HAND_START};
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword, PlaySource};
use digimon_engine::events::GameEvent;
use digimon_engine::owned_card_choice::{CardChoiceOperation, CardChoiceZone};
use digimon_engine::permanent::PermanentHandle;
use digimon_engine::selection::SelectionKind;
use digimon_engine::{CardEffect, CardHandle, Effect, Game};

const CARD_ID: &str = "EX10-061";

fn make_dark_master(id: &str, name: &str, color: CardColor, level: u8) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(11000);
    c.play_cost = 11;
    c.colors = vec![color];
    c.traits = vec!["Dark Masters".to_string()];
    c
}

fn make_plain_digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.colors = vec![color];
    c
}

fn make_dm_option(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Option;
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c.colors = vec![CardColor::White];
    c.traits = vec!["Dark Masters".to_string()];
    c
}

fn make_lv7_evo_from_green_lv6(id: &str, name: &str) -> CardData {
    let mut c = make_plain_digimon(id, name, CardColor::White, 7, 15000);
    c.evo_costs = vec![EvoCost {
        card_color: CardColor::Green as u8,
        level: 6,
        memory_cost: 3,
    }];
    c
}

struct OnLoseSecurityCounter {
    hits: Arc<AtomicUsize>,
}

impl CardEffect for OnLoseSecurityCounter {
    fn effects(&self, card: CardHandle) -> Vec<Effect> {
        let hits = Arc::clone(&self.hits);
        vec![Effect::on_lose_security(card)
            .name("Count OnLoseSecurity")
            .process(move |_| {
                hits.fetch_add(1, Ordering::SeqCst);
            })
            .build()]
    }
}

fn base_builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX10-061 compiles")
        .add_card(make_dark_master(
            "DM-METAL-A",
            "MetalSeadramon",
            CardColor::Blue,
            6,
        ))
        .add_card(make_dark_master(
            "DM-METAL-B",
            "MetalSeadramon",
            CardColor::Blue,
            6,
        ))
        .add_card(make_dark_master(
            "DM-PUPPET",
            "Puppetmon",
            CardColor::Green,
            6,
        ))
        .add_card(make_dark_master(
            "DM-MACHINE",
            "Machinedramon",
            CardColor::Black,
            6,
        ))
        .add_card(make_dark_master(
            "DM-PIED",
            "Piedmon",
            CardColor::Purple,
            6,
        ))
        .add_card(make_dark_master(
            "DM-LV5",
            "DarkMasterLv5",
            CardColor::Blue,
            5,
        ))
        .add_card(make_dm_option("SPIRAL", "Spiral Mountain"))
        .add_card(make_plain_digimon(
            "NON-DM-LV6",
            "WhiteMega",
            CardColor::White,
            6,
            12000,
        ))
        .add_card(make_plain_digimon(
            "PLAIN",
            "Agumon",
            CardColor::Red,
            3,
            2000,
        ))
        .add_card(make_lv7_evo_from_green_lv6("EVO-LV7", "Omnimon"))
        .add_card(make_plain_digimon(
            "OBS",
            "SecObserver",
            CardColor::Yellow,
            3,
            2000,
        ))
        .deck(0, &["PLAIN"; 10])
        .deck(1, &["PLAIN"; 10])
}

fn material_rows(game: &Game) -> Vec<(u16, String, CardChoiceZone)> {
    let pending = game
        .pending_selection
        .as_ref()
        .expect("cast_time_assembly selection");
    let Some(choice) = pending.card_choice.as_ref() else {
        return Vec::new();
    };
    choice
        .view(game, pending.selecting_player)
        .rows
        .into_iter()
        .filter(|row| matches!(row.operation, CardChoiceOperation::CommitCard))
        .map(|row| {
            (
                row.action_id,
                row.card_id.expect("face-up security material is public"),
                row.zone.expect("committable row names zone"),
            )
        })
        .collect()
}

fn material_ids(game: &Game) -> Vec<String> {
    let mut ids: Vec<String> = material_rows(game).into_iter().map(|(_, id, _)| id).collect();
    ids.sort();
    ids
}

fn material_action(game: &Game, card_id: &str, zone: CardChoiceZone) -> u16 {
    let (action, _, found) = material_rows(game)
        .into_iter()
        .find(|(_, id, _)| id == card_id)
        .unwrap_or_else(|| panic!("{card_id} must be a legal candidate"));
    assert_eq!(
        format!("{found:?}"),
        format!("{zone:?}"),
        "{card_id} must come from {zone:?}"
    );
    let player = game.pending_selection.as_ref().unwrap().selecting_player;
    assert_eq!(build_action_mask(game, player)[action as usize], 1.0);
    action
}

fn find_field_handle(runner: &DebugRunner, player: u8, card_id: &str) -> Option<PermanentHandle> {
    runner.game.players[player as usize]
        .battle_area
        .iter()
        .enumerate()
        .find(|(_, p)| p.top_card().card_id(&runner.game.card_data) == card_id)
        .map(|(idx, _)| PermanentHandle {
            player,
            index: idx as u8,
        })
}

fn field_top_ids(runner: &DebugRunner, player: u8) -> Vec<String> {
    runner.game.players[player as usize]
        .battle_area
        .iter()
        .map(|p| p.top_card().card_id(&runner.game.card_data).to_string())
        .collect()
}

fn mark_security_face_up(runner: &mut DebugRunner, player: u8, index: usize) {
    let key = runner.game.players[player as usize].security[index].card_index;
    runner.game.players[player as usize]
        .face_up_security
        .insert(key);
}

// ─── 1. [Digivolve] Lv.6 w/[Dark Masters] trait: Cost 5 ─────────────────────

#[test]
fn ex10_061_alt_digivolve_lv6_dark_masters_any_color_cost_5_and_rejects_others() {
    let mut r = base_builder().hand(0, &[CARD_ID]).memory(10).start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let non_dm = r.place_on_field(0, "NON-DM-LV6", Some(0));
    let dm_lv5 = r.place_on_field(0, "DM-LV5", Some(0));
    let dm_lv6 = r.place_on_field(0, "DM-METAL-A", Some(0));

    assert!(
        !r.game
            .digivolve_from_hand(0, 0, non_dm.index as usize, PlaySource::ByDigivolve),
        "must NOT digivolve onto a White Lv.6 without [Dark Masters] trait"
    );
    assert!(
        !r.game
            .digivolve_from_hand(0, 0, dm_lv5.index as usize, PlaySource::ByDigivolve),
        "must NOT digivolve onto a Lv.5 with [Dark Masters] trait"
    );
    assert!(
        r.game
            .digivolve_from_hand(0, 0, dm_lv6.index as usize, PlaySource::ByDigivolve),
        "must digivolve onto a Blue Lv.6 with [Dark Masters] trait"
    );
    assert_eq!(r.memory(), 5, "[Digivolve] Lv.6 w/[Dark Masters]: Cost 5");
}

// ─── 2. Cast-time assembly from face-up security ────────────────────────────

#[test]
fn ex10_061_cast_time_assembly_places_face_up_security_reduces_cost_and_fires_on_lose_security() {
    let mut r = base_builder()
        .security(0, &["DM-METAL-A", "DM-PUPPET", "DM-MACHINE", "PLAIN"])
        .hand(0, &[CARD_ID])
        .memory(0)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let lose_sec_hits = Arc::new(AtomicUsize::new(0));
    r.register_effect(
        "OBS",
        Arc::new(OnLoseSecurityCounter {
            hits: Arc::clone(&lose_sec_hits),
        }),
    );
    r.place_on_field(0, "OBS", Some(0));

    // Face-up: DM-METAL-A (0), DM-PUPPET (1), PLAIN (3). Face-down: DM-MACHINE (2).
    mark_security_face_up(&mut r, 0, 0);
    mark_security_face_up(&mut r, 0, 1);
    mark_security_face_up(&mut r, 0, 3);

    // Base cost 17 is unpayable from memory 0 (max spend 10), but placing 2
    // differently-named face-up Dark Masters reduces cost by 8 to 9 <= 10.
    assert_eq!(
        build_action_mask(&r.game, 0)[PLAY_HAND_START as usize],
        1.0,
        "EX10-061 must be offered via security cast-time assembly cost reduction"
    );

    r.game.decode_action(PLAY_HAND_START, 0);
    assert!(r.pending_selection().is_some());
    assert_eq!(
        material_ids(&r.game),
        vec!["DM-METAL-A", "DM-PUPPET"],
        "only face-up [Dark Masters] security cards are eligible (face-down and non-DM excluded)"
    );
    assert_eq!(
        build_action_mask(&r.game, 0)[PASS as usize],
        0.0,
        "cannot stop at 0 placed while remaining cost 17 exceeds max memory spend 10"
    );

    // Pick first face-up Dark Master from security.
    let pick_metal = material_action(&r.game, "DM-METAL-A", CardChoiceZone::Security);
    r.game.decode_action(pick_metal, 0);
    assert_eq!(
        build_action_mask(&r.game, 0)[PASS as usize],
        0.0,
        "cannot stop at 1 placed while remaining cost 13 exceeds max memory spend 10"
    );
    assert_eq!(material_ids(&r.game), vec!["DM-PUPPET"]);

    // Pick second face-up Dark Master -> cost becomes 9 (paid: memory 0 -> -9).
    let pick_puppet = material_action(&r.game, "DM-PUPPET", CardChoiceZone::Security);
    r.game.decode_action(pick_puppet, 0);

    // Apocalymon is now on the field with both security cards underneath BEFORE
    // [On Play] resolves, security lost 2 cards, and OnLoseSecurity fired twice.
    assert_eq!(r.memory(), -9, "paid reduced cost 17 - 8 = 9 from memory 0");
    assert_eq!(
        r.security_count(0),
        2,
        "2 placed cards removed from security; DM-MACHINE (face-down) & PLAIN remain"
    );
    let apoc_handle = find_field_handle(&r, 0, CARD_ID).expect("Apocalymon on field");
    let sources: Vec<String> = r.game.players[0].battle_area[apoc_handle.index as usize]
        .card_sources
        .iter()
        .take(
            r.game.players[0].battle_area[apoc_handle.index as usize]
                .card_sources
                .len()
                - 1,
        )
        .map(|c| c.card_id(&r.game.card_data).to_string())
        .collect();
    assert!(
        sources.contains(&"DM-METAL-A".to_string()) && sources.contains(&"DM-PUPPET".to_string()),
        "both security cards must be under Apocalymon before [On Play] drains; got {sources:?}"
    );

    // Drain any simultaneous EffectOrder prompts (OnLoseSecurity x2 + OnPlay)
    // until the [On Play] play-from-sources prompt opens, then decline it with PASS.
    let mut declined_on_play = false;
    for _ in 0..10 {
        let Some(pending) = r.pending_selection() else {
            break;
        };
        if matches!(pending.kind, SelectionKind::TriggerOrder) {
            let act = pending.valid_action_ids[0];
            r.game.decode_action(act, pending.selecting_player);
        } else {
            assert_eq!(
                build_action_mask(&r.game, pending.selecting_player)[PASS as usize],
                1.0,
                "[On Play] play-from-sources must allow PASS"
            );
            r.game.decode_action(PASS, pending.selecting_player);
            declined_on_play = true;
        }
    }
    let _ = r.auto_resolve();
    assert!(declined_on_play, "[On Play] play-from-sources prompt must have opened");

    assert_eq!(
        lose_sec_hits.load(Ordering::SeqCst),
        2,
        "OnLoseSecurity must fire for each security card placed under Apocalymon"
    );
    let apoc_after = find_field_handle(&r, 0, CARD_ID).expect("Apocalymon remains on field");
    assert_eq!(
        r.game.players[0].battle_area[apoc_after.index as usize]
            .card_sources
            .len(),
        3,
        "declining [On Play] leaves both placed Dark Masters as digivolution cards"
    );
}

#[test]
fn ex10_061_cast_time_assembly_enforces_distinct_names_and_allows_non_digimon_dm_card() {
    // 2 copies of MetalSeadramon (same name) + 1 Spiral Mountain (Option with [Dark Masters] trait).
    let mut r = base_builder()
        .security(0, &["DM-METAL-A", "DM-METAL-B", "SPIRAL"])
        .hand(0, &[CARD_ID])
        .memory(-2)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    mark_security_face_up(&mut r, 0, 0);
    mark_security_face_up(&mut r, 0, 1);
    mark_security_face_up(&mut r, 0, 2);

    // Only 2 distinct names ("MetalSeadramon", "Spiral Mountain") -> max reduction 8 -> min cost 9.
    // At memory -2, max spend is 8 < 9, so EX10-061 must NOT be playable!
    assert_eq!(
        build_action_mask(&r.game, 0)[PLAY_HAND_START as usize],
        0.0,
        "duplicate MetalSeadramon name must not double-count cost reduction (min cost 9 > max spend 8)"
    );

    // At memory -1, max spend is 9 -> playable via 1 MetalSeadramon + 1 Spiral Mountain!
    r.game.set_memory(-1);
    assert_eq!(
        build_action_mask(&r.game, 0)[PLAY_HAND_START as usize],
        1.0,
        "1 MetalSeadramon + 1 Spiral Mountain (Option w/[Dark Masters] trait) reduces cost to 9"
    );

    r.game.decode_action(PLAY_HAND_START, 0);
    let pick_metal = material_action(&r.game, "DM-METAL-A", CardChoiceZone::Security);
    r.game.decode_action(pick_metal, 0);

    // Duplicate name DM-METAL-B must now be excluded; only SPIRAL remains!
    assert_eq!(
        material_ids(&r.game),
        vec!["SPIRAL"],
        "distinct_by: name must exclude duplicate MetalSeadramon while allowing [Dark Masters] Option"
    );
    let pick_spiral = material_action(&r.game, "SPIRAL", CardChoiceZone::Security);
    r.game.decode_action(pick_spiral, 0);

    assert_eq!(r.memory(), -10, "paid cost 9 from memory -1");

    // [On Play] opens: SPIRAL is an Option (cannot be played), so ONLY DM-METAL-A is offered!
    let view = r
        .pending_selection_view()
        .expect("[On Play] prompt with DM-METAL-A playable");
    let non_pass: Vec<u16> = view
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&a| a != PASS)
        .collect();
    assert_eq!(
        non_pass.len(),
        1,
        "only the playable Digimon DM-METAL-A (not Option SPIRAL) may be offered by [On Play]"
    );
    r.game.decode_action(non_pass[0], 0);
    let _ = r.auto_resolve();

    let played_free_dm = r.game.events().iter().any(|e| {
        matches!(
            e,
            GameEvent::Play {
                card_id,
                cost_paid: 0,
                effect_initiated: true,
                ..
            } if card_id == "DM-METAL-A"
        )
    });
    assert!(
        played_free_dm,
        "DM-METAL-A must be played free from digivolution cards"
    );
    // Memory hit -10 so P0's turn ended after [On Play], deleting DM-METAL-A to trash.
    assert!(
        r.game.players[0]
            .trash
            .iter()
            .any(|c| c.card_id(&r.game.card_data) == "DM-METAL-A"),
        "DM-METAL-A played by [On Play] was deleted at turn end (memory -10)"
    );
    assert!(
        find_field_handle(&r, 0, "SPIRAL").is_none(),
        "Option SPIRAL was not played"
    );
    let apoc = find_field_handle(&r, 0, CARD_ID).expect("Apocalymon on field");
    assert_eq!(
        r.game.players[0].battle_area[apoc.index as usize]
            .card_sources
            .len(),
        2,
        "Option SPIRAL stays under Apocalymon as a digivolution card"
    );
}

// ─── 3. [On Play] multi-play, require_max, continuous <Rush>, EoT deletion ──

#[test]
fn ex10_061_on_play_plays_one_of_each_distinct_name_grants_continuous_rush_and_deletes_at_eot() {
    let mut r = base_builder()
        .hand(0, &["DM-MACHINE"])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    // Pre-existing Dark Master on board (played earlier, NOT by EX10-061).
    let existing_dm = r.place_on_field(0, "DM-PIED", Some(1));

    // Stack (bottom -> top):
    // 0: PLAIN (non-DM)
    // 1: DM-PIED (face-down!)
    // 2: DM-METAL-A ("MetalSeadramon")
    // 3: DM-METAL-B ("MetalSeadramon" — duplicate name)
    // 4: DM-PUPPET ("Puppetmon")
    // 5: EX10-061 (top)
    let apoc = r.place_stack(
        0,
        &[
            "PLAIN",
            "DM-PIED",
            "DM-METAL-A",
            "DM-METAL-B",
            "DM-PUPPET",
            CARD_ID,
        ],
    );
    r.game.players[0].battle_area[apoc.index as usize].card_sources[1].face_down = true;

    r.fire_on_play(0, apoc.index as usize);

    // Step 1: optional_zero -> PASS + the 3 face-up Dark Masters (no PLAIN, no face-down DM-PIED).
    let mask1 = build_action_mask(&r.game, 0);
    assert_eq!(mask1[PASS as usize], 1.0, "PASS must be legal at 0 picks");
    assert_eq!(
        material_ids(&r.game),
        vec!["DM-METAL-A", "DM-METAL-B", "DM-PUPPET"],
        "only face-up [Dark Masters] sources are offered (PLAIN and face-down DM-PIED excluded)"
    );

    // Pick DM-METAL-A -> DM-METAL-B excluded (duplicate name), AND PASS forbidden (require_max: must also pick Puppetmon).
    let pick_metal_a = material_action(&r.game, "DM-METAL-A", CardChoiceZone::BattleSource);
    r.game.decode_action(pick_metal_a, 0);
    let mask2 = build_action_mask(&r.game, 0);
    assert_eq!(
        mask2[PASS as usize], 0.0,
        "Official Q&A: once choosing to play, cannot stop at 1 when another distinct [Dark Masters] name is available"
    );
    assert_eq!(
        material_ids(&r.game),
        vec!["DM-PUPPET"],
        "duplicate MetalSeadramon must be excluded after picking DM-METAL-A; only DM-PUPPET remains"
    );

    // Pick DM-PUPPET -> commits [DM-METAL-A, DM-PUPPET] simultaneously!
    let pick_puppet = material_action(&r.game, "DM-PUPPET", CardChoiceZone::BattleSource);
    r.game.decode_action(pick_puppet, 0);
    let _ = r.auto_resolve();

    let played_metal =
        find_field_handle(&r, 0, "DM-METAL-A").expect("DM-METAL-A played free");
    let played_puppet =
        find_field_handle(&r, 0, "DM-PUPPET").expect("DM-PUPPET played free");
    assert_eq!(r.memory(), 10, "both Dark Masters played without paying costs");
    // Apocalymon still holds PLAIN, face-down DM-PIED, unpicked DM-METAL-B, plus top EX10-061 = 4 cards.
    assert_eq!(
        r.game.players[0].battle_area[apoc.index as usize]
            .card_sources
            .len(),
        4,
        "unpicked duplicate DM-METAL-B, face-down DM-PIED, and PLAIN stay under Apocalymon"
    );

    // Continuous <Rush> grant: all own [Dark Masters] Digimon have Rush; Apocalymon does NOT.
    assert!(
        r.game.has_keyword(played_metal, Keyword::Rush),
        "played MetalSeadramon must gain <Rush>"
    );
    assert!(
        r.game.has_keyword(played_puppet, Keyword::Rush),
        "played Puppetmon must gain <Rush>"
    );
    assert!(
        r.game.has_keyword(existing_dm, Keyword::Rush),
        "pre-existing [Dark Masters] Digimon must gain <Rush>"
    );
    assert!(
        !r.game.has_keyword(apoc, Keyword::Rush),
        "Apocalymon ([Unidentified]) must NOT gain <Rush>"
    );

    // Play another [Dark Masters] Digimon later in the same turn -> continuous grant covers it!
    let later_idx = r.play(0, 0).expect("hard-play DM-MACHINE later in turn");
    let later_dm = PermanentHandle {
        player: 0,
        index: later_idx as u8,
    };
    assert!(
        r.game.has_keyword(later_dm, Keyword::Rush),
        "continuous player-level <Rush> grant must apply to [Dark Masters] Digimon played later this turn"
    );

    // End turn -> BOTH Digimon played by EX10-061 are deleted; EX10-061, existing_dm, and later_dm survive!
    r.end_turn();
    let _ = r.auto_resolve();

    let surviving = field_top_ids(&r, 0);
    assert!(
        !surviving.contains(&"DM-METAL-A".to_string()),
        "DM-METAL-A played by EX10-061 must be deleted at turn end; surviving={surviving:?}"
    );
    assert!(
        !surviving.contains(&"DM-PUPPET".to_string()),
        "DM-PUPPET played by EX10-061 must be deleted at turn end; surviving={surviving:?}"
    );
    assert!(
        surviving.contains(&CARD_ID.to_string()),
        "Apocalymon itself must survive turn end"
    );
    assert!(
        surviving.contains(&"DM-PIED".to_string()),
        "pre-existing Dark Master must survive turn end"
    );
    assert!(
        surviving.contains(&"DM-MACHINE".to_string()),
        "separately played Dark Master must survive turn end"
    );

    // <Rush> expired at end of turn.
    let pied_after = find_field_handle(&r, 0, "DM-PIED").unwrap();
    let mach_after = find_field_handle(&r, 0, "DM-MACHINE").unwrap();
    assert!(
        !r.game.has_keyword(pied_after, Keyword::Rush),
        "<Rush> must expire after the turn ends"
    );
    assert!(
        !r.game.has_keyword(mach_after, Keyword::Rush),
        "<Rush> must expire after the turn ends"
    );
}

// ─── 4. [When Digivolving] decline still grants <Rush>, & digivolved played DM still deleted ──

#[test]
fn ex10_061_when_digivolving_decline_still_grants_rush() {
    let mut r = base_builder().hand(0, &[CARD_ID]).memory(10).start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let other_dm = r.place_on_field(0, "DM-METAL-A", Some(3));
    let base_dm = r.place_on_field(0, "DM-PUPPET", Some(1));
    assert!(
        !r.game.has_keyword(other_dm, Keyword::Rush),
        "other Dark Master starts without <Rush>"
    );

    assert!(r
        .game
        .digivolve_from_hand(0, 0, base_dm.index as usize, PlaySource::ByDigivolve));
    // [When Digivolving] offers DM-PUPPET + PASS. Decline with PASS.
    assert!(r.pending_selection().is_some());
    assert_eq!(build_action_mask(&r.game, 0)[PASS as usize], 1.0);
    r.game.decode_action(PASS, 0);
    let _ = r.auto_resolve();

    // Nothing extra was played, DM-PUPPET remains under Apocalymon, AND other_dm STILL gained <Rush>!
    assert_eq!(r.battle_area_size(0), 2);
    assert!(
        r.game.has_keyword(other_dm, Keyword::Rush),
        "'Then, all of your [Dark Masters] trait Digimon gain <Rush>' must run even when declining the play"
    );
}

#[test]
fn ex10_061_played_dark_master_that_digivolves_is_still_deleted_at_turn_end() {
    let mut r = base_builder()
        .hand(0, &[CARD_ID, "EVO-LV7"])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let base_dm = r.place_on_field(0, "DM-PUPPET", Some(1));

    // Digivolve DM-PUPPET -> EX10-061 for cost 5 (memory 10 -> 5).
    assert!(r
        .game
        .digivolve_from_hand(0, 0, base_dm.index as usize, PlaySource::ByDigivolve));

    // [When Digivolving] offers single available Dark Master (DM-PUPPET). Play it!
    let view = r
        .pending_selection_view()
        .expect("[When Digivolving] selection");
    let pick_puppet = *view
        .valid_action_ids
        .iter()
        .find(|&&a| a != PASS)
        .expect("DM-PUPPET selectable");
    r.game.decode_action(pick_puppet, 0);
    let _ = r.auto_resolve();

    let played_puppet =
        find_field_handle(&r, 0, "DM-PUPPET").expect("DM-PUPPET played free from digivolution cards");
    assert!(r.game.has_keyword(played_puppet, Keyword::Rush));

    // Digivolve the played DM-PUPPET into EVO-LV7 before turn end.
    let evo_idx = r.game.players[0]
        .hand
        .iter()
        .position(|c| c.card_id(&r.game.card_data) == "EVO-LV7")
        .expect("EVO-LV7 in hand");
    assert!(
        r.game
            .digivolve_from_hand(0, evo_idx, played_puppet.index as usize, PlaySource::ByDigivolve),
        "EVO-LV7 digivolves onto played green Lv.6 Puppetmon"
    );
    let _ = r.auto_resolve();
    assert!(find_field_handle(&r, 0, "EVO-LV7").is_some());

    // Official Q&A: "Yes, it's deleted upon the deletion timing."
    r.end_turn();
    let _ = r.auto_resolve();

    assert!(
        find_field_handle(&r, 0, "EVO-LV7").is_none(),
        "Digimon played by EX10-061 must still be deleted at turn end even after digivolving"
    );
    assert!(
        find_field_handle(&r, 0, CARD_ID).is_some(),
        "Apocalymon itself survives"
    );
}
