//! Event-driven Aegis replay driver against `digimon_engine::Game`.
//!
//! Drives a `digimon_engine::Game` initialized from reconstructed post-mulligan
//! zones through the top-level player actions and nested selection outcomes
//! recorded in an `.aegis-replay` file, verifying action legality, actor
//! identity, memory parity, and terminal winner parity.

use std::collections::{BTreeMap, HashMap, HashSet};

use digimon_engine::action::space as sp;
use digimon_engine::build_action_mask;
use digimon_engine::card_data::CardData;
use digimon_engine::card_source::CardHandle;
use digimon_engine::enums::{CardKind, EffectTiming, GamePhase, Keyword, PlayerId};
use digimon_engine::game::Game;
use digimon_engine::owned_card_choice::{CardChoiceOperation, CardChoiceZone};
use digimon_engine::rules::Rules;
use digimon_engine::selection::{is_dna_material_prompt, AttackState, SelectionKind};
use serde::Serialize;
use serde_json::Value;

use crate::format::{reconstruct_initial_zones, to_ordered_engine_deck, AegisRecording};

#[derive(Debug, Clone)]
pub struct AegisReplayConfig {
    pub max_steps: u32,
    pub verbose: bool,
    pub check_memory: bool,
}

impl Default for AegisReplayConfig {
    fn default() -> Self {
        Self {
            max_steps: 4000,
            verbose: false,
            check_memory: true,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AegisReplayOutcome {
    Pass {
        steps_consumed: u32,
        turns: u32,
        winner: Option<u8>,
    },
    Skipped {
        reason: String,
    },
    Fail(AegisReplayFail),
}

#[derive(Debug, Clone, Serialize)]
pub struct AegisReplayFail {
    pub kind: String,
    pub step: u32,
    pub frame: usize,
    pub turn: u32,
    pub actor: u8,
    pub phase: String,
    pub card: Option<String>,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AegisGameEntry {
    pub file: String,
    pub game_id: String,
    pub decks: Vec<String>,
    pub missing_yaml: Vec<String>,
    pub outcome: AegisReplayOutcome,
}

#[derive(Debug, Clone, Serialize)]
pub struct AegisReplayReport {
    pub total: u32,
    pub pass: u32,
    pub fail: u32,
    pub skipped: u32,
    pub by_kind: BTreeMap<String, u32>,
    pub by_card: BTreeMap<String, u32>,
    pub games: Vec<AegisGameEntry>,
}

/// A top-level player decision extracted from the Aegis event stream.
#[derive(Debug, Clone)]
#[allow(dead_code)]
struct TopAction {
    frame_idx: usize,
    end_frame_idx: usize,
    turn: u32,
    actor: u8,
    memory_before: i16,
    kind: TopActionKind,
    /// Snapshot of Aegis permanent IDs on each seat's battle area right BEFORE this action.
    aegis_board_before: [Vec<(String, String)>; 2],
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
enum TopActionKind {
    Hatch {
        card_id: String,
        perm_id: String,
    },
    MoveFromBreeding {
        card_id: String,
        perm_id: String,
    },
    BreedingPass,
    PlayHand {
        card_id: String,
        instance_id: String,
        perm_id: Option<String>,
        mechanic: Option<String>,
        /// For DNA digivolve, the 2 source permanent IDs consumed from battle area.
        dna_roots: Vec<(String, String)>,
        memory_delta: i16,
    },
    Link {
        card_id: String,
        from_hand: bool,
        source_perm_id: Option<String>,
        host_perm_id: Option<String>,
        memory_delta: i16,
    },
    Digivolve {
        card_id: String,
        target_perm_id: String,
        target_card_id_before: Option<String>,
        in_breeding: bool,
        mechanic: String,
        memory_delta: i16,
    },
    Attack {
        attacker_perm_id: String,
        attacker_card_id: String,
        target_player: bool,
        target_perm_id: Option<String>,
        target_card_id: Option<String>,
    },
    ActivateEffect {
        source_card_id: String,
        effect_key: String,
        description: String,
        /// Whether this activation came from a hand card (e.g. Link / [Main] hand) vs field vs trash.
        source_perm_id: Option<String>,
        from_hand: bool,
    },
    PassTurn,
    Surrender {
        loser: u8,
    },
}

/// Extract the (permanentId, topCard.cardId) pairs for both battle areas from an Aegis frame state.
fn extract_boards(state: &Value) -> [Vec<(String, String)>; 2] {
    let mut out = [Vec::new(), Vec::new()];
    if let Some(pls) = state.get("players").and_then(|v| v.as_array()) {
        for s in 0..2 {
            if let Some(ba) = pls
                .get(s)
                .and_then(|p| p.get("battleArea"))
                .and_then(|v| v.as_array())
            {
                for perm in ba {
                    let pid = perm
                        .get("permanentId")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let cid = perm
                        .get("topCard")
                        .and_then(|t| t.get("cardId"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    out[s].push((pid, cid));
                }
            }
        }
    }
    out
}

fn find_perm_card_in_state(state: &Value, seat: usize, perm_id: &str) -> Option<String> {
    let pl = state.get("players")?.as_array()?.get(seat)?;
    if let Some(br) = pl.get("breeding") {
        if br.get("permanentId").and_then(|v| v.as_str()) == Some(perm_id) {
            return br
                .get("topCard")
                .and_then(|t| t.get("cardId"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
        }
    }
    if let Some(ba) = pl.get("battleArea").and_then(|v| v.as_array()) {
        for perm in ba {
            if perm.get("permanentId").and_then(|v| v.as_str()) == Some(perm_id) {
                return perm
                    .get("topCard")
                    .and_then(|t| t.get("cardId"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
            }
        }
    }
    None
}

fn find_link_host_diff(prev_state: &Value, cur_state: &Value, seat: usize) -> Option<String> {
    let prev_ba = prev_state
        .get("players")
        .and_then(|v| v.as_array())
        .and_then(|a| a.get(seat))
        .and_then(|p| p.get("battleArea"))
        .and_then(|v| v.as_array())?;
    let cur_ba = cur_state
        .get("players")
        .and_then(|v| v.as_array())
        .and_then(|a| a.get(seat))
        .and_then(|p| p.get("battleArea"))
        .and_then(|v| v.as_array())?;
    for cp in cur_ba {
        let pid = cp.get("permanentId").and_then(|v| v.as_str())?;
        let cur_len = cp
            .get("linked")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        let prev_len = prev_ba
            .iter()
            .find(|pp| pp.get("permanentId").and_then(|v| v.as_str()) == Some(pid))
            .and_then(|pp| pp.get("linked"))
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        if cur_len > prev_len {
            return Some(pid.to_string());
        }
    }
    None
}

fn find_under_tamer_diff(prev_state: &Value, cur_state: &Value, seat: usize) -> Option<String> {
    let prev_ba = prev_state
        .get("players")
        .and_then(|v| v.as_array())
        .and_then(|a| a.get(seat))
        .and_then(|p| p.get("battleArea"))
        .and_then(|v| v.as_array())?;
    let cur_ba = cur_state
        .get("players")
        .and_then(|v| v.as_array())
        .and_then(|a| a.get(seat))
        .and_then(|p| p.get("battleArea"))
        .and_then(|v| v.as_array())?;
    for cp in cur_ba {
        let pid = cp.get("permanentId").and_then(|v| v.as_str())?;
        let cur_len = cp
            .get("stack")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        let prev_len = prev_ba
            .iter()
            .find(|pp| pp.get("permanentId").and_then(|v| v.as_str()) == Some(pid))
            .and_then(|pp| pp.get("stack"))
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        if cur_len > prev_len {
            return Some(pid.to_string());
        }
    }
    None
}

fn hand_contains_card(state: &Value, seat: usize, card_id: &str) -> bool {
    state
        .get("players")
        .and_then(|v| v.as_array())
        .and_then(|a| a.get(seat))
        .and_then(|p| p.get("hand"))
        .and_then(|v| v.as_array())
        .map(|h| {
            h.iter()
                .any(|c| c.get("cardId").and_then(|v| v.as_str()) == Some(card_id))
        })
        .unwrap_or(false)
}

/// Extract ordered top-level player actions from the materialized Aegis frames.
fn extract_top_actions(rec: &AegisRecording, start_frame: usize) -> Vec<TopAction> {
    let mut raw_actions: Vec<TopAction> = Vec::new();
    let mut open_effects: i32 = 0;
    let mut in_attack = false;
    let mut in_security_check = false;
    let mut breeding_acted_this_turn = false;
    let mut last_turn: u32 = 0;
    let mut last_phase = String::new();
    let mut resolved_main_keys: HashSet<String> = HashSet::new();

    for fi in start_frame..rec.frames.len() {
        let frame = &rec.frames[fi];
        let prev_state = if fi > 0 {
            &rec.frames[fi - 1].state
        } else {
            &frame.state
        };
        let prev_mem = prev_state
            .get("memory")
            .and_then(|v| v.as_i64())
            .unwrap_or(0) as i16;
        let cur_turn = frame
            .state
            .get("turnCount")
            .and_then(|v| v.as_u64())
            .unwrap_or(last_turn as u64) as u32;
        let cur_seat = frame
            .state
            .get("turnSeat")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u8;
        let cur_phase = frame
            .state
            .get("phase")
            .and_then(|v| v.as_str())
            .unwrap_or(&last_phase)
            .to_string();

        if cur_turn != last_turn {
            breeding_acted_this_turn = false;
            open_effects = 0;
            in_attack = false;
            in_security_check = false;
            last_turn = cur_turn;
        }

        let boards_before = extract_boards(prev_state);

        // Compute memory change on this frame if any.
        let mut frame_mem_delta: i16 = 0;
        for ev in &frame.events {
            if ev.get("kind").and_then(|v| v.as_str()) == Some("memoryChanged") {
                let from = ev.get("from").and_then(|v| v.as_i64()).unwrap_or(0) as i16;
                let to = ev.get("to").and_then(|v| v.as_i64()).unwrap_or(0) as i16;
                frame_mem_delta = from - to; // positive = cost paid
                break;
            }
        }

        for ev in &frame.events {
            let Some(kind) = ev.get("kind").and_then(|v| v.as_str()) else {
                continue;
            };
            match kind {
                "phaseChanged" => {
                    let ph = ev.get("phase").and_then(|v| v.as_str()).unwrap_or("");
                    if ph == "Main" && last_phase == "Breeding" && !breeding_acted_this_turn {
                        raw_actions.push(TopAction {
                            frame_idx: fi,
                            end_frame_idx: fi + 1,
                            turn: cur_turn,
                            actor: cur_seat,
                            memory_before: prev_mem,
                            kind: TopActionKind::BreedingPass,
                            aegis_board_before: boards_before.clone(),
                        });
                    }
                    last_phase = ph.to_string();
                }
                "hatched" => {
                    if cur_phase == "Breeding" && open_effects == 0 {
                        breeding_acted_this_turn = true;
                        let actor = ev.get("seat").and_then(|v| v.as_u64()).unwrap_or(cur_seat as u64) as u8;
                        let card_id = ev.get("cardId").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let perm_id = ev.get("permanentId").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        raw_actions.push(TopAction {
                            frame_idx: fi,
                            end_frame_idx: fi + 1,
                            turn: cur_turn,
                            actor,
                            memory_before: prev_mem,
                            kind: TopActionKind::Hatch { card_id, perm_id },
                            aegis_board_before: boards_before.clone(),
                        });
                    }
                }
                "movedFromBreeding" => {
                    if cur_phase == "Breeding" && open_effects == 0 {
                        breeding_acted_this_turn = true;
                        let actor = ev.get("seat").and_then(|v| v.as_u64()).unwrap_or(cur_seat as u64) as u8;
                        let card_id = ev.get("cardId").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let perm_id = ev.get("permanentId").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        raw_actions.push(TopAction {
                            frame_idx: fi,
                            end_frame_idx: fi + 1,
                            turn: cur_turn,
                            actor,
                            memory_before: prev_mem,
                            kind: TopActionKind::MoveFromBreeding { card_id, perm_id },
                            aegis_board_before: boards_before.clone(),
                        });
                    }
                }
                "cardPlayed" => {
                    let from_zone = ev.get("fromZone").and_then(|v| v.as_str()).unwrap_or("");
                    let mechanic = ev.get("mechanic").and_then(|v| v.as_str()).map(|s| s.to_string());
                    let actor = ev.get("seat").and_then(|v| v.as_u64()).unwrap_or(cur_seat as u64) as u8;
                    if open_effects == 0
                        && !in_attack
                        && !in_security_check
                        && cur_phase == "Main"
                        && (from_zone == "hand" || mechanic.as_deref() == Some("dna"))
                    {
                        let card_id = ev.get("cardId").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let instance_id = ev.get("instanceId").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let perm_id = ev.get("permanentId").and_then(|v| v.as_str()).map(|s| s.to_string());
                        // For DNA digivolve, find which 2 permanents vanished from prev_state -> frame.state.
                        let mut dna_roots = Vec::new();
                        if mechanic.as_deref() == Some("dna") {
                            let boards_after = extract_boards(&frame.state);
                            let after_ids: HashSet<&str> = boards_after[actor as usize]
                                .iter()
                                .map(|(p, _)| p.as_str())
                                .collect();
                            for (pid, cid) in &boards_before[actor as usize] {
                                if !after_ids.contains(pid.as_str()) {
                                    dna_roots.push((pid.clone(), cid.clone()));
                                }
                            }
                        }
                        raw_actions.push(TopAction {
                            frame_idx: fi,
                            end_frame_idx: fi + 1,
                            turn: cur_turn,
                            actor,
                            memory_before: prev_mem,
                            kind: TopActionKind::PlayHand {
                                card_id,
                                instance_id,
                                perm_id,
                                mechanic,
                                dna_roots,
                                memory_delta: frame_mem_delta,
                            },
                            aegis_board_before: boards_before.clone(),
                        });
                    }
                }
                "digivolved" => {
                    let mechanic = ev.get("mechanic").and_then(|v| v.as_str()).unwrap_or("normal").to_string();
                    let actor = ev.get("seat").and_then(|v| v.as_u64()).unwrap_or(cur_seat as u64) as u8;
                    let from_resolving_option = frame.events.iter().any(|other| {
                        other.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                            && other.get("from").and_then(|v| v.as_str()) == Some("resolvingOption")
                    });
                    if open_effects == 0
                        && !in_attack
                        && !in_security_check
                        && cur_phase == "Main"
                        && mechanic != "blast"
                        && !from_resolving_option
                    {
                        let card_id = ev.get("cardId").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let target_perm_id = ev.get("permanentId").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let in_breeding = ev.get("inBreeding").and_then(|v| v.as_bool()).unwrap_or(false);
                        let target_card_id_before =
                            find_perm_card_in_state(prev_state, actor as usize, &target_perm_id);
                        raw_actions.push(TopAction {
                            frame_idx: fi,
                            end_frame_idx: fi + 1,
                            turn: cur_turn,
                            actor,
                            memory_before: prev_mem,
                            kind: TopActionKind::Digivolve {
                                card_id,
                                target_perm_id,
                                target_card_id_before,
                                in_breeding,
                                mechanic,
                                memory_delta: frame_mem_delta,
                            },
                            aegis_board_before: boards_before.clone(),
                        });
                    }
                }
                "attackDeclared" => {
                    let redirected = ev.get("redirected").and_then(|v| v.as_bool()).unwrap_or(false);
                    if !redirected {
                        in_attack = true;
                        let actor = ev.get("seat").and_then(|v| v.as_u64()).unwrap_or(cur_seat as u64) as u8;
                        if open_effects == 0 && cur_phase == "Main" {
                            let attacker_perm_id = ev
                                .get("attackerPermanentId")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let attacker_card_id = ev
                                .get("attackerCardId")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let target_obj = ev.get("target");
                            let target_kind = target_obj
                                .and_then(|t| t.get("kind"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("player");
                            let target_player = target_kind == "player";
                            let target_perm_id = target_obj
                                .and_then(|t| t.get("permanentId"))
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string());
                            let target_card_id = ev
                                .get("targetCardId")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string());
                            raw_actions.push(TopAction {
                                frame_idx: fi,
                                end_frame_idx: fi + 1,
                                turn: cur_turn,
                                actor,
                                memory_before: prev_mem,
                                kind: TopActionKind::Attack {
                                    attacker_perm_id,
                                    attacker_card_id,
                                    target_player,
                                    target_perm_id,
                                    target_card_id,
                                },
                                aegis_board_before: boards_before.clone(),
                            });
                        }
                    }
                }
                "attackEnded" => {
                    in_attack = false;
                }
                "securityRevealed" => {
                    in_security_check = true;
                }
                "securityChecked" => {
                    in_security_check = false;
                }
                "effectActivated" => {
                    let actor = ev.get("seat").and_then(|v| v.as_u64()).unwrap_or(cur_seat as u64) as u8;
                    let effect_key = ev
                        .get("effectKey")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let receipt_only = ev.get("receiptOnly").and_then(|v| v.as_bool()).unwrap_or(false);
                    if receipt_only && resolved_main_keys.remove(&effect_key) {
                        continue;
                    }
                    if open_effects == 0 && !in_attack && !in_security_check && cur_phase == "Main" {
                        let source_card_id = ev
                            .get("sourceCardId")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let description = ev
                            .get("description")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let source_perm_id = ev
                            .get("sourcePermanentId")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string());
                        let from_hand = source_perm_id.is_none()
                            && hand_contains_card(prev_state, actor as usize, &source_card_id);
                        raw_actions.push(TopAction {
                            frame_idx: fi,
                            end_frame_idx: fi + 1,
                            turn: cur_turn,
                            actor,
                            memory_before: prev_mem,
                            kind: TopActionKind::ActivateEffect {
                                source_card_id,
                                effect_key,
                                description,
                                source_perm_id,
                                from_hand,
                            },
                            aegis_board_before: boards_before.clone(),
                        });
                    }
                }
                "effectTriggered" => {
                    let timing = ev.get("timing").and_then(|v| v.as_str()).unwrap_or("");
                    let actor = ev.get("seat").and_then(|v| v.as_u64()).unwrap_or(cur_seat as u64) as u8;
                    if open_effects == 0
                        && !in_attack
                        && !in_security_check
                        && cur_phase == "Main"
                        && (timing == "Main" || timing == "Delay")
                    {
                        let source_card_id = ev
                            .get("sourceCardId")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let effect_key = ev
                            .get("effectKey")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let description = ev
                            .get("description")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let source_perm_id = ev
                            .get("sourcePermanentId")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string());
                        let from_hand = source_perm_id.is_none()
                            && hand_contains_card(prev_state, actor as usize, &source_card_id);
                        resolved_main_keys.insert(effect_key.clone());
                        raw_actions.push(TopAction {
                            frame_idx: fi,
                            end_frame_idx: fi + 1,
                            turn: cur_turn,
                            actor,
                            memory_before: prev_mem,
                            kind: TopActionKind::ActivateEffect {
                                source_card_id,
                                effect_key,
                                description,
                                source_perm_id,
                                from_hand,
                            },
                            aegis_board_before: boards_before.clone(),
                        });
                    }
                    open_effects += 1;
                }
                "effectResolved" | "effectHadNoEffect" => {
                    open_effects = (open_effects - 1).max(0);
                }
                "memoryChanged" => {
                    if ev.get("reason").and_then(|v| v.as_str()) == Some("passTurn") {
                        let pass_mem_before = ev
                            .get("from")
                            .and_then(|v| v.as_i64())
                            .map(|m| m as i16)
                            .unwrap_or(prev_mem);
                        raw_actions.push(TopAction {
                            frame_idx: fi,
                            end_frame_idx: fi + 1,
                            turn: cur_turn,
                            actor: cur_seat,
                            memory_before: pass_mem_before,
                            kind: TopActionKind::PassTurn,
                            aegis_board_before: boards_before.clone(),
                        });
                    }
                }
                "turnEnded" => {
                    // Explicit passes already emitted `PassTurn` at `memoryChanged { reason: "passTurn" }`,
                    // keeping End-of-Turn triggers inside the PassTurn (or triggering Play/Digivolve) window.
                    open_effects = 0;
                    in_attack = false;
                    in_security_check = false;
                }
                "cardsMoved" => {
                    let from = ev.get("from").and_then(|v| v.as_str()).unwrap_or("");
                    let to = ev.get("to").and_then(|v| v.as_str()).unwrap_or("");
                    if to == "linkedCards"
                        && matches!(from, "hand" | "battleArea")
                        && open_effects == 0
                        && !in_attack
                        && !in_security_check
                        && cur_phase == "Main"
                    {
                        let actor = ev
                            .get("fromSeat")
                            .or_else(|| ev.get("seat"))
                            .and_then(|v| v.as_u64())
                            .unwrap_or(cur_seat as u64) as u8;
                        let card_id = ev
                            .get("cardIds")
                            .and_then(|v| v.as_array())
                            .and_then(|a| a.first())
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let from_hand = from == "hand";
                        let source_perm_id = if !from_hand {
                            let boards_after = extract_boards(&frame.state);
                            let after_ids: HashSet<&str> = boards_after[actor as usize]
                                .iter()
                                .map(|(p, _)| p.as_str())
                                .collect();
                            boards_before[actor as usize]
                                .iter()
                                .find(|(pid, _)| !after_ids.contains(pid.as_str()))
                                .map(|(pid, _)| pid.clone())
                        } else {
                            None
                        };
                        let host_perm_id = find_link_host_diff(prev_state, &frame.state, actor as usize);
                        // Aegis emits `<Link>` across up to 3 frames:
                        //   fi-2: `memoryChanged { reason: "payCost" }`
                        //   fi-1: `cardsMoved { from: "linkedCards", to: "trash" }` (if replacing existing link)
                        //   fi:   `cardsMoved { from: "hand"|"battleArea", to: "linkedCards" }`
                        // Recover the pre-payment memory and actual paid delta when `memoryChanged`
                        // appeared 1..=3 frames earlier without an intervening action boundary.
                        let mut link_mem_before = prev_mem;
                        let mut link_mem_delta = frame_mem_delta;
                        if link_mem_delta == 0 && fi > 0 {
                            let lo = fi.saturating_sub(3);
                            for fj in (lo..fi).rev() {
                                let mut hit_boundary = false;
                                let mut found_pay: Option<(i16, i16)> = None;
                                for ev2 in &rec.frames[fj].events {
                                    let k2 = ev2.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                                    if matches!(
                                        k2,
                                        "attackEnded"
                                            | "effectResolved"
                                            | "phaseChanged"
                                            | "cardPlayed"
                                            | "digivolved"
                                            | "hatched"
                                            | "movedFromBreeding"
                                            | "turnEnded"
                                    ) {
                                        hit_boundary = true;
                                        break;
                                    }
                                    if k2 == "memoryChanged"
                                        && matches!(
                                            ev2.get("reason").and_then(|v| v.as_str()),
                                            Some("payCost" | "link")
                                        )
                                    {
                                        let from_m = ev2.get("from").and_then(|v| v.as_i64()).unwrap_or(0) as i16;
                                        let to_m = ev2.get("to").and_then(|v| v.as_i64()).unwrap_or(0) as i16;
                                        found_pay = Some((from_m, from_m - to_m));
                                    }
                                }
                                if hit_boundary {
                                    break;
                                }
                                if let Some((fm, dm)) = found_pay {
                                    link_mem_before = fm;
                                    link_mem_delta = dm;
                                    break;
                                }
                            }
                        }
                        raw_actions.push(TopAction {
                            frame_idx: fi,
                            end_frame_idx: fi + 1,
                            turn: cur_turn,
                            actor,
                            memory_before: link_mem_before,
                            kind: TopActionKind::Link {
                                card_id,
                                from_hand,
                                source_perm_id,
                                host_perm_id,
                                memory_delta: link_mem_delta,
                            },
                            aegis_board_before: boards_before.clone(),
                        });
                    }
                }
                "gameOver" => {
                    let reason = ev.get("reason").and_then(|v| v.as_str()).unwrap_or("");
                    let winner = ev
                        .get("result")
                        .and_then(|r| r.get("winnerSeat"))
                        .and_then(|v| v.as_u64())
                        .map(|w| w as u8);
                    if matches!(reason, "surrender" | "concede" | "forfeit" | "timeout" | "disconnect") {
                        if let Some(w) = winner {
                            let loser = 1 - w;
                            raw_actions.push(TopAction {
                                frame_idx: fi,
                                end_frame_idx: rec.frames.len(),
                                turn: cur_turn,
                                actor: loser,
                                memory_before: prev_mem,
                                kind: TopActionKind::Surrender { loser },
                                aegis_board_before: boards_before.clone(),
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // Set each action's `end_frame_idx` to the next top-level action's `frame_idx` (or end of frames).
    for i in 0..raw_actions.len() {
        raw_actions[i].end_frame_idx = if i + 1 < raw_actions.len() {
            raw_actions[i + 1].frame_idx
        } else {
            rec.frames.len()
        };
    }
    raw_actions
}

/// Live state for resolving an Aegis recording through `digimon_engine::Game`.
struct Driver<'a> {
    rec: &'a AegisRecording,
    game: Game,
    actions: Vec<TopAction>,
    action_idx: usize,
    /// Events consumed inside the active resolution window `[win_start, win_end)`, keyed by `(frame_idx, ev_idx)`.
    consumed_events: HashSet<(usize, usize)>,
    /// `effectTriggered` events already matched by `TriggerOrder` (kept separate from `consumed_events`
    /// so `Replacement` and optional single-choice `EffectChoice` can still inspect the same event).
    consumed_trigger_order_events: HashSet<(usize, usize)>,
    /// Chronological per-player frame cursor inside `[win_start, win_end)` so stale single-trigger
    /// `effectTriggered` events from earlier resolved frames cannot match a later `TriggerOrder`.
    trigger_order_cursor: [usize; 2],
    /// Aegis `timing` of the most recent `effectTriggered` matched by `TriggerOrder` per player
    /// inside `[win_start, win_end)` (prevents jumping past same-wave triggers like `3fdb043d`
    /// `OnStartMainPhase` without blocking later `resolutionOrderChosen` waves like `52f9ed6e`).
    last_trigger_order_timing: [Option<String>; 2],
    /// Per-item consumption inside multi-card events (e.g. `cardsMoved` with 2+ cardIds), keyed by `(frame_idx, ev_idx, item_idx)`.
    consumed_sub_items: HashSet<(usize, usize, usize)>,
    /// Per-event use count for `cardsMoved { fromHost }` host-selection prompts (kept separate from
    /// `consumed_events` so the follow-up `Source` / `SourceMulti` prompt can still read `cardIds`,
    /// while supporting multi-card `fromHost` events like 2-card Tamer trash costs).
    from_host_uses: HashMap<(usize, usize), usize>,
    /// Link frames for which a link-cost-reduction replacement was already accepted (prevents double-spending OPT reductions).
    consumed_link_cost_frames: HashSet<usize>,
    /// Digivolve frames whose memory delta was already used by a digivolve-cost `EffectChoice`.
    consumed_digi_cost_frames: HashSet<usize>,
    /// Current active resolution window (from the last applied top-level action).
    win_start: usize,
    win_end: usize,
    /// Live mapping from Aegis `permanentId` -> engine top card `card_index` (unique per physical card).
    perm_to_engine_card: HashMap<String, u16>,
    /// All observed engine `card_index`es ever in an Aegis `permanentId`'s stack so bindings survive
    /// both `<De-Digivolve>` (strips top) AND "trash bottom digivolution card" (strips bottom).
    perm_to_engine_stack: HashMap<String, HashSet<u16>>,
    /// Global Aegis `instanceId` -> `cardId` map (handles face-down `cardsMoved` rows lacking `cardIds`).
    inst_to_card: HashMap<String, String>,
    /// Queued DNA root permanent IDs for the active DNA digivolve's 2 material prompts.
    pending_dna_roots: Vec<(String, String)>,
    /// Memory cost expected for the active digivolve (used to pick among multiple cost routes).
    pending_digivolve_cost: Option<i16>,
    /// Mechanic (`"normal"` vs `"alternate"`) for the active top-level digivolve.
    pending_digivolve_mechanic: Option<String>,
    /// Card ID of the active top-level digivolve (prevents stale `pending_digivolve_cost` from leaking into mid-window effect digivolves).
    pending_digivolve_card_id: Option<String>,
    /// Card ID most recently picked for an effect-driven digivolve (used by `5a` cost matching).
    last_digivolve_card_id: Option<String>,
    /// Host permanent ID (+ cardId hint at frame `fi`) from the most recently consumed
    /// `placedUnder` card-choice event, so a follow-up host-selection `OwnField` prompt (e.g.
    /// `EX11-058` "to receive the bottom digivolution card" or `BT22-021` newly-played `perm-19`)
    /// can locate the exact host even after `SelectHand` consumed the event.
    pending_placed_under_host: Option<(u8, String, Option<String>)>,
    /// Intent of the active `CountCappedMultiSelect` / `SourceMulti` prompt so empty-prompt
    /// continuation picks (`picked > 0 && prompt.is_empty()`, e.g. `94ba0963` BT18-019) preserve
    /// their original intent instead of degrading to `CardChoiceIntent::Any`.
    last_multi_select_intent: Option<CardChoiceIntent>,
    /// `effectTriggered` frame indices already scanned for `"otherwise"` opponent-choice field
    /// prompts (e.g. `ec3a3c8e` EX10-052 firing twice in one window).
    consumed_otherwise_spans: HashSet<usize>,
    /// `effectTriggered` frame indices already scanned for optional effect-driven digivolve
    /// target prompts (e.g. `b4e06e8b` `BT26-091` declining its optional digivolve).
    consumed_digivolve_spans: HashSet<usize>,
    /// `effectTriggered` frame indices already scanned for optional delete target prompts
    /// (e.g. `94ba0963` `P-220` declining `"You may delete 1 Digimon"` after combat deletion).
    consumed_delete_spans: HashSet<usize>,
    /// `effectTriggered` frame indices already scanned for optional pure-suspend prompts
    /// (e.g. `87352cd5` two `EX11-065` Tamers firing in the same window).
    consumed_suspend_spans: HashSet<usize>,
    /// `effectTriggered` frame indices already scanned for DP-modifier target prompts
    /// (e.g. `85606972` `EX12-045` `-4000 DP` and `EX12-057` `-6000 DP` in one window).
    consumed_dp_spans: HashSet<usize>,
    /// `(card_id, actual_memory_paid)` for the active play-from-hand action (used for static cost-reduction gates).
    pending_play_cost: Option<(String, i16)>,
    /// Target host permanentId for the active top-level `<Link>` action.
    pending_link_host: Option<String>,
    /// Actual memory paid on the active top-level `<Link>` action (`Some(0)` triggers link cost-reduction replacements).
    pending_link_cost: Option<i16>,
    steps: u32,
    verbose: bool,
    check_memory: bool,
}

impl<'a> Driver<'a> {
    fn decision_player(&self) -> PlayerId {
        if let Some(p) = self.game.mulligan_current_player() {
            return p;
        }
        if let Some(sel) = self.game.pending_selection.as_ref() {
            return sel.selecting_player;
        }
        self.game.turn_player()
    }

    fn card_id_by_handle(&self, handle: CardHandle) -> Option<String> {
        if let Some(cd) = self.game.card_data_for_handle(handle) {
            return Some(cd.card_id.clone());
        }
        let idx = handle.0;
        for pl in &self.game.players {
            if let Some(cs) = pl.digitama_deck.iter().find(|c| c.card_index == idx) {
                return Some(cs.card_id(&self.game.card_data).to_string());
            }
        }
        None
    }

    fn consume_event(&mut self, fi: usize, ei: usize) {
        self.consumed_events.insert((fi, ei));
        if fi >= self.win_start && fi < self.win_end {
            if self
                .rec
                .frames
                .get(fi)
                .and_then(|f| f.events.get(ei))
                .and_then(|ev| ev.get("kind"))
                .and_then(|v| v.as_str())
                == Some("effectTriggered")
            {
                self.consumed_trigger_order_events.insert((fi, ei));
            }
        }
    }

    fn perm_matches_engine_perm(&self, pid: &str, ep: &digimon_engine::permanent::Permanent) -> bool {
        if let Some(&eng_ci) = self.perm_to_engine_card.get(pid) {
            if ep.card_sources.iter().any(|cs| cs.card_index == eng_ci) {
                return true;
            }
        }
        if let Some(stack) = self.perm_to_engine_stack.get(pid) {
            if ep.card_sources.iter().any(|cs| stack.contains(&cs.card_index)) {
                return true;
            }
        }
        false
    }

    fn record_perm_binding(&mut self, pid: &str, ep: &digimon_engine::permanent::Permanent) {
        let top_ci = ep.top_card().card_index;
        self.perm_to_engine_card.insert(pid.to_string(), top_ci);
        // Replace with ONLY the permanent's CURRENT live stack card_indices so trashed cards
        // re-played later as a different permanent (e.g. `5aa9846d` `BT23-076` `perm-27` -> `perm-31`)
        // can never be hijacked by an older permanentId!
        let cur_stack: HashSet<u16> = ep.card_sources.iter().map(|cs| cs.card_index).collect();
        self.perm_to_engine_stack.insert(pid.to_string(), cur_stack);
    }

    /// Bind any newly entered mid-chain engine permanents (e.g. from effect `cardPlayed` / tokens)
    /// against previously unseen Aegis `permanentId`s inside `[win_start, win_end)`.
    fn sync_new_perm_bindings_in_window(&mut self) {
        let win_end = self.win_end.min(self.rec.frames.len());
        let win_start = self.win_start.min(win_end);
        // Fast path: check whether any engine battle-area permanent is currently unbound.
        let mut bound_eng_by_seat: [HashSet<u16>; 2] = [HashSet::new(), HashSet::new()];
        for s in 0..2 {
            let p_eng = &self.game.players[s];
            for pid in self.perm_to_engine_card.keys() {
                if let Some(ep) = p_eng
                    .battle_area
                    .iter()
                    .find(|ep| self.perm_matches_engine_perm(pid, ep))
                {
                    bound_eng_by_seat[s].insert(ep.top_card().card_index);
                }
            }
        }
        let has_unbound = (0..2).any(|s| {
            self.game.players[s]
                .battle_area
                .iter()
                .any(|ep| !bound_eng_by_seat[s].contains(&ep.top_card().card_index))
        });
        if !has_unbound {
            return;
        }
        for fi in win_start..win_end {
            let Some(pls) = self.rec.frames[fi]
                .state
                .get("players")
                .and_then(|v| v.as_array())
            else {
                continue;
            };
            for s in 0..2 {
                let Some(a_ba) = pls
                    .get(s)
                    .and_then(|p| p.get("battleArea"))
                    .and_then(|v| v.as_array())
                else {
                    continue;
                };
                let mut to_bind: Vec<(String, usize)> = Vec::new();
                {
                    let p_eng = &self.game.players[s];
                    for ap in a_ba {
                        let Some(pid) = ap.get("permanentId").and_then(|v| v.as_str()) else {
                            continue;
                        };
                        let already_live = p_eng
                            .battle_area
                            .iter()
                            .any(|ep| self.perm_matches_engine_perm(pid, ep));
                        if already_live {
                            continue;
                        }
                        let cid = ap
                            .get("topCard")
                            .and_then(|t| t.get("cardId"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let is_aegis_token = cid.starts_with("TOKEN-")
                            || ap
                                .get("topCard")
                                .and_then(|t| t.get("isToken"))
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                        if let Some((slot_idx, ep)) =
                            p_eng.battle_area.iter().enumerate().find(|(_, ep)| {
                                !bound_eng_by_seat[s].contains(&ep.top_card().card_index)
                                    && (ep.top_card().card_id(&self.game.card_data) == cid
                                        || (is_aegis_token
                                            && ep.top_card().card_kind(&self.game.card_data)
                                                == CardKind::Token))
                            })
                        {
                            bound_eng_by_seat[s].insert(ep.top_card().card_index);
                            to_bind.push((pid.to_string(), slot_idx));
                        }
                    }
                }
                for (pid, slot_idx) in to_bind {
                    let ep = self.game.players[s].battle_area[slot_idx].clone();
                    self.record_perm_binding(&pid, &ep);
                }
            }
        }
    }

    fn sync_perm_bindings(&mut self, frame_idx: usize) {
        let Some(frame) = self.rec.frames.get(frame_idx) else {
            return;
        };
        let Some(pls) = frame.state.get("players").and_then(|v| v.as_array()) else {
            return;
        };
        let mut live_aegis_pids: HashSet<String> = HashSet::new();
        for s in 0..2 {
            // Breeding: bind and record all stack card_indices so both `<De-Digivolve>` and
            // trash-bottom-source preserve the permanent binding.
            let br_pid = pls
                .get(s)
                .and_then(|p| p.get("breeding"))
                .filter(|v| !v.is_null())
                .and_then(|a_br| a_br.get("permanentId"))
                .and_then(|v| v.as_str())
                .map(|x| x.to_string());
            if let Some(ref pid) = br_pid {
                live_aegis_pids.insert(pid.clone());
            }
            if let (Some(pid), Some(e_br)) = (br_pid, self.game.players[s].breeding_area.clone()) {
                self.record_perm_binding(&pid, &e_br);
            }
            // Battle area: bind unmatched Aegis permanents to unmatched engine permanents with same top card_id.
            let Some(a_ba) = pls
                .get(s)
                .and_then(|p| p.get("battleArea"))
                .and_then(|v| v.as_array())
            else {
                continue;
            };
            for ap in a_ba {
                if let Some(pid) = ap.get("permanentId").and_then(|v| v.as_str()) {
                    live_aegis_pids.insert(pid.to_string());
                }
            }
            // Track bound engine permanents by their CURRENT `top_card().card_index` (not stale
            // pre-digivolve `eng_ci`) so a digivolved permanent is never double-bound to a second
            // Aegis `permanentId` with the same top card (e.g. `560c3d40` two `BT26-103`s).
            let mut bound_eng_top: HashSet<u16> = HashSet::new();
            let mut bound_pids: HashSet<String> = HashSet::new();
            let mut refresh: Vec<(String, usize)> = Vec::new();
            // First keep valid existing bindings and refresh their stack card_indices.
            {
                let p_eng = &self.game.players[s];
                for ap in a_ba {
                    let Some(pid) = ap.get("permanentId").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    if let Some((slot_idx, ep)) = p_eng
                        .battle_area
                        .iter()
                        .enumerate()
                        .find(|(_, ep)| self.perm_matches_engine_perm(pid, ep))
                    {
                        bound_eng_top.insert(ep.top_card().card_index);
                        bound_pids.insert(pid.to_string());
                        refresh.push((pid.to_string(), slot_idx));
                    }
                }
            }
            for (pid, slot_idx) in refresh {
                let ep = self.game.players[s].battle_area[slot_idx].clone();
                self.record_perm_binding(&pid, &ep);
            }
            // Bind any new (or invalidated) Aegis permanent by matching card_id among
            // unbound engine permanents.
            let mut newly_bound: Vec<(String, usize)> = Vec::new();
            {
                let p_eng = &self.game.players[s];
                for ap in a_ba {
                    let Some(pid) = ap.get("permanentId").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    if bound_pids.contains(pid) {
                        continue;
                    }
                    let cid = ap
                        .get("topCard")
                        .and_then(|t| t.get("cardId"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let is_aegis_token = cid.starts_with("TOKEN-")
                        || ap
                            .get("topCard")
                            .and_then(|t| t.get("isToken"))
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                    if let Some((slot_idx, ep)) =
                        p_eng.battle_area.iter().enumerate().find(|(_, ep)| {
                            !bound_eng_top.contains(&ep.top_card().card_index)
                                && (ep.top_card().card_id(&self.game.card_data) == cid
                                    || (is_aegis_token
                                        && ep.top_card().card_kind(&self.game.card_data)
                                            == CardKind::Token))
                        })
                    {
                        bound_eng_top.insert(ep.top_card().card_index);
                        bound_pids.insert(pid.to_string());
                        newly_bound.push((pid.to_string(), slot_idx));
                    }
                }
            }
            for (pid, slot_idx) in newly_bound {
                let ep = self.game.players[s].battle_area[slot_idx].clone();
                self.record_perm_binding(&pid, &ep);
            }
        }
        // Prune dead Aegis permanentIds that have left breeding/battleArea so re-playing their
        // physical cards from trash can never collide with a stale binding.
        self.perm_to_engine_card
            .retain(|pid, _| live_aegis_pids.contains(pid));
        self.perm_to_engine_stack
            .retain(|pid, _| live_aegis_pids.contains(pid));
    }

    fn find_engine_battle_slot(&self, seat: u8, perm_id: &str, card_id_hint: Option<&str>) -> Option<usize> {
        let ba = &self.game.players[seat as usize].battle_area;
        if let Some(pos) = ba
            .iter()
            .position(|ep| self.perm_matches_engine_perm(perm_id, ep))
        {
            return Some(pos);
        }
        if let Some(cid) = card_id_hint {
            let is_token_hint = cid.starts_with("TOKEN-");
            let cid_matches = |ep: &digimon_engine::Permanent| {
                ep.top_card().card_id(&self.game.card_data) == cid
                    || (is_token_hint
                        && ep.top_card().card_kind(&self.game.card_data) == CardKind::Token)
            };
            // Prefer an unbound permanent over one already bound to a different `perm_id`
            // (e.g. `cdb3f980` `perm-9` vs newly-played `perm-26` `TOKEN-Kotenken`).
            if let Some(pos) = ba.iter().position(|ep| {
                cid_matches(ep)
                    && !self.perm_to_engine_card.iter().any(|(k, &ci)| {
                        k != perm_id && ep.card_sources.iter().any(|cs| cs.card_index == ci)
                    })
            }) {
                return Some(pos);
            }
            if let Some(pos) = ba.iter().position(cid_matches) {
                return Some(pos);
            }
        }
        None
    }

    fn find_hand_slot(&self, seat: u8, card_id: &str) -> Option<usize> {
        self.game.players[seat as usize]
            .hand
            .iter()
            .position(|cs| cs.card_id(&self.game.card_data) == card_id)
    }

    /// Resolve a parked `PendingSelection` using the events in `[self.win_start, self.win_end)`.
    fn resolve_pending_selection(&mut self) -> Result<u16, AegisReplayFail> {
        let sel = self
            .game
            .pending_selection
            .as_ref()
            .expect("called with pending_selection");
        let kind = sel.kind;
        let actor = sel.selecting_player;
        let is_optional = sel.is_optional;
        let valid_ids = sel.valid_action_ids.clone();
        let prompt = sel.prompt.clone();
        let source_card_handle = sel.source_card;
        let source_permanent = sel.source_permanent;
        let source_card_id = self
            .card_id_by_handle(source_card_handle)
            .unwrap_or_else(|| "?".to_string());
        let previous_phase = sel.previous_phase;
        let effect_choices = sel.effect_choices.clone();
        let card_choice_view = sel
            .card_choice
            .as_ref()
            .map(|cc| cc.view(&self.game, actor));
        let zone_owner = sel.zone_owner;

        let step_now = self.steps;
        let frame_now = self.win_start;
        let turn_now = self.game.turn_count as u32;
        let phase_now = format!("{:?}", self.game.current_phase);
        let fail_card = source_card_id.clone();
        let fail = move |detail: String| AegisReplayFail {
            kind: "selection_resolution".to_string(),
            step: step_now,
            frame: frame_now,
            turn: turn_now,
            actor,
            phase: phase_now.clone(),
            card: Some(fail_card.clone()),
            detail,
        };

        let win_end = self.win_end.min(self.rec.frames.len());
        let win_start = self.win_start.min(win_end);
        // Consume immediately-preceding `SelectHand`/`SelectTrash` `placedUnder` host hint so it
        // can ONLY be used by the immediately following host-selection prompt (never leaking into
        // unrelated later `"trash from under"` prompts like `b4e06e8b` / `d7bcd1f2`).
        let prev_placed_under_host = self.pending_placed_under_host.take();

        // 1. TriggerOrder: match next chronological `effectTriggered` FIRST (since Aegis's
        // `resolutionOrderChosen.entries` lists candidates in original queue order, NOT the
        // player's chosen order — e.g. `cdb3f980` f=40 lists `[EX12-062, EX9-067]` while f=41
        // executes `EX9-067` first!), falling back to `resolutionOrderChosen` only if needed.
        if kind == SelectionKind::TriggerOrder {
            if let Some(ref choices) = effect_choices {
                let mut scan_start = self.trigger_order_cursor[actor as usize]
                    .max(win_start)
                    .min(win_end);
                // Helper: ignore Option `[Main]` execution `effectTriggered` events (e.g.
                // `BT25-057/ir-25-0` in `7b06304f` f=106); they are not queued triggered effects.
                let is_option_main_exec = |ev: &Value| -> bool {
                    let ek = ev.get("effectKey").and_then(|v| v.as_str()).unwrap_or("");
                    let desc = ev
                        .get("description")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim_start();
                    ek.ends_with("/ir-25-0") || desc.starts_with("[Main]")
                };
                // If Aegis emitted a `resolutionOrderChosen` for this actor whose entries overlap
                // at least 2 of our current `TriggerOrder` choices, advance `scan_start` to that
                // frame so earlier auto-resolved single-trigger `effectTriggered` events cannot
                // steal a match.
                let legal_choice_cids: Vec<String> = choices
                    .iter()
                    .filter(|c| valid_ids.contains(&c.action_id))
                    .filter_map(|c| c.source_card.and_then(|h| self.card_id_by_handle(h)))
                    .collect();
                let pre_battle_trigger_order = self.is_pre_battle_attack_selection();
                let is_combat_boundary = |ev: &Value| -> bool {
                    matches!(
                        ev.get("kind").and_then(|v| v.as_str()),
                        Some("battleCompared" | "securityRevealed" | "attackEnded")
                    )
                };
                if legal_choice_cids.len() >= 2 {
                    for fi in scan_start..win_end {
                        if pre_battle_trigger_order
                            && self.rec.frames[fi].events.iter().any(is_combat_boundary)
                        {
                            break;
                        }
                        // Never jump `scan_start` past an unconsumed `effectTriggered` for one of
                        // our legal choices that belongs to an earlier trigger wave (e.g. `7b06304f`
                        // f=110 `BT25-090` before f=115 `resolutionOrderChosen [BT25-057]`).
                        let has_earlier_legal_trigger = self.rec.frames[fi].events.iter().enumerate().any(|(ei, ev)| {
                            !self.consumed_trigger_order_events.contains(&(fi, ei))
                                && ev.get("kind").and_then(|v| v.as_str()) == Some("effectTriggered")
                                && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                                && !is_option_main_exec(ev)
                                && ev
                                    .get("sourceCardId")
                                    .and_then(|v| v.as_str())
                                    .is_some_and(|cid| legal_choice_cids.iter().any(|c| c == cid))
                        });
                        if has_earlier_legal_trigger {
                            // Check if this frame itself (or `fi - 1`) had a `resolutionOrderChosen`
                            // for this actor; if so, stop scanning so we match this wave first.
                            // (Do NOT break unconditionally, or an earlier already-resolved single-
                            // trigger `[On Play]` like `8589c5dd` f=42 `EX11-067` or `39efa814`
                            // f=216 `BT26-059` prevents jumping to the `resolutionOrderChosen` wave!)
                            let prev_had_roc = fi > scan_start
                                && self.rec.frames[fi - 1].events.iter().any(|ev| {
                                    ev.get("kind").and_then(|v| v.as_str())
                                        == Some("resolutionOrderChosen")
                                        && ev.get("seat").and_then(|v| v.as_u64())
                                            == Some(actor as u64)
                                });
                            // Continue staying on the active multi-trigger wave (e.g. `3fdb043d`
                            // `OnStartMainPhase` at f=247, f=249 before f=258 `whenAddSecurity` roc)
                            // without blocking jumps to later `resolutionOrderChosen` waves caused
                            // by single-trigger roots (`OnPlay`/`WhenDigivolving`/`OnUseAttack`,
                            // e.g. `52f9ed6e` f=110 before f=114, `5850b49a` f=87/98 before f=101).
                            let same_wave_timing = self.last_trigger_order_timing[actor as usize]
                                .as_deref()
                                .is_some_and(|last_t| {
                                    !last_t.is_empty()
                                        && !matches!(
                                            last_t,
                                            "OnPlay" | "WhenDigivolving" | "OnUseAttack"
                                        )
                                        && self.rec.frames[fi].events.iter().enumerate().any(
                                            |(ei, ev)| {
                                                !self
                                                    .consumed_trigger_order_events
                                                    .contains(&(fi, ei))
                                                    && ev.get("kind").and_then(|v| v.as_str())
                                                        == Some("effectTriggered")
                                                    && ev.get("seat").and_then(|v| v.as_u64())
                                                        == Some(actor as u64)
                                                    && ev.get("timing").and_then(|v| v.as_str()).is_some_and(|cur_t| {
                                                        cur_t == last_t
                                                            || (matches!(last_t, "onDeletionOf" | "OnDestroyedAnyone")
                                                                && matches!(cur_t, "onDeletionOf" | "OnDestroyedAnyone"))
                                                    })
                                                    && ev
                                                        .get("sourceCardId")
                                                        .and_then(|v| v.as_str())
                                                        .is_some_and(|cid| {
                                                            legal_choice_cids
                                                                .iter()
                                                                .any(|c| c == cid)
                                                        })
                                            },
                                        )
                                });
                            if prev_had_roc || same_wave_timing {
                                break;
                            }
                        }
                        let has_matching_roc = self.rec.frames[fi].events.iter().any(|ev| {
                            if ev.get("kind").and_then(|v| v.as_str())
                                != Some("resolutionOrderChosen")
                                || ev.get("seat").and_then(|v| v.as_u64()) != Some(actor as u64)
                            {
                                return false;
                            }
                            let Some(entries) = ev.get("entries").and_then(|v| v.as_array()) else {
                                return false;
                            };
                            let mut rem = legal_choice_cids.clone();
                            let mut matched = 0usize;
                            for entry in entries {
                                let ecid = entry
                                    .get("sourceCardId")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                if let Some(pos) = rem.iter().position(|c| c == ecid) {
                                    rem.remove(pos);
                                    matched += 1;
                                }
                            }
                            matched >= 2
                        });
                        if has_matching_roc {
                            scan_start = fi;
                            break;
                        }
                    }
                }
                'trig_scan: for fi in scan_start..win_end {
                    for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                        if pre_battle_trigger_order && is_combat_boundary(ev) {
                            break 'trig_scan;
                        }
                        if self.consumed_trigger_order_events.contains(&(fi, ei)) {
                            continue;
                        }
                        if ev.get("kind").and_then(|v| v.as_str()) == Some("effectTriggered")
                            && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                            && !is_option_main_exec(ev)
                        {
                            let ecid = ev
                                .get("sourceCardId")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let ev_timing = ev.get("timing").and_then(|v| v.as_str()).unwrap_or("");
                            let timing_compatible = |src_card: Option<digimon_engine::card_source::CardHandle>| -> bool {
                                let Some(sh) = src_card else {
                                    return true;
                                };
                                match ev_timing {
                                    "WhenDigivolving" => self.game.effect_queue.iter().any(|qe| {
                                        qe.controller == actor
                                            && qe.source_card == sh
                                            && qe.timing
                                                == digimon_engine::enums::EffectTiming::WhenDigivolving
                                    }),
                                    "OnPlay" => self.game.effect_queue.iter().any(|qe| {
                                        qe.controller == actor
                                            && qe.source_card == sh
                                            && qe.timing
                                                == digimon_engine::enums::EffectTiming::OnPlay
                                    }),
                                    _ => true,
                                }
                            };
                            // For delayed end-of-turn deletions (`timing == "endOfTurn"`, e.g.
                            // `ba59efff` f=188 `EX12-061` delayed-delete created by `EX11-022`),
                            // Aegis logs `sourceCardId` as the deleted Digimon while the Rust
                            // engine tracks the scheduled deletion under the creator card
                            // (`turnEndDeletion.sourceCardId` in `fi + 1`, e.g. `EX11-022`).
                            let delayed_del_creator_cid: Option<&str> = if ev_timing == "endOfTurn"
                                && fi + 1 < win_end
                            {
                                self.rec.frames[fi + 1].events.iter().find_map(|ne| {
                                    ne.get("turnEndDeletion")
                                        .and_then(|td| td.get("sourceCardId"))
                                        .and_then(|v| v.as_str())
                                })
                            } else {
                                None
                            };
                            let matching_choices: Vec<_> = choices
                                .iter()
                                .filter(|c| {
                                    let ccid = c.source_card.and_then(|h| self.card_id_by_handle(h));
                                    valid_ids.contains(&c.action_id)
                                        && (ccid.as_deref() == Some(ecid)
                                            || (delayed_del_creator_cid.is_some()
                                                && ccid.as_deref() == delayed_del_creator_cid))
                                        && timing_compatible(c.source_card)
                                })
                                .collect();
                            if !matching_choices.is_empty() {
                                let chosen = if matching_choices.len() == 1 {
                                    matching_choices[0]
                                } else {
                                    self.pick_best_trigger_order_choice(
                                        &matching_choices,
                                        actor,
                                        ev,
                                    )
                                };
                                self.consumed_trigger_order_events.insert((fi, ei));
                                self.trigger_order_cursor[actor as usize] =
                                    self.trigger_order_cursor[actor as usize].max(fi);
                                self.last_trigger_order_timing[actor as usize] = ev
                                    .get("timing")
                                    .and_then(|v| v.as_str())
                                    .map(|s| s.to_string());
                                return Ok(chosen.action_id);
                            }
                        }
                    }
                }
                // Fallback: `resolutionOrderChosen` for this actor (ONLY for mandatory waves —
                // Aegis logs all optional triggers in `resolutionOrderChosen` even when the player
                // declined them, e.g. `3fdb043d` f=258 where only 1 of 3 `BT23-083` activated!).
                if !is_optional {
                'roc_fallback: for fi in scan_start..win_end {
                    for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                        if pre_battle_trigger_order && is_combat_boundary(ev) {
                            break 'roc_fallback;
                        }
                        if self.consumed_events.contains(&(fi, ei)) {
                            continue;
                        }
                        if ev.get("kind").and_then(|v| v.as_str()) == Some("resolutionOrderChosen")
                            && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                        {
                            if let Some(entries) = ev.get("entries").and_then(|v| v.as_array()) {
                                for entry in entries {
                                    let ecid = entry
                                        .get("sourceCardId")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("");
                                    let matching_choices: Vec<_> = choices
                                        .iter()
                                        .filter(|c| {
                                            valid_ids.contains(&c.action_id)
                                                && c.source_card
                                                    .and_then(|h| self.card_id_by_handle(h))
                                                    .as_deref()
                                                    == Some(ecid)
                                        })
                                        .collect();
                                    if !matching_choices.is_empty() {
                                        let chosen = if matching_choices.len() == 1 {
                                            matching_choices[0]
                                        } else {
                                            self.pick_best_trigger_order_choice(
                                                &matching_choices,
                                                actor,
                                                entry,
                                            )
                                        };
                                        self.consume_event(fi, ei);
                                        return Ok(chosen.action_id);
                                    }
                                }
                            }
                        }
                    }
                }
                }
                // Cost-reduction TriggerOrder gates (e.g. `7b06304f` f=205..206 `BT25-057`
                // `"Choose which Option-use cost reduction effect to activate"` — created as
                // `SelectionKind::TriggerOrder` in `options.rs`): Aegis does not emit
                // `effectTriggered` for these cost reductions; match pre-play `digivolutionCards`
                // source-trash payments or `pending_play_cost` (`actual_paid < printed_cost`).
                if prompt.to_ascii_lowercase().contains("cost reduction") {
                    let legal_cr: Vec<_> = choices
                        .iter()
                        .filter(|c| valid_ids.contains(&c.action_id))
                        .collect();
                    if !legal_cr.is_empty() {
                        let lookback_start = win_start.saturating_sub(2);
                        for fi in lookback_start..win_end {
                            for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                                if self.consumed_events.contains(&(fi, ei)) {
                                    continue;
                                }
                                if ev.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                                    && ev.get("from").and_then(|v| v.as_str())
                                        == Some("digivolutionCards")
                                    && ev
                                        .get("fromSeat")
                                        .or_else(|| ev.get("seat"))
                                        .and_then(|v| v.as_u64())
                                        == Some(actor as u64)
                                {
                                    let trashed_src = ev
                                        .get("trashedSources")
                                        .and_then(|t| t.get("sourceCardId"))
                                        .and_then(|v| v.as_str());
                                    let host_cid = ev
                                        .get("fromHost")
                                        .and_then(|h| h.get("hostCardId"))
                                        .and_then(|v| v.as_str());
                                    let ev_cids = self.extract_cards_moved_cids(fi, ev, actor);
                                    if let Some(ch) = legal_cr.iter().find(|c| {
                                        let ccid =
                                            c.source_card.and_then(|h| self.card_id_by_handle(h));
                                        let target_cid = ccid.as_deref().unwrap_or("");
                                        !target_cid.is_empty()
                                            && (trashed_src == Some(target_cid)
                                                || host_cid == Some(target_cid)
                                                || (fi < win_start
                                                    && ev_cids.iter().any(|x| x == target_cid)))
                                    }) {
                                        return Ok(ch.action_id);
                                    }
                                }
                            }
                        }
                        if let Some((ref played_cid, paid)) = self.pending_play_cost {
                            if let Some(cd) =
                                self.game.card_data.iter().find(|c| c.card_id == *played_cid)
                            {
                                if paid < cd.play_cost as i16 {
                                    return Ok(legal_cr[0].action_id);
                                }
                            }
                        }
                        if is_optional {
                            return Ok(sp::PASS);
                        }
                    }
                }
                // Fallback for `OnDiscardDeck` / trash-play triggers that Aegis executes directly
                // via `cardPlayed(fromZone="trash")` without emitting `effectTriggered` (e.g.
                // `af8d542e` f=225..227 where milling 2x `EX2-044` directly plays `BT6-068` &
                // `BT2-068` from trash). Record in `consumed_trigger_order_events` (leaving
                // `consumed_events` open for the follow-up `SelectTrash`).
                if is_optional {
                    let trash_play_choice = choices.iter().find(|c| {
                        if !valid_ids.contains(&c.action_id) {
                            return false;
                        }
                        let in_trash = c.source_card.is_some_and(|h| {
                            self.game.players[actor as usize]
                                .trash
                                .iter()
                                .any(|cs| cs.handle() == h)
                        });
                        let lo = c.label.to_ascii_lowercase();
                        in_trash || (lo.contains("trash") && lo.contains("play"))
                    });
                    if let Some(ch) = trash_play_choice {
                        for fi in (win_start + 1)..win_end {
                            for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                                if self.consumed_trigger_order_events.contains(&(fi, ei))
                                    || self.consumed_events.contains(&(fi, ei))
                                {
                                    continue;
                                }
                                if ev.get("kind").and_then(|v| v.as_str()) == Some("cardPlayed")
                                    && ev.get("seat").and_then(|v| v.as_u64())
                                        == Some(actor as u64)
                                    && ev.get("fromZone").and_then(|v| v.as_str()) == Some("trash")
                                {
                                    self.consumed_trigger_order_events.insert((fi, ei));
                                    return Ok(ch.action_id);
                                }
                            }
                        }
                    }
                    return Ok(sp::PASS);
                }
                // Fallback: if mandatory triggers exist and Aegis fired them in same order, pick first valid.
                if let Some(&first_id) = valid_ids.first() {
                    return Ok(first_id);
                }
            }
        }

        // 2. Replacement / optional outer gate (action 59 vs PASS 62).
        if kind == SelectionKind::Replacement {
            let prompt_lo = prompt.to_ascii_lowercase();
            let is_evade_prompt = prompt_lo.contains("<evade>");
            let is_barrier_prompt = prompt_lo.contains("<barrier>");
            let is_leave_replacement = prompt_lo.starts_with("may accept replacement:");
            let is_eot_phase = previous_phase == GamePhase::EndOfTurnAction;
            // For generic "You may activate X's triggered effect" gates, probe accepting once so we
            // can reject an earlier trigger from a DIFFERENT effect on the same card (e.g. BT22-077's
            // already-resolved WhenDigivolving must not match its declined End-of-Turn unsuspend).
            let probed_followup_prompt: Option<String> = if prompt_lo.starts_with("you may activate ")
                && valid_ids.contains(&sp::REPLACEMENT_ACCEPT)
            {
                let mut probe = self.game.clone();
                probe.decode_action(sp::REPLACEMENT_ACCEPT, actor);
                probe
                    .pending_selection
                    .as_ref()
                    .filter(|p| p.source_card == source_card_handle)
                    .map(|p| p.prompt.to_ascii_lowercase())
            } else {
                None
            };
            let mut accepted = false;
            for fi in win_start..win_end {
                for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                    if self.consumed_events.contains(&(fi, ei)) {
                        continue;
                    }
                    let ek = ev.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                    match ek {
                        "evadeResolved" if is_evade_prompt || !is_barrier_prompt => {
                            if ev.get("accepted").and_then(|v| v.as_bool()) == Some(true) {
                                self.consumed_events.insert((fi, ei));
                                accepted = true;
                                break;
                            }
                        }
                        "cardsMoved"
                            if is_evade_prompt
                                && ev.get("from").and_then(|v| v.as_str()) == Some("unsuspended")
                                && ev.get("to").and_then(|v| v.as_str()) == Some("suspended") =>
                        {
                            // Aegis sometimes logs `<Evade>` purely as `cardsMoved(unsuspended ->
                            // suspended, instanceIds: [perm_id])` without an `evadeResolved` event
                            // (e.g. `38843591` f=322 `perm-20 EX12-035` evading `BT7-107`).
                            let matches_evade_perm = ev
                                .get("instanceIds")
                                .and_then(|v| v.as_array())
                                .is_some_and(|arr| {
                                    arr.iter().filter_map(|x| x.as_str()).any(|pid| {
                                        let not_deleted = !self.rec.frames[fi].events.iter().any(|e2| {
                                            e2.get("deletedPermanents")
                                                .and_then(|v| v.as_array())
                                                .is_some_and(|da| {
                                                    da.iter().any(|item| {
                                                        item.get("permanentId")
                                                            .and_then(|v| v.as_str())
                                                            == Some(pid)
                                                    })
                                                })
                                        });
                                        if !not_deleted {
                                            return false;
                                        }
                                        if let Some(src_ph) = source_permanent {
                                            if src_ph.player == actor {
                                                if let (Some(src_ep), Some(&ci)) = (
                                                    self.game.players[actor as usize]
                                                        .battle_area
                                                        .get(src_ph.index as usize),
                                                    self.perm_to_engine_card.get(pid),
                                                ) {
                                                    return src_ep
                                                        .card_sources
                                                        .iter()
                                                        .any(|cs| cs.card_index == ci);
                                                }
                                            }
                                        }
                                        find_perm_card_in_state(
                                            &self.rec.frames[fi].state,
                                            actor as usize,
                                            pid,
                                        )
                                        .as_deref()
                                            == Some(source_card_id.as_str())
                                    })
                                });
                            if matches_evade_perm {
                                self.consumed_events.insert((fi, ei));
                                accepted = true;
                                break;
                            }
                        }
                        "barrierResolved" if is_barrier_prompt => {
                            if ev.get("accepted").and_then(|v| v.as_bool()) == Some(false) {
                                continue;
                            }
                            let cid = ev.get("cardId").and_then(|v| v.as_str()).unwrap_or("");
                            let bpid = ev.get("permanentId").and_then(|v| v.as_str()).unwrap_or("");
                            let pid_ok = if !bpid.is_empty() {
                                if let Some(&ci) = self.perm_to_engine_card.get(bpid) {
                                    let live = self.game.players[actor as usize]
                                        .battle_area
                                        .iter()
                                        .any(|ep| ep.card_sources.iter().any(|cs| cs.card_index == ci));
                                    if live {
                                        self.game.players[actor as usize].battle_area.iter().any(|ep| {
                                            ep.card_sources.iter().any(|cs| cs.card_index == ci)
                                                && ep
                                                    .card_sources
                                                    .iter()
                                                    .any(|cs| cs.handle() == source_card_handle)
                                        })
                                    } else {
                                        true
                                    }
                                } else {
                                    true
                                }
                            } else {
                                true
                            };
                            if pid_ok && (cid.is_empty() || cid == source_card_id) {
                                self.consume_event(fi, ei);
                                accepted = true;
                                break;
                            }
                        }
                        "deletionPrevented" if !is_evade_prompt && !is_barrier_prompt => {
                            let seat_ok = ev
                                .get("seat")
                                .and_then(|v| v.as_u64())
                                .is_none_or(|s| s == actor as u64);
                            if !seat_ok {
                                continue;
                            }
                            let cid = ev.get("cardId").and_then(|v| v.as_str()).unwrap_or("");
                            let paid_cid = ev.get("paidCardId").and_then(|v| v.as_str()).unwrap_or("");
                            let paid_pid = ev.get("paidPermanentId").and_then(|v| v.as_str()).unwrap_or("");
                            let kw = ev
                                .get("keyword")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_ascii_lowercase();
                            let kw_ok = kw.is_empty()
                                || !prompt_lo.contains('<')
                                || prompt_lo.contains(&format!("<{}>", kw));
                            let card_ok = if !paid_cid.is_empty() && kw != "scapegoat" {
                                let src_perm_top_handle = source_permanent.and_then(|ph| {
                                    self.game
                                        .players
                                        .get(ph.player as usize)
                                        .and_then(|p| p.battle_area.get(ph.index as usize))
                                        .map(|ep| ep.top_card().handle())
                                });
                                let src_perm_top_cid = src_perm_top_handle
                                    .and_then(|h| self.card_id_by_handle(h));
                                let is_token_match = paid_cid.starts_with("TOKEN-")
                                    && (self
                                        .game
                                        .card_data_for_handle(source_card_handle)
                                        .is_some_and(|d| d.card_kind == CardKind::Token)
                                        || src_perm_top_handle.is_some_and(|h| {
                                            self.game
                                                .card_data_for_handle(h)
                                                .is_some_and(|d| d.card_kind == CardKind::Token)
                                        }));
                                let live_pid_bound = !paid_pid.is_empty()
                                    && self.perm_to_engine_card.get(paid_pid).is_some_and(|&ci| {
                                        self.game.players[actor as usize]
                                            .battle_area
                                            .iter()
                                            .any(|ep| {
                                                ep.card_sources.iter().any(|cs| cs.card_index == ci)
                                                    && (ep.top_card().card_id(&self.game.card_data)
                                                        == paid_cid
                                                        || (paid_cid.starts_with("TOKEN-")
                                                            && ep
                                                                .top_card()
                                                                .card_kind(&self.game.card_data)
                                                                == CardKind::Token))
                                            })
                                    });
                                if live_pid_bound {
                                    let ci = self.perm_to_engine_card[paid_pid];
                                    let matches_src_perm = source_permanent.is_some_and(|ph| {
                                        ph.player == actor
                                            && self.game.players[actor as usize]
                                                .battle_area
                                                .get(ph.index as usize)
                                                .is_some_and(|ep| {
                                                    ep.card_sources
                                                        .iter()
                                                        .any(|cs| cs.card_index == ci)
                                                })
                                    });
                                    matches_src_perm
                                        || self.game.players[actor as usize]
                                            .battle_area
                                            .iter()
                                            .any(|ep| {
                                                ep.card_sources
                                                    .iter()
                                                    .any(|cs| cs.card_index == ci)
                                                    && ep
                                                        .card_sources
                                                        .iter()
                                                        .any(|cs| cs.handle() == source_card_handle)
                                            })
                                } else {
                                    paid_cid == source_card_id
                                        || src_perm_top_cid.as_deref() == Some(paid_cid)
                                        || is_token_match
                                }
                            } else {
                                cid.is_empty() || cid == source_card_id
                            };
                            if kw_ok && card_ok {
                                self.consume_event(fi, ei);
                                // Consume sibling `deletionPrevented` entries on the same frame
                                // paid by the same permanent (multi-target batch `<Guard>`).
                                if !paid_pid.is_empty() {
                                    for (ei2, ev2) in self.rec.frames[fi].events.iter().enumerate() {
                                        if ei2 != ei
                                            && ev2.get("kind").and_then(|v| v.as_str())
                                                == Some("deletionPrevented")
                                            && ev2.get("paidPermanentId").and_then(|v| v.as_str())
                                                == Some(paid_pid)
                                        {
                                            self.consume_event(fi, ei2);
                                        }
                                    }
                                }
                                accepted = true;
                                break;
                            }
                        }
                        "effectTriggered" | "effectActivated"
                            if !is_evade_prompt && !is_barrier_prompt =>
                        {
                            let seat_ok = ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64);
                            let cid = ev.get("sourceCardId").and_then(|v| v.as_str()).unwrap_or("");
                            if !seat_ok || cid != source_card_id {
                                continue;
                            }
                            // Never let a later `"You may activate X's triggered effect"` gate
                            // steal an earlier synchronous `effectTriggered` that was ALREADY
                            // dispatched before `trigger_order_cursor[actor]` — either directly
                            // via `TriggerOrder` (`3fdb043d` f=247 `BT23-083`) or as an earlier
                            // single-trigger root before a later `resolutionOrderChosen` wave
                            // (`f2360239` f=224 `BT26-059 OnUseAttack` before f=229 roc + f=236).
                            if prompt_lo.starts_with("you may activate ")
                                && fi < self.trigger_order_cursor[actor as usize]
                                && (self.consumed_trigger_order_events.contains(&(fi, ei))
                                    || ((fi + 1)..=self.trigger_order_cursor[actor as usize]).any(
                                        |fj| {
                                            self.rec.frames[fj].events.iter().any(|e2| {
                                                e2.get("kind").and_then(|v| v.as_str())
                                                    == Some("resolutionOrderChosen")
                                                    && e2.get("seat").and_then(|v| v.as_u64())
                                                        == Some(actor as u64)
                                            })
                                        },
                                    ))
                            {
                                continue;
                            }
                            let timing = ev.get("timing").and_then(|v| v.as_str()).unwrap_or("");
                            // Never let an earlier `whenSuspended` interrupt (e.g. `87352cd5`
                            // f=162 `EX11-065 #1` suspending) steal a later wave's `whenSuspended`
                            // trigger (`f=176 EX10-069` after `f=165` roc + `f=173` second suspend).
                            if prompt_lo.starts_with("you may activate ")
                                && timing == "whenSuspended"
                                && self.trigger_order_cursor[actor as usize] > win_start
                                && fi > self.trigger_order_cursor[actor as usize]
                            {
                                let cursor = self.trigger_order_cursor[actor as usize];
                                if let Some(roc_fi) = ((cursor + 1)..fi).find(|&fj| {
                                    self.rec.frames[fj].events.iter().any(|e2| {
                                        e2.get("kind").and_then(|v| v.as_str())
                                            == Some("resolutionOrderChosen")
                                            && e2.get("seat").and_then(|v| v.as_u64())
                                                == Some(actor as u64)
                                    })
                                }) {
                                    let later_suspend = ((roc_fi + 1)..fi).any(|fj| {
                                        self.rec.frames[fj].events.iter().any(|e2| {
                                            e2.get("kind").and_then(|v| v.as_str())
                                                == Some("cardsMoved")
                                                && e2.get("from").and_then(|v| v.as_str())
                                                    == Some("unsuspended")
                                                && e2.get("to").and_then(|v| v.as_str())
                                                    == Some("suspended")
                                        })
                                    });
                                    if later_suspend {
                                        continue;
                                    }
                                }
                            }
                            let printed_timing = ev
                                .get("printedTiming")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let effect_key = ev.get("effectKey").and_then(|v| v.as_str()).unwrap_or("");
                            let before_removal = ev
                                .get("beforeRemoval")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            // A leave-battle-area replacement prompt (`May accept replacement: ...`)
                            // must only match replacement/beforeRemoval triggers, NOT normal
                            // AllTurns/OnPlay/WhenDigivolving effects on the same card.
                            if is_leave_replacement
                                && !prompt_lo.contains("link")
                                && !prompt_lo.contains("cost")
                                && !before_removal
                                && timing != "wouldLeavePlay"
                                && !effect_key.starts_with("replacement/")
                            {
                                continue;
                            }
                            // Aegis emits `effectTriggered (beforeRemoval: true)` immediately followed
                            // by `effectResolved (beforeRemoval: true)` on `fi + 1` with zero cost
                            // payment when a player declines an optional leave-replacement (e.g.
                            // `a12a517e` f=219..221 BT25-084). Skip those no-op declines.
                            if is_leave_replacement && before_removal {
                                let has_action_on = |idx: usize| -> bool {
                                    self.rec.frames.get(idx).is_some_and(|fr| {
                                        fr.events.iter().any(|e2| {
                                            matches!(
                                                e2.get("kind").and_then(|v| v.as_str()),
                                                Some(
                                                    "cardsMoved"
                                                        | "cardPlayed"
                                                        | "digivolved"
                                                        | "deletionPrevented"
                                                        | "memoryChanged"
                                                        | "effectTargetsSelected"
                                                )
                                            )
                                        })
                                    })
                                };
                                let resolved_next_noop = self
                                    .rec
                                    .frames
                                    .get(fi + 1)
                                    .is_some_and(|fr| {
                                        fr.events.iter().any(|e2| {
                                            e2.get("kind").and_then(|v| v.as_str())
                                                == Some("effectResolved")
                                                && e2.get("sourceCardId").and_then(|v| v.as_str())
                                                    == Some(cid)
                                        })
                                    })
                                    && !has_action_on(fi)
                                    && !has_action_on(fi + 1);
                                if resolved_next_noop {
                                    continue;
                                }
                            }
                            // End-of-turn optional gates must not reuse an earlier WhenDigivolving
                            // or OnPlay `effectTriggered` for the same card (e.g. BT22-077).
                            if is_eot_phase {
                                let is_eot_ev = matches!(
                                    timing,
                                    "OnEndTurn" | "endOfTurn" | "EndOfYourTurn" | "EndOfOpponentsTurn"
                                ) || printed_timing.contains("EndOf");
                                if !is_eot_ev {
                                    continue;
                                }
                            }
                            // An Option card's `[Main]` execution (`effectKey: ".../ir-25-0"`) is
                            // never a `"You may activate X's triggered effect"` gate for an
                            // ALREADY-ON-BOARD permanent (`source_permanent.is_some()`, e.g.
                            // `3c4a73fc` f=214 newly played `LM-031` `[Main]` must not accept an
                            // on-board `LM-031`'s Start-of-Turn `<Delay>`). Do NOT skip
                            // `".../main/0"` on Digimon (e.g. `BT27-035/main/0` in `97b5a8db`,
                            // where `[When Digivolving]` explicitly activates a `[Main]` effect).
                            if prompt_lo.starts_with("you may activate ")
                                && source_permanent.is_some()
                                && effect_key.ends_with("/ir-25-0")
                            {
                                continue;
                            }
                            if let Some(ref follow) = probed_followup_prompt {
                                let desc_lo = ev
                                    .get("description")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_ascii_lowercase();
                                if !desc_lo.is_empty() {
                                    let verb_mismatch = (follow.contains("unsuspend")
                                        && !desc_lo.contains("unsuspend"))
                                        || (follow.contains("digivolve")
                                            && !desc_lo.contains("digivolv"))
                                        || (follow.contains("delete")
                                            && !desc_lo.contains("delet"))
                                        || (follow.contains("security")
                                            && !desc_lo.contains("security"))
                                        || (follow.contains("link") && !desc_lo.contains("link"));
                                    if verb_mismatch {
                                        continue;
                                    }
                                }
                            }
                            self.consume_event(fi, ei);
                            accepted = true;
                            break;
                        }
                        _ => {}
                    }
                }
                if accepted {
                    break;
                }
            }
            if !accepted
                && prompt.to_ascii_lowercase().contains("link")
                && prompt.to_ascii_lowercase().contains("reduce")
            {
                if self.pending_link_cost == Some(0) {
                    // Consume both `pending_link_cost` AND `win_start` so only ONE cost-reduction
                    // replacement is accepted per top-level link (don't double-spend a second OPT!).
                    self.pending_link_cost = None;
                    self.consumed_link_cost_frames.insert(win_start);
                    accepted = true;
                } else if let Some(fi) = (win_start..win_end).find(|&fi| {
                    if self.consumed_link_cost_frames.contains(&fi) {
                        return false;
                    }
                    let has_link = self.rec.frames[fi].events.iter().any(|ev| {
                        ev.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                            && ev.get("to").and_then(|v| v.as_str()) == Some("linkedCards")
                    });
                    let has_pay = self.rec.frames[fi].events.iter().any(|ev| {
                        ev.get("kind").and_then(|v| v.as_str()) == Some("memoryChanged")
                    });
                    has_link && !has_pay
                }) {
                    self.consumed_link_cost_frames.insert(fi);
                    accepted = true;
                }
            }
            if !accepted && prompt_lo.starts_with("you may activate ") {
                let src_in_trash = self.game.players[actor as usize]
                    .trash
                    .iter()
                    .any(|cs| cs.handle() == source_card_handle);
                if src_in_trash {
                    for fi in (win_start + 1)..win_end {
                        for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                            if self.consumed_events.contains(&(fi, ei)) {
                                continue;
                            }
                            if ev.get("kind").and_then(|v| v.as_str()) == Some("cardPlayed")
                                && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                                && ev.get("fromZone").and_then(|v| v.as_str()) == Some("trash")
                            {
                                accepted = true;
                                break;
                            }
                        }
                        if accepted {
                            break;
                        }
                    }
                }
            }
            if accepted && valid_ids.contains(&sp::REPLACEMENT_ACCEPT) {
                return Ok(sp::REPLACEMENT_ACCEPT);
            }
            if is_optional {
                return Ok(sp::PASS);
            }
            if let Some(&first_id) = valid_ids.first() {
                return Ok(first_id);
            }
        }

        // 3. Combat interrupts: BlockTiming, AllianceTiming, CounterTiming.
        if self.game.current_phase == GamePhase::BlockTiming {
            for fi in win_start..win_end {
                for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                    if self.consumed_events.contains(&(fi, ei)) {
                        continue;
                    }
                    let ek = ev.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                    if ek == "blocked" {
                        let bpid = ev
                            .get("blockerPermanentId")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let cid_hint = find_perm_card_in_state(&self.rec.frames[fi].state, actor as usize, bpid);
                        if let Some(slot) = self.find_engine_battle_slot(actor, bpid, cid_hint.as_deref()) {
                            let aid = sp::encode_attack(0, slot as u16);
                            if valid_ids.contains(&aid) {
                                self.consumed_events.insert((fi, ei));
                                return Ok(aid);
                            }
                        }
                        // If a newly replayed card (e.g. `b4e06e8b` `perm-25` replayed from trash)
                        // wasn't bound yet and `find_engine_battle_slot` matched an older suspended
                        // copy with the same `card_id`, fall back to any legal blocker in `valid_ids`
                        // matching `cid_hint` and repair `perm_to_engine_card`.
                        if let Some(cid) = cid_hint.as_deref() {
                            if let Some(&aid) = valid_ids.iter().find(|&&aid| {
                                let (_, slot) = sp::decode_attack(aid);
                                self.game.players[actor as usize]
                                    .battle_area
                                    .get(slot as usize)
                                    .is_some_and(|ep| {
                                        ep.top_card().card_id(&self.game.card_data) == cid
                                    })
                            }) {
                                let (_, slot) = sp::decode_attack(aid);
                                let ci = self.game.players[actor as usize].battle_area
                                    [slot as usize]
                                    .top_card()
                                    .card_index;
                                self.perm_to_engine_card.insert(bpid.to_string(), ci);
                                self.consumed_events.insert((fi, ei));
                                return Ok(aid);
                            }
                        }
                    } else if ek == "blockDeclined" {
                        self.consumed_events.insert((fi, ei));
                        return Ok(sp::PASS);
                    }
                }
            }
            if is_optional {
                return Ok(sp::PASS);
            }
        }

        if self.game.current_phase == GamePhase::AllianceTiming {
            for fi in win_start..win_end {
                for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                    if self.consumed_events.contains(&(fi, ei)) {
                        continue;
                    }
                    if ev.get("kind").and_then(|v| v.as_str()) == Some("allianceResolved") {
                        // Find which own Digimon became suspended at `fi` or `fi + 1` (Aegis
                        // sometimes applies the ally suspension on the frame right after
                        // `allianceResolved`, e.g. `ba59efff` f305 -> f306).
                        if fi > 0 {
                            let prev_ba = self.rec.frames[fi - 1]
                                .state
                                .get("players")
                                .and_then(|v| v.as_array())
                                .and_then(|a| a.get(actor as usize))
                                .and_then(|p| p.get("battleArea"))
                                .and_then(|v| v.as_array());
                            for check_fi in [
                                fi,
                                (fi + 1).min(self.rec.frames.len() - 1),
                                (fi + 2).min(self.rec.frames.len() - 1),
                            ] {
                                let cur_ba = self.rec.frames[check_fi]
                                    .state
                                    .get("players")
                                    .and_then(|v| v.as_array())
                                    .and_then(|a| a.get(actor as usize))
                                    .and_then(|p| p.get("battleArea"))
                                    .and_then(|v| v.as_array());
                                if let (Some(pba), Some(cba)) = (prev_ba, cur_ba) {
                                    for cp in cba {
                                        let pid = cp.get("permanentId").and_then(|v| v.as_str()).unwrap_or("");
                                        let now_susp = cp.get("isSuspended").and_then(|v| v.as_bool()).unwrap_or(false);
                                        let was_susp = pba
                                            .iter()
                                            .find(|pp| pp.get("permanentId").and_then(|v| v.as_str()) == Some(pid))
                                            .and_then(|pp| pp.get("isSuspended"))
                                            .and_then(|v| v.as_bool())
                                            .unwrap_or(true);
                                        if now_susp && !was_susp {
                                            let cid = cp.get("topCard").and_then(|t| t.get("cardId")).and_then(|v| v.as_str());
                                            let mut slot_opt = self.find_engine_battle_slot(actor, pid, cid);
                                            // If `pid` is unbound (e.g. `cdb3f980` two `TOKEN-Kotenken`
                                            // `perm-9` and `perm-26` where neither had `cardPlayed`),
                                            // disambiguate by ordinal position among same-card/token
                                            // permanents in `cba` so we suspend the exact copy Aegis did!
                                            if !self.perm_to_engine_card.contains_key(pid) {
                                                if let Some(c) = cid {
                                                    let is_tok = c.starts_with("TOKEN-");
                                                    let nth = cba
                                                        .iter()
                                                        .take_while(|p2| {
                                                            p2.get("permanentId").and_then(|v| v.as_str()) != Some(pid)
                                                        })
                                                        .filter(|p2| {
                                                            let c2 = p2
                                                                .get("topCard")
                                                                .and_then(|t| t.get("cardId"))
                                                                .and_then(|v| v.as_str())
                                                                .unwrap_or("");
                                                            c2 == c || (is_tok && c2.starts_with("TOKEN-"))
                                                        })
                                                        .count();
                                                    let nth_slot = self.game.players[actor as usize]
                                                        .battle_area
                                                        .iter()
                                                        .enumerate()
                                                        .filter(|(_, ep)| {
                                                            ep.top_card().card_id(&self.game.card_data) == c
                                                                || (is_tok
                                                                    && ep.top_card().card_kind(&self.game.card_data)
                                                                        == CardKind::Token)
                                                        })
                                                        .nth(nth)
                                                        .map(|(idx, _)| idx);
                                                    if nth_slot.is_some() {
                                                        slot_opt = nth_slot;
                                                    }
                                                }
                                            }
                                            if let Some(slot) = slot_opt {
                                                let aid = sp::encode_attack(0, slot as u16);
                                                if valid_ids.contains(&aid) {
                                                    self.consumed_events.insert((fi, ei));
                                                    return Ok(aid);
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        self.consumed_events.insert((fi, ei));
                        if is_optional {
                            return Ok(sp::PASS);
                        }
                    }
                }
            }
            // Fallback when Aegis emits `effectTriggered(.../alliance/...)` and flips the ally's
            // `isSuspended` (`false -> true`) in the state snapshot WITHOUT emitting
            // `allianceResolved` or `cardsMoved(unsuspended->suspended)` (e.g. `86ad2c95` f=348).
            for fi in win_start.max(1)..win_end {
                for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                    if self.consumed_events.contains(&(fi, ei)) {
                        continue;
                    }
                    if ev.get("kind").and_then(|v| v.as_str()) == Some("effectTriggered")
                        && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                        && ev
                            .get("effectKey")
                            .and_then(|v| v.as_str())
                            .is_some_and(|k| k.contains("/alliance/"))
                    {
                        let atk_pid = ev
                            .get("sourcePermanentId")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let prev_ba = self.rec.frames[fi - 1]
                            .state
                            .get("players")
                            .and_then(|v| v.as_array())
                            .and_then(|a| a.get(actor as usize))
                            .and_then(|p| p.get("battleArea"))
                            .and_then(|v| v.as_array());
                        for check_fi in [fi, (fi + 1).min(win_end.saturating_sub(1))] {
                            let cur_ba = self.rec.frames[check_fi]
                                .state
                                .get("players")
                                .and_then(|v| v.as_array())
                                .and_then(|a| a.get(actor as usize))
                                .and_then(|p| p.get("battleArea"))
                                .and_then(|v| v.as_array());
                            if let (Some(pba), Some(cba)) = (prev_ba, cur_ba) {
                                for cp in cba {
                                    let pid = cp
                                        .get("permanentId")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("");
                                    if !atk_pid.is_empty() && pid == atk_pid {
                                        continue;
                                    }
                                    let now_susp = cp
                                        .get("isSuspended")
                                        .and_then(|v| v.as_bool())
                                        .unwrap_or(false);
                                    let was_susp = pba
                                        .iter()
                                        .find(|pp| {
                                            pp.get("permanentId").and_then(|v| v.as_str())
                                                == Some(pid)
                                        })
                                        .and_then(|pp| pp.get("isSuspended"))
                                        .and_then(|v| v.as_bool())
                                        .unwrap_or(true);
                                    if now_susp && !was_susp {
                                        let cid = cp
                                            .get("topCard")
                                            .and_then(|t| t.get("cardId"))
                                            .and_then(|v| v.as_str());
                                        if let Some(slot) =
                                            self.find_engine_battle_slot(actor, pid, cid)
                                        {
                                            let aid = sp::encode_attack(0, slot as u16);
                                            if valid_ids.contains(&aid) {
                                                self.consumed_events.insert((fi, ei));
                                                return Ok(aid);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if is_optional {
                return Ok(sp::PASS);
            }
        }

        if self.game.current_phase == GamePhase::CounterTiming {
            self.sync_new_perm_bindings_in_window();
            let mut counter_activated_frame: Option<(usize, usize)> = None;
            for fi in win_start..win_end {
                for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                    if self.consumed_events.contains(&(fi, ei)) {
                        continue;
                    }
                    let ek = ev.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                    if ek == "digivolved"
                        && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                    {
                        let cid = ev.get("cardId").and_then(|v| v.as_str()).unwrap_or("");
                        let tpid = ev.get("permanentId").and_then(|v| v.as_str()).unwrap_or("");
                        let cid_hint = find_perm_card_in_state(
                            &self.rec.frames[fi.saturating_sub(1)].state,
                            actor as usize,
                            tpid,
                        );
                        if let (Some(hslot), Some(fslot)) = (
                            self.find_hand_slot(actor, cid),
                            self.find_engine_battle_slot(actor, tpid, cid_hint.as_deref()),
                        ) {
                            let aid = sp::encode_digivolve(hslot as u16, fslot as u16);
                            if valid_ids.contains(&aid) {
                                self.consume_event(fi, ei);
                                return Ok(aid);
                            }
                        }
                    } else if ek == "cardPlayed"
                        && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                    {
                        let cid = ev.get("cardId").and_then(|v| v.as_str()).unwrap_or("");
                        if let Some(hslot) = self.find_hand_slot(actor, cid) {
                            let aid = if ev.get("mechanic").and_then(|v| v.as_str()) == Some("dna") {
                                sp::DNA_DIGIVOLVE_START + hslot as u16
                            } else {
                                sp::PLAY_HAND_START + hslot as u16
                            };
                            if valid_ids.contains(&aid) {
                                self.consume_event(fi, ei);
                                return Ok(aid);
                            }
                        }
                    } else if ek == "counterResolved"
                        && ev.get("activated").and_then(|v| v.as_bool()) == Some(true)
                        && counter_activated_frame.is_none()
                    {
                        counter_activated_frame = Some((fi, ei));
                    }
                }
            }
            if let Some((cfi, cei)) = counter_activated_frame {
                // Match field `[Counter]` ability (`CounterCandidate::FieldAbility` -> `encode_attack(0, slot)`).
                for fi in cfi..win_end {
                    for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                        if self.consumed_events.contains(&(fi, ei)) {
                            continue;
                        }
                        let ek = ev.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                        if matches!(ek, "effectActivated" | "effectTriggered")
                            && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                        {
                            let scid = ev
                                .get("sourceCardId")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let spid = ev
                                .get("sourcePermanentId")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            if !spid.is_empty() {
                                if let Some(fslot) =
                                    self.find_engine_battle_slot(actor, spid, Some(scid))
                                {
                                    let aid = sp::encode_attack(0, fslot as u16);
                                    if valid_ids.contains(&aid) {
                                        self.consume_event(cfi, cei);
                                        self.consume_event(fi, ei);
                                        return Ok(aid);
                                    }
                                }
                            }
                            if !scid.is_empty() {
                                if let Some(fslot) = self.game.players[actor as usize]
                                    .battle_area
                                    .iter()
                                    .enumerate()
                                    .find_map(|(slot, ep)| {
                                        let aid = sp::encode_attack(0, slot as u16);
                                        (valid_ids.contains(&aid)
                                            && ep.card_sources.iter().any(|cs| {
                                                cs.card_id(&self.game.card_data) == scid
                                            }))
                                        .then_some(slot)
                                    })
                                {
                                    let aid = sp::encode_attack(0, fslot as u16);
                                    self.consume_event(cfi, cei);
                                    self.consume_event(fi, ei);
                                    return Ok(aid);
                                }
                            }
                        }
                    }
                }
            }
            if is_optional {
                return Ok(sp::PASS);
            }
        }

        // 4. DNA material selection (raw own battle-area indices) & DigiXros material selection.
        if kind == SelectionKind::Material {
            if is_dna_material_prompt(&prompt) {
                if !self.pending_dna_roots.is_empty() {
                    for idx in 0..self.pending_dna_roots.len() {
                        let (pid, cid) = self.pending_dna_roots[idx].clone();
                        if let Some(slot) = self.find_engine_battle_slot(actor, &pid, Some(&cid)) {
                            let aid = slot as u16;
                            if valid_ids.contains(&aid) {
                                self.pending_dna_roots.remove(idx);
                                return Ok(aid);
                            }
                        }
                    }
                }
                if valid_ids.len() == 1 {
                    return Ok(valid_ids[0]);
                }
                return Err(fail(format!(
                    "DNA material prompt `{}`: pending_roots={:?} did not match valid={:?}",
                    prompt, self.pending_dna_roots, valid_ids
                )));
            }
            // DigiXros / assembly material selection: Aegis logs `cardsMoved { placedUnder: Some(...) }`
            // on the `cardPlayed` frame (`fi == win_start`) or immediately after!
            // Gate strictly on DigiXros/Assembly prompts so play-from-sources `SelectionKind::Material`
            // prompts (e.g. `1d399ed6` `BT22-028` / `BT19-024`) fall through to Section 9 and never
            // steal unrelated `placedUnder` events in the window.
            let prompt_lo_mat = prompt.to_ascii_lowercase();
            let is_xros_or_assembly_prompt = prompt_lo_mat.contains("digixros")
                || prompt_lo_mat.contains("assembly")
                || prompt_lo_mat.contains("place under");
            if is_xros_or_assembly_prompt {
            let mut xros_cids: Vec<(usize, usize, usize, String)> = Vec::new();
            for fi in win_start..win_end {
                for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                    if self.consumed_events.contains(&(fi, ei)) {
                        continue;
                    }
                    if ev.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                        && ev.get("placedUnder").is_some()
                    {
                        let mut cids: Vec<String> = ev
                            .get("cardIds")
                            .and_then(|v| v.as_array())
                            .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
                            .unwrap_or_default();
                        if cids.is_empty() {
                            if let Some(iids) = ev.get("instanceIds").and_then(|v| v.as_array()) {
                                for v in iids {
                                    if let Some(iid) = v.as_str() {
                                        if let Some(cid) = self.inst_to_card.get(iid) {
                                            cids.push(cid.clone());
                                        }
                                    }
                                }
                            }
                        }
                        for (ci, cid) in cids.into_iter().enumerate() {
                            if !self.consumed_sub_items.contains(&(fi, ei, ci)) {
                                xros_cids.push((fi, ei, ci, cid));
                            }
                        }
                    }
                }
            }
            if let Some(ref view) = card_choice_view {
                for (fi, ei, ci, cid) in &xros_cids {
                    if let Some(row) = view.rows.iter().find(|r| {
                        matches!(r.operation, CardChoiceOperation::CommitCard)
                            && valid_ids.contains(&r.action_id)
                            && r.card_id.as_deref() == Some(cid.as_str())
                    }) {
                        self.consumed_sub_items.insert((*fi, *ei, *ci));
                        return Ok(row.action_id);
                    }
                }
            }
            // Non-owned DigiXros fallback: hand (0..30), battle_area (100..), trash (1150..).
            for (fi, ei, ci, cid) in &xros_cids {
                for &aid in &valid_ids {
                    let matched = if aid < sp::PLAY_HAND_END {
                        self.game.players[actor as usize]
                            .hand
                            .get(aid as usize)
                            .is_some_and(|cs| cs.card_id(&self.game.card_data) == cid.as_str())
                    } else if (sp::TRASH_EFFECT_START..sp::TRASH_EFFECT_END).contains(&aid) {
                        self.game.players[actor as usize]
                            .trash
                            .get((aid - sp::TRASH_EFFECT_START) as usize)
                            .is_some_and(|cs| cs.card_id(&self.game.card_data) == cid.as_str())
                    } else if (sp::ATTACK_START..sp::ATTACK_END).contains(&aid) {
                        let (_, slot) = sp::decode_attack(aid);
                        self.game.players[actor as usize]
                            .battle_area
                            .get(slot as usize)
                            .is_some_and(|ep| ep.top_card().card_id(&self.game.card_data) == cid.as_str())
                    } else {
                        false
                    };
                    if matched {
                        self.consumed_sub_items.insert((*fi, *ei, *ci));
                        return Ok(aid);
                    }
                }
            }
            if is_optional {
                return Ok(sp::PASS);
            }
            }
        }

        // 5. EffectChoice: match `effectOptionChosen`, digivolve cost choice, or branch outcome.
        if kind == SelectionKind::EffectChoice {
            if let Some(ref choices) = effect_choices {
                // 5a. Digivolve cost choice ("Digivolve for cost N").
                let is_digivolve_cost_choice = prompt.to_ascii_lowercase().contains("digivolution cost")
                    || choices
                        .iter()
                        .filter(|c| valid_ids.contains(&c.action_id))
                        .all(|c| c.label.to_ascii_lowercase().starts_with("digivolve for cost "));
                if is_digivolve_cost_choice {
                    let parse_cost = |label: &str| -> Option<i16> {
                        let lo = label.to_ascii_lowercase();
                        let pos = lo.find("cost ")?;
                        lo[pos + 5..].split_whitespace().next()?.parse::<i16>().ok()
                    };
                    let last_digi_cid = self.last_digivolve_card_id.take();
                    let top_digi_matches = last_digi_cid.is_none()
                        && self.pending_digivolve_card_id.as_deref()
                            == Some(source_card_id.as_str());
                    let mut target_mechanic = if top_digi_matches {
                        self.pending_digivolve_mechanic.take()
                    } else {
                        None
                    };
                    let top_cost = if top_digi_matches {
                        self.pending_digivolve_card_id = None;
                        self.pending_digivolve_cost.take()
                    } else {
                        None
                    };
                    let target_cost = top_cost.or_else(|| {
                        // Mid-window effect digivolve: skip `fi == win_start` (the top-level action
                        // frame) so a mid-window effect digivolve never steals the top-level digivolve's cost.
                        let scan_lo = (win_start + 1).min(win_end);
                        for pass in 0..2 {
                            for fi in scan_lo..win_end {
                                if fi == 0 || self.consumed_digi_cost_frames.contains(&fi) {
                                    continue;
                                }
                                let digi_ev = self.rec.frames[fi].events.iter().find(|ev| {
                                    let ev_cid = ev.get("cardId").and_then(|v| v.as_str());
                                    ev.get("kind").and_then(|v| v.as_str()) == Some("digivolved")
                                        && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                                        && (pass == 1
                                            || if let Some(ref lcid) = last_digi_cid {
                                                ev_cid == Some(lcid.as_str())
                                            } else {
                                                ev_cid == Some(source_card_id.as_str())
                                            })
                                });
                                if let Some(ev) = digi_ev {
                                    self.consumed_digi_cost_frames.insert(fi);
                                    if target_mechanic.is_none() {
                                        target_mechanic = ev
                                            .get("mechanic")
                                            .and_then(|v| v.as_str())
                                            .map(|s| s.to_string());
                                    }
                                    let m0 = self.rec.frames[fi - 1]
                                        .state
                                        .get("memory")
                                        .and_then(|v| v.as_i64())
                                        .unwrap_or(0) as i16;
                                    let m1 = self.rec.frames[fi]
                                        .state
                                        .get("memory")
                                        .and_then(|v| v.as_i64())
                                        .unwrap_or(0) as i16;
                                    let turn_seat = self.rec.frames[fi]
                                        .state
                                        .get("turnSeat")
                                        .and_then(|v| v.as_u64())
                                        .unwrap_or(actor as u64) as u8;
                                    return Some(if actor == turn_seat { m0 - m1 } else { m1 - m0 });
                                }
                            }
                        }
                        None
                    });
                    if let Some(expected_cost) = target_cost {
                        // Probe each candidate route on a clone so active digivolution cost reductions
                        // (e.g. BT24-003 "-1", EX12-019, static reductions) are reflected in the
                        // actual memory delta paid!
                        let before_mem = self.game.memory;
                        let turn_p = self.game.turn_player();
                        let probe_matches: Vec<_> = choices
                            .iter()
                            .filter(|c| valid_ids.contains(&c.action_id))
                            .filter(|c| {
                                let mut probe = self.game.clone();
                                probe.decode_action(c.action_id, actor);
                                if probe.turn_player() == turn_p {
                                    let delta = if actor == turn_p {
                                        before_mem - probe.memory
                                    } else {
                                        probe.memory - before_mem
                                    };
                                    delta == expected_cost
                                } else {
                                    false
                                }
                            })
                            .collect();
                        if probe_matches.len() == 1 {
                            return Ok(probe_matches[0].action_id);
                        } else if probe_matches.len() > 1 {
                            // Burst Digivolve disambiguation: when 2+ Burst routes cost the same
                            // memory (returning different Tamers to hand, e.g. `86ad2c95` f=360
                            // `perm-22 AD1-021` vs `perm-6 ST24-13`), probe which candidate removes
                            // the exact Tamer recorded in Aegis's `returnedPermanents`.
                            let mut returned_tamer_targets: Vec<(String, Option<String>)> =
                                Vec::new();
                            for rfi in win_start.saturating_sub(2)..=win_start.min(self.rec.frames.len().saturating_sub(1)) {
                                for ev in &self.rec.frames[rfi].events {
                                    if ev.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                                        && ev.get("from").and_then(|v| v.as_str())
                                            == Some("battleArea")
                                        && ev.get("to").and_then(|v| v.as_str()) == Some("hand")
                                    {
                                        if let Some(arr) =
                                            ev.get("returnedPermanents").and_then(|v| v.as_array())
                                        {
                                            for item in arr {
                                                if item.get("seat").and_then(|v| v.as_u64())
                                                    == Some(actor as u64)
                                                {
                                                    if let Some(pid) = item
                                                        .get("permanentId")
                                                        .and_then(|v| v.as_str())
                                                    {
                                                        let cid = item
                                                            .get("cardId")
                                                            .and_then(|v| v.as_str())
                                                            .map(|s| s.to_string());
                                                        returned_tamer_targets
                                                            .push((pid.to_string(), cid));
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            if !returned_tamer_targets.is_empty() {
                                let before_top_cis: Vec<u16> = self.game.players[actor as usize]
                                    .battle_area
                                    .iter()
                                    .map(|ep| ep.top_card().card_index)
                                    .collect();
                                if let Some(ch) = probe_matches.iter().find(|c| {
                                    let mut probe = self.game.clone();
                                    probe.decode_action(c.action_id, actor);
                                    let after_top_cis: HashSet<u16> = probe.players[actor as usize]
                                        .battle_area
                                        .iter()
                                        .map(|ep| ep.top_card().card_index)
                                        .collect();
                                    let removed_cis: Vec<u16> = before_top_cis
                                        .iter()
                                        .copied()
                                        .filter(|ci| !after_top_cis.contains(ci))
                                        .collect();
                                    returned_tamer_targets.iter().any(|(rpid, rcid)| {
                                        if let Some(&eng_ci) = self.perm_to_engine_card.get(rpid) {
                                            if self.game.players[actor as usize]
                                                .battle_area
                                                .iter()
                                                .any(|ep| {
                                                    ep.card_sources
                                                        .iter()
                                                        .any(|cs| cs.card_index == eng_ci)
                                                        && removed_cis
                                                            .contains(&ep.top_card().card_index)
                                                })
                                            {
                                                return true;
                                            }
                                        }
                                        if let Some(ref cid) = rcid {
                                            return self.game.players[actor as usize]
                                                .battle_area
                                                .iter()
                                                .any(|ep| {
                                                    removed_cis
                                                        .contains(&ep.top_card().card_index)
                                                        && ep
                                                            .top_card()
                                                            .card_id(&self.game.card_data)
                                                            == cid.as_str()
                                                });
                                        }
                                        false
                                    })
                                }) {
                                    return Ok(ch.action_id);
                                }
                            }
                            if let Some(ref mech) = target_mechanic {
                                let wants_alt = mech == "alternate";
                                if let Some(ch) = probe_matches.iter().find(|c| {
                                    let lo = c.label.to_ascii_lowercase();
                                    let is_alt = lo.contains("alternate")
                                        || lo.contains("special")
                                        || lo.contains("alt");
                                    is_alt == wants_alt
                                }) {
                                    return Ok(ch.action_id);
                                }
                            }
                            return Ok(probe_matches[0].action_id);
                        }
                        if let Some(ch) = choices.iter().find(|c| {
                            valid_ids.contains(&c.action_id) && parse_cost(&c.label) == Some(expected_cost)
                        }) {
                            return Ok(ch.action_id);
                        }
                    }
                    // When a cost-reduction effect lowered actual paid memory below the unreduced route costs,
                    // pick the cheapest legal digivolution route whose unreduced cost is >= expected_cost
                    // (a cost reduction can only reduce a route's cost, never turn a 0-cost Burst route into cost 4!).
                    if let Some(expected_cost) = target_cost {
                        if let Some(ch) = choices
                            .iter()
                            .filter(|c| {
                                valid_ids.contains(&c.action_id)
                                    && parse_cost(&c.label).is_some_and(|cost| cost >= expected_cost)
                            })
                            .min_by_key(|c| parse_cost(&c.label).unwrap_or(i16::MAX))
                        {
                            return Ok(ch.action_id);
                        }
                    }
                    if let Some(ch) = choices
                        .iter()
                        .filter(|c| valid_ids.contains(&c.action_id))
                        .min_by_key(|c| parse_cost(&c.label).unwrap_or(i16::MAX))
                    {
                        return Ok(ch.action_id);
                    }
                } else if let Some(expected_cost) = self.pending_digivolve_cost {
                    let needle = format!("cost {}", expected_cost);
                    if let Some(ch) = choices.iter().find(|c| {
                        valid_ids.contains(&c.action_id)
                            && c.label.to_ascii_lowercase().contains(&needle)
                    }) {
                        self.pending_digivolve_cost = None;
                        return Ok(ch.action_id);
                    }
                }
                // 5a2. De-Digivolve count declaration ("Declare N (N payable)").
                if prompt.to_ascii_lowercase().contains("declare how many cards to trash") {
                    let mut strip_count = 0usize;
                    for fi in win_start..win_end {
                        for ev in &self.rec.frames[fi].events {
                            if ev.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                                && ev.get("strippedStackTops").is_some()
                            {
                                strip_count += 1;
                            }
                        }
                    }
                    let needle = format!("declare {}", strip_count.max(1));
                    if let Some(ch) = choices.iter().find(|c| {
                        valid_ids.contains(&c.action_id)
                            && c.label.to_ascii_lowercase().starts_with(&needle)
                    }) {
                        return Ok(ch.action_id);
                    }
                    if let Some(&last_id) = valid_ids.last() {
                        return Ok(last_id);
                    }
                }
                // 5b. Match `effectOptionChosen` clause text similarity.
                for fi in win_start..win_end {
                    for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                        if self.consumed_events.contains(&(fi, ei)) {
                            continue;
                        }
                        if ev.get("kind").and_then(|v| v.as_str()) == Some("effectOptionChosen")
                            && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                        {
                            let clause = ev
                                .get("clause")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_ascii_lowercase();
                            let best = choices
                                .iter()
                                .filter(|c| valid_ids.contains(&c.action_id))
                                .max_by_key(|c| token_overlap(&clause, &c.label.to_ascii_lowercase()));
                            if let Some(ch) = best {
                                if token_overlap(&clause, &ch.label.to_ascii_lowercase()) > 0 {
                                    self.consumed_events.insert((fi, ei));
                                    return Ok(ch.action_id);
                                }
                            }
                        }
                    }
                }
                // 5b2. Optional cost-reduction EffectChoice (single-choice "Use Cost reduction (-1)?"
                // OR multi-choice "Choose which Option-use cost reduction effect to activate", e.g.
                // `7b06304f` f=204..206 BT25-057 where source-trash payments log 1-2 frames BEFORE
                // the `cardPlayed` / `digivolved` frame itself!).
                let prompt_lo_5b2 = prompt.to_ascii_lowercase();
                let legal_5b2: Vec<_> = choices
                    .iter()
                    .filter(|c| valid_ids.contains(&c.action_id))
                    .collect();
                let is_cost_red_choice = prompt_lo_5b2.contains("cost reduction");
                if is_optional && (legal_5b2.len() == 1 || (is_cost_red_choice && !legal_5b2.is_empty())) {
                    let lookback_start = win_start.saturating_sub(2);
                    let mut matched_aid: Option<u16> = None;
                    for fi in lookback_start..win_end {
                        for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                            if self.consumed_events.contains(&(fi, ei)) {
                                continue;
                            }
                            let ek = ev.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                            if (ek == "effectTriggered" || ek == "effectActivated")
                                && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                            {
                                // Cost-reduction gates (`"Use Cost reduction to reduce play cost?"`,
                                // e.g. `94ba0963` f=305..308 `BT18-073` played free by `P-220`)
                                // must NEVER match the card's own `[On Play]` / `[When Digivolving]`
                                // / `[On Deletion]` / `[When Attacking]` `effectTriggered`!
                                let ev_timing =
                                    ev.get("timing").and_then(|v| v.as_str()).unwrap_or("");
                                if is_cost_red_choice
                                    && matches!(
                                        ev_timing,
                                        "OnPlay"
                                            | "WhenDigivolving"
                                            | "OnDestroyedAnyone"
                                            | "OnUseAttack"
                                    )
                                {
                                    continue;
                                }
                                let ecid = ev.get("sourceCardId").and_then(|v| v.as_str()).unwrap_or("");
                                if let Some(ch) = legal_5b2.iter().find(|c| {
                                    c.source_card
                                        .and_then(|h| self.card_id_by_handle(h))
                                        .as_deref()
                                        == Some(ecid)
                                        || (legal_5b2.len() == 1 && ecid == source_card_id.as_str())
                                }) {
                                    self.consumed_events.insert((fi, ei));
                                    matched_aid = Some(ch.action_id);
                                    break;
                                }
                            }
                            if ek == "cardsMoved"
                                && ev.get("from").and_then(|v| v.as_str()) == Some("digivolutionCards")
                                && ev
                                    .get("fromSeat")
                                    .or_else(|| ev.get("seat"))
                                    .and_then(|v| v.as_u64())
                                    == Some(actor as u64)
                            {
                                let trashed_src = ev
                                    .get("trashedSources")
                                    .and_then(|t| t.get("sourceCardId"))
                                    .and_then(|v| v.as_str());
                                let host_cid = ev
                                    .get("fromHost")
                                    .and_then(|h| h.get("hostCardId"))
                                    .and_then(|v| v.as_str());
                                let ev_cids = self.extract_cards_moved_cids(fi, ev, actor);
                                if let Some(ch) = legal_5b2.iter().find(|c| {
                                    let ccid = c.source_card.and_then(|h| self.card_id_by_handle(h));
                                    let target_cid = ccid.as_deref().unwrap_or(source_card_id.as_str());
                                    trashed_src == Some(target_cid)
                                        || host_cid == Some(target_cid)
                                        || (is_cost_red_choice
                                            && fi < win_start
                                            && ev_cids.iter().any(|x| x == target_cid))
                                }) {
                                    // Keep `cardsMoved` unconsumed so follow-up `SelectTarget`
                                    // (e.g. BT25-087 "Choose a Tamer to trash a face-down card from under")
                                    // can still locate `fromHost.permanentId`.
                                    matched_aid = Some(ch.action_id);
                                    break;
                                }
                            }
                        }
                        if matched_aid.is_some() {
                            break;
                        }
                    }
                    // Static/continuous cost reduction gates (e.g. BT13-007 King Drasil_7D6 or
                    // Option-use cost reductions in `7b06304f`) do not emit `effectTriggered` in
                    // Aegis; detect them from actual memory paid < base cost.
                    if matched_aid.is_none() && is_cost_red_choice {
                        if prompt_lo_5b2.contains("play cost")
                            || prompt_lo_5b2.contains("option-use cost")
                            || prompt_lo_5b2.contains("use cost")
                        {
                            if let Some((ref played_cid, paid)) = self.pending_play_cost {
                                if let Some(cd) = self.game.card_data.iter().find(|c| c.card_id == *played_cid) {
                                    if paid < cd.play_cost as i16 {
                                        // If multiple cost-reduction choices exist, prefer one whose
                                        // source card matches an unconsumed pre-play `cardsMoved`
                                        // from `digivolutionCards`, else first legal choice.
                                        matched_aid = Some(legal_5b2[0].action_id);
                                    }
                                }
                            }
                        } else if prompt_lo_5b2.contains("digivolution cost") {
                            if let Some(paid) = self.pending_digivolve_cost {
                                if paid <= 0 {
                                    matched_aid = Some(legal_5b2[0].action_id);
                                }
                            }
                        }
                    }
                    return Ok(matched_aid.unwrap_or(sp::PASS));
                }
                // 5b3. Replacement effect ordering ("Choose the next immediate replacement effect").
                if prompt.to_ascii_lowercase().contains("immediate replacement effect") {
                    self.sync_new_perm_bindings_in_window();
                    for fi in win_start..win_end {
                        for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                            if self.consumed_events.contains(&(fi, ei)) {
                                continue;
                            }
                            let ek = ev.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                            if ek == "barrierResolved" {
                                if ev.get("accepted").and_then(|v| v.as_bool()) == Some(false) {
                                    continue;
                                }
                                let bpid =
                                    ev.get("permanentId").and_then(|v| v.as_str()).unwrap_or("");
                                if let Some(ch) = choices.iter().find(|c| {
                                    valid_ids.contains(&c.action_id)
                                        && c.label.to_ascii_lowercase().contains("barrier")
                                        && (bpid.is_empty()
                                            || !self.perm_to_engine_card.contains_key(bpid)
                                            || c.source_card.is_some_and(|h| {
                                                self.perm_to_engine_card.get(bpid).is_some_and(
                                                    |&ci| {
                                                        self.game.players[actor as usize]
                                                            .battle_area
                                                            .iter()
                                                            .any(|ep| {
                                                                ep.card_sources
                                                                    .iter()
                                                                    .any(|cs| cs.card_index == ci)
                                                                    && ep
                                                                        .card_sources
                                                                        .iter()
                                                                        .any(|cs| cs.handle() == h)
                                                            })
                                                    },
                                                )
                                            }))
                                }) {
                                    return Ok(ch.action_id);
                                }
                                continue;
                            }
                            if ek == "deletionPrevented" {
                                let seat_ok = ev
                                    .get("seat")
                                    .and_then(|v| v.as_u64())
                                    .is_none_or(|s| s == actor as u64);
                                if !seat_ok {
                                    continue;
                                }
                                let paid_cid = ev
                                    .get("paidCardId")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                let paid_pid = ev
                                    .get("paidPermanentId")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                if !paid_cid.is_empty() {
                                    // Prefer exact `paidPermanentId` match if bound on board.
                                    if !paid_pid.is_empty() {
                                        if let Some(&ci) = self.perm_to_engine_card.get(paid_pid) {
                                            if let Some(ch) = choices.iter().find(|c| {
                                                valid_ids.contains(&c.action_id)
                                                    && c.source_card.is_some_and(|h| {
                                                        self.game.players[actor as usize]
                                                            .battle_area
                                                            .iter()
                                                            .any(|ep| {
                                                                ep.card_sources
                                                                    .iter()
                                                                    .any(|cs| cs.card_index == ci)
                                                                    && ep
                                                                        .card_sources
                                                                        .iter()
                                                                        .any(|cs| cs.handle() == h)
                                                            })
                                                    })
                                            }) {
                                                return Ok(ch.action_id);
                                            }
                                        }
                                    }
                                    if let Some(ch) = choices.iter().find(|c| {
                                        valid_ids.contains(&c.action_id)
                                            && c.source_card.is_some_and(|h| {
                                                self.card_id_by_handle(h).as_deref()
                                                    == Some(paid_cid)
                                                    || (paid_cid.starts_with("TOKEN-")
                                                        && self
                                                            .game
                                                            .card_data_for_handle(h)
                                                            .is_some_and(|d| {
                                                                d.card_kind == CardKind::Token
                                                            }))
                                            })
                                    }) {
                                        return Ok(ch.action_id);
                                    }
                                    continue;
                                }
                                let ecid = ev.get("cardId").and_then(|v| v.as_str()).unwrap_or("");
                                if let Some(ch) = choices.iter().find(|c| {
                                    valid_ids.contains(&c.action_id)
                                        && c.source_card
                                            .and_then(|h| self.card_id_by_handle(h))
                                            .as_deref()
                                            == Some(ecid)
                                }) {
                                    return Ok(ch.action_id);
                                }
                                continue;
                            }
                            if matches!(ek, "effectTriggered" | "effectActivated") {
                                let seat_ok = ev
                                    .get("seat")
                                    .and_then(|v| v.as_u64())
                                    .is_none_or(|s| s == actor as u64);
                                if !seat_ok {
                                    continue;
                                }
                                let ecid = ev
                                    .get("sourceCardId")
                                    .or_else(|| ev.get("cardId"))
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                if let Some(ch) = choices.iter().find(|c| {
                                    valid_ids.contains(&c.action_id)
                                        && c.source_card
                                            .and_then(|h| self.card_id_by_handle(h))
                                            .as_deref()
                                            == Some(ecid)
                                }) {
                                    return Ok(ch.action_id);
                                }
                            }
                        }
                    }
                    // Prefer a replacement sourced from a permanent's top card over an
                    // inherited under-source (e.g. BT25-045 face-up before buried BT25-004,
                    // so the inherited OPT stays available after App Fuse).
                    if let Some(top_ch) = choices.iter().find(|c| {
                        valid_ids.contains(&c.action_id)
                            && c.source_card.is_some_and(|h| {
                                self.game.players.iter().any(|p| {
                                    p.battle_area
                                        .iter()
                                        .any(|perm| perm.top_card().handle() == h)
                                })
                            })
                    }) {
                        return Ok(top_ch.action_id);
                    }
                    if let Some(&first_id) = valid_ids.first() {
                        return Ok(first_id);
                    }
                }
                // 5b4. Link-source area choice ("From which area do you select a card to link?").
                if prompt.to_ascii_lowercase().contains("which area")
                    && prompt.to_ascii_lowercase().contains("link")
                {
                    let mut linked_from: Option<&str> = None;
                    for fi in win_start..win_end {
                        for ev in &self.rec.frames[fi].events {
                            if ev.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                                && ev.get("to").and_then(|v| v.as_str()) == Some("linkedCards")
                            {
                                linked_from = ev.get("from").and_then(|v| v.as_str());
                                break;
                            }
                        }
                        if linked_from.is_some() {
                            break;
                        }
                    }
                    let needle = match linked_from {
                        Some("digivolutionCards") => "digivolution",
                        _ => "hand",
                    };
                    if let Some(ch) = choices.iter().find(|c| {
                        valid_ids.contains(&c.action_id)
                            && c.label.to_ascii_lowercase().contains(needle)
                    }) {
                        return Ok(ch.action_id);
                    }
                }
                // 5b5. Top vs bottom digivolution cards placement choice.
                if prompt.to_ascii_lowercase().contains("top or bottom digivolution") {
                    let mut placed_at_bottom = false;
                    let mut placed_at_top = false;
                    for fi in win_start.max(1)..win_end {
                        for ev in &self.rec.frames[fi].events {
                            if ev.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                                && ev.get("placedUnder").is_some()
                            {
                                let pid = ev
                                    .get("placedUnder")
                                    .and_then(|p| p.get("permanentId"))
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                let moved_iid = ev
                                    .get("instanceIds")
                                    .and_then(|v| v.as_array())
                                    .and_then(|a| a.first())
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                if let Some(stack) = self.rec.frames[fi]
                                    .state
                                    .get("players")
                                    .and_then(|v| v.as_array())
                                    .and_then(|a| a.get(actor as usize))
                                    .and_then(|p| p.get("battleArea"))
                                    .and_then(|v| v.as_array())
                                    .and_then(|ba| {
                                        ba.iter().find(|perm| {
                                            perm.get("permanentId").and_then(|v| v.as_str()) == Some(pid)
                                        })
                                    })
                                    .and_then(|perm| perm.get("stack"))
                                    .and_then(|v| v.as_array())
                                {
                                    if stack.first().and_then(|c| c.get("instanceId")).and_then(|v| v.as_str())
                                        == Some(moved_iid)
                                    {
                                        placed_at_bottom = true;
                                    } else if stack.len() >= 2
                                        && stack[stack.len() - 2]
                                            .get("instanceId")
                                            .and_then(|v| v.as_str())
                                            == Some(moved_iid)
                                    {
                                        placed_at_top = true;
                                    }
                                }
                            }
                        }
                    }
                    let needle = if placed_at_top && !placed_at_bottom {
                        "top"
                    } else {
                        "bottom"
                    };
                    if let Some(ch) = choices.iter().find(|c| {
                        valid_ids.contains(&c.action_id)
                            && c.label.to_ascii_lowercase().contains(needle)
                    }) {
                        return Ok(ch.action_id);
                    }
                }
                // 5c. Multi-choice suspend-and-stash, zone-choice (2-way/3-way), or binary Yes/No EffectChoice.
                let decline_choice = choices.iter().find(|c| {
                    valid_ids.contains(&c.action_id) && {
                        let lo = c.label.to_ascii_lowercase();
                        lo.starts_with("don't")
                            || lo.starts_with("do not")
                            || lo.starts_with("decline")
                            || lo == "no"
                            || lo == "skip"
                    }
                });
                let legal_choice_count = choices.iter().filter(|c| valid_ids.contains(&c.action_id)).count();
                // 5b8 (hoisted before 5c): Area-to-play / area-to-digivolve choices (both 2-way and
                // 3-way with Decline) must route `hand` / `trash` / `digivolution` BEFORE 5c's
                // 3-way fallback unconditionally declines them.
                let prompt_lo_5 = prompt.to_ascii_lowercase();
                let non_decline_choices: Vec<_> = choices
                    .iter()
                    .filter(|c| {
                        valid_ids.contains(&c.action_id)
                            && decline_choice.is_none_or(|d| d.action_id != c.action_id)
                    })
                    .collect();
                let zone_label_count = non_decline_choices
                    .iter()
                    .filter(|c| {
                        let lo = c.label.to_ascii_lowercase();
                        lo.contains("hand")
                            || lo.contains("trash")
                            || lo.contains("digivolution")
                            || lo.contains("source")
                            || lo.contains("security")
                            || lo.contains("battle")
                            || lo.contains("breeding")
                    })
                    .count();
                let is_battle_vs_breeding = non_decline_choices
                    .iter()
                    .any(|c| c.label.to_ascii_lowercase().contains("battle"))
                    && non_decline_choices
                        .iter()
                        .any(|c| c.label.to_ascii_lowercase().contains("breeding"));
                // Do not let 5b8 hijack destination choices ("Add to hand" vs "Place as bottom
                // digivolution card", e.g. `1d399ed6` BT18-023) — those belong to 5d's
                // `is_post_reveal_hand_or_under` matcher!
                let is_hand_vs_under_dest = non_decline_choices.iter().any(|c| {
                    let lo = c.label.to_ascii_lowercase();
                    lo.contains("add to hand") || lo.contains("to your hand")
                }) && non_decline_choices.iter().any(|c| {
                    let lo = c.label.to_ascii_lowercase();
                    lo.contains("bottom digivolution")
                        || lo.contains("top digivolution")
                        || (lo.contains("place") && lo.contains("under"))
                });
                // Do not let 5b8 hijack cost-mode choices where both choices pull from the SAME
                // zone (`hand`, e.g. `07a77853` BT26-072 "Trash 1 card in your hand" vs "Place 1
                // card in your hand face down under a [Keenan Crier]") — those belong to the
                // 3-way cost matcher below!
                let is_trash_vs_place_cost = non_decline_choices.iter().any(|c| {
                    let lo = c.label.to_ascii_lowercase();
                    lo.contains("trash") && lo.contains("hand")
                }) && non_decline_choices.iter().any(|c| {
                    let lo = c.label.to_ascii_lowercase();
                    lo.contains("place") && lo.contains("under")
                });
                let is_area_play_or_digi_choice = !is_hand_vs_under_dest
                    && !is_trash_vs_place_cost
                    && ((prompt_lo_5.contains("area") && zone_label_count >= 2)
                        || (non_decline_choices.len() >= 2
                            && zone_label_count == non_decline_choices.len()));
                if is_area_play_or_digi_choice {
                    let is_digi_area = !is_battle_vs_breeding
                        && (prompt_lo_5.contains("digivolve")
                            || non_decline_choices
                                .iter()
                                .any(|c| c.label.to_ascii_lowercase().contains("digivolve")));
                    let is_play_area = !is_battle_vs_breeding
                        && !is_digi_area
                        && (prompt_lo_5.contains("play")
                            || prompt_lo_5.contains("use")
                            || non_decline_choices
                                .iter()
                                .any(|c| c.label.to_ascii_lowercase().contains("play")));
                    let is_place_area = !is_battle_vs_breeding
                        && !is_digi_area
                        && !is_play_area
                        && (prompt_lo_5.contains("place")
                            || prompt_lo_5.contains("under")
                            || prompt_lo_5.contains("digivolution card"));
                    let mut matched_area: Option<&str> = None;
                    for fi in (win_start + 1)..win_end {
                        if is_battle_vs_breeding {
                            // E.g. EX11-067 "Choose the area of your Digimon with [Lucemon] in its text"
                            // -> Battle area vs Breeding area vs Decline.
                            if let Some(ev) = self.rec.frames[fi].events.iter().enumerate().find_map(
                                |(ei, ev)| {
                                    if self.consumed_events.contains(&(fi, ei)) {
                                        return None;
                                    }
                                    let ek = ev.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                                    let seat_ok = ev
                                        .get("seat")
                                        .or_else(|| ev.get("fromSeat"))
                                        .and_then(|v| v.as_u64())
                                        .is_none_or(|s| s == actor as u64);
                                    if !seat_ok {
                                        return None;
                                    }
                                    match ek {
                                        "digivolved" => Some(ev),
                                        "cardsMoved"
                                            if matches!(
                                                ev.get("to").and_then(|v| v.as_str()),
                                                Some("breeding" | "battleArea")
                                            ) =>
                                        {
                                            Some(ev)
                                        }
                                        _ => None,
                                    }
                                },
                            ) {
                                let ek = ev.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                                matched_area = if ek == "digivolved" {
                                    if ev.get("inBreeding").and_then(|v| v.as_bool()) == Some(true)
                                    {
                                        Some("breeding")
                                    } else {
                                        Some("battle")
                                    }
                                } else if ev.get("to").and_then(|v| v.as_str()) == Some("breeding")
                                {
                                    Some("breeding")
                                } else {
                                    Some("battle")
                                };
                                break;
                            }
                        } else if is_digi_area {
                            let has_digi = self.rec.frames[fi].events.iter().enumerate().any(|(ei, ev)| {
                                !self.consumed_events.contains(&(fi, ei))
                                    && ev.get("kind").and_then(|v| v.as_str()) == Some("digivolved")
                                    && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                            });
                            if has_digi {
                                matched_area = self.rec.frames[fi]
                                    .events
                                    .iter()
                                    .find(|ev| {
                                        ev.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                                            && matches!(
                                                ev.get("from").and_then(|v| v.as_str()),
                                                Some("hand" | "trash" | "digivolutionCards" | "security")
                                            )
                                    })
                                    .and_then(|ev| ev.get("from").and_then(|v| v.as_str()))
                                    .or(Some("hand"));
                                break;
                            }
                        } else if is_play_area {
                            if let Some(ev) = self.rec.frames[fi].events.iter().enumerate().find_map(|(ei, ev)| {
                                (!self.consumed_events.contains(&(fi, ei))
                                    && ev.get("kind").and_then(|v| v.as_str()) == Some("cardPlayed")
                                    && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64))
                                .then_some(ev)
                            }) {
                                matched_area = ev
                                    .get("fromZone")
                                    .and_then(|v| v.as_str())
                                    .filter(|z| !z.is_empty() && *z != "resolvingOption")
                                    .or_else(|| {
                                        self.rec.frames[fi]
                                            .events
                                            .iter()
                                            .find(|e2| {
                                                e2.get("kind").and_then(|v| v.as_str())
                                                    == Some("cardsMoved")
                                                    && matches!(
                                                        e2.get("from").and_then(|v| v.as_str()),
                                                        Some(
                                                            "hand"
                                                                | "trash"
                                                                | "digivolutionCards"
                                                                | "security"
                                                        )
                                                    )
                                            })
                                            .and_then(|e2| e2.get("from").and_then(|v| v.as_str()))
                                    })
                                    .or(Some("hand"));
                                break;
                            }
                        } else {
                            // General area choice (e.g. "Choose a [Mineral]/[Rock] card from hand or trash to place...",
                            // or "Choose the area of your Digimon with [Lucemon] in its text").
                            if let Some(ev) = self.rec.frames[fi].events.iter().enumerate().find_map(|(ei, ev)| {
                                if self.consumed_events.contains(&(fi, ei)) {
                                    return None;
                                }
                                let ek = ev.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                                let seat_ok = ev
                                    .get("fromSeat")
                                    .or_else(|| ev.get("seat"))
                                    .and_then(|v| v.as_u64())
                                    .is_none_or(|s| s == actor as u64);
                                if !seat_ok {
                                    return None;
                                }
                                match ek {
                                    "cardPlayed" if !is_place_area => Some(ev),
                                    "digivolved" if !is_place_area => Some(ev),
                                    "cardsMoved" => {
                                        let frm = ev.get("from").and_then(|v| v.as_str()).unwrap_or("");
                                        let to = ev.get("to").and_then(|v| v.as_str()).unwrap_or("");
                                        let zone_ok = matches!(
                                            frm,
                                            "hand" | "trash" | "digivolutionCards" | "security"
                                        );
                                        let dest_ok = if is_place_area {
                                            ev.get("placedUnder").is_some()
                                                || matches!(
                                                    to,
                                                    "battleArea" | "breeding" | "digivolutionCards"
                                                )
                                        } else {
                                            to != "deck" && to != "deckBottom" && to != "deckTop"
                                        };
                                        (zone_ok && dest_ok).then_some(ev)
                                    }
                                    _ => None,
                                }
                            }) {
                                matched_area = self
                                    .infer_event_source_zone(fi, ev)
                                    .or(Some("hand"));
                                break;
                            }
                        }
                    }
                    if let Some(area) = matched_area {
                        let ch_opt = non_decline_choices.iter().copied().find(|c| {
                            let lo = c.label.to_ascii_lowercase();
                            match area {
                                "digivolutionCards" => {
                                    lo.contains("digivolution") || lo.contains("source")
                                }
                                other => lo.contains(other),
                            }
                        });
                        if let Some(ch) = ch_opt {
                            return Ok(ch.action_id);
                        }
                    }
                    if let Some(no_ch) = decline_choice {
                        return Ok(no_ch.action_id);
                    }
                    if is_optional {
                        return Ok(sp::PASS);
                    }
                }
                if legal_choice_count == 3 && decline_choice.is_some() {
                    let no_ch = decline_choice.unwrap();
                    let place_ch = choices.iter().find(|c| {
                        valid_ids.contains(&c.action_id)
                            && c.action_id != no_ch.action_id
                            && c.label.to_ascii_lowercase().contains("place")
                    });
                    let suspend_only_ch = choices.iter().find(|c| {
                        valid_ids.contains(&c.action_id)
                            && c.action_id != no_ch.action_id
                            && place_ch.is_none_or(|p| p.action_id != c.action_id)
                    });
                    if let (Some(p_ch), Some(s_ch)) = (place_ch, suspend_only_ch) {
                        let s_is_trash_hand = {
                            let lo = s_ch.label.to_ascii_lowercase();
                            lo.contains("trash") && lo.contains("hand")
                        };
                        let mut did_place = false;
                        let mut did_trash_hand = false;
                        let mut did_trigger = false;
                        for fi in win_start..win_end {
                            for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                                if self.consumed_events.contains(&(fi, ei)) {
                                    continue;
                                }
                                let ek = ev.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                                if ek == "effectTriggered"
                                    && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                                    && ev.get("sourceCardId").and_then(|v| v.as_str()) == Some(source_card_id.as_str())
                                {
                                    did_trigger = true;
                                }
                                if ek == "cardsMoved"
                                    && (ev.get("placedUnder").is_some() || ev.get("deckToUnder").is_some())
                                {
                                    let s_ok = ev
                                        .get("deckToUnder")
                                        .and_then(|d| d.get("seat"))
                                        .and_then(|v| v.as_u64())
                                        .or_else(|| ev.get("fromSeat").and_then(|v| v.as_u64()))
                                        .or_else(|| ev.get("seat").and_then(|v| v.as_u64()))
                                        == Some(actor as u64);
                                    if s_ok {
                                        did_place = true;
                                    }
                                }
                                if s_is_trash_hand
                                    && ek == "cardsMoved"
                                    && ev.get("from").and_then(|v| v.as_str()) == Some("hand")
                                    && ev.get("to").and_then(|v| v.as_str()) == Some("trash")
                                {
                                    let s_ok = ev
                                        .get("fromSeat")
                                        .and_then(|v| v.as_u64())
                                        .or_else(|| ev.get("seat").and_then(|v| v.as_u64()))
                                        .is_none_or(|s| s == actor as u64);
                                    if s_ok {
                                        did_trash_hand = true;
                                    }
                                }
                            }
                        }
                        if did_place {
                            return Ok(p_ch.action_id);
                        } else if s_is_trash_hand {
                            return Ok(if did_trash_hand {
                                s_ch.action_id
                            } else {
                                no_ch.action_id
                            });
                        } else if did_trigger {
                            return Ok(s_ch.action_id);
                        } else {
                            return Ok(no_ch.action_id);
                        }
                    }
                    // General 3-way cost-choice (e.g. "Delete this Digimon" / "Trash 2 bottom
                    // face-down cards from under any of your Tamers" / "Don't pay"). Scan frames
                    // chronologically on the outside so the earliest actual cost event wins (e.g.
                    // `b4e06e8b` f=454 `digivolutionCards -> trash` beats f=464 opponent deletion).
                    let active_choices: Vec<_> = choices
                        .iter()
                        .filter(|c| valid_ids.contains(&c.action_id) && c.action_id != no_ch.action_id)
                        .collect();
                    for fi in win_start..win_end {
                        for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                            if self.consumed_events.contains(&(fi, ei)) {
                                continue;
                            }
                            let ek = ev.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                            for ch in &active_choices {
                                let lo = ch.label.to_ascii_lowercase();
                                let matched = if lo.contains("trash")
                                    && (lo.contains("under") || lo.contains("digivolution"))
                                {
                                    ek == "cardsMoved"
                                        && ev.get("from").and_then(|v| v.as_str())
                                            == Some("digivolutionCards")
                                        && ev.get("to").and_then(|v| v.as_str()) == Some("trash")
                                        && ev.get("fromSeat").and_then(|v| v.as_u64())
                                            == Some(actor as u64)
                                        && ev
                                            .get("trashedSources")
                                            .and_then(|t| t.get("sourceCardId"))
                                            .and_then(|v| v.as_str())
                                            .is_none_or(|scid| {
                                                source_card_id.is_empty()
                                                    || scid == source_card_id.as_str()
                                            })
                                } else if lo.contains("delete") {
                                    ek == "cardsMoved"
                                        && ev
                                            .get("deletedPermanents")
                                            .and_then(|v| v.as_array())
                                            .is_some_and(|arr| {
                                                arr.iter().any(|d| {
                                                    d.get("seat").and_then(|v| v.as_u64())
                                                        == Some(actor as u64)
                                                })
                                            })
                                } else if lo.contains("suspend") {
                                    ek == "cardsMoved"
                                        && ev.get("from").and_then(|v| v.as_str())
                                            == Some("unsuspended")
                                        && ev.get("to").and_then(|v| v.as_str()) == Some("suspended")
                                } else {
                                    false
                                };
                                if matched {
                                    return Ok(ch.action_id);
                                }
                            }
                        }
                    }
                    return Ok(no_ch.action_id);
                }
                let accept_choice = choices.iter().find(|c| {
                    valid_ids.contains(&c.action_id)
                        && decline_choice.is_some_and(|d| d.action_id != c.action_id)
                });
                if let (Some(yes_ch), Some(no_ch)) = (accept_choice, decline_choice) {
                    if legal_choice_count == 2 {
                        let yes_lo = format!(
                            "{} {}",
                            yes_ch.label.to_ascii_lowercase(),
                            prompt.to_ascii_lowercase()
                        );
                        let mut did_accept = false;
                        for fi in win_start..win_end {
                            for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                                if self.consumed_events.contains(&(fi, ei)) {
                                    continue;
                                }
                                let ek = ev.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                                if yes_lo.contains("hatch")
                                    && ((ek == "hatched"
                                        && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64))
                                        || (ek == "cardsMoved"
                                            && ev.get("from").and_then(|v| v.as_str()) == Some("eggDeck")
                                            && ev.get("to").and_then(|v| v.as_str()) == Some("breeding")))
                                {
                                    self.consumed_events.insert((fi, ei));
                                    did_accept = true;
                                    break;
                                }
                                if (yes_lo.contains("place") && yes_lo.contains("under"))
                                    && ek == "cardsMoved"
                                    && (ev.get("placedUnder").is_some()
                                        || ev.get("deckToUnder").is_some())
                                {
                                    let seat_ok = ev
                                        .get("deckToUnder")
                                        .and_then(|d| d.get("seat"))
                                        .and_then(|v| v.as_u64())
                                        .or_else(|| ev.get("fromSeat").and_then(|v| v.as_u64()))
                                        .or_else(|| ev.get("seat").and_then(|v| v.as_u64()))
                                        .is_none_or(|s| s == actor as u64);
                                    let from_ok = !yes_lo.contains("deck")
                                        || ev.get("from").and_then(|v| v.as_str()) == Some("deck");
                                    // Don't let Start-of-Main-Phase Tamers (e.g. ST24-14) steal a
                                    // Breeding-phase `[When Moving]` deck-to-under move (ST24-04).
                                    let phase_ok = !(previous_phase == GamePhase::Main
                                        && self.rec.frames[fi]
                                            .state
                                            .get("phase")
                                            .and_then(|v| v.as_str())
                                            == Some("Breeding"));
                                    if seat_ok && from_ok && phase_ok {
                                        self.consumed_events.insert((fi, ei));
                                        did_accept = true;
                                        break;
                                    }
                                }
                                if yes_lo.contains("draw")
                                    && ek == "cardsMoved"
                                    && ev.get("from").and_then(|v| v.as_str()) == Some("deck")
                                    && ev.get("to").and_then(|v| v.as_str()) == Some("hand")
                                    && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                                {
                                    self.consumed_events.insert((fi, ei));
                                    did_accept = true;
                                    break;
                                }
                                if yes_lo.contains("trash")
                                    && yes_lo.contains("security")
                                    && ek == "cardsMoved"
                                    && ev.get("from").and_then(|v| v.as_str()) == Some("security")
                                    && ev.get("to").and_then(|v| v.as_str()) == Some("trash")
                                {
                                    let seat_ok = ev
                                        .get("fromSeat")
                                        .and_then(|v| v.as_u64())
                                        .or_else(|| ev.get("seat").and_then(|v| v.as_u64()))
                                        .is_none_or(|s| s == actor as u64);
                                    if seat_ok {
                                        self.consumed_events.insert((fi, ei));
                                        did_accept = true;
                                        break;
                                    }
                                }
                                if yes_lo.contains("place")
                                    && yes_lo.contains("security")
                                    && ek == "cardsMoved"
                                    && ev.get("to").and_then(|v| v.as_str()) == Some("security")
                                    && ev.get("from").and_then(|v| v.as_str()) != Some("deck")
                                {
                                    self.consumed_events.insert((fi, ei));
                                    did_accept = true;
                                    break;
                                }
                                if yes_lo.contains("suspend")
                                    && !yes_lo.contains("unsuspend")
                                    && ek == "cardsMoved"
                                    && ev.get("from").and_then(|v| v.as_str()) == Some("unsuspended")
                                    && ev.get("to").and_then(|v| v.as_str()) == Some("suspended")
                                {
                                    self.consume_event(fi, ei);
                                    did_accept = true;
                                    break;
                                }
                                if yes_lo.contains("trash")
                                    && (yes_lo.contains("under")
                                        || yes_lo.contains("digivolution")
                                        || yes_lo.contains("face-down"))
                                    && ek == "cardsMoved"
                                    && ev.get("from").and_then(|v| v.as_str())
                                        == Some("digivolutionCards")
                                    && ev.get("to").and_then(|v| v.as_str()) == Some("trash")
                                {
                                    let expected_seat = if yes_lo.contains("opponent") {
                                        1 - actor
                                    } else {
                                        actor
                                    };
                                    let seat_ok = ev
                                        .get("fromSeat")
                                        .or_else(|| ev.get("seat"))
                                        .and_then(|v| v.as_u64())
                                        .is_none_or(|s| s == expected_seat as u64);
                                    if seat_ok {
                                        let mut probe = self.game.clone();
                                        probe.decode_action(yes_ch.action_id, actor);
                                        if probe.pending_selection.is_none() {
                                            self.consume_event(fi, ei);
                                        }
                                        did_accept = true;
                                        break;
                                    }
                                }
                                if yes_lo.contains("delete")
                                    && ek == "cardsMoved"
                                    && ev.get("battleDeletion").and_then(|v| v.as_bool())
                                        != Some(true)
                                    && ev
                                        .get("deletedPermanents")
                                        .and_then(|v| v.as_array())
                                        .is_some_and(|arr| !arr.is_empty())
                                {
                                    let del_arr = ev
                                        .get("deletedPermanents")
                                        .and_then(|v| v.as_array())
                                        .unwrap();
                                    let seat_ok = if yes_lo.contains("opponent")
                                        && !yes_lo.contains("your")
                                    {
                                        del_arr.iter().any(|d| {
                                            d.get("seat").and_then(|v| v.as_u64())
                                                == Some((1 - actor) as u64)
                                        })
                                    } else if yes_lo.contains("your")
                                        && !yes_lo.contains("opponent")
                                    {
                                        del_arr.iter().any(|d| {
                                            d.get("seat").and_then(|v| v.as_u64())
                                                == Some(actor as u64)
                                        })
                                    } else {
                                        true
                                    };
                                    if seat_ok {
                                        let mut probe = self.game.clone();
                                        probe.decode_action(yes_ch.action_id, actor);
                                        if probe.pending_selection.is_none() {
                                            self.consume_event(fi, ei);
                                        }
                                        did_accept = true;
                                        break;
                                    }
                                }
                                if yes_lo.contains("return")
                                    && yes_lo.contains("deck")
                                    && ek == "cardsMoved"
                                    && ev.get("from").and_then(|v| v.as_str()) != Some("deck")
                                    && matches!(
                                        ev.get("to").and_then(|v| v.as_str()),
                                        Some("deck" | "deckBottom" | "deckTop")
                                    )
                                {
                                    let seat_ok = if yes_lo.contains("opponent") {
                                        ev.get("fromSeat")
                                            .or_else(|| ev.get("seat"))
                                            .and_then(|v| v.as_u64())
                                            .is_none_or(|s| s == (1 - actor) as u64)
                                    } else if yes_lo.contains("your") || yes_lo.contains("this") {
                                        ev.get("fromSeat")
                                            .or_else(|| ev.get("seat"))
                                            .and_then(|v| v.as_u64())
                                            .is_none_or(|s| s == actor as u64)
                                    } else {
                                        true
                                    };
                                    if seat_ok {
                                        let mut probe = self.game.clone();
                                        probe.decode_action(yes_ch.action_id, actor);
                                        if probe.pending_selection.is_none() {
                                            self.consume_event(fi, ei);
                                        }
                                        did_accept = true;
                                        break;
                                    }
                                }
                            }
                            if did_accept {
                                break;
                            }
                        }
                        return Ok(if did_accept {
                            yes_ch.action_id
                        } else {
                            no_ch.action_id
                        });
                    }
                }
                // 5b6. Plug-In Option play mode ("Choose how to play this Plug-In Option").
                if prompt.to_ascii_lowercase().contains("plug-in option")
                    || choices
                        .iter()
                        .any(|c| c.label.to_ascii_lowercase().contains("plug in via link"))
                {
                    let used_as_option = (win_start..win_end).any(|fi| {
                        self.rec.frames[fi].events.iter().any(|ev| {
                            ev.get("kind").and_then(|v| v.as_str()) == Some("effectTriggered")
                                && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                                && ev.get("sourceCardId").and_then(|v| v.as_str())
                                    == Some(source_card_id.as_str())
                                && ev.get("timing").and_then(|v| v.as_str()) == Some("OnUseOption")
                        })
                    });
                    let needle = if used_as_option { "main" } else { "link" };
                    if let Some(ch) = choices.iter().find(|c| {
                        valid_ids.contains(&c.action_id)
                            && c.label.to_ascii_lowercase().contains(needle)
                    }) {
                        return Ok(ch.action_id);
                    }
                }
                // 5b7. Top vs bottom security card placement choice.
                if prompt.to_ascii_lowercase().contains("top or bottom security") {
                    let mut placed_at_top = false;
                    let mut placed_at_bottom = false;
                    for fi in win_start..win_end {
                        for ev in &self.rec.frames[fi].events {
                            if ev.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                                && ev.get("from").and_then(|v| v.as_str()) != Some("deck")
                            {
                                let seat_ok = ev
                                    .get("seat")
                                    .or_else(|| ev.get("fromSeat"))
                                    .and_then(|v| v.as_u64())
                                    .is_none_or(|s| s == actor as u64);
                                if !seat_ok {
                                    continue;
                                }
                                match ev.get("to").and_then(|v| v.as_str()) {
                                    Some("securityTop") => placed_at_top = true,
                                    Some("securityBottom") => placed_at_bottom = true,
                                    Some("security") => {
                                        let moved_iid = ev
                                            .get("instanceIds")
                                            .and_then(|v| v.as_array())
                                            .and_then(|a| a.first())
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("");
                                        if let Some(sv) = self.rec.frames[fi]
                                            .state
                                            .get("players")
                                            .and_then(|v| v.as_array())
                                            .and_then(|a| a.get(actor as usize))
                                            .and_then(|p| p.get("securityView"))
                                            .and_then(|v| v.as_array())
                                        {
                                            if sv
                                                .first()
                                                .and_then(|c| c.get("instanceId"))
                                                .and_then(|v| v.as_str())
                                                == Some(moved_iid)
                                            {
                                                placed_at_top = true;
                                            } else if sv
                                                .last()
                                                .and_then(|c| c.get("instanceId"))
                                                .and_then(|v| v.as_str())
                                                == Some(moved_iid)
                                            {
                                                placed_at_bottom = true;
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    let needle = if placed_at_bottom && !placed_at_top {
                        "bottom"
                    } else {
                        "top"
                    };
                    if let Some(ch) = choices.iter().find(|c| {
                        valid_ids.contains(&c.action_id)
                            && c.label.to_ascii_lowercase().contains(needle)
                    }) {
                        return Ok(ch.action_id);
                    }
                }
                // 5d. General multi-branch outcome matcher (e.g. "Add to hand" vs "Place as bottom
                // digivolution card", "Play 1 Tamer" vs "Hatch", "Digivolve" vs "DNA digivolve").
                // Run Pass 0 over unconsumed events, then Pass 1 allowing already-consumed `cardsMoved`
                // (needed when a preceding `SelectReveal` consumed the same `deck -> hand`/`placedUnder`
                // move before asking `"Add to hand or place as bottom digivolution card?"`).
                if legal_choice_count >= 2 && decline_choice.is_none() {
                    let is_post_reveal_hand_or_under = choices
                        .iter()
                        .filter(|c| valid_ids.contains(&c.action_id))
                        .any(|c| {
                            let lo = c.label.to_ascii_lowercase();
                            lo.contains("add to hand") || lo.contains("to your hand")
                        })
                        && choices
                            .iter()
                            .filter(|c| valid_ids.contains(&c.action_id))
                            .any(|c| {
                                let lo = c.label.to_ascii_lowercase();
                                lo.contains("bottom digivolution")
                                    || lo.contains("top digivolution")
                                    || (lo.contains("place") && lo.contains("under"))
                            });
                    let mut best_branch: Option<(usize, u16)> = None;
                    for allow_consumed_move in [false, true] {
                        for ch in choices.iter().filter(|c| valid_ids.contains(&c.action_id)) {
                            let lo = ch.label.to_ascii_lowercase();
                            let mut score = 0usize;
                            for fi in win_start..win_end {
                                for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                                    let ek = ev.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                                    if self.consumed_events.contains(&(fi, ei))
                                        && !(allow_consumed_move && ek == "cardsMoved")
                                    {
                                        continue;
                                    }
                                    let seat_ok = ev
                                        .get("seat")
                                        .or_else(|| ev.get("fromSeat"))
                                        .and_then(|v| v.as_u64())
                                        .is_none_or(|s| s == actor as u64);
                                    if !seat_ok {
                                        continue;
                                    }
                                    if lo.contains("dna") {
                                        if ek == "cardPlayed"
                                            && fi > win_start
                                            && ev.get("mechanic").and_then(|v| v.as_str())
                                                == Some("dna")
                                        {
                                            score += 10;
                                        }
                                    } else if lo.contains("digivolve") {
                                        if ek == "digivolved" && fi > win_start {
                                            score += 8;
                                        }
                                    } else if lo.contains("hatch") {
                                        if ek == "hatched"
                                            || (ek == "cardsMoved"
                                                && ev.get("from").and_then(|v| v.as_str())
                                                    == Some("eggDeck")
                                                && ev.get("to").and_then(|v| v.as_str())
                                                    == Some("breeding"))
                                        {
                                            score += 10;
                                        }
                                    } else if lo.contains("bottom digivolution")
                                        || lo.contains("top digivolution")
                                        || (lo.contains("place") && lo.contains("under"))
                                    {
                                        // For post-reveal "Add to hand or place under?" (e.g. `1d399ed6`
                                        // BT26-018), only count deck/reveal `placedUnder`, never an
                                        // unrelated `from: "trash"` `placedUnder` earlier in the window.
                                        let from_reveal_ok = !is_post_reveal_hand_or_under
                                            || matches!(
                                                ev.get("from").and_then(|v| v.as_str()),
                                                Some("deck" | "reveal")
                                            )
                                            || ev.get("deckToUnder").is_some();
                                        if ek == "cardsMoved"
                                            && from_reveal_ok
                                            && (ev.get("placedUnder").is_some()
                                                || ev.get("deckToUnder").is_some())
                                        {
                                            score += 10;
                                        }
                                    } else if lo.contains("add to hand") || lo.contains("to your hand")
                                    {
                                        if ek == "cardsMoved"
                                            && ev.get("to").and_then(|v| v.as_str()) == Some("hand")
                                            && matches!(
                                                ev.get("from").and_then(|v| v.as_str()),
                                                Some("deck" | "reveal")
                                            )
                                            && ev.get("drawReason").is_none()
                                            && ev.get("handAddition").and_then(|v| v.as_str())
                                                != Some("draw")
                                        {
                                            score += 8;
                                        }
                                    } else if lo.contains("play ") && !lo.contains("option") {
                                        if ek == "cardPlayed" && fi > win_start {
                                            score += 8;
                                        }
                                    }
                                }
                            }
                            if score > 0 && best_branch.is_none_or(|(bs, _)| score > bs) {
                                best_branch = Some((score, ch.action_id));
                            }
                        }
                        if best_branch.is_some() {
                            break;
                        }
                    }
                    if let Some((_, aid)) = best_branch {
                        return Ok(aid);
                    }
                    // If no branch produced an observable event and the choices are optional
                    // ("may ..."), pick a branch whose follow-up selection is optional/passable
                    // (e.g. EX13-070 suspended to activate and then declined both optional effects).
                    if choices
                        .iter()
                        .filter(|c| valid_ids.contains(&c.action_id))
                        .any(|c| c.label.to_ascii_lowercase().contains(" may "))
                    {
                        if let Some(ch) = choices.iter().find(|c| {
                            if !valid_ids.contains(&c.action_id) {
                                return false;
                            }
                            let mut probe = self.game.clone();
                            probe.decode_action(c.action_id, actor);
                            probe
                                .pending_selection
                                .as_ref()
                                .is_none_or(|p| p.is_optional)
                        }) {
                            return Ok(ch.action_id);
                        }
                    }
                }
                // 5d2. Card-name EffectChoice labels (e.g. ST20-14 "Play 1 level 5 or lower
                // [ADVENTURE] Digimon from hand (free)" listing candidate card names as labels).
                {
                    let mut matched_card_choice: Option<(usize, usize, String, u16)> = None;
                    for fi in win_start..win_end {
                        for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                            if self.consumed_events.contains(&(fi, ei)) {
                                continue;
                            }
                            let ek = ev.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                            let seat_ok = ev
                                .get("fromSeat")
                                .or_else(|| ev.get("seat"))
                                .and_then(|v| v.as_u64())
                                .is_none_or(|s| s == actor as u64);
                            if !seat_ok {
                                continue;
                            }
                            let ev_cids: Vec<String> = match ek {
                                "cardPlayed" if fi > win_start => ev
                                    .get("cardId")
                                    .and_then(|v| v.as_str())
                                    .map(|s| vec![s.to_string()])
                                    .unwrap_or_default(),
                                "digivolved" if fi > win_start => ev
                                    .get("cardId")
                                    .and_then(|v| v.as_str())
                                    .map(|s| vec![s.to_string()])
                                    .unwrap_or_default(),
                                "cardsMoved" => {
                                    let frm = ev.get("from").and_then(|v| v.as_str()).unwrap_or("");
                                    let to = ev.get("to").and_then(|v| v.as_str()).unwrap_or("");
                                    if fi == win_start
                                        && frm == "hand"
                                        && matches!(to, "battleArea" | "breeding")
                                        && ev.get("placedUnder").is_none()
                                    {
                                        Vec::new()
                                    } else {
                                        self.extract_cards_moved_cids(fi, ev, actor)
                                    }
                                }
                                _ => Vec::new(),
                            };
                            for cid in ev_cids {
                                let cname_lo = self
                                    .game
                                    .card_data
                                    .iter()
                                    .find(|cd| cd.card_id == cid)
                                    .map(|cd| cd.card_name.to_ascii_lowercase());
                                let exact = choices.iter().find(|c| {
                                    valid_ids.contains(&c.action_id) && {
                                        let lbl_lo = c.label.to_ascii_lowercase();
                                        cname_lo.as_deref() == Some(lbl_lo.as_str())
                                            || c.label == cid
                                    }
                                });
                                let found = exact.or_else(|| {
                                    choices.iter().find(|c| {
                                        valid_ids.contains(&c.action_id) && {
                                            let lbl_lo = c.label.to_ascii_lowercase();
                                            cname_lo.as_deref().is_some_and(|nm| {
                                                !nm.is_empty() && lbl_lo.contains(nm)
                                            }) || c.label.contains(&cid)
                                        }
                                    })
                                });
                                if let Some(ch) = found {
                                    matched_card_choice = Some((fi, ei, cid, ch.action_id));
                                    break;
                                }
                            }
                            if matched_card_choice.is_some() {
                                break;
                            }
                        }
                        if matched_card_choice.is_some() {
                            break;
                        }
                    }
                    if let Some((fi, ei, cid, aid)) = matched_card_choice {
                        self.consume_event(fi, ei);
                        self.consume_frame_card_siblings(fi, &cid);
                        return Ok(aid);
                    }
                    // If optional and labels look like card names (none occurred in window), pass.
                    if is_optional
                        && choices.iter().any(|c| {
                            valid_ids.contains(&c.action_id)
                                && self.game.card_data.iter().any(|cd| {
                                    cd.card_name.eq_ignore_ascii_case(c.label.trim())
                                })
                        })
                    {
                        return Ok(sp::PASS);
                    }
                }
                // 5e. Single valid choice (non-optional).
                if valid_ids.len() == 1 && !is_optional {
                    return Ok(valid_ids[0]);
                }
            }
            return Err(fail(format!(
                "EffectChoice `{}` (optional={}) unmapped; choices={:?}",
                prompt,
                is_optional,
                effect_choices
                    .as_ref()
                    .map(|v| v.iter().map(|c| (&c.label, c.action_id)).collect::<Vec<_>>())
            )));
        }

        // 6. OrderedPermutation (e.g. "Return remaining cards to bottom of deck in any order").
        if matches!(kind, SelectionKind::OrderedPermutation { .. }) {
            for fi in win_start..win_end {
                for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                    if ev.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                        && (matches!(
                            ev.get("to").and_then(|v| v.as_str()),
                            Some("deckBottom" | "deckTop")
                        ) || (ev.get("to").and_then(|v| v.as_str()) == Some("deck")
                            && ev.get("deckReturnOrder").is_some()))
                    {
                        if let Some(cids) = ev.get("cardIds").and_then(|v| v.as_array()) {
                            for cid_v in cids {
                                let Some(cid) = cid_v.as_str() else { continue };
                                if let Some(aid) = self.match_reveal_action_by_card_id(&valid_ids, cid) {
                                    let _ = ei;
                                    return Ok(aid);
                                }
                            }
                        }
                    }
                }
            }
            // If only 1 valid card remains or order isn't constrained, pick first valid.
            if let Some(&first_id) = valid_ids.first() {
                return Ok(first_id);
            }
        }

        // 7. Reveal / RevealBucket: match `cardsMoved` from="deck" (to hand/battleArea/trash/security) or `cardPlayed`.
        if matches!(kind, SelectionKind::Reveal | SelectionKind::RevealBucket { .. }) {
            let prompt_lo_rev = prompt.to_ascii_lowercase();
            let allow_reveal_to_trash = prompt_lo_rev.contains("trash")
                && !prompt_lo_rev.contains("trash the rest")
                && !prompt_lo_rev.contains("trash the remaining");
            for fi in win_start..win_end {
                for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                    if self.consumed_events.contains(&(fi, ei)) {
                        continue;
                    }
                    let ek = ev.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                    let to_z = ev.get("to").and_then(|v| v.as_str());
                    let is_deck_return = matches!(to_z, Some("deckBottom" | "deckTop"))
                        || (to_z == Some("deck") && ev.get("deckReturnOrder").is_some());
                    let is_normal_draw = ev.get("drawReason").is_some()
                        || ev.get("handAddition").and_then(|v| v.as_str()) == Some("draw");
                    if ek == "cardsMoved"
                        && matches!(ev.get("from").and_then(|v| v.as_str()), Some("deck" | "reveal"))
                        && !is_deck_return
                        && !is_normal_draw
                        && (allow_reveal_to_trash || to_z != Some("trash"))
                    {
                        let mut moved_cids: Vec<String> = ev
                            .get("cardIds")
                            .and_then(|v| v.as_array())
                            .map(|a| {
                                a.iter()
                                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                                    .collect()
                            })
                            .unwrap_or_default();
                        if moved_cids.is_empty() {
                            if let Some(iids) = ev.get("instanceIds").and_then(|v| v.as_array()) {
                                for v in iids {
                                    if let Some(iid) = v.as_str() {
                                        if let Some(cid) = self.inst_to_card.get(iid) {
                                            moved_cids.push(cid.clone());
                                        }
                                    }
                                }
                            }
                        }
                        // For multi-bucket reveals (e.g. EX13-047: Royal Knight + Blocker) where
                        // Aegis emits 2+ cards in a single `cardsMoved`, choosing a card that
                        // satisfies BOTH buckets for bucket 1 can starve bucket 2. Probe each
                        // candidate on a clone and prefer one whose follow-up RevealBucket still
                        // accepts another unconsumed card from `moved_cids`.
                        let unconsumed: Vec<(usize, &String, u16)> = moved_cids
                            .iter()
                            .enumerate()
                            .filter(|(ci, _)| !self.consumed_sub_items.contains(&(fi, ei, *ci)))
                            .filter_map(|(ci, cid)| {
                                self.match_reveal_action_by_card_id(&valid_ids, cid)
                                    .map(|aid| (ci, cid, aid))
                            })
                            .collect();
                        if unconsumed.len() > 1
                            && matches!(kind, SelectionKind::RevealBucket { .. })
                        {
                            if let Some((best_ci, _, best_aid)) =
                                unconsumed.iter().copied().find(|&(ci, _, aid)| {
                                    let mut probe = self.game.clone();
                                    probe.decode_action(aid, actor);
                                    let Some(next_p) = probe.pending_selection.as_ref() else {
                                        return false;
                                    };
                                    if !matches!(
                                        next_p.kind,
                                        SelectionKind::Reveal | SelectionKind::RevealBucket { .. }
                                    ) {
                                        return false;
                                    }
                                    moved_cids.iter().enumerate().any(|(ci2, cid2)| {
                                        ci2 != ci
                                            && !self.consumed_sub_items.contains(&(fi, ei, ci2))
                                            && next_p.valid_action_ids.iter().any(|&naid| {
                                                if naid >= sp::SEL_REVEAL_START {
                                                    let ridx =
                                                        (naid - sp::SEL_REVEAL_START) as usize;
                                                    probe
                                                        .revealed_cards
                                                        .get(ridx)
                                                        .is_some_and(|c| {
                                                            c.card_id(&probe.card_data) == *cid2
                                                        })
                                                } else {
                                                    false
                                                }
                                            })
                                    })
                                })
                            {
                                self.consumed_sub_items.insert((fi, ei, best_ci));
                                return Ok(best_aid);
                            }
                        }
                        if let Some(&(ci, _, aid)) = unconsumed.first() {
                            self.consumed_sub_items.insert((fi, ei, ci));
                            if moved_cids.len() <= 1 {
                                self.consumed_events.insert((fi, ei));
                            }
                            return Ok(aid);
                        }
                    } else if ek == "cardPlayed"
                        && fi > win_start
                        && ev.get("fromZone").and_then(|v| v.as_str()) != Some("hand")
                        && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                    {
                        if let Some(cid) = ev.get("cardId").and_then(|v| v.as_str()) {
                            if let Some(aid) = self.match_reveal_action_by_card_id(&valid_ids, cid) {
                                self.consumed_events.insert((fi, ei));
                                return Ok(aid);
                            }
                        }
                    }
                }
            }
            // Elimination fallback for face-down deck-to-under-Tamer reveals (where Aegis omits cardIds):
            // exclude cards explicitly returned to deckBottom or trashed in this window.
            if !is_optional {
                let mut returned_cids: Vec<String> = Vec::new();
                for fi in win_start..win_end {
                    for ev in &self.rec.frames[fi].events {
                        if ev.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                            && matches!(
                                ev.get("to").and_then(|v| v.as_str()),
                                Some("deckBottom" | "trash")
                            )
                        {
                            if let Some(arr) = ev.get("cardIds").and_then(|v| v.as_array()) {
                                for v in arr {
                                    if let Some(s) = v.as_str() {
                                        returned_cids.push(s.to_string());
                                    }
                                }
                            }
                        }
                    }
                }
                let remaining_valid: Vec<u16> = valid_ids
                    .iter()
                    .copied()
                    .filter(|&aid| {
                        if (sp::SEL_REVEAL_START..sp::SEL_REVEAL_END).contains(&aid) {
                            let idx = (aid - sp::SEL_REVEAL_START) as usize;
                            if let Some(rc) = self.game.revealed_cards.get(idx) {
                                let cid = rc.card_id(&self.game.card_data);
                                return !returned_cids.iter().any(|r| r == cid);
                            }
                        }
                        true
                    })
                    .collect();
                if remaining_valid.len() == 1 {
                    return Ok(remaining_valid[0]);
                }
                if valid_ids.len() == 1 {
                    return Ok(valid_ids[0]);
                }
            }
            if is_optional {
                return Ok(sp::PASS);
            }
            let revealed_cids: Vec<&str> = self
                .game
                .revealed_cards
                .iter()
                .map(|c| c.card_id(&self.game.card_data))
                .collect();
            return Err(fail(format!(
                "Reveal prompt `{}`: no matching moved/played card in frames {}..{}; valid={:?}; revealed={:?}",
                prompt, win_start, win_end, valid_ids, revealed_cids
            )));
        }

        // 8. Field permanent selections (`Target`, `OwnField`, `OppField`, `AnyField`, `DpBudget`,
        // `PlayCostBudget` with field action IDs, `BreedingPermanent`).
        // Note: `PlayCostBudget` over hand/trash (e.g. `BT26-081` "play up to 8 play cost's total
        // worth from hand or trash") has hand/trash action IDs (not `ATTACK_START..ATTACK_END`)
        // and must fall through to Section 9!
        let has_field_valid_ids = valid_ids
            .iter()
            .any(|&id| id >= sp::ATTACK_START && id < sp::ATTACK_END);
        if matches!(
            kind,
            SelectionKind::Target
                | SelectionKind::OwnField
                | SelectionKind::OppField
                | SelectionKind::AnyField
                | SelectionKind::DpBudget { .. }
                | SelectionKind::BreedingPermanent
        ) || (matches!(kind, SelectionKind::PlayCostBudget { .. })
            && card_choice_view.is_none()
            && has_field_valid_ids)
        {
            self.sync_new_perm_bindings_in_window();
            if kind == SelectionKind::BreedingPermanent {
                if valid_ids.len() == 1 {
                    return Ok(valid_ids[0]);
                }
            }
            // If we just declared a top-level `<Link>`, use the precomputed host permanentId.
            if let Some(host_pid) = self.pending_link_host.take() {
                if let Some(aid) = self.match_field_selection_action(
                    kind,
                    actor,
                    &valid_ids,
                    Some(actor),
                    &host_pid,
                    None,
                ) {
                    return Ok(aid);
                }
            }
            // Pre-digivolve cost reductions (e.g. BT25-087 trashing a face-down card under a Tamer)
            // log `cardsMoved { from: "digivolutionCards" }` 1-2 frames BEFORE `win_start`.
            let prompt_lo = prompt.to_ascii_lowercase();
            // `<Raid>` target-switch prompt: Aegis logs an accepted `<Raid>` exclusively as
            // `attackDeclared { redirected: true, target: { kind: "permanent", permanentId } }`.
            // Never let a declined `<Raid>` steal a later `effectTargetsSelected` (e.g. `7b211e65`).
            if prompt_lo.contains("raid") && prompt_lo.contains("switch") {
                for fi in win_start..win_end {
                    for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                        if self.consumed_events.contains(&(fi, ei)) {
                            continue;
                        }
                        if ev.get("kind").and_then(|v| v.as_str()) == Some("attackDeclared")
                            && ev.get("redirected").and_then(|v| v.as_bool()) == Some(true)
                            && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                        {
                            if let Some(tpid) = ev
                                .get("target")
                                .and_then(|t| t.get("permanentId"))
                                .and_then(|v| v.as_str())
                            {
                                let tcid = ev.get("targetCardId").and_then(|v| v.as_str());
                                if let Some(aid) = self.match_field_selection_action(
                                    kind,
                                    actor,
                                    &valid_ids,
                                    Some(1 - actor),
                                    tpid,
                                    tcid,
                                ) {
                                    self.consumed_events.insert((fi, ei));
                                    return Ok(aid);
                                }
                            }
                        }
                    }
                }
                if is_optional {
                    return Ok(sp::PASS);
                }
            }
            // Effect-granted `"may attack"` own-attacker prompt (e.g. "1 of your Digimon may attack"):
            // match `attackDeclared { seat == actor }` via `attackerPermanentId` / `attackerCardId`,
            // leaving `attackDeclared` unconsumed so the follow-up attack-target prompt can read `target`.
            let has_security_target = valid_ids.iter().any(|&id| {
                id >= sp::ATTACK_START
                    && id < sp::ATTACK_END
                    && sp::decode_attack(id).1 == sp::SECURITY_TARGET
            });
            let wants_own_attacker = prompt_lo.contains("may attack")
                || prompt_lo.contains("and attack")
                || (kind == SelectionKind::OwnField
                    && prompt_lo.contains("attack")
                    && !prompt_lo.contains("can't attack")
                    && !prompt_lo.contains("cannot attack")
                    && !prompt_lo.contains("end the attack")
                    && !prompt_lo.contains("end that attack")
                    && !prompt_lo.contains("delete"));
            if matches!(kind, SelectionKind::OwnField | SelectionKind::Target)
                && wants_own_attacker
                && !has_security_target
            {
                let skip_win_start_attack = self.game.pending_attack.is_some();
                for fi in win_start..win_end {
                    if skip_win_start_attack && fi == win_start {
                        continue;
                    }
                    for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                        if self.consumed_events.contains(&(fi, ei)) {
                            continue;
                        }
                        if ev.get("kind").and_then(|v| v.as_str()) == Some("attackDeclared")
                            && ev.get("redirected").and_then(|v| v.as_bool()) != Some(true)
                            && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                        {
                            if let Some(apid) =
                                ev.get("attackerPermanentId").and_then(|v| v.as_str())
                            {
                                let acid = ev.get("attackerCardId").and_then(|v| v.as_str());
                                if let Some(aid) = self.match_field_selection_action(
                                    kind,
                                    actor,
                                    &valid_ids,
                                    Some(actor),
                                    apid,
                                    acid,
                                ) {
                                    return Ok(aid);
                                }
                            }
                        }
                    }
                }
                // Prompts like `"Choose 1 other [SW] Digimon to gain Alliance and attack"`
                // (`EX12-056` in `cdb3f980` f=363) can grant `<Alliance>` even when the follow-up
                // attack is declined (`effectTargetsSelected` from `source_permanent`, no
                // `attackDeclared`). Check `effectTargetsSelected` from `source_permanent` before
                // declining, without falling through to unrelated earlier targets (`68d03540`).
                if prompt_lo.contains("gain") {
                    if let Some(src_ph) = source_permanent {
                        for fi in win_start..win_end {
                            for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                                if self.consumed_events.contains(&(fi, ei)) {
                                    continue;
                                }
                                if ev.get("kind").and_then(|v| v.as_str())
                                    == Some("effectTargetsSelected")
                                    && ev.get("seat").and_then(|v| v.as_u64())
                                        == Some(actor as u64)
                                {
                                    let spid = ev
                                        .get("sourcePermanentId")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("");
                                    let src_ok = !spid.is_empty()
                                        && (self
                                            .game
                                            .players
                                            .get(src_ph.player as usize)
                                            .and_then(|p| p.battle_area.get(src_ph.index as usize))
                                            .is_some_and(|ep| {
                                                self.perm_matches_engine_perm(spid, ep)
                                            })
                                            || (!self.perm_to_engine_card.contains_key(spid)
                                                && !source_card_id.is_empty()
                                                && self.rec.frames[win_start..=fi].iter().any(
                                                    |fr| {
                                                        fr.events.iter().any(|e| {
                                                            e.get("kind").and_then(|v| v.as_str())
                                                                == Some("effectTriggered")
                                                                && e.get("sourcePermanentId")
                                                                    .and_then(|v| v.as_str())
                                                                    == Some(spid)
                                                                && e.get("sourceCardId")
                                                                    .and_then(|v| v.as_str())
                                                                    == Some(source_card_id.as_str())
                                                        })
                                                    },
                                                )));
                                    if src_ok {
                                        if let Some(arr) =
                                            ev.get("targetPermanentIds").and_then(|v| v.as_array())
                                        {
                                            for p in arr {
                                                if let Some(tpid) = p.as_str() {
                                                    let tcid = find_perm_card_in_state(
                                                        &self.rec.frames[fi].state,
                                                        actor as usize,
                                                        tpid,
                                                    );
                                                    if let Some(aid) = self
                                                        .match_field_selection_action(
                                                            kind,
                                                            actor,
                                                            &valid_ids,
                                                            Some(actor),
                                                            tpid,
                                                            tcid.as_deref(),
                                                        )
                                                    {
                                                        self.consume_event(fi, ei);
                                                        return Ok(aid);
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if is_optional {
                    return Ok(sp::PASS);
                }
            }
            // Impending-deletion replacement target choice ("Choose the impending deletion this effect processes"):
            // prefer the permanent that triggered `beforeRemoval` or any candidate that survived the deletion wave.
            if prompt_lo.contains("impending deletion") {
                for fi in win_start..win_end {
                    for ev in &self.rec.frames[fi].events {
                        if ev.get("kind").and_then(|v| v.as_str()) == Some("effectTriggered")
                            && ev.get("beforeRemoval").and_then(|v| v.as_bool()) == Some(true)
                            && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                        {
                            if let Some(spid) =
                                ev.get("sourcePermanentId").and_then(|v| v.as_str())
                            {
                                let scid = ev.get("sourceCardId").and_then(|v| v.as_str());
                                if let Some(aid) = self.match_field_selection_action(
                                    kind,
                                    actor,
                                    &valid_ids,
                                    Some(actor),
                                    spid,
                                    scid,
                                ) {
                                    return Ok(aid);
                                }
                            }
                        }
                    }
                }
                if let Some(&first_id) = valid_ids.first() {
                    return Ok(first_id);
                }
            }
            let mut field_scan_start = if prompt_lo.contains("under") && prompt_lo.contains("trash") {
                win_start.saturating_sub(2)
            } else {
                win_start
            };
            let mut field_scan_end = win_end;
            let prompt_no_unsuspended = prompt_lo.replace("unsuspended", "");
            let is_cant_unsuspend_prompt = prompt_lo.contains("can't unsuspend")
                || prompt_lo.contains("cannot unsuspend");
            let is_pure_suspend_prompt = prompt_no_unsuspended.contains("suspend")
                && !prompt_no_unsuspended.contains("suspended")
                && !prompt_no_unsuspended.contains("unsuspend")
                && !prompt_lo.contains("can't suspend")
                && !prompt_lo.contains("cannot suspend")
                && !prompt_lo.contains("return")
                && !prompt_lo.contains("delete");
            // For opponent-triggered `"otherwise"` prompts (e.g. EX10-052 leave-prevention or
            // `<Recovery +1>` firing twice in one window in `ec3a3c8e`, or EX6-054 in `8589c5dd`),
            // scope the scan strictly to the next unconsumed `effectTriggered(source_card_id) ..=
            // effectResolved(source_card_id)` span so an earlier declined trigger cannot steal a
            // later trigger's deletion (and vice versa).
            if is_optional
                && prompt_lo.contains("otherwise")
                && (prompt_lo.contains("doesn't leave")
                    || prompt_lo.contains("recovery")
                    || prompt_lo.contains("top security"))
            {
                if let Some(trig_fi) = (win_start..win_end).find(|&fi| {
                    !self.consumed_otherwise_spans.contains(&fi)
                        && self.rec.frames[fi].events.iter().any(|ev| {
                            ev.get("kind").and_then(|v| v.as_str()) == Some("effectTriggered")
                                && ev.get("sourceCardId").and_then(|v| v.as_str())
                                    == Some(source_card_id.as_str())
                        })
                }) {
                    self.consumed_otherwise_spans.insert(trig_fi);
                    field_scan_start = trig_fi;
                    if let Some(res_fi) = (trig_fi..win_end).find(|&fi| {
                        self.rec.frames[fi].events.iter().any(|ev| {
                            ev.get("kind").and_then(|v| v.as_str()) == Some("effectResolved")
                                && ev.get("sourceCardId").and_then(|v| v.as_str())
                                    == Some(source_card_id.as_str())
                        })
                    }) {
                        field_scan_end = (res_fi + 1).min(win_end);
                    }
                }
            } else if (is_pure_suspend_prompt || is_cant_unsuspend_prompt)
                && !source_card_id.is_empty()
            {
                // Scope multi-clause / multi-target suspend & can't-unsuspend prompts (e.g.
                // `BT26-050` `[Main]` vs `[When Digivolving]` in `039dae66` f=175..183 and
                // `b4e06e8b` f=291..299) to the matching `effectTriggered ..= effectResolved` span
                // so `[Main]` cannot steal `[When Digivolving]`'s suspend target and `[When
                // Digivolving]` cannot scan earlier Tamer suspends or a later `attackDeclared`!
                let expect_opt_main = source_permanent.is_none()
                    && self
                        .game
                        .card_data_for_handle(source_card_handle)
                        .is_some_and(|d| d.card_kind == CardKind::Option);
                let span_matches = |ev: &Value| -> bool {
                    if ev.get("kind").and_then(|v| v.as_str()) != Some("effectTriggered")
                        || ev.get("seat").and_then(|v| v.as_u64()) != Some(actor as u64)
                        || ev.get("sourceCardId").and_then(|v| v.as_str())
                            != Some(source_card_id.as_str())
                    {
                        return false;
                    }
                    let ev_is_opt_main = ev.get("timing").and_then(|v| v.as_str())
                        == Some("OnUseOption")
                        || ev
                            .get("effectKey")
                            .and_then(|v| v.as_str())
                            .is_some_and(|k| k.ends_with("/ir-25-0"));
                    if source_permanent.is_some() && ev_is_opt_main {
                        return false;
                    }
                    if expect_opt_main && !ev_is_opt_main {
                        return false;
                    }
                    let desc_lo = ev
                        .get("description")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if desc_lo.is_empty() {
                        return true;
                    }
                    if is_cant_unsuspend_prompt {
                        desc_lo.contains("unsuspend")
                    } else {
                        desc_lo.contains("suspend") && !desc_lo.starts_with("[when digivolving] [when attacking] by returning")
                    }
                };
                let src_matches_perm = |ev: &Value| -> bool {
                    let Some(src_ph) = source_permanent else {
                        return false;
                    };
                    let Some(spid) = ev.get("sourcePermanentId").and_then(|v| v.as_str()) else {
                        return false;
                    };
                    self.game
                        .players
                        .get(src_ph.player as usize)
                        .and_then(|p| p.battle_area.get(src_ph.index as usize))
                        .is_some_and(|ep| self.perm_matches_engine_perm(spid, ep))
                };
                let track_suspend_span = is_pure_suspend_prompt && is_optional && !is_cant_unsuspend_prompt;
                if let Some(trig_fi) = (win_start..win_end)
                    .find(|&fi| {
                        (!track_suspend_span || !self.consumed_suspend_spans.contains(&fi))
                            && self.rec.frames[fi]
                                .events
                                .iter()
                                .any(|ev| span_matches(ev) && src_matches_perm(ev))
                    })
                    .or_else(|| {
                        (win_start..win_end).find(|&fi| {
                            (!track_suspend_span || !self.consumed_suspend_spans.contains(&fi))
                                && self.rec.frames[fi].events.iter().any(span_matches)
                        })
                    })
                {
                    if track_suspend_span {
                        self.consumed_suspend_spans.insert(trig_fi);
                    }
                    field_scan_start = trig_fi;
                    if let Some(res_fi) = (trig_fi..win_end).find(|&fi| {
                        self.rec.frames[fi].events.iter().any(|ev| {
                            ev.get("kind").and_then(|v| v.as_str()) == Some("effectResolved")
                                && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                                && ev.get("sourceCardId").and_then(|v| v.as_str())
                                    == Some(source_card_id.as_str())
                        })
                    }) {
                        field_scan_end = (res_fi + 1).min(win_end);
                    }
                } else if track_suspend_span
                    && (win_start..win_end).any(|fi| {
                        self.consumed_suspend_spans.contains(&fi)
                            && self.rec.frames[fi].events.iter().any(span_matches)
                    })
                {
                    // Another copy of the same optional pure-suspend trigger already consumed
                    // the only matching `effectTriggered` in this window (e.g. `3c4a73fc` two
                    // `P-245` eggs when only 1 suspended `perm-7` at f=221); decline this copy.
                    return Ok(sp::PASS);
                }
            } else if is_optional
                && kind == SelectionKind::OwnField
                && source_permanent.is_some()
                && prompt_lo.contains("digivolve")
                && !prompt_lo.contains("arts digivolve")
                && !source_card_id.is_empty()
            {
                // Scope optional effect-driven digivolve target prompts (e.g. `b4e06e8b` f=287..289
                // `BT26-091` declining its optional digivolve before f=294 `BT26-050` digivolves)
                // to the matching `effectTriggered ..= effectResolved` span so a declined digivolve
                // trigger cannot steal a later unrelated card's `digivolved` event!
                let src_matches_perm = |ev: &Value| -> bool {
                    let Some(src_ph) = source_permanent else {
                        return false;
                    };
                    let Some(spid) = ev.get("sourcePermanentId").and_then(|v| v.as_str()) else {
                        return false;
                    };
                    let Some(&ci) = self.perm_to_engine_card.get(spid) else {
                        return false;
                    };
                    self.game
                        .players
                        .get(src_ph.player as usize)
                        .and_then(|p| p.battle_area.get(src_ph.index as usize))
                        .is_some_and(|ep| ep.card_sources.iter().any(|cs| cs.card_index == ci))
                };
                let want_dna = prompt_lo.contains("dna");
                let trig_match = |fi: usize, require_perm: bool| -> bool {
                    !self.consumed_digivolve_spans.contains(&fi)
                        && self.rec.frames[fi].events.iter().any(|ev| {
                            if ev.get("kind").and_then(|v| v.as_str()) != Some("effectTriggered")
                                || ev.get("seat").and_then(|v| v.as_u64()) != Some(actor as u64)
                                || ev.get("sourceCardId").and_then(|v| v.as_str())
                                    != Some(source_card_id.as_str())
                                || (require_perm && !src_matches_perm(ev))
                            {
                                return false;
                            }
                            let desc_lo = ev
                                .get("description")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_ascii_lowercase();
                            if desc_lo.is_empty() {
                                true
                            } else if want_dna {
                                desc_lo.contains("dna")
                            } else {
                                desc_lo.contains("digivolve")
                            }
                        })
                };
                if let Some(trig_fi) = (win_start..win_end)
                    .find(|&fi| trig_match(fi, true))
                    .or_else(|| (win_start..win_end).find(|&fi| trig_match(fi, false)))
                {
                    self.consumed_digivolve_spans.insert(trig_fi);
                    field_scan_start = trig_fi;
                    if let Some(res_fi) = (trig_fi..win_end).find(|&fi| {
                        self.rec.frames[fi].events.iter().any(|ev| {
                            ev.get("kind").and_then(|v| v.as_str()) == Some("effectResolved")
                                && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                                && ev.get("sourceCardId").and_then(|v| v.as_str())
                                    == Some(source_card_id.as_str())
                        })
                    }) {
                        field_scan_end = (res_fi + 1).min(win_end);
                    }
                }
            } else if is_optional
                && (prompt_lo.starts_with("you may delete ")
                    || (kind == SelectionKind::OwnField
                        && prompt_lo.starts_with("delete ")
                        && prompt_lo.contains(" to delete ")))
                && !prompt_lo.contains("otherwise")
                && !prompt_lo.contains("return")
                && !source_card_id.is_empty()
            {
                // Scope optional delete target prompts (e.g. `94ba0963` f=346..348 `P-220`
                // declining `"You may delete 1 Digimon"` after an earlier combat deletion at
                // f=337) to the matching `effectTriggered ..= effectResolved` span.
                let src_matches_perm = |ev: &Value| -> bool {
                    let Some(src_ph) = source_permanent else {
                        return false;
                    };
                    let Some(spid) = ev.get("sourcePermanentId").and_then(|v| v.as_str()) else {
                        return false;
                    };
                    let Some(&ci) = self.perm_to_engine_card.get(spid) else {
                        return false;
                    };
                    self.game
                        .players
                        .get(src_ph.player as usize)
                        .and_then(|p| p.battle_area.get(src_ph.index as usize))
                        .is_some_and(|ep| ep.card_sources.iter().any(|cs| cs.card_index == ci))
                };
                let trig_match = |fi: usize, require_perm: bool| -> bool {
                    !self.consumed_delete_spans.contains(&fi)
                        && self.rec.frames[fi].events.iter().any(|ev| {
                            if ev.get("kind").and_then(|v| v.as_str()) != Some("effectTriggered")
                                || ev.get("seat").and_then(|v| v.as_u64()) != Some(actor as u64)
                                || ev.get("sourceCardId").and_then(|v| v.as_str())
                                    != Some(source_card_id.as_str())
                                || (require_perm && !src_matches_perm(ev))
                            {
                                return false;
                            }
                            let desc_lo = ev
                                .get("description")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_ascii_lowercase();
                            desc_lo.is_empty() || desc_lo.contains("delet")
                        })
                };
                if let Some(trig_fi) = (win_start..win_end)
                    .find(|&fi| trig_match(fi, true))
                    .or_else(|| (win_start..win_end).find(|&fi| trig_match(fi, false)))
                {
                    self.consumed_delete_spans.insert(trig_fi);
                    field_scan_start = trig_fi;
                    if let Some(res_fi) = (trig_fi..win_end).find(|&fi| {
                        self.rec.frames[fi].events.iter().any(|ev| {
                            ev.get("kind").and_then(|v| v.as_str()) == Some("effectResolved")
                                && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                                && ev.get("sourceCardId").and_then(|v| v.as_str())
                                    == Some(source_card_id.as_str())
                        })
                    }) {
                        field_scan_end = (res_fi + 1).min(win_end);
                    }
                }
            }
            // Forced-attack grant prompts (e.g. `38843591` f=150..153 `BT12-107` Laplace's Demon):
            // Aegis emits NO `effectTargetsSelected` for `BT12-107`, instead recording the grant in
            // `state.players[opp].battleArea[i].forcedAttackGrantsJson`. Diff that field BEFORE the
            // `effectTargetsSelected` scan so we never steal a later unrelated card's target!
            if prompt_lo.contains("attacks")
                && !prompt_lo.contains("can't attack")
                && !prompt_lo.contains("cannot attack")
                && !prompt_lo.contains("attack target")
            {
                for require_src_match in [true, false] {
                    if require_src_match && source_card_id.is_empty() {
                        continue;
                    }
                    for fi in field_scan_start.max(1)..field_scan_end {
                        let opp = 1 - actor;
                        let prev_ba = self.rec.frames[fi - 1]
                            .state
                            .get("players")
                            .and_then(|v| v.as_array())
                            .and_then(|a| a.get(opp as usize))
                            .and_then(|p| p.get("battleArea"))
                            .and_then(|v| v.as_array());
                        let cur_ba = self.rec.frames[fi]
                            .state
                            .get("players")
                            .and_then(|v| v.as_array())
                            .and_then(|a| a.get(opp as usize))
                            .and_then(|p| p.get("battleArea"))
                            .and_then(|v| v.as_array());
                        if let (Some(pba), Some(cba)) = (prev_ba, cur_ba) {
                            for cp in cba {
                                let pid = cp.get("permanentId").and_then(|v| v.as_str()).unwrap_or("");
                                let cur_g = cp
                                    .get("forcedAttackGrantsJson")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                if cur_g.is_empty() {
                                    continue;
                                }
                                let prev_g = pba
                                    .iter()
                                    .find(|pp| pp.get("permanentId").and_then(|v| v.as_str()) == Some(pid))
                                    .and_then(|pp| pp.get("forcedAttackGrantsJson"))
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                if cur_g != prev_g
                                    && (!require_src_match || cur_g.contains(source_card_id.as_str()))
                                {
                                    let cid = cp
                                        .get("topCard")
                                        .and_then(|t| t.get("cardId"))
                                        .and_then(|v| v.as_str());
                                    if let Some(aid) = self.match_field_selection_action(
                                        kind,
                                        actor,
                                        &valid_ids,
                                        Some(opp),
                                        pid,
                                        cid,
                                    ) {
                                        return Ok(aid);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            // Check `effectTargetsSelected`, `digivolved`, `dpModifierApplied`, `cardsMoved` (deleted/returned/trashed/fromHost), `attackDeclared`.
            let is_dedigivolve_or_trash_prompt = (prompt_lo.contains("de-digivolve")
                || prompt_lo.contains("trash"))
                && !prompt_lo.contains("delete")
                && !prompt_lo.contains("return")
                && !prompt_lo.contains("bottom");
            let is_dp_modifier_prompt = prompt_lo.contains("gets -")
                || prompt_lo.contains("gets +")
                || prompt_lo.contains("get -")
                || prompt_lo.contains("get +")
                || prompt_lo.contains("-dp")
                || prompt_lo.contains("+dp")
                || prompt_lo.contains("dp for")
                || prompt_lo.contains("dp until")
                || (prompt_lo.contains("dp")
                    && !prompt_lo.contains("delete")
                    && !prompt_lo.contains("return")
                    && !prompt_lo.contains("bottom")
                    && !prompt_lo.contains("de-digivolve"));
            // Scope DP-modifier target prompts (e.g. `85606972` `EX12-045` `-4000 DP` at f=492..494
            // after unconsumed `EX12-029` target at f=485) to the matching
            // `effectTriggered ..= effectResolved` span so they never steal an unrelated earlier
            // permanent's `effectTargetsSelected`.
            if is_dp_modifier_prompt
                && field_scan_start == win_start
                && field_scan_end == win_end
                && !source_card_id.is_empty()
            {
                let src_matches_perm = |ev: &Value| -> bool {
                    let Some(src_ph) = source_permanent else {
                        return false;
                    };
                    let Some(spid) = ev.get("sourcePermanentId").and_then(|v| v.as_str()) else {
                        return false;
                    };
                    self.game
                        .players
                        .get(src_ph.player as usize)
                        .and_then(|p| p.battle_area.get(src_ph.index as usize))
                        .is_some_and(|ep| self.perm_matches_engine_perm(spid, ep))
                };
                let dp_span_matches = |ev: &Value| -> bool {
                    if ev.get("kind").and_then(|v| v.as_str()) != Some("effectTriggered")
                        || ev.get("seat").and_then(|v| v.as_u64()) != Some(actor as u64)
                        || ev.get("sourceCardId").and_then(|v| v.as_str())
                            != Some(source_card_id.as_str())
                    {
                        return false;
                    }
                    let desc_lo = ev
                        .get("description")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    desc_lo.is_empty()
                        || (desc_lo.contains("dp")
                            && !desc_lo.contains("alliance")
                            && (!prompt_lo.contains('-') || desc_lo.contains('-')))
                };
                if let Some(trig_fi) = (win_start..win_end)
                    .find(|&fi| {
                        !self.consumed_dp_spans.contains(&fi)
                            && self.rec.frames[fi]
                                .events
                                .iter()
                                .any(|ev| dp_span_matches(ev) && src_matches_perm(ev))
                    })
                    .or_else(|| {
                        (win_start..win_end).find(|&fi| {
                            !self.consumed_dp_spans.contains(&fi)
                                && self.rec.frames[fi].events.iter().any(dp_span_matches)
                        })
                    })
                {
                    self.consumed_dp_spans.insert(trig_fi);
                    field_scan_start = trig_fi;
                    if let Some(res_fi) = (trig_fi..win_end).find(|&fi| {
                        self.rec.frames[fi].events.iter().any(|ev| {
                            ev.get("kind").and_then(|v| v.as_str()) == Some("effectResolved")
                                && ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                                && ev.get("sourceCardId").and_then(|v| v.as_str())
                                    == Some(source_card_id.as_str())
                        })
                    }) {
                        field_scan_end = (res_fi + 1).min(win_end);
                    }
                }
            }
            // For `<De-Digivolve>` prompts, Aegis emits `cardsMoved { strippedStackTops }` for the
            // de-digivolved permanent (often without a separate `effectTargetsSelected`, while a
            // sibling clause like `-6000 DP` in `85606972` f=495..500 DOES emit
            // `effectTargetsSelected` on a different permanent). Match `strippedStackTops` first!
            if prompt_lo.contains("de-digivolve") {
                for fi in field_scan_start..field_scan_end {
                    for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                        if self.consumed_events.contains(&(fi, ei)) {
                            continue;
                        }
                        if ev.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved") {
                            if let Some(st) = ev.get("strippedStackTops") {
                                let s = ev.get("seat").and_then(|v| v.as_u64()).map(|x| x as u8);
                                let ps = st
                                    .get("permanentId")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                if !ps.is_empty() {
                                    if let Some(aid) = self.match_field_selection_action(
                                        kind, actor, &valid_ids, s, ps, None,
                                    ) {
                                        self.consume_event(fi, ei);
                                        return Ok(aid);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            // If the immediately preceding `SelectHand`/`SelectTrash` just consumed a `placedUnder`
            // event for this actor, use its recorded host permanent ID for the follow-up host
            // placement prompt (e.g. `1d399ed6` f=248 `BT22-021`, f=417 `EX11-058`).
            if matches!(kind, SelectionKind::OwnField | SelectionKind::Target | SelectionKind::AnyField)
                && (prompt_lo.contains("place") || prompt_lo.contains("receive"))
                && !prompt_lo.contains("trash")
            {
                if let Some((host_actor, host_pid, host_cid)) = prev_placed_under_host.as_ref() {
                    if *host_actor == actor {
                        if let Some(aid) = self.match_field_selection_action(
                            kind,
                            actor,
                            &valid_ids,
                            Some(actor),
                            host_pid,
                            host_cid.as_deref(),
                        ) {
                            return Ok(aid);
                        }
                    }
                }
            }
            let is_end_attack_cost = is_optional
                && (prompt_lo.contains("end the attack") || prompt_lo.contains("end that attack"));
            'field_scan: for fi in field_scan_start..field_scan_end {
                for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                    let ek = ev.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                    if is_end_attack_cost
                        && matches!(ek, "securityRevealed" | "battleCompared" | "attackEnded")
                    {
                        break 'field_scan;
                    }
                    if self.consumed_events.contains(&(fi, ei)) {
                        continue;
                    }
                    let mut candidate_perms: Vec<(Option<u8>, String, Option<String>)> = Vec::new();
                    let mut keep_unconsumed = false;
                    match ek {
                        "effectTargetsSelected" => {
                            // Opponent-choice prompts ("You may delete 1 of your Digimon or Tamers
                            // (otherwise ...)", e.g. `ec3a3c8e` EX10-052) log `seat` as the effect
                            // controller (`1 - actor`) rather than the selecting player (`actor`).
                            let seat_ok = ev
                                .get("seat")
                                .and_then(|v| v.as_u64())
                                .is_none_or(|s| {
                                    s == actor as u64
                                        || (prompt_lo.contains("otherwise")
                                            && s == (1 - actor) as u64)
                                });
                            if !seat_ok {
                                continue;
                            }
                            // Never let a `<De-Digivolve>` prompt from one permanent (e.g.
                            // `68d03540` f=269 `EX12-056` `perm-17`) steal a later
                            // `effectTargetsSelected` emitted by a DIFFERENT live permanent
                            // (e.g. `f=278` `EX12-029` `perm-8`).
                            if prompt_lo.contains("de-digivolve") {
                                if let (Some(src_ph), Some(ev_spid)) = (
                                    source_permanent,
                                    ev.get("sourcePermanentId").and_then(|v| v.as_str()),
                                ) {
                                    if src_ph.player == actor {
                                        if let (Some(src_ep), Some(&ev_ci)) = (
                                            self.game.players[actor as usize]
                                                .battle_area
                                                .get(src_ph.index as usize),
                                            self.perm_to_engine_card.get(ev_spid),
                                        ) {
                                            let ev_live_on_actor = self.game.players[actor as usize]
                                                .battle_area
                                                .iter()
                                                .any(|ep| {
                                                    ep.card_sources
                                                        .iter()
                                                        .any(|cs| cs.card_index == ev_ci)
                                                });
                                            let same_perm = src_ep
                                                .card_sources
                                                .iter()
                                                .any(|cs| cs.card_index == ev_ci);
                                            if ev_live_on_actor && !same_perm {
                                                continue;
                                            }
                                        }
                                    }
                                }
                            }
                            // Never let one card's field prompt (e.g. `1d399ed6` f=483 `EX12-065`
                            // whose removal was prevented before emitting `effectTargetsSelected`)
                            // steal a later `effectTargetsSelected` emitted by a DIFFERENT card's
                            // `effectTriggered` on `sourcePermanentId` (e.g. f=497..499 `EX12-062`).
                            if !source_card_id.is_empty() {
                                if let Some(ev_spid) =
                                    ev.get("sourcePermanentId").and_then(|v| v.as_str())
                                {
                                    let latest_trig_cid = (win_start..=fi).rev().find_map(|tf| {
                                        self.rec.frames[tf].events.iter().rev().find_map(|te| {
                                            if te.get("kind").and_then(|v| v.as_str())
                                                == Some("effectTriggered")
                                                && te
                                                    .get("sourcePermanentId")
                                                    .and_then(|v| v.as_str())
                                                    == Some(ev_spid)
                                            {
                                                te.get("sourceCardId").and_then(|v| v.as_str())
                                            } else {
                                                None
                                            }
                                        })
                                    });
                                    if let Some(tcid) = latest_trig_cid {
                                        if tcid != source_card_id.as_str() {
                                            // Only skip if `source_card_id` is NOT anywhere in
                                            // `ev_spid`'s stack at `fi` (or `fi - 1`), so
                                            // inherited/top-card effects sharing a permanent stack
                                            // are never falsely excluded.
                                            let in_ev_stack = [fi, fi.saturating_sub(1)].iter().any(|&sf| {
                                                self.rec.frames[sf]
                                                    .state
                                                    .get("players")
                                                    .and_then(|v| v.as_array())
                                                    .and_then(|a| a.get(actor as usize))
                                                    .and_then(|p| p.get("battleArea"))
                                                    .and_then(|v| v.as_array())
                                                    .and_then(|ba| {
                                                        ba.iter().find(|perm| {
                                                            perm.get("permanentId")
                                                                .and_then(|v| v.as_str())
                                                                == Some(ev_spid)
                                                        })
                                                    })
                                                    .is_some_and(|perm| {
                                                        perm.get("topCard")
                                                            .and_then(|t| t.get("cardId"))
                                                            .and_then(|v| v.as_str())
                                                            == Some(source_card_id.as_str())
                                                            || perm
                                                                .get("stack")
                                                                .and_then(|v| v.as_array())
                                                                .is_some_and(|st| {
                                                                    st.iter().any(|c| {
                                                                        c.get("cardId")
                                                                            .and_then(|v| v.as_str())
                                                                            == Some(source_card_id.as_str())
                                                                    })
                                                                })
                                                    })
                                            });
                                            if !in_ev_stack {
                                                continue;
                                            }
                                        }
                                    }
                                }
                            }
                            // If this is a `"Suspend ..."` prompt (e.g. EX12-063 "Suspend 1 ...
                            // Then 1 can't unsuspend", or `5dcd02d7` BT25-058 "You may suspend 1 ...
                            // Then 1 can't unsuspend") and frame `fi` has NO `unsuspended -> suspended`
                            // event:
                            // - For OPTIONAL pure-suspend prompts (`5dcd02d7` f=266), require an
                            //   actual `unsuspended -> suspended` move or `isSuspended` flip
                            //   (`false -> true`) on one of the targets — otherwise `continue` so
                            //   the follow-up mandatory `"can't unsuspend"` prompt keeps
                            //   `effectTargetsSelected` and the optional suspend cleanly declines!
                            // - For MANDATORY pure-suspend prompts targeting an already-suspended
                            //   permanent, keep `effectTargetsSelected` unconsumed for the follow-up.
                            if is_pure_suspend_prompt && fi > 0 {
                                let has_suspend_flip = self.rec.frames[fi].events.iter().any(|e2| {
                                    e2.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                                        && e2.get("from").and_then(|v| v.as_str())
                                            == Some("unsuspended")
                                        && e2.get("to").and_then(|v| v.as_str())
                                            == Some("suspended")
                                });
                                if !has_suspend_flip {
                                    if is_optional {
                                        let any_state_flipped = ev
                                            .get("targetPermanentIds")
                                            .and_then(|v| v.as_array())
                                            .is_some_and(|arr| {
                                                arr.iter().any(|p| {
                                                    let Some(ps) = p.as_str() else {
                                                        return false;
                                                    };
                                                    let is_susp_at = |fidx: usize| -> Option<bool> {
                                                        self.rec.frames[fidx]
                                                            .state
                                                            .get("players")
                                                            .and_then(|v| v.as_array())?
                                                            .iter()
                                                            .find_map(|pl| {
                                                                pl.get("battleArea")
                                                                    .and_then(|v| v.as_array())?
                                                                    .iter()
                                                                    .find(|perm| {
                                                                        perm.get("permanentId")
                                                                            .and_then(|v| v.as_str())
                                                                            == Some(ps)
                                                                    })
                                                                    .and_then(|perm| {
                                                                        perm.get("isSuspended")
                                                                            .and_then(|v| v.as_bool())
                                                                    })
                                                            })
                                                    };
                                                    let was = is_susp_at(fi - 1).unwrap_or(true);
                                                    let now = is_susp_at(fi).unwrap_or(false)
                                                        || (fi + 1 < field_scan_end
                                                            && is_susp_at(fi + 1).unwrap_or(false));
                                                    !was && now
                                                })
                                            });
                                        if !any_state_flipped {
                                            continue;
                                        }
                                    }
                                    let all_already_susp = ev
                                        .get("targetPermanentIds")
                                        .and_then(|v| v.as_array())
                                        .is_some_and(|arr| {
                                            !arr.is_empty()
                                                && arr.iter().all(|p| {
                                                    let Some(ps) = p.as_str() else {
                                                        return false;
                                                    };
                                                    self.rec.frames[fi - 1]
                                                        .state
                                                        .get("players")
                                                        .and_then(|v| v.as_array())
                                                        .is_some_and(|pls| {
                                                            pls.iter().any(|pl| {
                                                                pl.get("battleArea")
                                                                    .and_then(|v| v.as_array())
                                                                    .is_some_and(|ba| {
                                                                        ba.iter().any(|perm| {
                                                                            perm.get("permanentId")
                                                                                .and_then(|v| v.as_str())
                                                                                == Some(ps)
                                                                                && perm
                                                                                    .get("isSuspended")
                                                                                    .and_then(|v| v.as_bool())
                                                                                    == Some(true)
                                                                        })
                                                                    })
                                                            })
                                                        })
                                                })
                                        });
                                    if all_already_susp {
                                        keep_unconsumed = true;
                                    }
                                }
                            }
                            if let Some(arr) = ev.get("targetPermanentIds").and_then(|v| v.as_array()) {
                                let is_opp_choice_own =
                                    prompt_lo.contains("otherwise") && prompt_lo.contains("of your ");
                                for p in arr {
                                    if let Some(ps) = p.as_str() {
                                        let mut hint_s = if is_opp_choice_own {
                                            Some(actor)
                                        } else {
                                            match kind {
                                                SelectionKind::OwnField => Some(actor),
                                                SelectionKind::OppField
                                                | SelectionKind::DpBudget { .. }
                                                | SelectionKind::PlayCostBudget { .. } => {
                                                    Some(1 - actor)
                                                }
                                                _ => None,
                                            }
                                        };
                                        let cid_h = if let Some(s) = hint_s {
                                            find_perm_card_in_state(
                                                &self.rec.frames[fi.saturating_sub(1)].state,
                                                s as usize,
                                                ps,
                                            )
                                            .or_else(|| {
                                                find_perm_card_in_state(
                                                    &self.rec.frames[fi].state,
                                                    s as usize,
                                                    ps,
                                                )
                                            })
                                        } else {
                                            // For `Target` / `AnyField`, look up across both seats
                                            // so mid-window permanents still get `seat_hint` + `cid`.
                                            let mut found: Option<(u8, String)> = None;
                                            for s in [1 - actor, actor] {
                                                if let Some(c) = find_perm_card_in_state(
                                                    &self.rec.frames[fi.saturating_sub(1)].state,
                                                    s as usize,
                                                    ps,
                                                )
                                                .or_else(|| {
                                                    find_perm_card_in_state(
                                                        &self.rec.frames[fi].state,
                                                        s as usize,
                                                        ps,
                                                    )
                                                }) {
                                                    found = Some((s, c));
                                                    break;
                                                }
                                            }
                                            if let Some((s, c)) = found {
                                                hint_s = Some(s);
                                                Some(c)
                                            } else {
                                                None
                                            }
                                        };
                                        candidate_perms.push((hint_s, ps.to_string(), cid_h));
                                    }
                                }
                            }
                        }
                        "effectTriggered"
                            if kind == SelectionKind::OwnField
                                && !source_card_id.is_empty()
                                && ev
                                    .get("activatedBy")
                                    .and_then(|ab| ab.get("cardId"))
                                    .and_then(|v| v.as_str())
                                    == Some(source_card_id.as_str())
                                && ev.get("seat").and_then(|v| v.as_u64())
                                    == Some(actor as u64) =>
                        {
                            // Borrowed-effect activation (e.g. `2de04426` f=179 `BT24-102`
                            // activating `BT26-081` `perm-7` via `activatedBy: { cardId }`).
                            if let Some(spid) =
                                ev.get("sourcePermanentId").and_then(|v| v.as_str())
                            {
                                let scid = ev
                                    .get("sourceCardId")
                                    .and_then(|v| v.as_str())
                                    .map(|s| s.to_string());
                                candidate_perms.push((Some(actor), spid.to_string(), scid));
                                keep_unconsumed = true;
                            }
                        }
                        "digivolved" if fi > win_start && prompt_lo.contains("digivolve") => {
                            let s = ev.get("seat").and_then(|v| v.as_u64()).map(|x| x as u8);
                            if let Some(ps) = ev.get("permanentId").and_then(|v| v.as_str()) {
                                // Populate pre-digivolve cardId hint so permanents played mid-window
                                // (e.g. EX13-066 Arts Digivolve onto a just-played Sistermon) match
                                // even before `sync_perm_bindings` runs on the next top-level action.
                                let cid_h = s.and_then(|seat| {
                                    find_perm_card_in_state(
                                        &self.rec.frames[fi.saturating_sub(1)].state,
                                        seat as usize,
                                        ps,
                                    )
                                });
                                candidate_perms.push((s, ps.to_string(), cid_h));
                                keep_unconsumed = true;
                            }
                        }
                        "dpModifierApplied" if is_dp_modifier_prompt => {
                            if let Some(ps) = ev.get("permanentId").and_then(|v| v.as_str()) {
                                candidate_perms.push((None, ps.to_string(), None));
                            }
                        }
                        "stackTopResolved" if is_dedigivolve_or_trash_prompt => {
                            if let Some(ps) = ev.get("permanentId").and_then(|v| v.as_str()) {
                                candidate_perms.push((None, ps.to_string(), None));
                            }
                        }
                        "battleCompared" if !prompt_lo.contains("delete") => {
                            // For `"This Digimon may battle 1 of your opponent's Digimon"` (e.g.
                            // `5dcd02d7` f=326 `BT25-058` `perm-17` declined before f=332 `BT25-020`
                            // battled with `perm-14`), skip any `battleCompared` whose attacker is a
                            // DIFFERENT live permanent than `source_permanent`!
                            if prompt_lo.contains("this digimon") && prompt_lo.contains("battle") {
                                if let (Some(src_ph), Some(atk_pid)) = (
                                    source_permanent,
                                    ev.get("attackerPermanentId").and_then(|v| v.as_str()),
                                ) {
                                    if src_ph.player == actor {
                                        if let (Some(src_ep), Some(&atk_ci)) = (
                                            self.game.players[actor as usize]
                                                .battle_area
                                                .get(src_ph.index as usize),
                                            self.perm_to_engine_card.get(atk_pid),
                                        ) {
                                            let atk_live = self.game.players[actor as usize]
                                                .battle_area
                                                .iter()
                                                .any(|ep| {
                                                    ep.card_sources
                                                        .iter()
                                                        .any(|cs| cs.card_index == atk_ci)
                                                });
                                            let same_perm = src_ep
                                                .card_sources
                                                .iter()
                                                .any(|cs| cs.card_index == atk_ci);
                                            if atk_live && !same_perm {
                                                continue;
                                            }
                                        }
                                    }
                                }
                            }
                            if kind != SelectionKind::OppField {
                                if let Some(ps) = ev.get("attackerPermanentId").and_then(|v| v.as_str()) {
                                    let cid_h = ev
                                        .get("effectBattle")
                                        .and_then(|eb| eb.get("attackerCardId"))
                                        .and_then(|v| v.as_str())
                                        .map(|s| s.to_string())
                                        .or_else(|| {
                                            find_perm_card_in_state(
                                                &self.rec.frames[fi].state,
                                                actor as usize,
                                                ps,
                                            )
                                        });
                                    candidate_perms.push((Some(actor), ps.to_string(), cid_h));
                                }
                            }
                            if let Some(ps) = ev.get("defenderPermanentId").and_then(|v| v.as_str()) {
                                let cid_h = ev
                                    .get("effectBattle")
                                    .and_then(|eb| eb.get("defenderCardId"))
                                    .and_then(|v| v.as_str())
                                    .map(|s| s.to_string())
                                    .or_else(|| {
                                        find_perm_card_in_state(
                                            &self.rec.frames[fi].state,
                                            (1 - actor) as usize,
                                            ps,
                                        )
                                    });
                                candidate_perms.push((Some(1 - actor), ps.to_string(), cid_h));
                            }
                            keep_unconsumed = true;
                        }
                        "attackDeclared" if fi >= win_start && prompt_lo.contains("attack") => {
                            if kind == SelectionKind::OwnField {
                                if ev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64) {
                                    if let Some(apid) =
                                        ev.get("attackerPermanentId").and_then(|v| v.as_str())
                                    {
                                        let acid = ev
                                            .get("attackerCardId")
                                            .and_then(|v| v.as_str())
                                            .map(|s| s.to_string());
                                        candidate_perms.push((Some(actor), apid.to_string(), acid));
                                        keep_unconsumed = true;
                                    }
                                }
                            } else {
                            if ev.get("seat").and_then(|v| v.as_u64()) != Some(actor as u64) {
                                continue;
                            }
                            let apid = ev.get("attackerPermanentId").and_then(|v| v.as_str());
                            let acid = ev.get("attackerCardId").and_then(|v| v.as_str());
                            // Verify the `attackDeclared` attacker matches the specific attacker
                            // slot encoded in `aid` so a declined `"Attack with this Digimon?"`
                            // (e.g. `68d03540` f=121..124 `EX12-029` on `perm-3`) cannot steal a
                            // later `attackDeclared` from a DIFFERENT Digimon (`f=134` `perm-8`)!
                            let atk_slot_ok = |aid: u16| -> bool {
                                let atk_slot = sp::decode_attack(aid).0 as usize;
                                let Some(ep) =
                                    self.game.players[actor as usize].battle_area.get(atk_slot)
                                else {
                                    return false;
                                };
                                if let Some(pid) = apid {
                                    if self.perm_to_engine_card.contains_key(pid) {
                                        return self.perm_matches_engine_perm(pid, ep);
                                    }
                                }
                                if let Some(c) = acid {
                                    return ep.top_card().card_id(&self.game.card_data) == c;
                                }
                                true
                            };
                            let target_obj = ev.get("target");
                            let t_kind = target_obj.and_then(|t| t.get("kind")).and_then(|v| v.as_str());
                            if t_kind == Some("player") {
                                if let Some(&sec_aid) = valid_ids.iter().find(|&&id| {
                                    id >= sp::ATTACK_START
                                        && id < sp::ATTACK_END
                                        && sp::decode_attack(id).1 == sp::SECURITY_TARGET
                                        && atk_slot_ok(id)
                                }) {
                                    self.consumed_events.insert((fi, ei));
                                    return Ok(sec_aid);
                                }
                            } else if let Some(tpid) = target_obj.and_then(|t| t.get("permanentId")).and_then(|v| v.as_str()) {
                                let tcid = ev.get("targetCardId").and_then(|v| v.as_str());
                                // Effect-granted attacks into an opponent Digimon (e.g. "Attack with
                                // this Digimon?") encode targets as `encode_attack(attacker_slot, target_slot)`
                                // for arbitrary `attacker_slot > 0`, so match by decoded target slot first!
                                if let Some(tslot) = self.find_engine_battle_slot(1 - actor, tpid, tcid) {
                                    if let Some(&atk_aid) = valid_ids.iter().find(|&&id| {
                                        id >= sp::ATTACK_START
                                            && id < sp::ATTACK_END
                                            && sp::decode_attack(id).1 == tslot as u16
                                            && atk_slot_ok(id)
                                    }) {
                                        self.consumed_events.insert((fi, ei));
                                        return Ok(atk_aid);
                                    }
                                }
                                if valid_ids.iter().any(|&id| {
                                    !(sp::ATTACK_START..sp::ATTACK_END).contains(&id)
                                        || atk_slot_ok(id)
                                }) {
                                    candidate_perms.push((
                                        Some(1 - actor),
                                        tpid.to_string(),
                                        tcid.map(|s| s.to_string()),
                                    ));
                                }
                            }
                            }
                        }
                        "cardPlayed" if fi > win_start && ev.get("mechanic").and_then(|v| v.as_str()) == Some("dna") => {
                            if fi > 0 {
                                let boards_before = extract_boards(&self.rec.frames[fi - 1].state);
                                let boards_after = extract_boards(&self.rec.frames[fi].state);
                                let after_ids: HashSet<&str> = boards_after[actor as usize]
                                    .iter()
                                    .map(|(p, _)| p.as_str())
                                    .collect();
                                for (pid, cid) in &boards_before[actor as usize] {
                                    if !after_ids.contains(pid.as_str()) {
                                        candidate_perms.push((Some(actor), pid.clone(), Some(cid.clone())));
                                    }
                                }
                            }
                            if let Some(srcs) = ev.get("sourceCardIds").and_then(|v| v.as_array()) {
                                for s in srcs {
                                    if let Some(cid) = s.as_str() {
                                        candidate_perms.push((Some(actor), String::new(), Some(cid.to_string())));
                                    }
                                }
                            }
                            keep_unconsumed = true;
                        }
                        "cardsMoved" => {
                            let is_return_not_delete = (prompt_lo.contains("return")
                                || prompt_lo.contains("bottom of the deck")
                                || prompt_lo.contains("top of the deck"))
                                && !prompt_lo.contains("delete");
                            let is_battle_not_delete = prompt_lo.contains("battle")
                                && !prompt_lo.contains("delete");
                            let is_delete_not_return = prompt_lo.contains("delete")
                                && !prompt_lo.contains("return")
                                && !prompt_lo.contains("bottom")
                                && !prompt_lo.contains("hand");
                            let is_trash_under_tamer =
                                prompt_lo.contains("under") && prompt_lo.contains("trash");
                            for key in ["deletedPermanents", "returnedPermanents", "trashedPermanents"] {
                                // Never let a leave-replacement cost deletion (e.g. `1c2a21ac`
                                // f=227 `EX9-032` deleting `perm-1` to protect `perm-12`) steal a
                                // `"return to the bottom of the deck"` prompt, nor let the battle
                                // deletion aftermath of a different Digimon (`5dcd02d7` f=333)
                                // steal `"This Digimon may battle 1 of your opponent's Digimon"`!
                                if key == "deletedPermanents"
                                    && (is_return_not_delete || is_battle_not_delete)
                                {
                                    continue;
                                }
                                // Conversely, never let an opponent's bounce (`returnedPermanents`,
                                // e.g. `cdb3f980` f=126 `EX12-034` bottom-decking `perm-12`) steal
                                // an optional `"Delete 1 of your Digimon"` prompt!
                                if key == "returnedPermanents" && is_delete_not_return {
                                    continue;
                                }
                                if let Some(arr) = ev.get(key).and_then(|v| v.as_array()) {
                                    for item in arr {
                                        let s = item.get("seat").and_then(|v| v.as_u64()).map(|x| x as u8);
                                        let ps = item.get("permanentId").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                        let cid = item.get("cardId").and_then(|v| v.as_str()).map(|x| x.to_string());
                                        if !ps.is_empty() {
                                            candidate_perms.push((s, ps, cid));
                                        }
                                    }
                                }
                            }
                            if is_dedigivolve_or_trash_prompt {
                                if let Some(st) = ev.get("strippedStackTops") {
                                    let s = ev.get("seat").and_then(|v| v.as_u64()).map(|x| x as u8);
                                    let ps = st.get("permanentId").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                    if !ps.is_empty() {
                                        candidate_perms.push((s, ps, None));
                                    }
                                }
                            }
                            // `<De-Digivolve>` emits `strippedStackTops` (never `from: "digivolutionCards"`),
                            // and pure permanent-deletion prompts never come from `fromHost` source-trash
                            // (`to: "trash"`, e.g. `1d399ed6` f=205 `BT26-018` `fromHost` vs declined
                            // `EX12-065`), while STILL allowing `<Decode>` `fromHost` (`to: "battleArea"`,
                            // e.g. `38843591` f=320 `BT7-107` deleting `EX12-035`).
                            let is_from_host_trash =
                                ev.get("to").and_then(|v| v.as_str()) == Some("trash");
                            let allows_from_host = !prompt_lo.contains("de-digivolve")
                                && !(is_delete_not_return
                                    && is_from_host_trash
                                    && !prompt_lo.contains("digivolution")
                                    && !prompt_lo.contains("source")
                                    && !prompt_lo.contains("under")
                                    && !prompt_lo.contains("trash"));
                            if allows_from_host {
                                if let Some(fh) = ev.get("fromHost") {
                                    let max_uses = ev
                                        .get("instanceIds")
                                        .and_then(|v| v.as_array())
                                        .map(|a| a.len())
                                        .unwrap_or(1)
                                        .max(1);
                                    let used =
                                        *self.from_host_uses.get(&(fi, ei)).unwrap_or(&0);
                                    if used < max_uses {
                                        let s = ev.get("fromSeat").and_then(|v| v.as_u64()).map(|x| x as u8);
                                        let ps = fh.get("permanentId").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                        let cid = fh.get("hostCardId").and_then(|v| v.as_str()).map(|x| x.to_string());
                                        if !ps.is_empty() {
                                            candidate_perms.push((s, ps, cid));
                                            // Keep `consumed_events` open so follow-up `SourceMulti` /
                                            // `Source` can still read `cardIds`, while tracking per-card
                                            // uses in `from_host_uses` so multi-card Tamer trash costs
                                            // (`f834e39e`, `07a77853`) work and single-card events cannot
                                            // leak into later optional prompts (`039dae66` ST24-11).
                                            keep_unconsumed = true;
                                        }
                                    }
                                }
                            }
                            if is_trash_under_tamer {
                                // Only `fromHost` / `effectTargetsSelected` can satisfy a
                                // `"Choose a Tamer to trash a face-down card from under"` prompt.
                                // Skip unrelated `placedUnder` / orientation events.
                                // (candidate_perms already holds `fromHost` if present above.)
                            } else {
                            if !is_delete_not_return
                                && (prompt_lo.contains("place")
                                    || prompt_lo.contains("under")
                                    || prompt_lo.contains("digivolution"))
                            {
                                if let Some(pu) = ev.get("placedUnder") {
                                    let ps = pu.get("permanentId").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                    if !ps.is_empty() {
                                        candidate_perms.push((None, ps, None));
                                        keep_unconsumed = true;
                                    }
                                }
                            }
                            let frm = ev.get("from").and_then(|v| v.as_str());
                            let to = ev.get("to").and_then(|v| v.as_str());
                            if frm == Some("battleArea") && to == Some("battleArea") && fi > 0 {
                                if let Some(dst_pid) = find_under_tamer_diff(
                                    &self.rec.frames[fi - 1].state,
                                    &self.rec.frames[fi].state,
                                    actor as usize,
                                ) {
                                    candidate_perms.push((Some(actor), dst_pid, None));
                                }
                            }
                            if frm == Some("battleArea")
                                && matches!(to, Some("security" | "securityTop" | "securityBottom"))
                                && prompt_lo.contains("security")
                                && fi > 0
                            {
                                let boards_before = extract_boards(&self.rec.frames[fi - 1].state);
                                let boards_after = extract_boards(&self.rec.frames[fi].state);
                                for s in 0..2 {
                                    let after_ids: HashSet<&str> = boards_after[s]
                                        .iter()
                                        .map(|(p, _)| p.as_str())
                                        .collect();
                                    for (pid, cid) in &boards_before[s] {
                                        if !after_ids.contains(pid.as_str()) {
                                            candidate_perms.push((Some(s as u8), pid.clone(), Some(cid.clone())));
                                        }
                                    }
                                }
                            }
                            if to == Some("linkedCards") && fi > 0 {
                                if let Some(host_pid) = find_link_host_diff(
                                    &self.rec.frames[fi - 1].state,
                                    &self.rec.frames[fi].state,
                                    actor as usize,
                                ) {
                                    candidate_perms.push((Some(actor), host_pid, None));
                                }
                            }
                            // Only match orientation-flip `cardsMoved` when the prompt is actually
                            // about suspending/unsuspending/changing orientation — OR is a verb-less
                            // `OwnField` selection whose effect suspends the chosen Digimon (e.g.
                            // `2de04426` f=178 BT24-102 "Choose 1 of your Olympos XII Digimon").
                            // NEVER let a sibling `unsuspended -> suspended` steal a follow-up
                            // `can't unsuspend` prompt targeting a different permanent (`b8df3f77`).
                            let is_cant_unsuspend = prompt_lo.contains("can't unsuspend")
                                || prompt_lo.contains("cannot unsuspend");
                            let is_verbless_own_field = kind == SelectionKind::OwnField
                                && !is_cant_unsuspend
                                && !prompt_lo.contains("delete")
                                && !prompt_lo.contains("return")
                                && !prompt_lo.contains("attack")
                                && !prompt_lo.contains("unsuspend")
                                && !prompt_lo.contains("trash")
                                && !prompt_lo.contains("place")
                                && !prompt_lo.contains("digivolve")
                                && !prompt_lo.contains("battle")
                                && !prompt_lo.contains("dp");
                            let wants_suspend = !is_cant_unsuspend
                                && ((prompt_no_unsuspended.contains("suspend")
                                    || prompt_lo.contains("orientation"))
                                    && !prompt_no_unsuspended.contains("unsuspend")
                                    || is_verbless_own_field);
                            let wants_unsuspend = !is_cant_unsuspend
                                && (prompt_no_unsuspended.contains("unsuspend")
                                    || prompt_lo.contains("orientation"));
                            if (wants_suspend && frm == Some("unsuspended") && to == Some("suspended"))
                                || (wants_unsuspend
                                    && frm == Some("suspended")
                                    && to == Some("unsuspended"))
                            {
                                if let Some(arr) = ev.get("instanceIds").and_then(|v| v.as_array()) {
                                    for item in arr {
                                        if let Some(ps) = item.as_str() {
                                            candidate_perms.push((None, ps.to_string(), None));
                                        }
                                    }
                                }
                            }
                            }
                        }
                        _ => {}
                    }

                    let effective_kind = if kind == SelectionKind::OppField
                        && prompt_lo.contains("otherwise")
                        && prompt_lo.contains("of your ")
                    {
                        SelectionKind::OwnField
                    } else {
                        kind
                    };
                    for (seat_hint, pid, cid_hint) in candidate_perms {
                        if let Some(aid) =
                            self.match_field_selection_action(effective_kind, actor, &valid_ids, seat_hint, &pid, cid_hint.as_deref())
                        {
                            if ek == "cardsMoved" && ev.get("fromHost").is_some() {
                                *self.from_host_uses.entry((fi, ei)).or_insert(0) += 1;
                            }
                            if !keep_unconsumed {
                                self.consume_event(fi, ei);
                                // If `effectTargetsSelected` shares a frame with a `cardsMoved`
                                // for the same permanent (e.g. `unsuspended -> suspended` or
                                // `fromHost: { permanentId: pid }`), consume that sibling too so it
                                // cannot leak into the next selection (e.g. `039dae66` ST24-11),
                                // incrementing `from_host_uses` by 1 (not exhausting multi-card
                                // `fromHost` events like `f834e39e` f=177).
                                if ek == "effectTargetsSelected" {
                                    for (ei2, ev2) in self.rec.frames[fi].events.iter().enumerate() {
                                        if ei2 != ei
                                            && ev2.get("kind").and_then(|v| v.as_str())
                                                == Some("cardsMoved")
                                        {
                                            if ev2
                                                .get("instanceIds")
                                                .and_then(|v| v.as_array())
                                                .is_some_and(|a| {
                                                    a.len() == 1
                                                        && a[0].as_str() == Some(pid.as_str())
                                                })
                                            {
                                                self.consume_event(fi, ei2);
                                            }
                                            if ev2
                                                .get("fromHost")
                                                .and_then(|h| h.get("permanentId"))
                                                .and_then(|v| v.as_str())
                                                == Some(pid.as_str())
                                            {
                                                *self.from_host_uses.entry((fi, ei2)).or_insert(0) += 1;
                                            }
                                        }
                                    }
                                }
                            }
                            return Ok(aid);
                        }
                    }
                }
            }
            // State-diff fallback for permanent property changes that Aegis doesn't emit dedicated events for:
            // DP changes (`currentDP`), lock modifiers (`cannotUnsuspend`/`cannotAttack`/`cannotBlock`/`cannotSuspend`),
            // suspend (`isSuspended`), and placing under a Tamer (`stack.len()`).
            if win_start < win_end {
                let diff_field: Option<&str> = if prompt_lo.contains("can't unsuspend") || prompt_lo.contains("cannot unsuspend") {
                    Some("cannotUnsuspend")
                } else if prompt_lo.contains("can't attack") || prompt_lo.contains("cannot attack") {
                    Some("cannotAttack")
                } else if prompt_lo.contains("can't block") || prompt_lo.contains("cannot block") {
                    Some("cannotBlock")
                } else if prompt_lo.contains("can't suspend") || prompt_lo.contains("cannot suspend") {
                    Some("cannotSuspend")
                } else if prompt_lo.contains("isn't affected") || prompt_lo.contains("unaffected") {
                    Some("immuneToOpponentDigimonEffects")
                } else if prompt_lo.contains("dp") {
                    Some("currentDP")
                } else if prompt_lo.contains("place") && prompt_lo.contains("under") {
                    Some("stack_grow")
                } else if prompt_lo.contains("suspend") {
                    Some("isSuspended")
                } else {
                    None
                };
                if let Some(df) = diff_field {
                    let seats_to_check: Vec<u8> = match kind {
                        SelectionKind::OwnField => vec![actor],
                        SelectionKind::OppField | SelectionKind::DpBudget { .. } | SelectionKind::PlayCostBudget { .. } => {
                            vec![1 - actor]
                        }
                        _ => vec![actor, 1 - actor],
                    };
                    let state_diff_end = if df == "cannotUnsuspend" {
                        (field_scan_end + 1).min(win_end)
                    } else {
                        field_scan_end
                    };
                    for fi in field_scan_start.max(1)..state_diff_end {
                        // Never let an already-consumed `cardsMoved` frame (`placedUnder` or
                        // `unsuspended -> suspended`) re-trigger via state-diff on a second copy's
                        // OPTIONAL prompt (e.g. `87352cd5` EX11-065 copy 2), while still letting
                        // mandatory follow-up host selections (e.g. `ST24-04` / `EX13-026` Tamer
                        // pick right after `SelectReveal`) inspect `stack_grow`.
                        if is_optional
                            && df == "stack_grow"
                            && self.rec.frames[fi].events.iter().enumerate().any(|(ei, ev)| {
                                ev.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                                    && ev.get("placedUnder").is_some()
                                    && (self.consumed_events.contains(&(fi, ei))
                                        || self.consumed_sub_items.contains(&(fi, ei, 0)))
                            })
                        {
                            continue;
                        }
                        if is_optional
                            && df == "isSuspended"
                            && self.rec.frames[fi].events.iter().enumerate().any(|(ei, ev)| {
                                ev.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                                    && ev.get("from").and_then(|v| v.as_str()) == Some("unsuspended")
                                    && ev.get("to").and_then(|v| v.as_str()) == Some("suspended")
                                    && self.consumed_events.contains(&(fi, ei))
                            })
                        {
                            continue;
                        }
                        for &s in &seats_to_check {
                            let prev_ba = self.rec.frames[fi - 1]
                                .state
                                .get("players")
                                .and_then(|v| v.as_array())
                                .and_then(|a| a.get(s as usize))
                                .and_then(|p| p.get("battleArea"))
                                .and_then(|v| v.as_array());
                            let cur_ba = self.rec.frames[fi]
                                .state
                                .get("players")
                                .and_then(|v| v.as_array())
                                .and_then(|a| a.get(s as usize))
                                .and_then(|p| p.get("battleArea"))
                                .and_then(|v| v.as_array());
                            if let (Some(pba), Some(cba)) = (prev_ba, cur_ba) {
                                for cp in cba {
                                    let pid = cp.get("permanentId").and_then(|v| v.as_str()).unwrap_or("");
                                    let prev_perm = pba
                                        .iter()
                                        .find(|pp| pp.get("permanentId").and_then(|v| v.as_str()) == Some(pid));
                                    let changed = match df {
                                        "currentDP" => {
                                            let c = cp.get("currentDP").and_then(|v| v.as_i64());
                                            let p = prev_perm.and_then(|pp| pp.get("currentDP")).and_then(|v| v.as_i64());
                                            c.is_some() && p.is_some() && c != p
                                        }
                                        "stack_grow" => {
                                            let c = cp.get("stack").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
                                            let p = prev_perm
                                                .and_then(|pp| pp.get("stack"))
                                                .and_then(|v| v.as_array())
                                                .map(|a| a.len())
                                                .unwrap_or(0);
                                            c > p
                                        }
                                        bool_key => {
                                            let c = cp.get(bool_key).and_then(|v| v.as_bool()).unwrap_or(false);
                                            let p = prev_perm
                                                .and_then(|pp| pp.get(bool_key))
                                                .and_then(|v| v.as_bool())
                                                .unwrap_or(false);
                                            let is_attack_suspend = bool_key == "isSuspended"
                                                && self.rec.frames[fi].events.iter().any(|ev| {
                                                    ev.get("kind").and_then(|v| v.as_str())
                                                        == Some("attackDeclared")
                                                        && ev
                                                            .get("attackerPermanentId")
                                                            .and_then(|v| v.as_str())
                                                            == Some(pid)
                                                });
                                            c && !p && !is_attack_suspend
                                        }
                                    };
                                    if changed {
                                        let cid = cp
                                            .get("topCard")
                                            .and_then(|t| t.get("cardId"))
                                            .and_then(|v| v.as_str());
                                        if let Some(aid) = self.match_field_selection_action(
                                            kind,
                                            actor,
                                            &valid_ids,
                                            Some(s),
                                            pid,
                                            cid,
                                        ) {
                                            return Ok(aid);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    // Second pass for boolean lock modifiers (`cannotUnsuspend` etc.): if the chosen target
                    // ALREADY carried that flag from an earlier effect, `c && !p` was false; match any
                    // permanent carrying `true` at the end of the window.
                    if matches!(
                        df,
                        "cannotUnsuspend" | "cannotAttack" | "cannotBlock" | "cannotSuspend"
                    ) {
                        let end_fr = win_end.saturating_sub(1);
                        for &s in &seats_to_check {
                            if let Some(cba) = self.rec.frames[end_fr]
                                .state
                                .get("players")
                                .and_then(|v| v.as_array())
                                .and_then(|a| a.get(s as usize))
                                .and_then(|p| p.get("battleArea"))
                                .and_then(|v| v.as_array())
                            {
                                for cp in cba {
                                    if cp.get(df).and_then(|v| v.as_bool()) == Some(true) {
                                        let pid = cp.get("permanentId").and_then(|v| v.as_str()).unwrap_or("");
                                        let cid = cp
                                            .get("topCard")
                                            .and_then(|t| t.get("cardId"))
                                            .and_then(|v| v.as_str());
                                        if let Some(aid) = self.match_field_selection_action(
                                            kind,
                                            actor,
                                            &valid_ids,
                                            Some(s),
                                            pid,
                                            cid,
                                        ) {
                                            return Ok(aid);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            // Look ahead for forced-attack grants (e.g. BT12-107 Laplace's Demon):
            // Aegis doesn't emit a modifier-added event, so match the opponent's next attackDeclared permanent.
            if prompt.to_ascii_lowercase().contains("attacks") {
                for fi in win_end..self.rec.frames.len() {
                    for ev in &self.rec.frames[fi].events {
                        if ev.get("kind").and_then(|v| v.as_str()) == Some("attackDeclared")
                            && ev.get("seat").and_then(|v| v.as_u64()) == Some((1 - actor) as u64)
                        {
                            if let Some(pid) = ev.get("attackerPermanentId").and_then(|v| v.as_str()) {
                                let cid = ev.get("attackerCardId").and_then(|v| v.as_str());
                                if let Some(aid) = self.match_field_selection_action(
                                    kind,
                                    actor,
                                    &valid_ids,
                                    Some(1 - actor),
                                    pid,
                                    cid,
                                ) {
                                    return Ok(aid);
                                }
                            }
                        }
                    }
                }
            }
            // Fallback for "can't unsuspend" prompts when Aegis omits a second
            // `effectTargetsSelected` and doesn't expose `cannotUnsuspend` in the snapshot
            // (e.g. EX11-031 `3fdb043d`, EX12-063 `5dcd02d7`/`635f370c`):
            // 1) Look ahead to the opponent's next Draw phase (right after Active-phase unsuspend)
            //    and match a permanent that remained `isSuspended == true` across the Active phase!
            // 2) Reuse any `effectTargetsSelected { seat == actor }` in this window (even if
            //    consumed by the sibling `"Suspend 1 ..."` step of the same effect).
            // 3) Reuse `unsuspended -> suspended` `instanceIds`.
            if prompt_lo.contains("can't unsuspend") || prompt_lo.contains("cannot unsuspend") {
                let opp = 1 - actor;
                let mut saw_turn_end = false;
                let look_end = self.rec.frames.len().min(win_end + 16);
                for fi in win_start..look_end {
                    if self.rec.frames[fi]
                        .events
                        .iter()
                        .any(|ev| ev.get("kind").and_then(|v| v.as_str()) == Some("turnEnded"))
                    {
                        saw_turn_end = true;
                    }
                    if saw_turn_end
                        && self.rec.frames[fi]
                            .state
                            .get("phase")
                            .and_then(|v| v.as_str())
                            == Some("Draw")
                        && self.rec.frames[fi]
                            .state
                            .get("turnSeat")
                            .and_then(|v| v.as_u64())
                            == Some(opp as u64)
                    {
                        if let Some(opp_ba) = self.rec.frames[fi]
                            .state
                            .get("players")
                            .and_then(|v| v.as_array())
                            .and_then(|a| a.get(opp as usize))
                            .and_then(|p| p.get("battleArea"))
                            .and_then(|v| v.as_array())
                        {
                            for cp in opp_ba {
                                if cp.get("isSuspended").and_then(|v| v.as_bool()) == Some(true) {
                                    let pid = cp
                                        .get("permanentId")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("");
                                    let cid = cp
                                        .get("topCard")
                                        .and_then(|t| t.get("cardId"))
                                        .and_then(|v| v.as_str());
                                    if let Some(aid) = self.match_field_selection_action(
                                        kind,
                                        actor,
                                        &valid_ids,
                                        Some(opp),
                                        pid,
                                        cid,
                                    ) {
                                        return Ok(aid);
                                    }
                                }
                            }
                        }
                        break;
                    }
                }
                for fi in win_start..win_end {
                    for ev in &self.rec.frames[fi].events {
                        if ev.get("kind").and_then(|v| v.as_str()) == Some("effectTargetsSelected")
                            && ev
                                .get("seat")
                                .and_then(|v| v.as_u64())
                                .is_none_or(|s| s == actor as u64)
                        {
                            if let Some(arr) =
                                ev.get("targetPermanentIds").and_then(|v| v.as_array())
                            {
                                for p in arr {
                                    if let Some(ps) = p.as_str() {
                                        let cid_h = find_perm_card_in_state(
                                            &self.rec.frames[fi].state,
                                            opp as usize,
                                            ps,
                                        );
                                        if let Some(aid) = self.match_field_selection_action(
                                            kind,
                                            actor,
                                            &valid_ids,
                                            Some(opp),
                                            ps,
                                            cid_h.as_deref(),
                                        ) {
                                            return Ok(aid);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                for fi in win_start..win_end {
                    for ev in &self.rec.frames[fi].events {
                        if ev.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                            && ev.get("from").and_then(|v| v.as_str()) == Some("unsuspended")
                            && ev.get("to").and_then(|v| v.as_str()) == Some("suspended")
                        {
                            if let Some(arr) = ev.get("instanceIds").and_then(|v| v.as_array()) {
                                for item in arr {
                                    if let Some(ps) = item.as_str() {
                                        if let Some(aid) = self.match_field_selection_action(
                                            kind,
                                            actor,
                                            &valid_ids,
                                            None,
                                            ps,
                                            None,
                                        ) {
                                            return Ok(aid);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            // Fallback for prevented removal targets (e.g. `bbcef889` f200 where opponent's
            // `<Armor Purge>` / `beforeRemoval` replacement saved the targeted Digimon so no
            // `deletedPermanents` / `returnedPermanents` or `effectTargetsSelected` was logged):
            // match the permanent whose `beforeRemoval: true` trigger fired!
            if !prompt_lo.contains("otherwise")
                && (prompt_lo.contains("delete")
                    || prompt_lo.contains("bottom")
                    || prompt_lo.contains("return")
                    || prompt_lo.contains("leave")
                    || prompt_lo.contains("remove"))
            {
                for fi in win_start..win_end {
                    for ev in &self.rec.frames[fi].events {
                        if ev.get("kind").and_then(|v| v.as_str()) == Some("effectTriggered")
                            && ev.get("beforeRemoval").and_then(|v| v.as_bool()) == Some(true)
                        {
                            let s = ev.get("seat").and_then(|v| v.as_u64()).map(|x| x as u8);
                            if let Some(pid) = ev.get("sourcePermanentId").and_then(|v| v.as_str()) {
                                let cid = ev.get("sourceCardId").and_then(|v| v.as_str());
                                if let Some(aid) = self.match_field_selection_action(
                                    kind,
                                    actor,
                                    &valid_ids,
                                    s,
                                    pid,
                                    cid,
                                ) {
                                    return Ok(aid);
                                }
                            }
                        }
                    }
                }
                // Ally-protecting `beforeRemoval: true` (e.g. `1d399ed6` f=484 `BT24-030`
                // suspending itself to protect another Digimon from leaving without Aegis emitting
                // `effectTargetsSelected` / `returnedPermanents`): for mandatory removals, pick the
                // first legal target since the opponent's replacement cancels the removal.
                if !is_optional
                    && (win_start..win_end).any(|fi| {
                        self.rec.frames[fi].events.iter().any(|ev| {
                            ev.get("kind").and_then(|v| v.as_str()) == Some("effectTriggered")
                                && ev.get("beforeRemoval").and_then(|v| v.as_bool()) == Some(true)
                                && ev.get("seat").and_then(|v| v.as_u64())
                                    == Some((1 - actor) as u64)
                        })
                    })
                {
                    if let Some(&aid) = valid_ids.first() {
                        return Ok(aid);
                    }
                }
            }
            // Fallback for no-op `<De-Digivolve>` when every legal target had 0 digivolution
            // cards or was immune (so Aegis emitted no `strippedStackTops` or `effectTargetsSelected`).
            // Prefer a legal target that actually has 0 digivolution cards (`card_sources.len() <= 1`,
            // e.g. `68d03540` f=269 `perm-16 EX13-051`) so we don't strip a stacked Digimon by mistake!
            if !is_optional && prompt_lo.contains("de-digivolve") {
                let any_stripped = (win_start..win_end).any(|fi| {
                    self.rec.frames[fi].events.iter().any(|ev| {
                        ev.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                            && ev.get("strippedStackTops").is_some()
                    })
                });
                if !any_stripped {
                    let opp = (1 - actor) as usize;
                    if let Some(&sourceless_id) = valid_ids.iter().find(|&&aid| {
                        if aid >= sp::ATTACK_START && aid < sp::ATTACK_END {
                            let (_, slot) = sp::decode_attack(aid);
                            self.game.players[opp]
                                .battle_area
                                .get(slot as usize)
                                .is_some_and(|ep| ep.card_sources.len() <= 1)
                        } else {
                            false
                        }
                    }) {
                        return Ok(sourceless_id);
                    }
                    if let Some(&first_id) = valid_ids.first() {
                        return Ok(first_id);
                    }
                }
            }
            // Fallback for no-op mandatory suspend when no additional unsuspended permanent flipped
            // in the active effect span (e.g. `039dae66` BT26-050 2nd suspend pick when the 2nd
            // target `perm-2` was already suspended): prefer an ALREADY-SUSPENDED legal target
            // (opponent before own for `AnyField`) so we never falsely suspend an unsuspended
            // permanent like `BT26-050` itself!
            if !is_optional && is_pure_suspend_prompt {
                let any_unconsumed_suspended = (field_scan_start..field_scan_end).any(|fi| {
                    self.rec.frames[fi].events.iter().enumerate().any(|(ei, ev)| {
                        !self.consumed_events.contains(&(fi, ei))
                            && ev.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                            && ev.get("from").and_then(|v| v.as_str()) == Some("unsuspended")
                            && ev.get("to").and_then(|v| v.as_str()) == Some("suspended")
                    })
                });
                if !any_unconsumed_suspended {
                    let is_aid_already_suspended = |aid: u16| -> Option<u8> {
                        if !(sp::ATTACK_START..sp::ATTACK_END).contains(&aid) {
                            return None;
                        }
                        let (side, slot) = sp::decode_attack(aid);
                        let seat = match kind {
                            SelectionKind::AnyField => side as u8,
                            SelectionKind::OwnField => actor,
                            _ => 1 - actor,
                        };
                        self.game
                            .players
                            .get(seat as usize)
                            .and_then(|p| p.battle_area.get(slot as usize))
                            .and_then(|ep| ep.is_suspended.then_some(seat))
                    };
                    if let Some(&opp_susp) = valid_ids
                        .iter()
                        .find(|&&aid| is_aid_already_suspended(aid) == Some(1 - actor))
                    {
                        return Ok(opp_susp);
                    }
                    if let Some(&any_susp) = valid_ids
                        .iter()
                        .find(|&&aid| is_aid_already_suspended(aid).is_some())
                    {
                        return Ok(any_susp);
                    }
                    if let Some(&first_id) = valid_ids.first() {
                        return Ok(first_id);
                    }
                }
            }
            // Unlogged immunity & keyword/SA-modifier grants (e.g. BT26-058 in `6bddf812`,
            // BT17-031 `<Security A. -1>` in `bbcef889`, BT21-075 `<Raid>/<Retaliation>` in `f5686163`,
            // BT16-018 "can't be deleted in battle" in `1c2a21ac`):
            // Aegis emits no `effectTargetsSelected` for pure keyword/modifier grants.
            // Prefer the source permanent itself if eligible (for OwnField), otherwise first legal target.
            let is_unlogged_grant = prompt_lo.contains("isn't affected")
                || prompt_lo.contains("unaffected")
                || prompt_lo.contains("can't be deleted")
                || prompt_lo.contains("cannot be deleted")
                || prompt_lo.contains("can't be returned")
                || prompt_lo.contains("cannot be returned")
                || prompt_lo.contains("gains <")
                || prompt_lo.contains("gain <")
                || prompt_lo.contains("gain blocker")
                || prompt_lo.contains("gains blocker")
                || prompt_lo.contains("<security a.")
                || prompt_lo.contains("<security attack");
            if is_unlogged_grant {
                if let Some(slot) = self.game.players[actor as usize]
                    .battle_area
                    .iter()
                    .position(|ep| ep.card_sources.iter().any(|cs| cs.handle() == source_card_handle))
                {
                    let self_aid = sp::encode_attack(0, slot as u16);
                    if valid_ids.contains(&self_aid) {
                        return Ok(self_aid);
                    }
                }
                if let Some(&first_id) = valid_ids.first() {
                    return Ok(first_id);
                }
            }
            // Fallback for effect-battle defender pick when the sole legal opponent Digimon was
            // de-digivolved mid-window (so its `perm_to_engine_card` binding was stripped to trash,
            // e.g. `5dcd02d7` f=327..332 `EX12-063` de-digivolved before `BT25-020` battle):
            if prompt_lo.contains("battle")
                && !prompt_lo.contains("this digimon")
                && kind == SelectionKind::OppField
                && valid_ids.len() == 1
            {
                let has_effect_battle = (field_scan_start..field_scan_end).any(|fi| {
                    self.rec.frames[fi].events.iter().enumerate().any(|(ei, ev)| {
                        !self.consumed_events.contains(&(fi, ei))
                            && ev.get("kind").and_then(|v| v.as_str()) == Some("battleCompared")
                            && ev
                                .get("effectBattle")
                                .and_then(|eb| eb.get("attackerSeat"))
                                .and_then(|v| v.as_u64())
                                == Some(actor as u64)
                    })
                });
                if has_effect_battle {
                    return Ok(valid_ids[0]);
                }
            }
            if is_optional {
                return Ok(sp::PASS);
            }
            if valid_ids.len() == 1 {
                return Ok(valid_ids[0]);
            }
            return Err(fail(format!(
                "Field selection {:?} `{}`: no matching target in frames {}..{}; valid={:?}",
                kind, prompt, win_start, win_end, valid_ids
            )));
        }

        // 9. Owned card choice (`Hand`, `Trash`, `UnionZone`, `Source`, `SourceMulti`, `Security`, `CountCappedMultiSelect`).
        let raw_card_intent = classify_card_choice_intent(&prompt.to_ascii_lowercase());
        let card_intent = match kind {
            SelectionKind::CountCappedMultiSelect { picked, .. }
            | SelectionKind::SourceMulti { picked, .. } => {
                if prompt.is_empty() && picked > 0 {
                    self.last_multi_select_intent.unwrap_or(raw_card_intent)
                } else {
                    if !prompt.is_empty() {
                        self.last_multi_select_intent = Some(raw_card_intent);
                    }
                    raw_card_intent
                }
            }
            _ => raw_card_intent,
        };
        let target_seat = zone_owner.unwrap_or(actor);
        if let Some(ref view) = card_choice_view {
            if let Some(aid) = self.match_owned_card_choice(
                view,
                kind,
                card_intent,
                target_seat,
                is_optional,
                &valid_ids,
                win_start,
                win_end,
            ) {
                return Ok(aid);
            }
            // Face-down security picks (e.g. EX12-045 "Add top security to hand") emit `cardsMoved`
            // from `"security"` with opaque `instanceIds` and no `cardIds`.
            if kind == SelectionKind::Security {
                for fi in win_start..win_end {
                    for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                        if self.consumed_events.contains(&(fi, ei)) {
                            continue;
                        }
                        if ev.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                            && ev.get("from").and_then(|v| v.as_str()) == Some("security")
                        {
                            let seat_ok = ev
                                .get("fromSeat")
                                .and_then(|v| v.as_u64())
                                .or_else(|| ev.get("seat").and_then(|v| v.as_u64()))
                                .is_none_or(|s| s == actor as u64);
                            if seat_ok {
                                if let Some(row) = view.rows.iter().find(|r| {
                                    matches!(r.operation, CardChoiceOperation::CommitCard)
                                        && valid_ids.contains(&r.action_id)
                                }) {
                                    self.consumed_events.insert((fi, ei));
                                    return Ok(row.action_id);
                                }
                            }
                        }
                    }
                }
            }
            if is_optional {
                return Ok(sp::PASS);
            }
            // Exact-count forced pick (e.g. SourceMulti min=3, picked=0, valid.len()=3: all 3 must be picked).
            if let SelectionKind::SourceMulti { min, picked, .. }
            | SelectionKind::CountCappedMultiSelect { min, picked, .. } = kind
            {
                let needed = min.saturating_sub(picked) as usize;
                let commit_ids: Vec<u16> = view
                    .rows
                    .iter()
                    .filter(|r| {
                        matches!(r.operation, CardChoiceOperation::CommitCard)
                            && valid_ids.contains(&r.action_id)
                    })
                    .map(|r| r.action_id)
                    .collect();
                if needed > 0 && commit_ids.len() <= needed {
                    if let Some(&aid) = commit_ids.first() {
                        return Ok(aid);
                    }
                }
                // Mandatory `SourceMulti` immune-permanent no-op fallback (e.g. `893e1877` s=129
                // `BT22-077` `SourceMulti { min: 4, max: 4, picked: 3 }` when only immune
                // `EX13-062` Craniamon has sources left): per Bandai rules §15-15-5-3 the player
                // must still pick a legal source and the engine executes it as a rules-faithful
                // no-op (leaving Craniamon's stack untouched).
                if !is_optional
                    && picked > 0
                    && needed > 0
                    && matches!(kind, SelectionKind::SourceMulti { .. })
                    && !commit_ids.is_empty()
                {
                    let opp = (1 - actor) as usize;
                    let end_fr = win_end.saturating_sub(1);
                    let opp_has_immune_perm = self.rec.frames[end_fr]
                        .state
                        .get("players")
                        .and_then(|v| v.as_array())
                        .and_then(|a| a.get(opp))
                        .and_then(|p| p.get("battleArea"))
                        .and_then(|v| v.as_array())
                        .is_some_and(|ba| {
                            ba.iter().any(|perm| {
                                perm.get("immuneToOpponentDigimonEffects")
                                    .and_then(|v| v.as_bool())
                                    == Some(true)
                                    || perm
                                        .get("immuneToOpponentOptionEffects")
                                        .and_then(|v| v.as_bool())
                                        == Some(true)
                                    || perm
                                        .get("immuneToOpponentTamerEffects")
                                        .and_then(|v| v.as_bool())
                                        == Some(true)
                                    || perm
                                        .get("protectedFromStackTrash")
                                        .and_then(|v| v.as_bool())
                                        == Some(true)
                            })
                        });
                    if opp_has_immune_perm {
                        return Ok(commit_ids[0]);
                    }
                }
            }
        } else if matches!(
            kind,
            SelectionKind::SourceMulti { .. }
                | SelectionKind::CountCappedMultiSelect { .. }
                | SelectionKind::PlayCostBudget { .. }
        ) {
            let (min, picked) = match kind {
                SelectionKind::SourceMulti { min, picked, .. }
                | SelectionKind::CountCappedMultiSelect { min, picked, .. } => (min, picked),
                _ => (0, 0),
            };
            let is_play_cost_budget = matches!(kind, SelectionKind::PlayCostBudget { .. });
            let is_empty_cont = !is_play_cost_budget && prompt.is_empty() && picked > 0;
            // Match non-owned `CountCappedMultiSelect` / `SourceMulti` / hand+trash `PlayCostBudget`
            // picks (e.g. Assembly trash picks, BT26-081 play-cost budget from hand/trash, opponent
            // hand return without looking) against intent-filtered events in the window.
            for fi in win_start..win_end {
                for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                    if self.consumed_events.contains(&(fi, ei)) {
                        continue;
                    }
                    // Empty-prompt continuation picks of a bulk `CountCappedMultiSelect` (e.g.
                    // `784ade68` EX13-035 returning 10 cards from trash to deck bottom) must never
                    // consume a subsequent `cardPlayed` from trash — EXCEPT when the multi-select
                    // itself IS playing cards (`CardChoiceIntent::Play`, e.g. `94ba0963` P-220)!
                    if is_empty_cont
                        && card_intent != CardChoiceIntent::Play
                        && ev.get("kind").and_then(|v| v.as_str()) == Some("cardPlayed")
                    {
                        continue;
                    }
                    let cids = self.extract_intent_event_cids(
                        fi,
                        win_start,
                        ev,
                        kind,
                        card_intent,
                        target_seat,
                    );
                    if cids.is_empty() {
                        continue;
                    }
                    let ev_zone = if is_play_cost_budget {
                        self.infer_event_source_zone(fi, ev)
                    } else {
                        None
                    };
                    for (ci, cid) in cids.iter().enumerate() {
                        if self.consumed_sub_items.contains(&(fi, ei, ci)) {
                            continue;
                        }
                        for &aid in &valid_ids {
                            let matched = if aid < sp::PLAY_HAND_END {
                                ev_zone.is_none_or(|z| z == "hand")
                                    && self.game.players[target_seat as usize]
                                        .hand
                                        .get(aid as usize)
                                        .is_some_and(|cs| {
                                            cs.card_id(&self.game.card_data) == cid.as_str()
                                        })
                            } else if (sp::TRASH_EFFECT_START..sp::TRASH_EFFECT_END).contains(&aid)
                            {
                                ev_zone.is_none_or(|z| z == "trash")
                                    && self.game.players[target_seat as usize]
                                        .trash
                                        .get((aid - sp::TRASH_EFFECT_START) as usize)
                                        .is_some_and(|cs| {
                                            cs.card_id(&self.game.card_data) == cid.as_str()
                                        })
                            } else {
                                false
                            };
                            if matched {
                                self.consumed_sub_items.insert((fi, ei, ci));
                                if cids.len() <= 1 {
                                    self.consumed_events.insert((fi, ei));
                                    self.consume_frame_card_siblings(fi, cid);
                                }
                                return Ok(aid);
                            }
                        }
                    }
                }
            }
            if is_play_cost_budget && is_optional {
                return Ok(sp::PASS);
            }
            let needed = min.saturating_sub(picked) as usize;
            if !is_optional && needed > 0 && valid_ids.len() <= needed {
                if let Some(&aid) = valid_ids.first() {
                    return Ok(aid);
                }
            }
            // Mandatory mid-progress continuation fallback (e.g. `784ade68` EX13-035 where 9/10
            // returned trash cards matched and Aegis's 10th card `BT14-097` is an Option ineligible
            // for our engine's Digimon-only filter, or `d7bcd1f2` BT27-035 returning opponent hand
            // cards without looking where some returned cards are opaque `hidden-s0-...`):
            // - For trash picks: avoid cards needed by a later `cardPlayed` in the window.
            // - For hand picks: avoid cards that `target_seat` actually plays/digivolves/uses from
            //   hand in future frames (`win_end..`) without drawing a replacement first!
            let is_blind_return = !is_optional
                && (prompt.to_ascii_lowercase().contains("without looking")
                    || (picked > 0
                        && matches!(kind, SelectionKind::CountCappedMultiSelect { .. })
                        && card_intent == CardChoiceIntent::ReturnToDeck));
            if is_blind_return {
                let mut played_later: HashSet<&str> = HashSet::new();
                for fi in win_start..win_end {
                    for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                        if !self.consumed_events.contains(&(fi, ei))
                            && ev.get("kind").and_then(|v| v.as_str()) == Some("cardPlayed")
                        {
                            if let Some(cid) = ev.get("cardId").and_then(|v| v.as_str()) {
                                played_later.insert(cid);
                            }
                        }
                    }
                }
                let mut net_hand_need: HashMap<String, i32> = HashMap::new();
                let mut peak_hand_need: HashMap<String, i32> = HashMap::new();
                let has_hand_aids = valid_ids.iter().any(|&aid| aid < sp::PLAY_HAND_END);
                if has_hand_aids {
                    for fi in win_end..self.rec.frames.len() {
                        let mut frame_from_hand_cids: Vec<String> = Vec::new();
                        let mut frame_saw_from_hand_move = false;
                        for ev in &self.rec.frames[fi].events {
                            if ev.get("kind").and_then(|v| v.as_str()) != Some("cardsMoved") {
                                continue;
                            }
                            let frm = ev.get("from").and_then(|v| v.as_str()).unwrap_or("");
                            let to = ev.get("to").and_then(|v| v.as_str()).unwrap_or("");
                            let seat_match = ev
                                .get("fromSeat")
                                .or_else(|| ev.get("seat"))
                                .and_then(|v| v.as_u64())
                                .map(|s| s == target_seat as u64)
                                .unwrap_or_else(|| {
                                    ev.get("instanceIds")
                                        .and_then(|v| v.as_array())
                                        .and_then(|a| a.first())
                                        .and_then(|v| v.as_str())
                                        .is_some_and(|iid| {
                                            let pfx = format!("s{}-", target_seat);
                                            let hpfx = format!("hidden-s{}-", target_seat);
                                            iid.starts_with(&pfx) || iid.starts_with(&hpfx)
                                        })
                                });
                            if !seat_match {
                                continue;
                            }
                            if to == "hand" {
                                for cid in self.extract_cards_moved_cids(fi, ev, target_seat) {
                                    *net_hand_need.entry(cid).or_insert(0) -= 1;
                                }
                            } else if frm == "hand" {
                                frame_saw_from_hand_move = true;
                                for cid in self.extract_cards_moved_cids(fi, ev, target_seat) {
                                    frame_from_hand_cids.push(cid);
                                }
                            }
                        }
                        // Aegis `digivolved` and `cardPlayed { fromZone: "hand" }` carry explicit
                        // `cardId` even when the paired `cardsMoved { from: "hand" }` only has an
                        // unresolved `instanceId` (e.g. `d7bcd1f2` f=325 `EX13-026` digivolve).
                        if frame_saw_from_hand_move && frame_from_hand_cids.is_empty() {
                            for ev in &self.rec.frames[fi].events {
                                let ek = ev.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                                let is_hand_use = (ek == "digivolved"
                                    && ev.get("seat").and_then(|v| v.as_u64())
                                        == Some(target_seat as u64))
                                    || (ek == "cardPlayed"
                                        && ev.get("seat").and_then(|v| v.as_u64())
                                            == Some(target_seat as u64)
                                        && ev.get("fromZone").and_then(|v| v.as_str())
                                            == Some("hand"));
                                if is_hand_use {
                                    if let Some(cid) = ev.get("cardId").and_then(|v| v.as_str()) {
                                        frame_from_hand_cids.push(cid.to_string());
                                    }
                                }
                            }
                        }
                        for cid in frame_from_hand_cids {
                            let n = net_hand_need.entry(cid.clone()).or_insert(0);
                            *n += 1;
                            let p = peak_hand_need.entry(cid).or_insert(0);
                            if *n > *p {
                                *p = *n;
                            }
                        }
                    }
                }
                let mut cur_hand_counts: HashMap<String, i32> = HashMap::new();
                if has_hand_aids {
                    for cs in &self.game.players[target_seat as usize].hand {
                        *cur_hand_counts
                            .entry(cs.card_id(&self.game.card_data).to_string())
                            .or_insert(0) += 1;
                    }
                }
                // First pass for hand slots: prefer a card with zero future hand demand;
                // second pass: prefer a card with surplus copies (`cur_count > peak_need`).
                if has_hand_aids {
                    if let Some(&aid) = valid_ids.iter().find(|&&aid| {
                        aid < sp::PLAY_HAND_END
                            && self.game.players[target_seat as usize]
                                .hand
                                .get(aid as usize)
                                .is_some_and(|cs| {
                                    let cid = cs.card_id(&self.game.card_data);
                                    peak_hand_need.get(cid).copied().unwrap_or(0) <= 0
                                })
                    }) {
                        return Ok(aid);
                    }
                    if let Some(&aid) = valid_ids.iter().find(|&&aid| {
                        aid < sp::PLAY_HAND_END
                            && self.game.players[target_seat as usize]
                                .hand
                                .get(aid as usize)
                                .is_some_and(|cs| {
                                    let cid = cs.card_id(&self.game.card_data);
                                    let cur = cur_hand_counts.get(cid).copied().unwrap_or(0);
                                    let need = peak_hand_need.get(cid).copied().unwrap_or(0);
                                    cur > need
                                })
                    }) {
                        return Ok(aid);
                    }
                }
                if let Some(&aid) = valid_ids.iter().find(|&&aid| {
                    if (sp::TRASH_EFFECT_START..sp::TRASH_EFFECT_END).contains(&aid) {
                        self.game.players[target_seat as usize]
                            .trash
                            .get((aid - sp::TRASH_EFFECT_START) as usize)
                            .is_some_and(|cs| !played_later.contains(cs.card_id(&self.game.card_data)))
                    } else {
                        true
                    }
                }) {
                    return Ok(aid);
                }
                if let Some(&aid) = valid_ids.first() {
                    return Ok(aid);
                }
            }
        }

        // 10. Non-owned legacy Hand / Trash fallback.
        if matches!(kind, SelectionKind::Hand | SelectionKind::Trash) {
            // Trash DNA material pick (e.g. `94ba0963` f=190 `BT18-073` "Select 1 [Machinedramon]
            // in your trash as the DNA material"): Aegis only emits `cardPlayed { mechanic: "dna" }`
            // without a separate `cardsMoved` for the trash material, so diff `trash` across that frame.
            if kind == SelectionKind::Trash && prompt.to_ascii_lowercase().contains("dna material")
            {
                let mut matched_dna_cid: Option<String> = None;
                for fi in (win_start + 1)..win_end {
                    let has_dna = self.rec.frames[fi].events.iter().any(|ev| {
                        ev.get("kind").and_then(|v| v.as_str()) == Some("cardPlayed")
                            && ev.get("mechanic").and_then(|v| v.as_str()) == Some("dna")
                            && ev
                                .get("seat")
                                .and_then(|v| v.as_u64())
                                .is_none_or(|s| s == target_seat as u64)
                    });
                    if has_dna && fi > 0 {
                        let prev_trash = self.rec.frames[fi - 1]
                            .state
                            .get("players")
                            .and_then(|v| v.as_array())
                            .and_then(|a| a.get(target_seat as usize))
                            .and_then(|p| p.get("trash"))
                            .and_then(|v| v.as_array());
                        let cur_trash = self.rec.frames[fi]
                            .state
                            .get("players")
                            .and_then(|v| v.as_array())
                            .and_then(|a| a.get(target_seat as usize))
                            .and_then(|p| p.get("trash"))
                            .and_then(|v| v.as_array());
                        if let (Some(pt), Some(ct)) = (prev_trash, cur_trash) {
                            let cur_iids: HashSet<&str> = ct
                                .iter()
                                .filter_map(|c| c.get("instanceId").and_then(|v| v.as_str()))
                                .collect();
                            for c in pt {
                                let iid = c.get("instanceId").and_then(|v| v.as_str()).unwrap_or("");
                                if !iid.is_empty() && !cur_iids.contains(iid) {
                                    if let Some(cid) = c.get("cardId").and_then(|v| v.as_str()) {
                                        let trash = &self.game.players[target_seat as usize].trash;
                                        for &aid in &valid_ids {
                                            if aid >= sp::TRASH_EFFECT_START {
                                                let idx = (aid - sp::TRASH_EFFECT_START) as usize;
                                                if trash
                                                    .get(idx)
                                                    .is_some_and(|cs| cs.card_id(&self.game.card_data) == cid)
                                                {
                                                    return Ok(aid);
                                                }
                                            }
                                        }
                                        matched_dna_cid = Some(cid.to_string());
                                    }
                                }
                            }
                        }
                        break;
                    }
                }
                // If all legal trash slots have the same card ID (e.g. multiple copies of the same
                // `[Machinedramon]`), pick the first legal slot.
                let trash = &self.game.players[target_seat as usize].trash;
                let distinct_cids: HashSet<&str> = valid_ids
                    .iter()
                    .filter_map(|&aid| {
                        (aid >= sp::TRASH_EFFECT_START)
                            .then(|| trash.get((aid - sp::TRASH_EFFECT_START) as usize))
                            .flatten()
                            .map(|cs| cs.card_id(&self.game.card_data))
                    })
                    .collect();
                if (!is_optional || matched_dna_cid.is_some()) && distinct_cids.len() == 1 {
                    if let Some(&aid) = valid_ids.first() {
                        return Ok(aid);
                    }
                }
            }
            let stop_at_battle_boundary = is_optional && self.is_pre_battle_attack_selection();
            'legacy_scan: for fi in win_start..win_end {
                for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                    if stop_at_battle_boundary
                        && matches!(
                            ev.get("kind").and_then(|v| v.as_str()),
                            Some("securityRevealed" | "battleCompared" | "attackEnded")
                        )
                    {
                        break 'legacy_scan;
                    }
                    if self.consumed_events.contains(&(fi, ei)) {
                        continue;
                    }
                    let picked_cids = self.extract_intent_event_cids(
                        fi,
                        win_start,
                        ev,
                        kind,
                        card_intent,
                        target_seat,
                    );
                    for (ci, cid) in picked_cids.iter().enumerate() {
                        if self.consumed_sub_items.contains(&(fi, ei, ci)) {
                            continue;
                        }
                        let list = if kind == SelectionKind::Hand {
                            &self.game.players[target_seat as usize].hand
                        } else {
                            &self.game.players[target_seat as usize].trash
                        };
                        for &aid in &valid_ids {
                            let idx = if kind == SelectionKind::Trash && aid >= sp::TRASH_EFFECT_START {
                                (aid - sp::TRASH_EFFECT_START) as usize
                            } else {
                                aid as usize
                            };
                            if let Some(cs) = list.get(idx) {
                                if cs.card_id(&self.game.card_data) == *cid {
                                    self.consumed_sub_items.insert((fi, ei, ci));
                                    if card_intent == CardChoiceIntent::Digivolve {
                                        self.last_digivolve_card_id = Some(cid.clone());
                                    }
                                    if let Some(pid) = ev
                                        .get("placedUnder")
                                        .and_then(|pu| pu.get("permanentId"))
                                        .and_then(|v| v.as_str())
                                    {
                                        let host_cid = find_perm_card_in_state(
                                            &self.rec.frames[fi].state,
                                            actor as usize,
                                            pid,
                                        );
                                        self.pending_placed_under_host =
                                            Some((actor, pid.to_string(), host_cid));
                                    }
                                    if picked_cids.len() <= 1 {
                                        self.consume_event(fi, ei);
                                        self.consume_frame_card_siblings(fi, cid);
                                    }
                                    return Ok(aid);
                                }
                            }
                        }
                    }
                }
            }
            if is_optional {
                return Ok(sp::PASS);
            }
            if valid_ids.len() == 1 {
                return Ok(valid_ids[0]);
            }
        }

        if is_optional {
            return Ok(sp::PASS);
        }
        if valid_ids.len() == 1 {
            return Ok(valid_ids[0]);
        }

        let valid_cards: Vec<String> = valid_ids
            .iter()
            .take(12)
            .map(|&aid| {
                let c = if aid < sp::PLAY_HAND_END {
                    self.game.players[target_seat as usize]
                        .hand
                        .get(aid as usize)
                        .map(|cs| cs.card_id(&self.game.card_data).to_string())
                } else if (sp::TRASH_EFFECT_START..sp::TRASH_EFFECT_END).contains(&aid) {
                    self.game.players[target_seat as usize]
                        .trash
                        .get((aid - sp::TRASH_EFFECT_START) as usize)
                        .map(|cs| cs.card_id(&self.game.card_data).to_string())
                } else {
                    None
                };
                format!("{}:{}", aid, c.unwrap_or_else(|| "?".to_string()))
            })
            .collect();
        Err(fail(format!(
            "Unhandled {:?} selection `{}` (optional={}, win={}..{}, has_view={}); valid={:?}",
            kind,
            prompt,
            is_optional,
            win_start,
            win_end,
            card_choice_view.is_some(),
            valid_cards
        )))
    }

    fn match_reveal_action_by_card_id(&self, valid_ids: &[u16], cid: &str) -> Option<u16> {
        for &aid in valid_ids {
            if (sp::SEL_REVEAL_START..sp::SEL_REVEAL_END).contains(&aid) {
                let idx = (aid - sp::SEL_REVEAL_START) as usize;
                if let Some(rc) = self.game.revealed_cards.get(idx) {
                    if rc.card_id(&self.game.card_data) == cid {
                        return Some(aid);
                    }
                }
            }
        }
        None
    }

    fn match_field_selection_action(
        &self,
        kind: SelectionKind,
        actor: PlayerId,
        valid_ids: &[u16],
        seat_hint: Option<u8>,
        perm_id: &str,
        card_id_hint: Option<&str>,
    ) -> Option<u16> {
        let seats: Vec<u8> = match kind {
            SelectionKind::OwnField => vec![actor],
            SelectionKind::OppField => vec![1 - actor],
            SelectionKind::DpBudget { .. } | SelectionKind::PlayCostBudget { .. } => {
                vec![1 - actor]
            }
            SelectionKind::Target | SelectionKind::AnyField => {
                if let Some(s) = seat_hint {
                    vec![s]
                } else {
                    vec![1 - actor, actor]
                }
            }
            _ => vec![actor, 1 - actor],
        };
        for s in seats {
            if let Some(slot) = self.find_engine_battle_slot(s, perm_id, card_id_hint) {
                let aid = match kind {
                    SelectionKind::AnyField => sp::encode_attack(s as u16, slot as u16),
                    _ => sp::encode_attack(0, slot as u16),
                };
                if valid_ids.contains(&aid) {
                    return Some(aid);
                }
                // Some target prompts also encode via `slot as u16` or `encode_attack(s, slot)`.
                let alt = sp::encode_attack(s as u16, slot as u16);
                if valid_ids.contains(&alt) {
                    return Some(alt);
                }
            }
        }
        None
    }

    fn extract_cards_moved_cids(&self, fi: usize, ev: &Value, actor: PlayerId) -> Vec<String> {
        let mut cids: Vec<String> = Vec::new();
        if let Some(arr) = ev.get("cardIds").and_then(|v| v.as_array()) {
            for v in arr {
                if let Some(s) = v.as_str() {
                    cids.push(s.to_string());
                }
            }
        }
        if cids.is_empty() {
            if let Some(iids) = ev.get("instanceIds").and_then(|v| v.as_array()) {
                for v in iids {
                    if let Some(iid) = v.as_str() {
                        if let Some(cid) = self.inst_to_card.get(iid) {
                            cids.push(cid.clone());
                        } else if fi > 0 {
                            // Fallback: look up `iid` in `frames[fi - 1].state.players[actor]`
                            // (`trash`, `hand`, `battleArea`, `breeding`) for opaque moves that
                            // omit `cardIds` (e.g. `57d260fc` f=88 `trash -> hand`).
                            if let Some(pl) = self.rec.frames[fi - 1]
                                .state
                                .get("players")
                                .and_then(|v| v.as_array())
                                .and_then(|a| a.get(actor as usize))
                            {
                                let mut found: Option<&str> = None;
                                for zkey in ["trash", "hand"] {
                                    if let Some(arr) = pl.get(zkey).and_then(|v| v.as_array()) {
                                        if let Some(cid) = arr.iter().find_map(|c| {
                                            (c.get("instanceId").and_then(|x| x.as_str()) == Some(iid))
                                                .then(|| c.get("cardId").and_then(|x| x.as_str()))
                                                .flatten()
                                        }) {
                                            found = Some(cid);
                                            break;
                                        }
                                    }
                                }
                                if found.is_none() {
                                    if let Some(ba) = pl.get("battleArea").and_then(|v| v.as_array()) {
                                        for perm in ba {
                                            if let Some(st) = perm.get("stack").and_then(|v| v.as_array()) {
                                                if let Some(cid) = st.iter().find_map(|c| {
                                                    (c.get("instanceId").and_then(|x| x.as_str()) == Some(iid))
                                                        .then(|| c.get("cardId").and_then(|x| x.as_str()))
                                                        .flatten()
                                                }) {
                                                    found = Some(cid);
                                                    break;
                                                }
                                            }
                                        }
                                    }
                                }
                                if let Some(cid) = found {
                                    cids.push(cid.to_string());
                                }
                            }
                        }
                    }
                }
            }
        }
        // Opponent hidden hand cards placed under a Tamer / revealed before moving
        // carry an opaque `instanceId` without `cardIds`, preceded by `cardRevealed`
        // at `fi - 1` or `fi` (e.g. `b4e06e8b` f=56..57 BT26-091 -> BT26-082).
        if cids.is_empty() && ev.get("from").and_then(|v| v.as_str()) == Some("hand") {
            let lo_f = fi.saturating_sub(1);
            for rfi in lo_f..=fi {
                for rev in &self.rec.frames[rfi].events {
                    if rev.get("kind").and_then(|v| v.as_str()) == Some("cardRevealed")
                        && rev.get("seat").and_then(|v| v.as_u64()) == Some(actor as u64)
                    {
                        if let Some(s) = rev.get("cardId").and_then(|v| v.as_str()) {
                            cids.push(s.to_string());
                        }
                    }
                }
            }
        }
        cids
    }

    /// Extract candidate cardIds from a single Aegis event that match the prompt's `CardChoiceIntent`
    /// and `SelectionKind`, preventing top-level `win_start` moves or wrong-verb events (e.g. trash
    /// vs play vs digivolve) from stealing a nested selection.
    fn extract_intent_event_cids(
        &self,
        fi: usize,
        win_start: usize,
        ev: &Value,
        kind: SelectionKind,
        intent: CardChoiceIntent,
        target_seat: PlayerId,
    ) -> Vec<String> {
        let ek = ev.get("kind").and_then(|v| v.as_str()).unwrap_or("");
        let allow_any_seat_source = matches!(
            kind,
            SelectionKind::Source | SelectionKind::SourceMulti { .. }
        ) && ev.get("from").and_then(|v| v.as_str())
            == Some("digivolutionCards");
        let seat_ok = allow_any_seat_source
            || ev
                .get("fromSeat")
                .or_else(|| ev.get("seat"))
                .and_then(|v| v.as_u64())
                .is_none_or(|s| s == target_seat as u64);
        if !seat_ok {
            return Vec::new();
        }
        let zone_matches = |z: &str| -> bool {
            match kind {
                SelectionKind::Hand => z == "hand",
                SelectionKind::Trash => z == "trash",
                SelectionKind::Source | SelectionKind::SourceMulti { .. } => {
                    matches!(z, "digivolutionCards" | "battleArea")
                }
                SelectionKind::Security => z == "security",
                _ => matches!(
                    z,
                    "hand" | "trash" | "digivolutionCards" | "security" | "battleArea"
                ),
            }
        };
        match intent {
            CardChoiceIntent::DnaDigivolve => {
                if ek == "cardPlayed"
                    && fi > win_start
                    && ev.get("mechanic").and_then(|v| v.as_str()) == Some("dna")
                {
                    if let Some(s) = ev.get("cardId").and_then(|v| v.as_str()) {
                        return vec![s.to_string()];
                    }
                }
            }
            CardChoiceIntent::Digivolve => {
                if ek == "digivolved" && fi > win_start {
                    if let Some(s) = ev.get("cardId").and_then(|v| v.as_str()) {
                        return vec![s.to_string()];
                    }
                }
            }
            CardChoiceIntent::Play => {
                if ek == "cardPlayed" && fi > win_start {
                    let fz = ev.get("fromZone").and_then(|v| v.as_str()).unwrap_or("");
                    if fz != "resolvingOption" && (fz.is_empty() || zone_matches(fz)) {
                        if let Some(s) = ev.get("cardId").and_then(|v| v.as_str()) {
                            return vec![s.to_string()];
                        }
                    }
                }
            }
            CardChoiceIntent::Link => {
                if ek == "cardsMoved"
                    && fi > win_start
                    && ev.get("to").and_then(|v| v.as_str()) == Some("linkedCards")
                {
                    let frm = ev.get("from").and_then(|v| v.as_str()).unwrap_or("");
                    if zone_matches(frm) {
                        return self.extract_cards_moved_cids(fi, ev, target_seat);
                    }
                }
            }
            CardChoiceIntent::Trash => {
                if ek == "cardsMoved"
                    && ev.get("to").and_then(|v| v.as_str()) == Some("trash")
                    && ev.get("deletedPermanents").is_none()
                    && ev.get("trashedPermanents").is_none()
                    && ev.get("strippedStackTops").is_none()
                {
                    let frm = ev.get("from").and_then(|v| v.as_str()).unwrap_or("");
                    if zone_matches(frm) {
                        return self.extract_cards_moved_cids(fi, ev, target_seat);
                    }
                }
            }
            CardChoiceIntent::PlaceUnder => {
                if ek == "cardsMoved" {
                    let frm = ev.get("from").and_then(|v| v.as_str()).unwrap_or("");
                    let to = ev.get("to").and_then(|v| v.as_str()).unwrap_or("");
                    let is_under = ev.get("placedUnder").is_some()
                        || (fi > win_start && matches!(to, "breeding" | "digivolutionCards"))
                        || (fi > win_start && frm == "trash" && to == "battleArea");
                    if is_under && zone_matches(frm) {
                        return self.extract_cards_moved_cids(fi, ev, target_seat);
                    }
                }
            }
            CardChoiceIntent::PlaceSecurity => {
                if ek == "cardsMoved"
                    && matches!(
                        ev.get("to").and_then(|v| v.as_str()),
                        Some("security" | "securityTop" | "securityBottom")
                    )
                {
                    let frm = ev.get("from").and_then(|v| v.as_str()).unwrap_or("");
                    if frm != "deck" && zone_matches(frm) {
                        return self.extract_cards_moved_cids(fi, ev, target_seat);
                    }
                }
            }
            CardChoiceIntent::ReturnToHand => {
                if ek == "cardsMoved" && ev.get("to").and_then(|v| v.as_str()) == Some("hand") {
                    let frm = ev.get("from").and_then(|v| v.as_str()).unwrap_or("");
                    if frm != "deck" && zone_matches(frm) {
                        return self.extract_cards_moved_cids(fi, ev, target_seat);
                    }
                }
            }
            CardChoiceIntent::ReturnToDeck => {
                if ek == "cardsMoved"
                    && matches!(
                        ev.get("to").and_then(|v| v.as_str()),
                        Some("deck" | "deckTop" | "deckBottom")
                    )
                {
                    let frm = ev.get("from").and_then(|v| v.as_str()).unwrap_or("");
                    if frm != "deck" && zone_matches(frm) {
                        return self.extract_cards_moved_cids(fi, ev, target_seat);
                    }
                }
            }
            CardChoiceIntent::Any => match ek {
                "cardsMoved" => {
                    let frm = ev.get("from").and_then(|v| v.as_str()).unwrap_or("");
                    let to = ev.get("to").and_then(|v| v.as_str()).unwrap_or("");
                    // Never let the top-level PlayHand / Digivolve move on `fi == win_start`
                    // steal a nested card selection.
                    if fi == win_start
                        && frm == "hand"
                        && matches!(to, "battleArea" | "breeding")
                        && ev.get("placedUnder").is_none()
                    {
                        return Vec::new();
                    }
                    if zone_matches(frm) {
                        return self.extract_cards_moved_cids(fi, ev, target_seat);
                    }
                }
                "cardPlayed" if fi > win_start => {
                    let fz = ev.get("fromZone").and_then(|v| v.as_str()).unwrap_or("");
                    if fz != "resolvingOption" && (fz.is_empty() || zone_matches(fz)) {
                        if let Some(s) = ev.get("cardId").and_then(|v| v.as_str()) {
                            return vec![s.to_string()];
                        }
                    }
                }
                "digivolved" if fi > win_start => {
                    if let Some(s) = ev.get("cardId").and_then(|v| v.as_str()) {
                        return vec![s.to_string()];
                    }
                }
                _ => {}
            },
        }
        Vec::new()
    }

    /// Consume sibling `cardsMoved` / `cardPlayed` / `digivolved` events on the SAME frame `fi`
    /// referring to the same card, so one Aegis action never satisfies two consecutive prompts.
    fn consume_frame_card_siblings(&mut self, fi: usize, cid: &str) {
        let Some(frame) = self.rec.frames.get(fi) else {
            return;
        };
        for (ei2, ev2) in frame.events.iter().enumerate() {
            if self.consumed_events.contains(&(fi, ei2)) {
                continue;
            }
            let ek2 = ev2.get("kind").and_then(|v| v.as_str()).unwrap_or("");
            let matches_same = match ek2 {
                "cardPlayed" | "digivolved" => {
                    ev2.get("cardId").and_then(|v| v.as_str()) == Some(cid)
                }
                "cardsMoved" => {
                    if let Some(arr) = ev2.get("cardIds").and_then(|v| v.as_array()) {
                        arr.len() == 1 && arr[0].as_str() == Some(cid)
                    } else if let Some(iids) = ev2.get("instanceIds").and_then(|v| v.as_array()) {
                        iids.len() == 1
                            && iids[0]
                                .as_str()
                                .and_then(|iid| self.inst_to_card.get(iid))
                                .map(|s| s.as_str())
                                == Some(cid)
                    } else {
                        false
                    }
                }
                _ => false,
            };
            if matches_same {
                self.consumed_events.insert((fi, ei2));
            }
        }
    }

    /// True when an attack is in flight and has not yet entered battle/security check
    /// (e.g. `WhenAttacking`, `RaidOpen`, `AllianceOpen`, `CounterOpen`, `BlockOpen`).
    fn is_pre_battle_attack_selection(&self) -> bool {
        self.game.pending_attack.as_ref().is_some_and(|pa| {
            !pa.battle_occurred
                && !pa.security_check_started
                && matches!(
                    pa.state,
                    AttackState::Declared
                        | AttackState::RaidOpen
                        | AttackState::AllianceOpen
                        | AttackState::CounterOpen
                        | AttackState::BlockOpen
                        | AttackState::PostBlock
                )
        })
    }

    fn infer_event_source_zone<'b>(&'b self, fi: usize, ev: &'b Value) -> Option<&'b str> {
        let ek = ev.get("kind").and_then(|v| v.as_str()).unwrap_or("");
        match ek {
            "cardsMoved" => ev
                .get("from")
                .and_then(|v| v.as_str())
                .filter(|z| !z.is_empty()),
            "cardPlayed" => ev
                .get("fromZone")
                .and_then(|v| v.as_str())
                .filter(|z| !z.is_empty() && *z != "resolvingOption")
                .or_else(|| {
                    let iid = ev.get("instanceId").and_then(|v| v.as_str());
                    self.rec.frames[fi].events.iter().find_map(|e2| {
                        if e2.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved") {
                            let same = iid.is_none_or(|id| {
                                e2.get("instanceIds")
                                    .and_then(|v| v.as_array())
                                    .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(id)))
                            });
                            if same {
                                return e2
                                    .get("from")
                                    .and_then(|v| v.as_str())
                                    .filter(|z| !z.is_empty() && *z != "resolvingOption");
                            }
                        }
                        None
                    })
                }),
            "digivolved" => self.rec.frames[fi].events.iter().find_map(|e2| {
                if e2.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                    && matches!(
                        e2.get("to").and_then(|v| v.as_str()),
                        Some("battleArea" | "breeding")
                    )
                {
                    e2.get("from")
                        .and_then(|v| v.as_str())
                        .filter(|z| !z.is_empty())
                } else {
                    None
                }
            }),
            _ => None,
        }
    }

    /// Disambiguate 2+ `TriggerOrder` choices sharing the same `sourceCardId` using:
    /// 1) `EffectChoiceEntry.keyword` & `timing` match against `ev`,
    /// 2) clone-probing `c.action_id` to inspect the actual follow-up prompt (since `TriggerOrder`
    ///    labels are just `"<card_id> slot N (optional|mandatory)"`),
    /// 3) strict `>` comparison so ties always preserve the FIRST choice (never `max_by_key`'s last).
    fn pick_best_trigger_order_choice<'b>(
        &self,
        matching_choices: &[&'b digimon_engine::selection::EffectChoiceEntry],
        actor: PlayerId,
        ev: &Value,
    ) -> &'b digimon_engine::selection::EffectChoiceEntry {
        let ev_text = format!(
            "{} {} {} {}",
            ev.get("description")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
            ev.get("effectKey")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
            ev.get("timing").and_then(|v| v.as_str()).unwrap_or(""),
            ev.get("printedTiming")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
        )
        .to_ascii_lowercase();
        let ev_timing_lo = ev
            .get("timing")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let ev_printed_lo = ev
            .get("printedTiming")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        let mut best = matching_choices[0];
        let mut best_score = i32::MIN;
        for &c in matching_choices {
            let mut score: i32 = 0;
            // 1. Keyword match/mismatch (e.g. `<Alliance>` vs normal `[When Attacking]`).
            if let Some(kw) = c.keyword {
                let kw_needle = match kw {
                    Keyword::Alliance => Some("alliance"),
                    Keyword::Fortitude => Some("fortitude"),
                    Keyword::Vortex => Some("vortex"),
                    Keyword::Overclock => Some("overclock"),
                    Keyword::Raid => Some("raid"),
                    Keyword::Piercing => Some("piercing"),
                    Keyword::Reboot => Some("reboot"),
                    Keyword::Save => Some("save"),
                    Keyword::Execute => Some("execute"),
                    Keyword::Blitz => Some("blitz"),
                    Keyword::Retaliation => Some("retaliation"),
                    Keyword::Barrier => Some("barrier"),
                    Keyword::Evade => Some("evade"),
                    Keyword::Decode => Some("decode"),
                    Keyword::Partition => Some("partition"),
                    Keyword::Guard => Some("guard"),
                    Keyword::Scapegoat => Some("scapegoat"),
                    Keyword::Ascension => Some("ascension"),
                    Keyword::MaterialSave(_) => Some("material save"),
                    Keyword::ArmorPurge => Some("armor purge"),
                    Keyword::Engage => Some("engage"),
                    Keyword::Fragment(_) => Some("fragment"),
                    Keyword::Collision => Some("collision"),
                    _ => None,
                };
                if let Some(needle) = kw_needle {
                    if ev_text.contains(needle) {
                        score += 100;
                    } else {
                        score -= 100;
                    }
                }
            }
            // 2. Timing match.
            if let Some(tim) = c.timing {
                let tim_match = match tim {
                    EffectTiming::WhenDigivolving => {
                        ev_timing_lo.contains("whendigivolving")
                            || ev_printed_lo.contains("whendigivolving")
                    }
                    EffectTiming::OnPlay => {
                        ev_timing_lo == "onplay" || ev_printed_lo == "onplay"
                    }
                    EffectTiming::WhenAttacking => {
                        ev_timing_lo.contains("attack") || ev_printed_lo.contains("attack")
                    }
                    EffectTiming::OnDeletion => {
                        ev_timing_lo.contains("destroy")
                            || ev_timing_lo.contains("delet")
                            || ev_printed_lo.contains("delet")
                    }
                    EffectTiming::EndOfYourTurn | EffectTiming::EndOfOpponentsTurn => {
                        ev_timing_lo.contains("endofturn")
                            || ev_timing_lo.contains("endturn")
                            || ev_printed_lo.contains("endof")
                    }
                    EffectTiming::StartOfYourMainPhase
                    | EffectTiming::StartOfOpponentsMainPhase => {
                        ev_timing_lo.contains("startmain")
                            || ev_printed_lo.contains("startofyourmain")
                            || ev_printed_lo.contains("startofopponent")
                    }
                    _ => false,
                };
                if tim_match {
                    score += 20;
                }
            }
            // 3. Probe `c.action_id` on a clone to read the actual inner prompt text.
            let mut probe = self.game.clone();
            let own_ba_before = probe.players[actor as usize].battle_area.len();
            let opp_ba_before = probe.players[(1 - actor) as usize].battle_area.len();
            let trash_before = probe.players[actor as usize].trash.len();
            let hand_before = probe.players[actor as usize].hand.len();
            let mem_before = probe.memory;
            probe.decode_action(c.action_id, actor);
            // Observable board-count deltas (apply even when the choice also opens a follow-up
            // selection, e.g. `<Fortitude>` replaying `EX12-065` in `57d260fc` and immediately
            // opening its `[On Play]` prompt while Aegis fired `[On Deletion]` return first).
            if probe.players[actor as usize].battle_area.len() > own_ba_before {
                if ev_text.contains("fortitude") || ev_text.contains("play ") {
                    score += 30;
                } else {
                    score -= 60;
                }
            }
            if probe.players[(1 - actor) as usize].battle_area.len() < opp_ba_before {
                if ev_text.contains("return")
                    || ev_text.contains("delet")
                    || ev_text.contains("retaliation")
                    || ev_text.contains("bottom")
                    || ev_text.contains("trash")
                {
                    score += 30;
                } else {
                    score -= 30;
                }
            }
            let mut probe_text = c.label.to_ascii_lowercase();
            if let Some(p) = probe.pending_selection.as_ref() {
                probe_text.push(' ');
                probe_text.push_str(&p.prompt.to_ascii_lowercase());
                if let Some(ref ecs) = p.effect_choices {
                    for ec in ecs {
                        probe_text.push(' ');
                        probe_text.push_str(&ec.label.to_ascii_lowercase());
                    }
                }
                // If this opened an optional `"You may activate ..."` gate, peek one step inside.
                if p.kind == SelectionKind::Replacement
                    && p.prompt.to_ascii_lowercase().starts_with("you may activate ")
                    && p.valid_action_ids.contains(&sp::REPLACEMENT_ACCEPT)
                {
                    let mut probe2 = probe.clone();
                    probe2.decode_action(sp::REPLACEMENT_ACCEPT, actor);
                    if let Some(p2) = probe2.pending_selection.as_ref() {
                        probe_text.push(' ');
                        probe_text.push_str(&p2.prompt.to_ascii_lowercase());
                    }
                }
            } else {
                // Synchronous resolution: reward observable state deltas matching `ev_text`.
                if probe.players[actor as usize].trash.len() > trash_before
                    && ev_text.contains("trash")
                {
                    score += 15;
                }
                if probe.players[actor as usize].hand.len() > hand_before
                    && (ev_text.contains("draw") || ev_text.contains("hand"))
                {
                    score += 15;
                }
                if probe.memory != mem_before && ev_text.contains("memory") {
                    score += 15;
                }
            }
            score += (trigger_label_score(&ev_text, &probe_text) as i32) * 4;
            // Strict `>`: ties always preserve the FIRST choice!
            if score > best_score {
                best_score = score;
                best = c;
            }
        }
        best
    }

    fn match_owned_card_choice(
        &mut self,
        view: &digimon_engine::owned_card_choice::CardChoiceView,
        kind: SelectionKind,
        intent: CardChoiceIntent,
        target_seat: PlayerId,
        is_optional: bool,
        valid_ids: &[u16],
        win_start: usize,
        win_end: usize,
    ) -> Option<u16> {
        let stop_at_battle_boundary = is_optional && self.is_pre_battle_attack_selection();
        let rows_have_zone_info = view.rows.iter().any(|r| {
            matches!(r.operation, CardChoiceOperation::CommitCard) && r.zone.is_some()
        });
        let zone_matches_row = |rz: Option<&CardChoiceZone>, ez: Option<&str>| -> bool {
            match (rz, ez) {
                (Some(CardChoiceZone::Hand), Some("hand")) => true,
                (Some(CardChoiceZone::Trash), Some("trash")) => true,
                (Some(CardChoiceZone::Security), Some("security")) => true,
                (
                    Some(CardChoiceZone::BattleSource | CardChoiceZone::BreedingSource),
                    Some("digivolutionCards"),
                ) => true,
                (Some(CardChoiceZone::BattleTop), Some("battleArea")) => true,
                (_, None) => true,
                _ => false,
            }
        };
        let mut had_candidate_cids = false;
        'scan: for fi in win_start..win_end {
            for (ei, ev) in self.rec.frames[fi].events.iter().enumerate() {
                if stop_at_battle_boundary
                    && matches!(
                        ev.get("kind").and_then(|v| v.as_str()),
                        Some("securityRevealed" | "battleCompared" | "attackEnded")
                    )
                {
                    break 'scan;
                }
                if self.consumed_events.contains(&(fi, ei)) {
                    continue;
                }
                let cids =
                    self.extract_intent_event_cids(fi, win_start, ev, kind, intent, target_seat);
                let ev_zone = self.infer_event_source_zone(fi, ev);
                let require_zone_match = rows_have_zone_info
                    && matches!(
                        ev_zone,
                        Some("hand" | "trash" | "security" | "digivolutionCards")
                    );
                for (ci, cid) in cids.iter().enumerate() {
                    if self.consumed_sub_items.contains(&(fi, ei, ci)) {
                        continue;
                    }
                    had_candidate_cids = true;
                    let zone_matched_row = view.rows.iter().find(|r| {
                        matches!(r.operation, CardChoiceOperation::CommitCard)
                            && valid_ids.contains(&r.action_id)
                            && r.card_id.as_deref() == Some(cid.as_str())
                            && zone_matches_row(r.zone.as_ref(), ev_zone)
                    });
                    let picked_row = if require_zone_match {
                        zone_matched_row
                    } else {
                        zone_matched_row.or_else(|| {
                            view.rows.iter().find(|r| {
                                matches!(r.operation, CardChoiceOperation::CommitCard)
                                    && valid_ids.contains(&r.action_id)
                                    && r.card_id.as_deref() == Some(cid.as_str())
                            })
                        })
                    };
                    if let Some(row) = picked_row {
                        self.consumed_sub_items.insert((fi, ei, ci));
                        if intent == CardChoiceIntent::Digivolve {
                            self.last_digivolve_card_id = Some(cid.clone());
                        }
                        if let Some(pid) = ev
                            .get("placedUnder")
                            .and_then(|pu| pu.get("permanentId"))
                            .and_then(|v| v.as_str())
                        {
                            let host_cid = find_perm_card_in_state(
                                &self.rec.frames[fi].state,
                                target_seat as usize,
                                pid,
                            );
                            self.pending_placed_under_host =
                                Some((target_seat, pid.to_string(), host_cid));
                        }
                        if cids.len() <= 1 {
                            self.consume_event(fi, ei);
                            self.consume_frame_card_siblings(fi, cid);
                        }
                        return Some(row.action_id);
                    }
                }
            }
        }
        // If Aegis recorded a matching card move in this window that isn't on the current page of a
        // paginated owned card choice (e.g. large hand+trash UnionZone), advance to the next page.
        if had_candidate_cids {
            if let Some(next_row) = view.rows.iter().find(|r| {
                matches!(r.operation, CardChoiceOperation::NextPage)
                    && valid_ids.contains(&r.action_id)
            }) {
                return Some(next_row.action_id);
            }
        }
        None
    }

    fn run(mut self, max_steps: u32) -> AegisReplayOutcome {
        // Initial mulligan: both players keep (our zones are already post-mulligan!).
        while self.game.current_phase == GamePhase::Mulligan && !self.game.game_over {
            let p = self.decision_player();
            self.game.decode_action(0, p);
        }

        while !self.game.game_over && self.steps < max_steps {
            // 1. Drain any parked PendingSelection first.
            if self.game.pending_selection.is_some() {
                // If the engine auto-ended a turn and/or auto-skipped Breeding into the next turn's
                // Start-of-Main-Phase triggers (e.g. `e1274fd2` Turn 2 -> Turn 3), advance past any
                // skipped `PassTurn`/`BreedingPass` actions so `[win_start, win_end)` covers the new
                // turn's Start-of-Main-Phase window instead of staying stuck on the previous turn!
                let logical_phase = self
                    .game
                    .pending_selection
                    .as_ref()
                    .map(|p| p.previous_phase)
                    .unwrap_or(self.game.current_phase);
                let turn_player = self.game.turn_player();
                while self.action_idx < self.actions.len() {
                    let act = &self.actions[self.action_idx];
                    let skip_pass = matches!(act.kind, TopActionKind::PassTurn)
                        && (act.turn < self.game.turn_count as u32
                            || (act.turn == self.game.turn_count as u32 && act.actor != turn_player));
                    let skip_breeding = matches!(act.kind, TopActionKind::BreedingPass)
                        && (act.turn < self.game.turn_count as u32
                            || (logical_phase == GamePhase::Main
                                && act.turn == self.game.turn_count as u32));
                    if skip_pass || skip_breeding {
                        self.win_start = act.frame_idx;
                        self.win_end = act.end_frame_idx;
                        self.consumed_events.clear();
                        self.consumed_trigger_order_events.clear();
                        self.trigger_order_cursor = [self.win_start; 2];
                        self.last_trigger_order_timing = [None, None];
                        self.consumed_sub_items.clear();
                        self.from_host_uses.clear();
                        self.consumed_link_cost_frames.clear();
                        self.last_multi_select_intent = None;
                        self.consumed_otherwise_spans.clear();
                        self.consumed_digivolve_spans.clear();
                        self.consumed_delete_spans.clear();
                        self.consumed_suspend_spans.clear();
                        self.consumed_digi_cost_frames.clear();
                        self.action_idx += 1;
                        continue;
                    }
                    break;
                }
                let actor = self.decision_player();
                match self.resolve_pending_selection() {
                    Ok(aid) => {
                        let mask = build_action_mask(&self.game, actor);
                        if aid as usize >= mask.len() || mask[aid as usize] < 0.5 {
                            return AegisReplayOutcome::Fail(AegisReplayFail {
                                kind: "illegal_selection_action".to_string(),
                                step: self.steps,
                                frame: self.win_start,
                                turn: self.game.turn_count as u32,
                                actor,
                                phase: format!("{:?}", self.game.current_phase),
                                card: self
                                    .game
                                    .pending_selection
                                    .as_ref()
                                    .and_then(|s| self.card_id_by_handle(s.source_card)),
                                detail: format!("chosen selection action {} not in mask", aid),
                            });
                        }
                        if self.verbose {
                            eprintln!(
                                "  [step {:3} t={} {:?} P{}] SEL -> action {} ({})",
                                self.steps,
                                self.game.turn_count,
                                self.game.current_phase,
                                actor,
                                aid,
                                self.game
                                    .pending_selection
                                    .as_ref()
                                    .map(|s| s.prompt.as_str())
                                    .unwrap_or("")
                            );
                        }
                        self.game.decode_action(aid, actor);
                        self.sync_new_perm_bindings_in_window();
                        self.steps += 1;
                        continue;
                    }
                    Err(fail) => {
                        // If the next recorded Aegis event is a surrender/timeout (e.g. a player
                        // timed out or conceded mid-prompt, as in `f5686163` f438), apply CONCEDE_GAME.
                        if let Some(TopAction {
                            kind: TopActionKind::Surrender { loser },
                            ..
                        }) = self.actions.get(self.action_idx)
                        {
                            let loser = *loser;
                            self.game.decode_action(sp::CONCEDE_GAME, loser);
                            self.action_idx += 1;
                            self.steps += 1;
                            continue;
                        }
                        return AegisReplayOutcome::Fail(fail);
                    }
                }
            }

            // 2. Otherwise we are at a top-level Breeding or Main decision point.
            if self.action_idx >= self.actions.len() {
                break;
            }

            // If the engine already ended the turn automatically (e.g. memory went < 0),
            // skip any trailing PassTurn from the previous turn.
            while self.action_idx < self.actions.len() {
                let act = &self.actions[self.action_idx];
                if matches!(act.kind, TopActionKind::PassTurn)
                    && (act.turn < self.game.turn_count as u32
                        || act.actor != self.decision_player())
                {
                    self.action_idx += 1;
                    continue;
                }
                // Skip BreedingPass if the engine already skipped Breeding (empty egg deck + no breeding Digimon).
                if matches!(act.kind, TopActionKind::BreedingPass)
                    && self.game.current_phase == GamePhase::Main
                    && act.turn == self.game.turn_count as u32
                {
                    self.action_idx += 1;
                    continue;
                }
                break;
            }
            if self.action_idx >= self.actions.len() {
                break;
            }

            let act = self.actions[self.action_idx].clone();
            let engine_actor = self.decision_player();

            // Surrender can happen regardless of actor/phase.
            if let TopActionKind::Surrender { loser } = act.kind {
                if self.verbose {
                    eprintln!("  [step {:3} t={}] SURRENDER P{}", self.steps, act.turn, loser);
                }
                self.game.decode_action(sp::CONCEDE_GAME, loser);
                self.action_idx += 1;
                self.steps += 1;
                continue;
            }

            // Sync permanent bindings right before this action.
            if act.frame_idx > 0 {
                self.sync_perm_bindings(act.frame_idx - 1);
            }

            if engine_actor != act.actor {
                return AegisReplayOutcome::Fail(AegisReplayFail {
                    kind: "actor_mismatch".to_string(),
                    step: self.steps,
                    frame: act.frame_idx,
                    turn: self.game.turn_count as u32,
                    actor: act.actor,
                    phase: format!("{:?}", self.game.current_phase),
                    card: None,
                    detail: format!(
                        "engine expected P{} (turn {}, phase {:?}, mem={}), Aegis action {:?} was P{} (turn {}, mem={})",
                        engine_actor,
                        self.game.turn_count,
                        self.game.current_phase,
                        self.game.memory,
                        act.kind,
                        act.actor,
                        act.turn,
                        act.memory_before
                    ),
                });
            }

            if self.check_memory && self.game.memory != act.memory_before {
                return AegisReplayOutcome::Fail(AegisReplayFail {
                    kind: "memory_mismatch".to_string(),
                    step: self.steps,
                    frame: act.frame_idx,
                    turn: self.game.turn_count as u32,
                    actor: act.actor,
                    phase: format!("{:?}", self.game.current_phase),
                    card: None,
                    detail: format!(
                        "before {:?}: engine memory={} vs Aegis memory={} (turn {})",
                        act.kind, self.game.memory, act.memory_before, act.turn
                    ),
                });
            }

            // Clear per-action transient metadata before mapping the new top-level action.
            self.pending_digivolve_cost = None;
            self.pending_digivolve_mechanic = None;
            self.pending_digivolve_card_id = None;
            self.last_digivolve_card_id = None;
            self.pending_placed_under_host = None;
            self.pending_play_cost = None;
            self.pending_link_host = None;
            self.pending_link_cost = None;

            // Map TopActionKind -> engine action_id.
            let mapped: Result<(u16, Option<String>), String> = match &act.kind {
                TopActionKind::Hatch { card_id, .. } => Ok((sp::HATCH, Some(card_id.clone()))),
                TopActionKind::MoveFromBreeding { card_id, .. } => {
                    Ok((sp::MOVE_FROM_BREEDING, Some(card_id.clone())))
                }
                TopActionKind::BreedingPass | TopActionKind::PassTurn => Ok((sp::PASS, None)),
                TopActionKind::PlayHand {
                    card_id,
                    mechanic,
                    dna_roots,
                    memory_delta,
                    ..
                } => {
                    let Some(slot) = self.find_hand_slot(act.actor, card_id) else {
                        return AegisReplayOutcome::Fail(AegisReplayFail {
                            kind: "hand_card_missing".to_string(),
                            step: self.steps,
                            frame: act.frame_idx,
                            turn: self.game.turn_count as u32,
                            actor: act.actor,
                            phase: format!("{:?}", self.game.current_phase),
                            card: Some(card_id.clone()),
                            detail: format!(
                                "Aegis played {} from P{} hand, but engine hand has {:?}",
                                card_id,
                                act.actor,
                                self.game.players[act.actor as usize]
                                    .hand
                                    .iter()
                                    .map(|c| c.card_id(&self.game.card_data))
                                    .collect::<Vec<_>>()
                            ),
                        });
                    };
                    self.pending_play_cost = Some((card_id.clone(), *memory_delta));
                    if mechanic.as_deref() == Some("dna") {
                        self.pending_dna_roots = dna_roots.clone();
                        Ok((sp::DNA_DIGIVOLVE_START + slot as u16, Some(card_id.clone())))
                    } else {
                        Ok((sp::PLAY_HAND_START + slot as u16, Some(card_id.clone())))
                    }
                }
                TopActionKind::Link {
                    card_id,
                    from_hand,
                    source_perm_id,
                    host_perm_id,
                    memory_delta,
                } => {
                    self.pending_link_host = host_perm_id.clone();
                    self.pending_link_cost = Some(*memory_delta);
                    if *from_hand {
                        let Some(slot) = self.find_hand_slot(act.actor, card_id) else {
                            return AegisReplayOutcome::Fail(AegisReplayFail {
                                kind: "hand_card_missing".to_string(),
                                step: self.steps,
                                frame: act.frame_idx,
                                turn: self.game.turn_count as u32,
                                actor: act.actor,
                                phase: format!("{:?}", self.game.current_phase),
                                card: Some(card_id.clone()),
                                detail: format!(
                                    "Aegis linked {} from P{} hand, but engine hand has {:?}",
                                    card_id,
                                    act.actor,
                                    self.game.players[act.actor as usize]
                                        .hand
                                        .iter()
                                        .map(|c| c.card_id(&self.game.card_data))
                                        .collect::<Vec<_>>()
                                ),
                            });
                        };
                        Ok((sp::HAND_EFFECT_START + slot as u16, Some(card_id.clone())))
                    } else {
                        let slot = source_perm_id
                            .as_deref()
                            .and_then(|pid| self.find_engine_battle_slot(act.actor, pid, Some(card_id.as_str())))
                            .or_else(|| {
                                self.game.players[act.actor as usize]
                                    .battle_area
                                    .iter()
                                    .position(|ep| ep.top_card().card_id(&self.game.card_data) == card_id.as_str())
                            });
                        match slot {
                            Some(s) => Ok((
                                sp::FIELD_EFFECT_START
                                    + (s as u16) * sp::EFFECTS_PER_PERMANENT
                                    + sp::FIELD_EFFECT_SLOT_FOR_LINK,
                                Some(card_id.clone()),
                            )),
                            None => Err(format!("link source {} ({:?}) not found on board", card_id, source_perm_id)),
                        }
                    }
                }
                TopActionKind::Digivolve {
                    card_id,
                    target_perm_id,
                    target_card_id_before,
                    in_breeding,
                    mechanic,
                    memory_delta,
                } => {
                    let Some(hslot) = self.find_hand_slot(act.actor, card_id) else {
                        return AegisReplayOutcome::Fail(AegisReplayFail {
                            kind: "hand_card_missing".to_string(),
                            step: self.steps,
                            frame: act.frame_idx,
                            turn: self.game.turn_count as u32,
                            actor: act.actor,
                            phase: format!("{:?}", self.game.current_phase),
                            card: Some(card_id.clone()),
                            detail: format!(
                                "Aegis digivolved {} from P{} hand, but engine hand has {:?}",
                                card_id,
                                act.actor,
                                self.game.players[act.actor as usize]
                                    .hand
                                    .iter()
                                    .map(|c| c.card_id(&self.game.card_data))
                                    .collect::<Vec<_>>()
                            ),
                        });
                    };
                    let target_slot = if *in_breeding {
                        Some(sp::BREEDING_TARGET as usize)
                    } else {
                        self.find_engine_battle_slot(
                            act.actor,
                            target_perm_id,
                            target_card_id_before.as_deref(),
                        )
                    };
                    let Some(tslot) = target_slot else {
                        return AegisReplayOutcome::Fail(AegisReplayFail {
                            kind: "target_missing".to_string(),
                            step: self.steps,
                            frame: act.frame_idx,
                            turn: self.game.turn_count as u32,
                            actor: act.actor,
                            phase: format!("{:?}", self.game.current_phase),
                            card: Some(card_id.clone()),
                            detail: format!(
                                "digivolve target {} ({:?}) not found on P{} board",
                                target_perm_id, target_card_id_before, act.actor
                            ),
                        });
                    };
                    self.pending_digivolve_cost = Some(*memory_delta);
                    self.pending_digivolve_mechanic = Some(mechanic.clone());
                    self.pending_digivolve_card_id = Some(card_id.clone());
                    Ok((
                        sp::encode_digivolve(hslot as u16, tslot as u16),
                        Some(card_id.clone()),
                    ))
                }
                TopActionKind::Attack {
                    attacker_perm_id,
                    attacker_card_id,
                    target_player,
                    target_perm_id,
                    target_card_id,
                } => {
                    let Some(aslot) = self.find_engine_battle_slot(
                        act.actor,
                        attacker_perm_id,
                        Some(attacker_card_id.as_str()),
                    ) else {
                        return AegisReplayOutcome::Fail(AegisReplayFail {
                            kind: "attacker_missing".to_string(),
                            step: self.steps,
                            frame: act.frame_idx,
                            turn: self.game.turn_count as u32,
                            actor: act.actor,
                            phase: format!("{:?}", self.game.current_phase),
                            card: Some(attacker_card_id.clone()),
                            detail: format!(
                                "attacker {} ({}) not found on P{} board",
                                attacker_perm_id, attacker_card_id, act.actor
                            ),
                        });
                    };
                    let tslot = if *target_player {
                        Some(sp::SECURITY_TARGET as usize)
                    } else if let Some(tpid) = target_perm_id {
                        self.find_engine_battle_slot(
                            1 - act.actor,
                            tpid,
                            target_card_id.as_deref(),
                        )
                    } else {
                        None
                    };
                    let Some(tslot) = tslot else {
                        return AegisReplayOutcome::Fail(AegisReplayFail {
                            kind: "attack_target_missing".to_string(),
                            step: self.steps,
                            frame: act.frame_idx,
                            turn: self.game.turn_count as u32,
                            actor: act.actor,
                            phase: format!("{:?}", self.game.current_phase),
                            card: Some(attacker_card_id.clone()),
                            detail: format!(
                                "attack target {:?} ({:?}) not found on P{} board",
                                target_perm_id,
                                target_card_id,
                                1 - act.actor
                            ),
                        });
                    };
                    let mut aid = sp::encode_attack(aslot as u16, tslot as u16);
                    let mask = build_action_mask(&self.game, act.actor);
                    if (aid as usize) >= mask.len() || mask[aid as usize] <= 0.5 {
                        // Disambiguate duplicate copies sharing `attacker_card_id` (e.g. `85606972`
                        // f=542 where `perm-1` `EX12-057` at slot 0 is already suspended while
                        // `perm-23` `EX12-057` at slot 2 is unsuspended and legal to attack!).
                        let atk_slots: Vec<usize> = self.game.players[act.actor as usize]
                            .battle_area
                            .iter()
                            .enumerate()
                            .filter_map(|(i, ep)| {
                                (ep.top_card().card_id(&self.game.card_data)
                                    == attacker_card_id.as_str())
                                .then_some(i)
                            })
                            .collect();
                        let tgt_slots: Vec<usize> = if *target_player {
                            vec![sp::SECURITY_TARGET as usize]
                        } else if let Some(ref tcid) = target_card_id {
                            let mut v: Vec<usize> = self.game.players[(1 - act.actor) as usize]
                                .battle_area
                                .iter()
                                .enumerate()
                                .filter_map(|(i, ep)| {
                                    (ep.top_card().card_id(&self.game.card_data) == tcid.as_str())
                                        .then_some(i)
                                })
                                .collect();
                            if !v.contains(&tslot) {
                                v.insert(0, tslot);
                            }
                            v
                        } else {
                            vec![tslot]
                        };
                        'find_legal_atk: for a_i in atk_slots {
                            for &t_i in &tgt_slots {
                                let cand = sp::encode_attack(a_i as u16, t_i as u16);
                                if (cand as usize) < mask.len() && mask[cand as usize] > 0.5 {
                                    aid = cand;
                                    break 'find_legal_atk;
                                }
                            }
                        }
                    }
                    Ok((aid, Some(attacker_card_id.clone())))
                }
                TopActionKind::ActivateEffect {
                    source_card_id,
                    source_perm_id,
                    from_hand,
                    ..
                } => {
                    let mask = build_action_mask(&self.game, act.actor);
                    let mut found: Option<u16> = None;
                    if *from_hand {
                        for (slot, cs) in self.game.players[act.actor as usize].hand.iter().enumerate() {
                            if cs.card_id(&self.game.card_data) == source_card_id.as_str() {
                                let aid = sp::HAND_EFFECT_START + slot as u16;
                                if (aid as usize) < mask.len() && mask[aid as usize] > 0.5 {
                                    found = Some(aid);
                                    break;
                                }
                            }
                        }
                    }
                    if found.is_none() {
                        // Search legal field effects on matching permanent.
                        for (slot, ep) in self.game.players[act.actor as usize].battle_area.iter().enumerate() {
                            let matches_perm = source_perm_id
                                .as_deref()
                                .and_then(|pid| self.perm_to_engine_card.get(pid))
                                .is_some_and(|ci| ep.card_sources.iter().any(|c| c.card_index == *ci));
                            let matches_card = ep.top_card().card_id(&self.game.card_data) == source_card_id.as_str();
                            if matches_perm || matches_card {
                                for eff_idx in 0..sp::EFFECTS_PER_PERMANENT {
                                    let aid = sp::FIELD_EFFECT_START
                                        + (slot as u16) * sp::EFFECTS_PER_PERMANENT
                                        + eff_idx;
                                    if (aid as usize) < mask.len() && mask[aid as usize] > 0.5 {
                                        found = Some(aid);
                                        break;
                                    }
                                }
                            }
                            if found.is_some() {
                                break;
                            }
                        }
                    }
                    if found.is_none() {
                        // Search legal trash effects.
                        for (slot, cs) in self.game.players[act.actor as usize].trash.iter().enumerate() {
                            if cs.card_id(&self.game.card_data) == source_card_id.as_str() {
                                let aid = sp::TRASH_EFFECT_START + slot as u16;
                                if (aid as usize) < mask.len() && mask[aid as usize] > 0.5 {
                                    found = Some(aid);
                                    break;
                                }
                            }
                        }
                    }
                    match found {
                        Some(aid) => Ok((aid, Some(source_card_id.clone()))),
                        None => Err(format!(
                            "activated effect of {} ({:?}) has no legal field/hand/trash action in mask",
                            source_card_id, source_perm_id
                        )),
                    }
                }
                TopActionKind::Surrender { .. } => unreachable!(),
            };

            let (action_id, card_opt) = match mapped {
                Ok(pair) => pair,
                Err(msg) => {
                    return AegisReplayOutcome::Fail(AegisReplayFail {
                        kind: "illegal_action".to_string(),
                        step: self.steps,
                        frame: act.frame_idx,
                        turn: self.game.turn_count as u32,
                        actor: act.actor,
                        phase: format!("{:?}", self.game.current_phase),
                        card: None,
                        detail: msg,
                    });
                }
            };

            let mask = build_action_mask(&self.game, act.actor);
            if action_id as usize >= mask.len() || mask[action_id as usize] < 0.5 {
                let sample: Vec<u16> = mask
                    .iter()
                    .enumerate()
                    .filter_map(|(i, &v)| if v > 0.5 { Some(i as u16) } else { None })
                    .take(12)
                    .collect();
                return AegisReplayOutcome::Fail(AegisReplayFail {
                    kind: "illegal_action".to_string(),
                    step: self.steps,
                    frame: act.frame_idx,
                    turn: self.game.turn_count as u32,
                    actor: act.actor,
                    phase: format!("{:?}", self.game.current_phase),
                    card: card_opt,
                    detail: format!(
                        "action {} ({:?}) masked out by engine; legal sample={:?}",
                        action_id, act.kind, sample
                    ),
                });
            }

            if self.verbose {
                eprintln!(
                    "  [step {:3} f={:3} t={} {:?} P{} mem={:+}] {:?} -> action {}",
                    self.steps,
                    act.frame_idx,
                    act.turn,
                    self.game.current_phase,
                    act.actor,
                    self.game.memory,
                    act.kind,
                    action_id
                );
            }

            self.win_start = act.frame_idx;
            self.win_end = act.end_frame_idx;
            self.consumed_events.clear();
            self.consumed_trigger_order_events.clear();
            self.trigger_order_cursor = [self.win_start; 2];
            self.last_trigger_order_timing = [None, None];
            self.consumed_sub_items.clear();
            self.from_host_uses.clear();
            self.consumed_link_cost_frames.clear();
            self.consumed_digi_cost_frames.clear();
            self.last_multi_select_intent = None;
            self.consumed_otherwise_spans.clear();
            self.consumed_digivolve_spans.clear();
            self.consumed_delete_spans.clear();
            self.consumed_suspend_spans.clear();
            self.consumed_dp_spans.clear();
            self.action_idx += 1;

            self.game.decode_action(action_id, act.actor);
            self.steps += 1;

            // Record newly created permanent binding immediately if applicable.
            self.sync_perm_bindings(act.frame_idx);
        }

        // Terminal winner check.
        if self.game.winner != self.rec.winner_seat {
            return AegisReplayOutcome::Fail(AegisReplayFail {
                kind: "winner_mismatch".to_string(),
                step: self.steps,
                frame: self.win_start,
                turn: self.game.turn_count as u32,
                actor: self.decision_player(),
                phase: format!("{:?}", self.game.current_phase),
                card: None,
                detail: format!(
                    "expected winner {:?} vs engine winner {:?} (game_over={}, remaining_actions={})",
                    self.rec.winner_seat,
                    self.game.winner,
                    self.game.game_over,
                    self.actions.len().saturating_sub(self.action_idx)
                ),
            });
        }

        AegisReplayOutcome::Pass {
            steps_consumed: self.steps,
            turns: self.game.turn_count as u32,
            winner: self.game.winner,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CardChoiceIntent {
    DnaDigivolve,
    Digivolve,
    Play,
    Link,
    Trash,
    PlaceUnder,
    PlaceSecurity,
    ReturnToHand,
    ReturnToDeck,
    Any,
}

fn classify_card_choice_intent(prompt_lo: &str) -> CardChoiceIntent {
    let mentions_from_trash = prompt_lo.contains("from your trash")
        || prompt_lo.contains("from trash")
        || prompt_lo.contains("opponent's trash");
    if prompt_lo.contains("assembly") || prompt_lo.contains("digixros") {
        return CardChoiceIntent::PlaceUnder;
    }
    // Hand-trash cost prompts that mention "from your trash" in the subsequent effect
    // (e.g. "Trash 1 card in your hand to use 1 [Titan] Option card from your trash") MUST still
    // classify as `Trash`, not `Play`!
    if prompt_lo.starts_with("trash ")
        || prompt_lo.contains("trash 1 card in your hand")
        || prompt_lo.contains("trash 1 card from your hand")
        || ((prompt_lo.contains("trash 1")
            || prompt_lo.contains("trash a ")
            || prompt_lo.contains("trash an ")
            || prompt_lo.contains("trash another")
            || prompt_lo.contains("discard"))
            && !mentions_from_trash)
    {
        return CardChoiceIntent::Trash;
    }
    if (prompt_lo.contains("place") || prompt_lo.contains("placing"))
        && prompt_lo.contains("security")
    {
        return CardChoiceIntent::PlaceSecurity;
    }
    if (prompt_lo.contains("place") || prompt_lo.contains("placing"))
        && (prompt_lo.contains("under")
            || prompt_lo.contains("digivolution card")
            || prompt_lo.contains("bottom digivolution")
            || prompt_lo.contains("top digivolution")
            || prompt_lo.starts_with("place the second ")
            || prompt_lo.starts_with("place the first "))
    {
        return CardChoiceIntent::PlaceUnder;
    }
    if prompt_lo.contains("link")
        && (prompt_lo.contains("card to link")
            || prompt_lo.contains("may link")
            || prompt_lo.contains("link 1")
            || prompt_lo.contains("to link"))
    {
        return CardChoiceIntent::Link;
    }
    if (prompt_lo.contains("return") || prompt_lo.contains("add"))
        && (prompt_lo.contains("to the hand")
            || prompt_lo.contains("to your hand")
            || prompt_lo.contains("to hand"))
    {
        return CardChoiceIntent::ReturnToHand;
    }
    if prompt_lo.contains("dna material") {
        return CardChoiceIntent::Any;
    }
    if prompt_lo.contains("dna") {
        return CardChoiceIntent::DnaDigivolve;
    }
    if prompt_lo.contains("digivolve") {
        return CardChoiceIntent::Digivolve;
    }
    if prompt_lo.contains("play ") || prompt_lo.contains("to play") || prompt_lo.contains("use ") {
        return CardChoiceIntent::Play;
    }
    if prompt_lo.contains("bottom of the deck")
        || prompt_lo.contains("top of the deck")
        || prompt_lo.contains("to the deck")
        || prompt_lo.contains("bottom of their deck")
        || prompt_lo.contains("top of their deck")
        || prompt_lo.contains("to their deck")
        || prompt_lo.contains("bottom of your deck")
        || prompt_lo.contains("top of your deck")
    {
        return CardChoiceIntent::ReturnToDeck;
    }
    if prompt_lo.contains("trash") && !mentions_from_trash {
        return CardChoiceIntent::Trash;
    }
    CardChoiceIntent::Any
}

fn token_overlap(a: &str, b: &str) -> usize {
    let sa: HashSet<&str> = a
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 3)
        .collect();
    let sb: HashSet<&str> = b
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 3)
        .collect();
    sa.intersection(&sb).count()
}

fn trigger_label_score(ev_text_lo: &str, label_lo: &str) -> usize {
    let sa: HashSet<&str> = ev_text_lo
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 2)
        .collect();
    let sb: HashSet<&str> = label_lo
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 2)
        .collect();
    sa.intersection(&sb).count()
}

pub fn replay_aegis_recording(
    rec: &AegisRecording,
    card_data: &HashMap<String, CardData>,
    config: &AegisReplayConfig,
) -> AegisReplayOutcome {
    let zones = match reconstruct_initial_zones(rec) {
        Ok(z) => z,
        Err(e) => return AegisReplayOutcome::Skipped { reason: e },
    };
    if zones.has_midgame_shuffle {
        return AegisReplayOutcome::Skipped {
            reason: "recording has mid-game deck shuffle (not yet supported)".into(),
        };
    }

    let deck0 = to_ordered_engine_deck(&zones.players[0]);
    let deck1 = to_ordered_engine_deck(&zones.players[1]);

    // Check unknown cards before constructing game.
    let mut unknown: Vec<String> = Vec::new();
    for cid in deck0.iter().chain(deck1.iter()) {
        if !card_data.contains_key(cid) && !unknown.contains(cid) {
            unknown.push(cid.clone());
        }
    }
    if !unknown.is_empty() {
        return AegisReplayOutcome::Skipped {
            reason: format!("unknown cards not in cards.json: {:?}", unknown),
        };
    }

    let game = match Game::new_with_ordered_decks(
        &[deck0, deck1],
        card_data,
        Rules::standard(),
        Some(0),
        zones.first_player,
    ) {
        Ok(g) => g,
        Err(e) => {
            return AegisReplayOutcome::Fail(AegisReplayFail {
                kind: "game_construction".to_string(),
                step: 0,
                frame: zones.start_frame_index,
                turn: 0,
                actor: zones.first_player,
                phase: "Init".to_string(),
                card: None,
                detail: e,
            });
        }
    };

    let actions = extract_top_actions(rec, zones.start_frame_index);
    let driver = Driver {
        rec,
        game,
        actions,
        action_idx: 0,
        consumed_events: HashSet::new(),
        consumed_trigger_order_events: HashSet::new(),
        trigger_order_cursor: [zones.start_frame_index; 2],
        last_trigger_order_timing: [None, None],
        consumed_sub_items: HashSet::new(),
        from_host_uses: HashMap::new(),
        consumed_link_cost_frames: HashSet::new(),
        consumed_digi_cost_frames: HashSet::new(),
        win_start: zones.start_frame_index,
        win_end: zones.start_frame_index,
        perm_to_engine_card: HashMap::new(),
        perm_to_engine_stack: HashMap::new(),
        inst_to_card: zones.inst_to_card,
        pending_dna_roots: Vec::new(),
        pending_digivolve_cost: None,
        pending_digivolve_mechanic: None,
        pending_digivolve_card_id: None,
        last_digivolve_card_id: None,
        pending_placed_under_host: None,
        last_multi_select_intent: None,
        consumed_otherwise_spans: HashSet::new(),
        consumed_digivolve_spans: HashSet::new(),
        consumed_delete_spans: HashSet::new(),
        consumed_suspend_spans: HashSet::new(),
        consumed_dp_spans: HashSet::new(),
        pending_play_cost: None,
        pending_link_host: None,
        pending_link_cost: None,
        steps: 0,
        verbose: config.verbose,
        check_memory: config.check_memory,
    };
    driver.run(config.max_steps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::{AegisDeck, AegisFrame, AegisRecording};
    use digimon_engine::card_data::CardData;
    use digimon_engine::debug_runner::make_test_card;
    use digimon_engine::enums::{CardColor, CardKind};
    use serde_json::json;

    fn synth_card(id: &str, kind: CardKind, level: Option<u8>, cost: u16, dp: Option<i32>) -> CardData {
        let mut c = make_test_card(id, id);
        c.card_kind = kind;
        c.level = level;
        c.play_cost = cost;
        c.dp = dp;
        c.colors = vec![CardColor::Black];
        c
    }

    #[test]
    fn replay_synthetic_hatch_pass_and_concede_passes() {
        let mut cards = HashMap::new();
        cards.insert("EGG-1".into(), synth_card("EGG-1", CardKind::DigiEgg, Some(2), 0, None));
        cards.insert("MON-3".into(), synth_card("MON-3", CardKind::Digimon, Some(3), 3, Some(2000)));

        let deck = AegisDeck {
            deck_name: "Synth".into(),
            main_deck: vec!["MON-3".into(); 50],
            egg_deck: vec!["EGG-1".into(); 4],
        };
        let mk_hand = |seat: usize| -> Vec<Value> {
            (0..5)
                .map(|i| json!({ "instanceId": format!("s{seat}-h{i}"), "cardId": "MON-3" }))
                .collect()
        };
        let mk_state = |turn: u32, turn_seat: u8, phase: &str, mem: i16, p0_breeding: Value| {
            json!({
                "turnCount": turn,
                "turnSeat": turn_seat,
                "phase": phase,
                "memory": mem,
                "players": [
                    {
                        "hand": mk_hand(0),
                        "battleArea": [],
                        "breedingArea": p0_breeding,
                        "trash": [],
                        "security": [],
                        "deckCount": 40
                    },
                    {
                        "hand": mk_hand(1),
                        "battleArea": [],
                        "breedingArea": null,
                        "trash": [],
                        "security": [],
                        "deckCount": 40
                    }
                ]
            })
        };

        let frames = vec![
            AegisFrame {
                index: 0,
                at_ms: 0,
                state: mk_state(0, 0, "Active", 0, Value::Null),
                events: vec![json!({"kind": "phaseChanged", "phase": "Active", "turnSeat": 0, "turnCount": 0})],
            },
            AegisFrame {
                index: 1,
                at_ms: 10,
                state: mk_state(1, 0, "Breeding", 0, Value::Null),
                events: vec![json!({"kind": "phaseChanged", "phase": "Breeding", "turnSeat": 0, "turnCount": 1})],
            },
            AegisFrame {
                index: 2,
                at_ms: 20,
                state: mk_state(
                    1,
                    0,
                    "Breeding",
                    0,
                    json!({"permanentId": "perm-1", "topCard": {"instanceId": "s0-e0", "cardId": "EGG-1"}}),
                ),
                events: vec![json!({"kind": "hatched", "seat": 0, "cardId": "EGG-1", "permanentId": "perm-1"})],
            },
            AegisFrame {
                index: 3,
                at_ms: 30,
                state: mk_state(
                    1,
                    0,
                    "Main",
                    0,
                    json!({"permanentId": "perm-1", "topCard": {"instanceId": "s0-e0", "cardId": "EGG-1"}}),
                ),
                events: vec![json!({"kind": "phaseChanged", "phase": "Main", "turnSeat": 0, "turnCount": 1})],
            },
            AegisFrame {
                index: 4,
                at_ms: 40,
                state: mk_state(
                    1,
                    0,
                    "Main",
                    -3,
                    json!({"permanentId": "perm-1", "topCard": {"instanceId": "s0-e0", "cardId": "EGG-1"}}),
                ),
                events: vec![json!({"kind": "memoryChanged", "from": 0, "to": -3, "reason": "passTurn"})],
            },
            AegisFrame {
                index: 5,
                at_ms: 50,
                state: mk_state(
                    1,
                    0,
                    "End",
                    -3,
                    json!({"permanentId": "perm-1", "topCard": {"instanceId": "s0-e0", "cardId": "EGG-1"}}),
                ),
                events: vec![json!({"kind": "turnEnded", "endingSeat": 0, "nextSeat": 1, "turnCount": 1})],
            },
            AegisFrame {
                index: 6,
                at_ms: 60,
                state: mk_state(
                    2,
                    1,
                    "Breeding",
                    3,
                    json!({"permanentId": "perm-1", "topCard": {"instanceId": "s0-e0", "cardId": "EGG-1"}}),
                ),
                events: vec![json!({
                    "kind": "gameOver",
                    "reason": "surrender",
                    "result": {"winnerSeat": 0}
                })],
            },
        ];

        let rec = AegisRecording {
            id: "synth-001".into(),
            version: 1,
            mode: "casual".into(),
            players: vec!["P0".into(), "P1".into()],
            winner_seat: Some(0),
            decks: vec![Some(deck.clone()), Some(deck)],
            frames,
        };

        let out = replay_aegis_recording(&rec, &cards, &AegisReplayConfig::default());
        match out {
            AegisReplayOutcome::Pass { winner, .. } => assert_eq!(winner, Some(0)),
            other => panic!("expected synthetic Aegis replay pass, got {other:?}"),
        }
    }

    #[test]
    fn classify_card_choice_intent_distinguishes_dna_and_hand_trash_costs() {
        assert_eq!(
            classify_card_choice_intent("choose a digimon card from hand to dna digivolve into"),
            CardChoiceIntent::DnaDigivolve
        );
        assert_eq!(
            classify_card_choice_intent(
                "trash 1 card in your hand to use 1 [titan] option card from your trash"
            ),
            CardChoiceIntent::Trash
        );
        assert_eq!(
            classify_card_choice_intent("free-digivolve into a puppet digimon card"),
            CardChoiceIntent::Digivolve
        );
        assert_eq!(
            classify_card_choice_intent("assembly: select 4 card(s) from trash to place under."),
            CardChoiceIntent::PlaceUnder
        );
        assert_eq!(
            classify_card_choice_intent(
                "return 5 cards from your opponent's trash to the bottom of their deck"
            ),
            CardChoiceIntent::ReturnToDeck
        );
        assert_eq!(
            classify_card_choice_intent(
                "return 1 of each digimon card with different levels from your opponent's trash to the top of their deck"
            ),
            CardChoiceIntent::ReturnToDeck
        );
    }
}
