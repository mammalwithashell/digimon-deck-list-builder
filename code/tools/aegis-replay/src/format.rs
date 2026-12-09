//! Parser, v2 delta-patch reconstructor, and exact post-mulligan initial-zone
//! reconstructor for Aegis `.aegis-replay` files.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::Read;
use std::path::Path;

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Top-level deck metadata stored in `.aegis-replay`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AegisDeck {
    #[serde(rename = "deckName", default)]
    pub deck_name: String,
    #[serde(rename = "mainDeck", default)]
    pub main_deck: Vec<String>,
    #[serde(rename = "eggDeck", default)]
    pub egg_deck: Vec<String>,
}

/// One reconstructed frame (full post-patch state + raw event list).
#[derive(Debug, Clone)]
pub struct AegisFrame {
    pub index: usize,
    pub at_ms: u64,
    pub events: Vec<Value>,
    pub state: Value,
}

/// Parsed `.aegis-replay` recording with all v1/v2 frames materialized.
#[derive(Debug, Clone)]
pub struct AegisRecording {
    pub id: String,
    pub version: u32,
    pub mode: String,
    pub players: Vec<String>,
    pub winner_seat: Option<u8>,
    pub decks: Vec<Option<AegisDeck>>,
    pub frames: Vec<AegisFrame>,
}

#[derive(Debug, Clone)]
pub struct PlayerInitialZones {
    pub hand: Vec<String>,
    /// Top-to-bottom: index 0 is checked first.
    pub security: Vec<String>,
    /// Top-to-bottom: index 0 is drawn first.
    pub library: Vec<String>,
    /// Top-to-bottom: index 0 is hatched first.
    pub eggs: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct InitialZones {
    pub first_player: u8,
    pub start_frame_index: usize,
    pub players: [PlayerInitialZones; 2],
    pub has_midgame_shuffle: bool,
    pub inst_to_card: HashMap<String, String>,
}

/// Apply an Aegis v2 delta patch (`{"r"}`, `{"o", "d"?}`, `{"a", "n"?}`) onto `state`.
pub fn apply_aegis_patch(state: Value, patch: &Value) -> Value {
    let Some(obj) = patch.as_object() else {
        return patch.clone();
    };
    if let Some(rep) = obj.get("r") {
        return rep.clone();
    }
    if obj.contains_key("o") || obj.contains_key("d") {
        let mut map = match state {
            Value::Object(m) => m,
            _ => Map::new(),
        };
        if let Some(Value::Array(dels)) = obj.get("d") {
            for k in dels {
                if let Some(ks) = k.as_str() {
                    map.remove(ks);
                }
            }
        }
        if let Some(Value::Object(inner)) = obj.get("o") {
            for (k, v_patch) in inner {
                let prev = map.remove(k).unwrap_or(Value::Null);
                map.insert(k.clone(), apply_aegis_patch(prev, v_patch));
            }
        }
        return Value::Object(map);
    }
    if let Some(Value::Object(arr_patches)) = obj.get("a") {
        let mut arr = match state {
            Value::Array(v) => v,
            _ => Vec::new(),
        };
        if let Some(new_len) = obj.get("n").and_then(|v| v.as_u64()) {
            arr.resize(new_len as usize, Value::Null);
        }
        for (idx_s, v_patch) in arr_patches {
            if let Ok(idx) = idx_s.parse::<usize>() {
                if idx >= arr.len() {
                    arr.resize(idx + 1, Value::Null);
                }
                let prev = std::mem::replace(&mut arr[idx], Value::Null);
                arr[idx] = apply_aegis_patch(prev, v_patch);
            }
        }
        return Value::Array(arr);
    }
    patch.clone()
}

/// Quick metadata-only read of an `.aegis-replay` file (skips frame patch
/// materialization) so `--only-implemented` can skip non-qualifying files fast.
pub fn peek_aegis_decks(path: &Path) -> Result<(String, Vec<Option<AegisDeck>>), String> {
    let raw = fs::read(path).map_err(|e| format!("read {}: {}", path.display(), e))?;
    let json_text = if raw.len() >= 2 && raw[0] == 0x1f && raw[1] == 0x8b {
        let mut dec = GzDecoder::new(raw.as_slice());
        let mut s = String::new();
        dec.read_to_string(&mut s)
            .map_err(|e| format!("gzip decode failed: {}", e))?;
        s
    } else {
        String::from_utf8(raw).map_err(|e| format!("utf8 decode failed: {}", e))?
    };
    #[derive(Deserialize)]
    struct HeaderOnly {
        #[serde(default)]
        id: String,
        #[serde(default)]
        decks: Vec<Option<AegisDeck>>,
    }
    let hdr: HeaderOnly =
        serde_json::from_str(&json_text).map_err(|e| format!("json header parse failed: {}", e))?;
    Ok((hdr.id, hdr.decks))
}

pub fn load_aegis_file(path: &Path) -> Result<AegisRecording, String> {
    let raw = fs::read(path).map_err(|e| format!("read {}: {}", path.display(), e))?;
    parse_aegis_bytes(&raw).map_err(|e| format!("parse {}: {}", path.display(), e))
}

pub fn parse_aegis_bytes(bytes: &[u8]) -> Result<AegisRecording, String> {
    // Support both gzip-compressed (.aegis-replay) and plain JSON (for tests).
    let json_text = if bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b {
        let mut dec = GzDecoder::new(bytes);
        let mut s = String::new();
        dec.read_to_string(&mut s)
            .map_err(|e| format!("gzip decode failed: {}", e))?;
        s
    } else {
        String::from_utf8(bytes.to_vec()).map_err(|e| format!("utf8 decode failed: {}", e))?
    };

    let root: Value =
        serde_json::from_str(&json_text).map_err(|e| format!("json parse failed: {}", e))?;

    let id = root
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string();
    let version = root.get("version").and_then(|v| v.as_u64()).unwrap_or(1) as u32;
    let mode = root
        .get("mode")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string();
    let players = root
        .get("players")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let winner_seat = root
        .get("winnerSeat")
        .and_then(|v| v.as_i64())
        .and_then(|w| if w == 0 || w == 1 { Some(w as u8) } else { None });

    let decks: Vec<Option<AegisDeck>> = root
        .get("decks")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .map(|entry| {
                    if entry.is_null() {
                        None
                    } else {
                        serde_json::from_value::<AegisDeck>(entry.clone()).ok()
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let raw_frames = root
        .get("frames")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "missing `frames` array".to_string())?;

    let mut frames = Vec::with_capacity(raw_frames.len());
    let mut cur_state = Value::Null;
    for (index, rf) in raw_frames.iter().enumerate() {
        let at_ms = rf.get("atMs").and_then(|v| v.as_u64()).unwrap_or(0);
        let events = rf
            .get("events")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        if let Some(st) = rf.get("state") {
            cur_state = st.clone();
        } else if let Some(patch) = rf.get("patch") {
            cur_state = apply_aegis_patch(cur_state, patch);
        }
        frames.push(AegisFrame {
            index,
            at_ms,
            events,
            state: cur_state.clone(),
        });
    }

    Ok(AegisRecording {
        id,
        version,
        mode,
        players,
        winner_seat,
        decks,
        frames,
    })
}

/// Normalize an Aegis card ID to our engine's card ID if needed.
/// Token IDs (e.g. `TOKEN-AthoRenePor-Token`) are preserved for logging; real cards pass through.
pub fn normalize_card_id(cid: &str) -> &str {
    cid.trim()
}

fn record_card_obj(c: &Value, inst_to_card: &mut HashMap<String, String>) {
    if let (Some(iid), Some(cid)) = (
        c.get("instanceId").and_then(|v| v.as_str()),
        c.get("cardId").and_then(|v| v.as_str()),
    ) {
        if !iid.is_empty() && !cid.is_empty() {
            inst_to_card.insert(iid.to_string(), cid.to_string());
        }
    }
}

fn infer_seat_from_event(ev: &Value, iids: &[&str]) -> Option<usize> {
    if let Some(s) = ev.get("fromSeat").and_then(|v| v.as_u64()) {
        if s <= 1 {
            return Some(s as usize);
        }
    }
    if let Some(s) = ev.get("seat").and_then(|v| v.as_u64()) {
        if s <= 1 {
            return Some(s as usize);
        }
    }
    if let Some(first) = iids.first() {
        if first.starts_with("s0-") || first.starts_with("hidden-s0-") {
            return Some(0);
        }
        if first.starts_with("s1-") || first.starts_with("hidden-s1-") {
            return Some(1);
        }
    }
    None
}

/// Reconstruct exact post-mulligan initial hands, security stacks, libraries, and egg decks
/// for both players from the full materialized Aegis frame stream.
pub fn reconstruct_initial_zones(rec: &AegisRecording) -> Result<InitialZones, String> {
    if rec.decks.len() < 2 {
        return Err("recording has fewer than 2 deck entries".into());
    }
    let deck0 = rec.decks[0]
        .as_ref()
        .ok_or_else(|| "seat 0 decklist missing".to_string())?;
    let deck1 = rec.decks[1]
        .as_ref()
        .ok_or_else(|| "seat 1 decklist missing".to_string())?;
    let decks = [deck0, deck1];

    // 1. Build global instanceId -> cardId table across all frames and events.
    let mut inst_to_card: HashMap<String, String> = HashMap::new();
    for frame in &rec.frames {
        if let Some(pls) = frame.state.get("players").and_then(|v| v.as_array()) {
            for pl in pls {
                for z in ["hand", "trash", "securityView", "delayZone"] {
                    if let Some(arr) = pl.get(z).and_then(|v| v.as_array()) {
                        for c in arr {
                            record_card_obj(c, &mut inst_to_card);
                        }
                    }
                }
                if let Some(opt) = pl.get("resolvingOption") {
                    record_card_obj(opt, &mut inst_to_card);
                }
                if let Some(ba) = pl.get("battleArea").and_then(|v| v.as_array()) {
                    for perm in ba {
                        if let Some(tc) = perm.get("topCard") {
                            record_card_obj(tc, &mut inst_to_card);
                        }
                        for sk in ["stack", "linked"] {
                            if let Some(arr) = perm.get(sk).and_then(|v| v.as_array()) {
                                for c in arr {
                                    record_card_obj(c, &mut inst_to_card);
                                }
                            }
                        }
                    }
                }
                if let Some(br) = pl.get("breeding") {
                    if let Some(tc) = br.get("topCard") {
                        record_card_obj(tc, &mut inst_to_card);
                    }
                    for sk in ["stack", "linked"] {
                        if let Some(arr) = br.get(sk).and_then(|v| v.as_array()) {
                            for c in arr {
                                record_card_obj(c, &mut inst_to_card);
                            }
                        }
                    }
                }
            }
        }
        for ev in &frame.events {
            if let (Some(iid), Some(cid)) = (
                ev.get("instanceId").and_then(|v| v.as_str()),
                ev.get("cardId").and_then(|v| v.as_str()),
            ) {
                if !iid.is_empty() && !cid.is_empty() {
                    inst_to_card.insert(iid.to_string(), cid.to_string());
                }
            }
            if let (Some(iids), Some(cids)) = (
                ev.get("instanceIds").and_then(|v| v.as_array()),
                ev.get("cardIds").and_then(|v| v.as_array()),
            ) {
                if iids.len() == cids.len() {
                    for (i, c) in iids.iter().zip(cids.iter()) {
                        if let (Some(iid), Some(cid)) = (i.as_str(), c.as_str()) {
                            if !iid.is_empty() && !cid.is_empty() {
                                inst_to_card.insert(iid.to_string(), cid.to_string());
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. Locate first post-mulligan Active frame and first player.
    let first_player = rec
        .frames
        .iter()
        .flat_map(|f| f.events.iter())
        .find_map(|ev| {
            if ev.get("kind").and_then(|v| v.as_str()) == Some("matchStarted") {
                ev.get("firstSeat").and_then(|v| v.as_u64()).map(|s| s as u8)
            } else {
                None
            }
        })
        .unwrap_or(0);

    let start_frame_index = rec
        .frames
        .iter()
        .position(|f| f.state.get("phase").and_then(|v| v.as_str()) == Some("Active"))
        .ok_or_else(|| "recording never reached Active phase".to_string())?;

    let start_players = rec.frames[start_frame_index]
        .state
        .get("players")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "start frame missing players".to_string())?;
    if start_players.len() < 2 {
        return Err("start frame has fewer than 2 players".into());
    }

    let mut hands: [Vec<String>; 2] = [Vec::new(), Vec::new()];
    let mut hand_iids: [HashSet<String>; 2] = [HashSet::new(), HashSet::new()];
    for s in 0..2 {
        if let Some(arr) = start_players[s].get("hand").and_then(|v| v.as_array()) {
            for c in arr {
                if let Some(cid) = c.get("cardId").and_then(|v| v.as_str()) {
                    hands[s].push(cid.to_string());
                }
                if let Some(iid) = c.get("instanceId").and_then(|v| v.as_str()) {
                    hand_iids[s].insert(iid.to_string());
                }
            }
        }
    }

    // 3. Walk frames from start_frame_index onward to collect exact observed deck, security, egg orders.
    // For deck reveals: a frame containing `cardRevealed` is ONLY a deck-top reveal when deckCount drops
    // or a subsequent cardsMoved with `from == "deck"` moves those cards. Track pending_reveal_batch
    // per seat and flush it into deck_order in cardRevealed order when a matching `from == "deck"` move occurs.
    #[derive(Debug, Clone)]
    enum SecSlot {
        Init(usize),
        Added(String),
    }

    let mut deck_order: [Vec<Option<String>>; 2] = [Vec::new(), Vec::new()];
    let mut deck_order_iid_slot: [HashMap<String, usize>; 2] = [HashMap::new(), HashMap::new()];
    let mut init_sec_cards: [[Option<String>; 5]; 2] = [
        [None, None, None, None, None],
        [None, None, None, None, None],
    ];
    let mut sec_sim: [VecDeque<SecSlot>; 2] = [
        VecDeque::from([
            SecSlot::Init(0),
            SecSlot::Init(1),
            SecSlot::Init(2),
            SecSlot::Init(3),
            SecSlot::Init(4),
        ]),
        VecDeque::from([
            SecSlot::Init(0),
            SecSlot::Init(1),
            SecSlot::Init(2),
            SecSlot::Init(3),
            SecSlot::Init(4),
        ]),
    ];
    let mut egg_order: [Vec<String>; 2] = [Vec::new(), Vec::new()];

    let mut seen_deck_iids: [HashSet<String>; 2] = [HashSet::new(), HashSet::new()];
    let mut seen_sec_iids: [HashSet<String>; 2] = [HashSet::new(), HashSet::new()];
    let mut returned_to_deck_iids: [HashSet<String>; 2] = [HashSet::new(), HashSet::new()];
    let mut pending_deck_reveals: [Vec<String>; 2] = [Vec::new(), Vec::new()];
    let mut has_midgame_shuffle = false;
    let mut prev_hand_iids: [HashSet<String>; 2] = [hand_iids[0].clone(), hand_iids[1].clone()];

    for fi in start_frame_index..rec.frames.len() {
        let frame = &rec.frames[fi];
        let turn_count = frame
            .state
            .get("turnCount")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);

        // Compute deckCount transitions once per frame (used by both silent Draw-phase draws
        // — which in Aegis commit on the Draw -> Breeding transition frame — and deck reveals).
        let prev_deck_counts = if fi > 0 {
            let mut arr = [0u64; 2];
            if let Some(pls) = rec.frames[fi - 1]
                .state
                .get("players")
                .and_then(|v| v.as_array())
            {
                for s in 0..2 {
                    arr[s] = pls
                        .get(s)
                        .and_then(|p| p.get("deckCount"))
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                }
            }
            arr
        } else {
            [0, 0]
        };
        let cur_deck_counts = {
            let mut arr = [0u64; 2];
            if let Some(pls) = frame.state.get("players").and_then(|v| v.as_array()) {
                for s in 0..2 {
                    arr[s] = pls
                        .get(s)
                        .and_then(|p| p.get("deckCount"))
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                }
            }
            arr
        };

        // Detect silent Draw-phase draws AND track newly added hand cardIds on every frame
        // (needed when `cardsMoved { from: "security"|"deck", to: "hand" }` uses an opaque
        // `hidden-*` instanceId while the receiving player's hand snapshot exposes the real cardId).
        let mut newly_added_hand_cids: [VecDeque<String>; 2] = [VecDeque::new(), VecDeque::new()];
        if fi > start_frame_index {
            let cur_phase = frame.state.get("phase").and_then(|v| v.as_str()).unwrap_or("");
            let has_explicit_deck_move = frame.events.iter().any(|ev| {
                ev.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                    && ev.get("from").and_then(|v| v.as_str()) == Some("deck")
            });
            let has_explicit_hand_move = frame.events.iter().any(|ev| {
                ev.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                    && ev.get("to").and_then(|v| v.as_str()) == Some("hand")
            });
            if let Some(pls) = frame.state.get("players").and_then(|v| v.as_array()) {
                for s in 0..2 {
                    let cur_hand: Vec<(String, Option<String>)> = pls
                        .get(s)
                        .and_then(|p| p.get("hand"))
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|c| {
                                    let iid = c.get("instanceId")?.as_str()?.to_string();
                                    let cid = c
                                        .get("cardId")
                                        .and_then(|v| v.as_str())
                                        .filter(|s| !s.is_empty())
                                        .map(|s| s.to_string())
                                        .or_else(|| inst_to_card.get(&iid).cloned());
                                    Some((iid, cid))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let is_silent_draw = !has_explicit_deck_move
                        && !has_explicit_hand_move
                        && (cur_phase == "Draw"
                            || (cur_phase == "Breeding"
                                && cur_deck_counts[s] < prev_deck_counts[s]));
                    for (iid, cid) in &cur_hand {
                        if !prev_hand_iids[s].contains(iid) {
                            if let Some(c) = cid {
                                newly_added_hand_cids[s].push_back(c.clone());
                            }
                            if is_silent_draw
                                && !seen_deck_iids[s].contains(iid)
                                && !returned_to_deck_iids[s].contains(iid)
                                && !hand_iids[s].contains(iid)
                            {
                                seen_deck_iids[s].insert(iid.clone());
                                if deck_order[s].len() < 40 {
                                    let slot = deck_order[s].len();
                                    if cid.is_none() {
                                        deck_order_iid_slot[s].insert(iid.clone(), slot);
                                    }
                                    deck_order[s].push(cid.clone());
                                }
                            }
                        }
                    }
                    prev_hand_iids[s] = cur_hand.into_iter().map(|(i, _)| i).collect();
                }
            }
        }
        // Check if this frame has cardRevealed events that correspond to a deck reveal (deckCount drops
        // here or within the next few frames, or a cardsMoved from="deck" appears within 4 frames).
        let frame_reveals: Vec<(usize, String)> = frame
            .events
            .iter()
            .filter_map(|ev| {
                if ev.get("kind").and_then(|v| v.as_str()) == Some("cardRevealed") {
                    let s = ev.get("seat").and_then(|v| v.as_u64())? as usize;
                    let cid = ev.get("cardId").and_then(|v| v.as_str())?.to_string();
                    if s < 2 {
                        return Some((s, cid));
                    }
                }
                None
            })
            .collect();

        if !frame_reveals.is_empty() {
            for (s, cid) in &frame_reveals {
                let s = *s;
                if deck_order[s].len() >= 40 {
                    continue;
                }
                let deck_dropped = cur_deck_counts[s] < prev_deck_counts[s];
                // Do not treat hand-reveals (e.g. BT26-091 revealing a card from hand before
                // placing it under a Tamer) as deck-top reveals when deckCount did not drop.
                let moved_from_hand_now = !deck_dropped
                    && (fi..rec.frames.len().min(fi + 2)).any(|fj| {
                        rec.frames[fj].events.iter().any(|ev2| {
                            if ev2.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                                && ev2.get("from").and_then(|v| v.as_str()) == Some("hand")
                            {
                                let iids: Vec<&str> = ev2
                                    .get("instanceIds")
                                    .and_then(|v| v.as_array())
                                    .map(|a| a.iter().filter_map(|x| x.as_str()).collect())
                                    .unwrap_or_default();
                                infer_seat_from_event(ev2, &iids) == Some(s)
                            } else {
                                false
                            }
                        })
                    });
                let mut moved_from_deck_soon = false;
                if !deck_dropped && !moved_from_hand_now {
                    for fj in fi..rec.frames.len().min(fi + 6) {
                        for ev2 in &rec.frames[fj].events {
                            if ev2.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                                && ev2.get("from").and_then(|v| v.as_str()) == Some("deck")
                            {
                                let iids: Vec<&str> = ev2
                                    .get("instanceIds")
                                    .and_then(|v| v.as_array())
                                    .map(|a| a.iter().filter_map(|x| x.as_str()).collect())
                                    .unwrap_or_default();
                                if infer_seat_from_event(ev2, &iids) == Some(s) {
                                    // Skip regular draws and cards already returned to deck bottom.
                                    let all_returned = !iids.is_empty()
                                        && iids
                                            .iter()
                                            .all(|iid| returned_to_deck_iids[s].contains(*iid));
                                    if !all_returned
                                        && ev2.get("drawReason").is_none()
                                        && ev2.get("handAddition").and_then(|v| v.as_str())
                                            != Some("draw")
                                    {
                                        moved_from_deck_soon = true;
                                    }
                                }
                            }
                        }
                    }
                }
                if deck_dropped || moved_from_deck_soon {
                    deck_order[s].push(Some(cid.clone()));
                    pending_deck_reveals[s].push(cid.clone());
                }
            }
        }

        for ev in &frame.events {
            let Some(kind) = ev.get("kind").and_then(|v| v.as_str()) else {
                continue;
            };
            match kind {
                "deckShuffled" => {
                    if turn_count >= 1 {
                        has_midgame_shuffle = true;
                    }
                }
                "hatched" => {
                    if let (Some(s), Some(cid)) = (
                        ev.get("seat").and_then(|v| v.as_u64()),
                        ev.get("cardId").and_then(|v| v.as_str()),
                    ) {
                        if (s as usize) < 2 {
                            egg_order[s as usize].push(cid.to_string());
                        }
                    }
                }
                "securityRevealed" => {
                    if let (Some(s), Some(cid)) = (
                        ev.get("seat").and_then(|v| v.as_u64()),
                        ev.get("revealedCardId").and_then(|v| v.as_str()),
                    ) {
                        let s = s as usize;
                        if s < 2 {
                            match sec_sim[s].pop_front() {
                                Some(SecSlot::Init(idx)) => {
                                    init_sec_cards[s][idx] = Some(cid.to_string());
                                }
                                Some(SecSlot::Added(added_iid)) => {
                                    if let Some(&slot) = deck_order_iid_slot[s].get(&added_iid) {
                                        if deck_order[s][slot].is_none() {
                                            deck_order[s][slot] = Some(cid.to_string());
                                        }
                                    }
                                }
                                None => {}
                            }
                        }
                    }
                }
                "cardPlayed" | "digivolved" => {
                    if let (Some(s), Some(iid), Some(cid)) = (
                        ev.get("seat").and_then(|v| v.as_u64()),
                        ev.get("instanceId").and_then(|v| v.as_str()),
                        ev.get("cardId").and_then(|v| v.as_str()),
                    ) {
                        let s = s as usize;
                        if s < 2 && !cid.is_empty() {
                            if let Some(&slot) = deck_order_iid_slot[s].get(iid) {
                                if deck_order[s][slot].is_none() {
                                    deck_order[s][slot] = Some(cid.to_string());
                                }
                            }
                        }
                    }
                }
                "securityChecked" => {}
                "cardsMoved" => {
                    let frm = ev.get("from").and_then(|v| v.as_str()).unwrap_or("");
                    let to = ev.get("to").and_then(|v| v.as_str()).unwrap_or("");
                    let iids: Vec<&str> = ev
                        .get("instanceIds")
                        .and_then(|v| v.as_array())
                        .map(|a| a.iter().filter_map(|x| x.as_str()).collect())
                        .unwrap_or_default();
                    let cids: Vec<&str> = ev
                        .get("cardIds")
                        .and_then(|v| v.as_array())
                        .map(|a| a.iter().filter_map(|x| x.as_str()).collect())
                        .unwrap_or_default();
                    let Some(s) = infer_seat_from_event(ev, &iids) else {
                        continue;
                    };

                    // In-place security flip (face-down <-> face-up) must not alter `sec_sim` order.
                    if frm == "security" && to == "security" {
                        continue;
                    }

                    if frm == "eggDeck" && to == "breeding" {
                        // Effect-driven hatch (e.g. BT16-082 Ukkomon) emits cardsMoved without `hatched`.
                        let already_has_hatched = frame.events.iter().any(|e2| {
                            e2.get("kind").and_then(|v| v.as_str()) == Some("hatched")
                                && e2.get("seat").and_then(|v| v.as_u64()) == Some(s as u64)
                        });
                        if !already_has_hatched {
                            for (idx_c, iid) in iids.iter().enumerate() {
                                let cid = cids
                                    .get(idx_c)
                                    .map(|x| (*x).to_string())
                                    .or_else(|| inst_to_card.get(*iid).cloned());
                                if let Some(c) = cid {
                                    egg_order[s].push(c);
                                }
                            }
                        }
                    } else if frm == "deck" {
                        for (idx_c, iid) in iids.iter().enumerate() {
                            if seen_deck_iids[s].contains(*iid)
                                || returned_to_deck_iids[s].contains(*iid)
                                || hand_iids[s].contains(*iid)
                            {
                                continue;
                            }
                            seen_deck_iids[s].insert((*iid).to_string());
                            let mut cid = cids
                                .get(idx_c)
                                .map(|x| (*x).to_string())
                                .or_else(|| inst_to_card.get(*iid).cloned());
                            if cid.is_none() && to == "hand" {
                                cid = newly_added_hand_cids[s].pop_front();
                            }
                            if let Some(ref c) = cid {
                                if let Some(pos) = pending_deck_reveals[s].iter().position(|x| x == c)
                                {
                                    pending_deck_reveals[s].remove(pos);
                                    continue;
                                }
                            } else if !pending_deck_reveals[s].is_empty()
                                && (ev.get("placedUnder").is_some()
                                    || ev.get("deckToUnder").is_some()
                                    || iid.starts_with("hidden-"))
                            {
                                // Face-down card moved from a deck reveal (e.g. ST23-06 placing a
                                // revealed card face-down under a Tamer) has an opaque `hidden-*`
                                // instanceId and no `cardIds`. Consume the revealed card that is
                                // NOT named by another `from == "deck"` move in the next few frames
                                // so it is neither duplicated in `deck_order` nor left dangling in
                                // `pending_deck_reveals`.
                                let mut upcoming_named: Vec<String> = Vec::new();
                                for fj in fi..rec.frames.len().min(fi + 5) {
                                    for ev2 in &rec.frames[fj].events {
                                        if ev2.get("kind").and_then(|v| v.as_str()) == Some("cardsMoved")
                                            && ev2.get("from").and_then(|v| v.as_str()) == Some("deck")
                                        {
                                            if let Some(arr) = ev2.get("cardIds").and_then(|v| v.as_array()) {
                                                for x in arr {
                                                    if let Some(cs) = x.as_str() {
                                                        upcoming_named.push(cs.to_string());
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                let drop_pos = pending_deck_reveals[s]
                                    .iter()
                                    .position(|x| !upcoming_named.contains(x))
                                    .unwrap_or(0);
                                pending_deck_reveals[s].remove(drop_pos);
                                continue;
                            }
                            if deck_order[s].len() < 40 {
                                let slot = deck_order[s].len();
                                if cid.is_none() {
                                    deck_order_iid_slot[s].insert((*iid).to_string(), slot);
                                }
                                deck_order[s].push(cid);
                            }
                        }
                    } else if frm == "security" {
                        let from_sec_check = ev
                            .get("fromSecurityCheck")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        // Detect whether this non-check removal pulled from the bottom of security
                        // (e.g. EX12-074, EX12-072, BT25-094 "Add your bottom security card to the hand").
                        let recent_desc_lo = (fi.saturating_sub(2)..=fi).rev().find_map(|fj| {
                            rec.frames[fj].events.iter().rev().find_map(|e2| {
                                if e2.get("kind").and_then(|v| v.as_str()) == Some("effectTriggered") {
                                    e2.get("description")
                                        .and_then(|v| v.as_str())
                                        .map(|d| d.to_ascii_lowercase())
                                } else {
                                    None
                                }
                            })
                        });
                        let pulls_from_bottom = recent_desc_lo.as_deref().is_some_and(|d| {
                            d.contains("add your bottom security")
                                || d.contains("trash your bottom security")
                                || d.contains("bottom of your security")
                                || d.contains("bottom of their security")
                                || d.contains("bottom of your opponent's security")
                                || d.contains("opponent's bottom security")
                        });
                        for (idx_c, iid) in iids.iter().enumerate() {
                            if seen_sec_iids[s].contains(*iid) {
                                continue;
                            }
                            seen_sec_iids[s].insert((*iid).to_string());
                            if from_sec_check {
                                // Already popped by `securityRevealed`.
                                continue;
                            }
                            let mut cid = cids
                                .get(idx_c)
                                .map(|x| (*x).to_string())
                                .or_else(|| inst_to_card.get(*iid).cloned());
                            if cid.is_none() && to == "hand" {
                                cid = newly_added_hand_cids[s].pop_front();
                            }
                            // If this exact post-deal instanceId is tracked in `sec_sim`, remove it directly
                            // and backfill any opaque `deck_order[s]` slot that originally pulled it.
                            if let Some(pos) = sec_sim[s]
                                .iter()
                                .position(|slot| matches!(slot, SecSlot::Added(id) if id == iid))
                            {
                                sec_sim[s].remove(pos);
                                if let Some(c) = cid {
                                    if let Some(&slot) = deck_order_iid_slot[s].get(*iid) {
                                        if deck_order[s][slot].is_none() {
                                            deck_order[s][slot] = Some(c);
                                        }
                                    }
                                }
                                continue;
                            }
                            // Otherwise this card is an initial security card (never added post-deal):
                            // claim the bottom-most or top-most remaining `SecSlot::Init` without letting
                            // an ambiguous face-down `Added` card eat an initial slot.
                            let init_pos = if pulls_from_bottom {
                                sec_sim[s]
                                    .iter()
                                    .rposition(|slot| matches!(slot, SecSlot::Init(_)))
                            } else {
                                sec_sim[s]
                                    .iter()
                                    .position(|slot| matches!(slot, SecSlot::Init(_)))
                            };
                            if let Some(pos) = init_pos {
                                if let Some(SecSlot::Init(idx)) = sec_sim[s].remove(pos) {
                                    if init_sec_cards[s][idx].is_none() {
                                        init_sec_cards[s][idx] = cid;
                                    }
                                }
                            }
                        }
                    } else {
                        // Backfill any previously opaque deck pull (`deckToUnder`, `securityRecovered`,
                        // or hidden hand draw) once its instanceId reveals a concrete cardId.
                        for (idx_c, iid) in iids.iter().enumerate() {
                            if let Some(&slot) = deck_order_iid_slot[s].get(*iid) {
                                if deck_order[s][slot].is_none() {
                                    let mut cid = cids
                                        .get(idx_c)
                                        .map(|x| (*x).to_string())
                                        .or_else(|| inst_to_card.get(*iid).cloned());
                                    if cid.is_none() && to == "hand" {
                                        cid = newly_added_hand_cids[s].pop_front();
                                    }
                                    if let Some(c) = cid {
                                        deck_order[s][slot] = Some(c);
                                    }
                                }
                            }
                        }
                    }

                    // Record destination-zone additions AFTER processing `frm` so that
                    // `from == "deck" -> to == "deckBottom"` (reveal-and-bottom) is still
                    // recorded in `deck_order` on its initial leave from deck top before
                    // being marked as returned!
                    if matches!(to, "security" | "securityTop" | "securityBottom") {
                        let sv = frame
                            .state
                            .get("players")
                            .and_then(|v| v.as_array())
                            .and_then(|a| a.get(s))
                            .and_then(|p| p.get("securityView"))
                            .and_then(|v| v.as_array());
                        let recent_desc_lo = (fi.saturating_sub(2)..=fi).rev().find_map(|fj| {
                            rec.frames[fj].events.iter().rev().find_map(|e2| {
                                if e2.get("kind").and_then(|v| v.as_str()) == Some("effectTriggered") {
                                    e2.get("description")
                                        .and_then(|v| v.as_str())
                                        .map(|d| d.to_ascii_lowercase())
                                } else {
                                    None
                                }
                            })
                        });
                        for iid in &iids {
                            let placed_at_bottom = if to == "securityBottom" {
                                true
                            } else if to == "securityTop" {
                                false
                            } else if let Some(arr) = sv {
                                if arr.len() >= 2
                                    && arr
                                        .last()
                                        .and_then(|c| c.get("instanceId"))
                                        .and_then(|v| v.as_str())
                                        == Some(*iid)
                                {
                                    true
                                } else if arr
                                    .first()
                                    .and_then(|c| c.get("instanceId"))
                                    .and_then(|v| v.as_str())
                                    == Some(*iid)
                                {
                                    false
                                } else {
                                    recent_desc_lo.as_deref().is_some_and(|d| {
                                        d.contains("as the bottom security")
                                            || d.contains("to the bottom of your security")
                                            || d.contains("to the bottom of their security")
                                    })
                                }
                            } else {
                                recent_desc_lo.as_deref().is_some_and(|d| {
                                    d.contains("as the bottom security")
                                        || d.contains("to the bottom of your security")
                                        || d.contains("to the bottom of their security")
                                })
                            };
                            if placed_at_bottom {
                                sec_sim[s].push_back(SecSlot::Added((*iid).to_string()));
                            } else {
                                sec_sim[s].push_front(SecSlot::Added((*iid).to_string()));
                            }
                        }
                    }
                    if to == "deckBottom" || to == "deckTop" || to == "deck" {
                        for iid in &iids {
                            returned_to_deck_iids[s].insert((*iid).to_string());
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // 4. Fill remaining slots from the deck multiset so every zone has exact deck composition.
    let mut player_zones: Vec<PlayerInitialZones> = Vec::with_capacity(2);
    for s in 0..2 {
        let max_library = decks[s]
            .main_deck
            .len()
            .saturating_sub(hands[s].len() + init_sec_cards[s].len());
        let mut remaining: HashMap<String, i32> = HashMap::new();
        for c in &decks[s].main_deck {
            *remaining.entry(c.clone()).or_insert(0) += 1;
        }
        for c in &hands[s] {
            if let Some(cnt) = remaining.get_mut(c) {
                if *cnt > 0 {
                    *cnt -= 1;
                }
            }
        }
        let mut resolved_init_sec: [Option<String>; 5] = [None, None, None, None, None];
        for (idx, opt) in init_sec_cards[s].iter().enumerate() {
            if let Some(c) = opt {
                if let Some(cnt) = remaining.get_mut(c) {
                    if *cnt > 0 {
                        *cnt -= 1;
                        resolved_init_sec[idx] = Some(c.clone());
                    }
                }
            }
        }
        // Cap `deck_order[s]` at `max_library` (40) and never debit `remaining` below 0,
        // so `init_sec_cards[s]` unknown slots are always guaranteed their reserved leftovers
        // and `library.len() + security.len() + hand.len() == main_deck.len()`.
        let mut resolved_deck_order: Vec<Option<String>> = Vec::with_capacity(deck_order[s].len().min(max_library));
        for opt in deck_order[s].iter().take(max_library) {
            if let Some(c) = opt {
                if let Some(cnt) = remaining.get_mut(c) {
                    if *cnt > 0 {
                        *cnt -= 1;
                        resolved_deck_order.push(Some(c.clone()));
                        continue;
                    }
                }
            }
            resolved_deck_order.push(None);
        }

        // Build deterministic pool of unallocated cards from main_deck order.
        let mut leftovers: Vec<String> = Vec::new();
        let mut rem_copy = remaining.clone();
        for c in &decks[s].main_deck {
            if let Some(cnt) = rem_copy.get_mut(c) {
                if *cnt > 0 {
                    *cnt -= 1;
                    leftovers.push(c.clone());
                }
            }
        }
        let mut leftover_iter = leftovers.into_iter();

        // Materialize security (exactly 5 cards, preserving exact top..bottom slots 0..5).
        let mut security: Vec<String> = Vec::with_capacity(5);
        for opt in &resolved_init_sec {
            if let Some(c) = opt {
                security.push(c.clone());
            } else if let Some(fill) = leftover_iter.next() {
                security.push(fill);
            }
        }

        // Materialize library (observed deck pulls first, then remaining leftovers).
        let mut library: Vec<String> = Vec::with_capacity(max_library);
        for opt in &resolved_deck_order {
            if let Some(c) = opt {
                library.push(c.clone());
            } else if let Some(fill) = leftover_iter.next() {
                library.push(fill);
            }
        }
        library.extend(leftover_iter);

        // Materialize egg deck (observed hatches first, then remaining eggs from egg_deck).
        let mut egg_rem: HashMap<String, i32> = HashMap::new();
        for e in &decks[s].egg_deck {
            *egg_rem.entry(e.clone()).or_insert(0) += 1;
        }
        for e in &egg_order[s] {
            *egg_rem.entry(e.clone()).or_insert(0) -= 1;
        }
        let mut eggs = egg_order[s].clone();
        for e in &decks[s].egg_deck {
            if let Some(cnt) = egg_rem.get_mut(e) {
                if *cnt > 0 {
                    *cnt -= 1;
                    eggs.push(e.clone());
                }
            }
        }

        player_zones.push(PlayerInitialZones {
            hand: hands[s].clone(),
            security,
            library,
            eggs,
        });
    }

    let [p0, p1]: [PlayerInitialZones; 2] = player_zones
        .try_into()
        .map_err(|_| "expected 2 players".to_string())?;

    Ok(InitialZones {
        first_player,
        start_frame_index,
        players: [p0, p1],
        has_midgame_shuffle,
        inst_to_card,
    })
}

/// Convert `PlayerInitialZones` into the single ordered deck `Vec<String>` expected by
/// `Game::new_with_ordered_decks` (which pops from the END: first 5 to hand, then 5 to security
/// via `put_on_security_top`, then remaining library top-to-bottom, and eggs top-to-bottom).
pub fn to_ordered_engine_deck(z: &PlayerInitialZones) -> Vec<String> {
    let mut out = Vec::with_capacity(z.library.len() + z.security.len() + z.hand.len() + z.eggs.len());
    // Library: pop-from-end yields index 0 first => push reversed.
    out.extend(z.library.iter().rev().cloned());
    // Security: setup_security pops 5 times and puts each on security top.
    // To have security[0] end up on top (pushed last), pop security[4], [3], [2], [1], [0]
    // => store in [security[0], ..., security[4]] order!
    out.extend(z.security.iter().cloned());
    // Hand: draw_many(5) pops 5 times => push reversed so hand[0] is drawn first.
    out.extend(z.hand.iter().rev().cloned());
    // Eggs: routed into digitama_deck in relative order; hatch pops from end => push reversed.
    out.extend(z.eggs.iter().rev().cloned());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn apply_patch_handles_replace_object_delete_and_array() {
        let base = json!({
            "phase": "None",
            "dropMe": 1,
            "arr": [{"x": 10}, {"x": 20}, {"x": 30}]
        });
        let patch = json!({
            "d": ["dropMe"],
            "o": {
                "phase": {"r": "Active"},
                "arr": {"n": 2, "a": {"1": {"o": {"x": {"r": 99}}}}}
            }
        });
        let out = apply_aegis_patch(base, &patch);
        assert_eq!(out["phase"], "Active");
        assert!(out.get("dropMe").is_none());
        assert_eq!(out["arr"].as_array().unwrap().len(), 2);
        assert_eq!(out["arr"][0]["x"], 10);
        assert_eq!(out["arr"][1]["x"], 99);
    }

    #[test]
    fn reconstruct_initial_zones_places_bottom_security_pull_at_slot_4() {
        let mut main = vec!["FILL".to_string(); 48];
        main.push("TOP-SEC".to_string());
        main.push("BOT-SEC".to_string());
        let deck = AegisDeck {
            deck_name: "SecTest".into(),
            main_deck: main,
            egg_deck: vec!["EGG-1".into(); 4],
        };
        let mk_hand = |seat: usize, extra: Option<(&str, &str)>| -> Vec<Value> {
            let mut h: Vec<Value> = (0..5)
                .map(|i| json!({ "instanceId": format!("s{seat}-h{i}"), "cardId": "FILL" }))
                .collect();
            if let Some((iid, cid)) = extra {
                h.push(json!({ "instanceId": iid, "cardId": cid }));
            }
            h
        };
        let frames = vec![
            AegisFrame {
                index: 0,
                at_ms: 0,
                state: json!({
                    "turnCount": 1,
                    "phase": "Active",
                    "players": [
                        { "hand": mk_hand(0, None), "securityView": [], "deckCount": 40 },
                        { "hand": mk_hand(1, None), "securityView": [], "deckCount": 40 }
                    ]
                }),
                events: vec![json!({"kind": "matchStarted", "firstSeat": 0})],
            },
            AegisFrame {
                index: 1,
                at_ms: 10,
                state: json!({
                    "turnCount": 1,
                    "phase": "Main",
                    "players": [
                        { "hand": mk_hand(0, Some(("s0-real-bot", "BOT-SEC"))), "securityView": [], "deckCount": 40 },
                        { "hand": mk_hand(1, None), "securityView": [], "deckCount": 40 }
                    ]
                }),
                events: vec![
                    json!({
                        "kind": "effectTriggered",
                        "seat": 0,
                        "sourceCardId": "EX12-074",
                        "description": "[Main] Add your bottom security card to the hand and place this card face up as the bottom security card."
                    }),
                    json!({
                        "kind": "cardsMoved",
                        "instanceIds": ["hidden-s0-opaque"],
                        "from": "security",
                        "to": "hand",
                        "seat": 0
                    }),
                ],
            },
            AegisFrame {
                index: 2,
                at_ms: 20,
                state: json!({
                    "turnCount": 2,
                    "phase": "Main",
                    "players": [
                        { "hand": mk_hand(0, Some(("s0-real-bot", "BOT-SEC"))), "securityView": [], "deckCount": 40 },
                        { "hand": mk_hand(1, None), "securityView": [], "deckCount": 40 }
                    ]
                }),
                events: vec![json!({
                    "kind": "securityRevealed",
                    "seat": 0,
                    "revealedCardId": "TOP-SEC"
                })],
            },
        ];
        let rec = AegisRecording {
            id: "sec-test".into(),
            version: 1,
            mode: "casual".into(),
            players: vec!["P0".into(), "P1".into()],
            winner_seat: None,
            decks: vec![Some(deck.clone()), Some(deck)],
            frames,
        };
        let zones = reconstruct_initial_zones(&rec).expect("reconstruct");
        assert_eq!(zones.players[0].security.len(), 5);
        assert_eq!(zones.players[0].security[0], "TOP-SEC");
        assert_eq!(zones.players[0].security[4], "BOT-SEC");
    }

    #[test]
    fn f1_backfills_opaque_deck_to_security_and_deck_to_under_pulls() {
        let mut main = vec!["FILL".to_string(); 48];
        main.push("REC-CARD".to_string());
        main.push("UNDER-CARD".to_string());
        let deck = AegisDeck {
            deck_name: "F1Test".into(),
            main_deck: main,
            egg_deck: vec!["EGG-1".into(); 4],
        };
        let mk_hand = |seat: usize| -> Vec<Value> {
            (0..5)
                .map(|i| json!({ "instanceId": format!("s{seat}-h{i}"), "cardId": "FILL" }))
                .collect()
        };
        let frames = vec![
            AegisFrame {
                index: 0,
                at_ms: 0,
                state: json!({
                    "turnCount": 1,
                    "phase": "Active",
                    "players": [
                        { "hand": mk_hand(0), "securityView": [], "deckCount": 40 },
                        { "hand": mk_hand(1), "securityView": [], "deckCount": 40 }
                    ]
                }),
                events: vec![json!({"kind": "matchStarted", "firstSeat": 0})],
            },
            // Opaque deck -> security recovery pull (slot 0 of P0 library)
            AegisFrame {
                index: 1,
                at_ms: 10,
                state: json!({
                    "turnCount": 1,
                    "phase": "Main",
                    "players": [
                        { "hand": mk_hand(0), "securityView": [], "deckCount": 39 },
                        { "hand": mk_hand(1), "securityView": [], "deckCount": 40 }
                    ]
                }),
                events: vec![json!({
                    "kind": "cardsMoved",
                    "instanceIds": ["hidden-s0-rec"],
                    "from": "deck",
                    "to": "security",
                    "seat": 0
                })],
            },
            // Opaque deck -> battleArea (deckToUnder) pull (slot 1 of P0 library)
            AegisFrame {
                index: 2,
                at_ms: 20,
                state: json!({
                    "turnCount": 1,
                    "phase": "Main",
                    "players": [
                        { "hand": mk_hand(0), "securityView": [], "deckCount": 38 },
                        { "hand": mk_hand(1), "securityView": [], "deckCount": 40 }
                    ]
                }),
                events: vec![json!({
                    "kind": "cardsMoved",
                    "instanceIds": ["hidden-s0-under"],
                    "from": "deck",
                    "fromSeat": 0,
                    "to": "battleArea",
                    "placedUnder": { "permanentId": "perm-1" },
                    "deckToUnder": { "seat": 0, "permanentId": "perm-1", "count": 1 }
                })],
            },
            // Later security check reveals the recovered card (`SecSlot::Added("hidden-s0-rec")`)
            AegisFrame {
                index: 3,
                at_ms: 30,
                state: json!({
                    "turnCount": 2,
                    "phase": "Main",
                    "players": [
                        { "hand": mk_hand(0), "securityView": [], "deckCount": 38 },
                        { "hand": mk_hand(1), "securityView": [], "deckCount": 40 }
                    ]
                }),
                events: vec![json!({
                    "kind": "securityRevealed",
                    "seat": 0,
                    "revealedCardId": "REC-CARD"
                })],
            },
            // Later trashedSources reveals `hidden-s0-under`
            AegisFrame {
                index: 4,
                at_ms: 40,
                state: json!({
                    "turnCount": 2,
                    "phase": "Main",
                    "players": [
                        { "hand": mk_hand(0), "securityView": [], "deckCount": 38 },
                        { "hand": mk_hand(1), "securityView": [], "deckCount": 40 }
                    ]
                }),
                events: vec![json!({
                    "kind": "cardsMoved",
                    "instanceIds": ["hidden-s0-under"],
                    "cardIds": ["UNDER-CARD"],
                    "from": "digivolutionCards",
                    "fromSeat": 0,
                    "to": "trash",
                    "seat": 0
                })],
            },
        ];
        let rec = AegisRecording {
            id: "f1-test".into(),
            version: 1,
            mode: "casual".into(),
            players: vec!["P0".into(), "P1".into()],
            winner_seat: None,
            decks: vec![Some(deck.clone()), Some(deck)],
            frames,
        };
        let zones = reconstruct_initial_zones(&rec).expect("reconstruct");
        assert_eq!(zones.players[0].security.len(), 5);
        assert_eq!(zones.players[0].library.len(), 40);
        assert_eq!(zones.players[0].library[0], "REC-CARD");
        assert_eq!(zones.players[0].library[1], "UNDER-CARD");
    }

    #[test]
    fn f2_deck_overcount_never_starves_security_and_f3_inplace_sec_flip_preserves_order() {
        let mut main = vec!["FILL".to_string(); 49];
        main.push("SEC-TOP".to_string());
        let deck = AegisDeck {
            deck_name: "F2F3Test".into(),
            main_deck: main,
            egg_deck: vec!["EGG-1".into(); 4],
        };
        let mk_hand = |seat: usize| -> Vec<Value> {
            (0..5)
                .map(|i| json!({ "instanceId": format!("s{seat}-h{i}"), "cardId": "FILL" }))
                .collect()
        };
        let mut frames = vec![AegisFrame {
            index: 0,
            at_ms: 0,
            state: json!({
                "turnCount": 1,
                "phase": "Active",
                "players": [
                    { "hand": mk_hand(0), "securityView": [], "deckCount": 40 },
                    { "hand": mk_hand(1), "securityView": [], "deckCount": 40 }
                ]
            }),
            events: vec![json!({"kind": "matchStarted", "firstSeat": 0})],
        }];
        // Push 45 distinct deck pulls (more than 40) to test F2 capping & multiset invariants.
        for k in 0..45usize {
            frames.push(AegisFrame {
                index: k + 1,
                at_ms: (k as u64 + 1) * 10,
                state: json!({
                    "turnCount": 1,
                    "phase": "Main",
                    "players": [
                        { "hand": mk_hand(0), "securityView": [], "deckCount": 40usize.saturating_sub(k + 1) },
                        { "hand": mk_hand(1), "securityView": [], "deckCount": 40 }
                    ]
                }),
                events: vec![json!({
                    "kind": "cardsMoved",
                    "instanceIds": [format!("s0-d{k}")],
                    "cardIds": ["FILL"],
                    "from": "deck",
                    "to": "trash",
                    "seat": 0
                })],
            });
        }
        // F3: In-place security flip (`from: "security", to: "security"`) must not eat Init(0).
        frames.push(AegisFrame {
            index: 46,
            at_ms: 460,
            state: json!({
                "turnCount": 2,
                "phase": "Main",
                "players": [
                    { "hand": mk_hand(0), "securityView": [], "deckCount": 0 },
                    { "hand": mk_hand(1), "securityView": [], "deckCount": 40 }
                ]
            }),
            events: vec![
                json!({
                    "kind": "cardsMoved",
                    "instanceIds": ["s0-flip-sec"],
                    "from": "security",
                    "to": "security",
                    "seat": 0
                }),
                json!({
                    "kind": "securityRevealed",
                    "seat": 0,
                    "revealedCardId": "SEC-TOP"
                }),
            ],
        });
        let rec = AegisRecording {
            id: "f2f3-test".into(),
            version: 1,
            mode: "casual".into(),
            players: vec!["P0".into(), "P1".into()],
            winner_seat: None,
            decks: vec![Some(deck.clone()), Some(deck)],
            frames,
        };
        let zones = reconstruct_initial_zones(&rec).expect("reconstruct");
        assert_eq!(zones.players[0].hand.len(), 5);
        assert_eq!(zones.players[0].security.len(), 5);
        assert_eq!(zones.players[0].library.len(), 40);
        assert_eq!(zones.players[0].security[0], "SEC-TOP");
    }

    #[test]
    fn infer_seat_handles_hidden_instance_prefixes() {
        let ev = json!({ "kind": "cardsMoved", "from": "deck", "to": "security" });
        assert_eq!(infer_seat_from_event(&ev, &["hidden-s0-4026abc"]), Some(0));
        assert_eq!(infer_seat_from_event(&ev, &["hidden-s1-7953def"]), Some(1));
        assert_eq!(infer_seat_from_event(&ev, &["s0-1234"]), Some(0));
        assert_eq!(infer_seat_from_event(&ev, &["s1-5678"]), Some(1));
        assert_eq!(infer_seat_from_event(&ev, &["opaque-id"]), None);
    }
}
