//! WebAssembly bindings for `digimon-engine` (Split-WASM browser client).
//!
//! Runs the full rules engine, embedded card database (`cards.json`), embedded
//! DSL card pack (`cards.pack`), deck tools, action masking, and observation
//! tensor computation inside a browser Web Worker. Private ONNX models remain
//! on `digimon-infer-server` — the browser only sends `(obs, action_mask)` and
//! receives the chosen `action_id`.

use std::collections::HashMap;
use std::sync::OnceLock;

use digimon_engine::action::explain::{
    explain_action, legal_decoded_actions, ActionExplanation, ActionKind, ActionZone,
};
use digimon_engine::action::{build_action_mask, ACTION_SPACE_SIZE};
use digimon_engine::card_data::CardData;
use digimon_engine::card_registry::CardRegistry;
use digimon_engine::deck_tools::{
    card_legality as engine_card_legality, card_legality_bulk as engine_card_legality_bulk,
    classify_parsed, out_of_set_cards, parse_deck, summarize_deck, tested_card_metadata,
    tested_cards_sorted, validate_deck_for_game_mode,
};
use digimon_engine::format::{self, RarityPolicy};
use digimon_engine::inference::contract::ModelContract;
use digimon_engine::observation::{
    build_observation_tensor_with_mask, observation_layout, parse_observation_profile,
    ObservationProfileId,
};
use digimon_engine::policies::greedy_action;
use digimon_engine::runners::HeadlessRunner;
use digimon_engine::serialization::to_ui_json;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;

// ─── Process-cached card data & registry (parsed once per Worker) ────────

fn cached_card_data() -> &'static HashMap<String, CardData> {
    static CELL: OnceLock<HashMap<String, CardData>> = OnceLock::new();
    CELL.get_or_init(digimon_engine::deck_tools::full_card_data)
}

fn cached_registry() -> &'static CardRegistry {
    static CELL: OnceLock<CardRegistry> = OnceLock::new();
    CELL.get_or_init(|| CardRegistry::from_cards(cached_card_data()))
}

fn to_js_err(msg: impl Into<String>) -> JsValue {
    JsValue::from_str(&msg.into())
}

// ─── Engine contract metadata ────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
struct EngineContractsResponse {
    default_profile: String,
    action_space_size: usize,
    action_schema_version: u32,
    profiles: Vec<ModelContract>,
}

/// Return the supported observation profiles and model contracts for this WASM
/// engine build so the browser can verify compatibility against `/v1/models`.
#[wasm_bindgen]
pub fn wasm_engine_contracts() -> String {
    let profile_ids = [
        ObservationProfileId::StandardV4,
        ObservationProfileId::StandardV3,
        ObservationProfileId::StandardLiteV2,
        ObservationProfileId::StandardLiteDeckV2,
        ObservationProfileId::StandardFullV2,
    ];
    let profiles: Vec<ModelContract> = profile_ids
        .iter()
        .map(|p| {
            let layout = observation_layout(*p);
            ModelContract::for_profile(&layout)
        })
        .collect();
    let resp = EngineContractsResponse {
        default_profile: ObservationProfileId::StandardV3.as_str().to_string(),
        action_space_size: ACTION_SPACE_SIZE,
        action_schema_version: digimon_engine::action::space::SCHEMA_VERSION,
        profiles,
    };
    serde_json::to_string(&resp).unwrap_or_else(|_| "{}".to_string())
}

// ─── Deck Tools ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ParseDeckDto {
    main_deck: Vec<String>,
    egg_deck: Vec<String>,
    warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ValidateDeckDto {
    is_valid: bool,
    errors: Vec<String>,
    warnings: Vec<String>,
    summary: HashMap<String, u32>,
    total_cards: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TestedCardsDto {
    card_ids: Vec<String>,
    card_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FormatDto {
    id: String,
    name: String,
    description: String,
    deck_size: u16,
    egg_max: u8,
    rarity_policy: String,
    singleton: bool,
    default_max_copies: u8,
    playable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CardLegalityDto {
    legal: bool,
    max_copies: u32,
    reason: Option<String>,
}

#[wasm_bindgen]
pub fn wasm_parse_deck(raw: &str) -> Result<String, JsValue> {
    let ids = parse_deck(raw).map_err(to_js_err)?;
    let parsed = classify_parsed(ids);
    let dto = ParseDeckDto {
        main_deck: parsed.main_deck,
        egg_deck: parsed.egg_deck,
        warnings: parsed.warnings,
    };
    serde_json::to_string(&dto).map_err(|e| to_js_err(e.to_string()))
}

#[wasm_bindgen]
pub fn wasm_validate_deck(
    main_deck_json: &str,
    egg_deck_json: &str,
    game_mode: &str,
) -> Result<String, JsValue> {
    let main_deck: Vec<String> =
        serde_json::from_str(main_deck_json).map_err(|e| to_js_err(e.to_string()))?;
    let egg_deck: Vec<String> =
        serde_json::from_str(egg_deck_json).map_err(|e| to_js_err(e.to_string()))?;

    let mut card_ids = Vec::with_capacity(main_deck.len() + egg_deck.len());
    card_ids.extend_from_slice(&main_deck);
    card_ids.extend_from_slice(&egg_deck);
    if card_ids.is_empty() {
        return Err(to_js_err("Provide deck or main_deck/egg_deck"));
    }

    let mode = if game_mode.is_empty() {
        "standard"
    } else {
        game_mode
    };
    let result = validate_deck_for_game_mode(&card_ids, mode).map_err(to_js_err)?;
    let summary = summarize_deck(&card_ids);
    let total_cards = card_ids.len();

    let mut errors = result.errors;
    let out_of_pool = out_of_set_cards(&card_ids);
    let mut is_valid = result.is_valid;
    if !out_of_pool.is_empty() {
        for cid in &out_of_pool {
            errors.push(format!(
                "Card {cid} is not yet available in this simulator build"
            ));
        }
        is_valid = false;
    }

    let dto = ValidateDeckDto {
        is_valid,
        errors,
        warnings: result.warnings,
        summary,
        total_cards,
    };
    serde_json::to_string(&dto).map_err(|e| to_js_err(e.to_string()))
}

#[wasm_bindgen]
pub fn wasm_list_tested_cards() -> String {
    let ids = tested_cards_sorted();
    let count = ids.len();
    serde_json::to_string(&TestedCardsDto {
        card_ids: ids,
        card_count: count,
    })
    .unwrap_or_else(|_| r#"{"card_ids":[],"card_count":0}"#.to_string())
}

#[wasm_bindgen]
pub fn wasm_card_database() -> String {
    serde_json::to_string(tested_card_metadata()).unwrap_or_else(|_| "[]".to_string())
}

#[wasm_bindgen]
pub fn wasm_list_formats() -> String {
    let formats: Vec<FormatDto> = format::list_formats()
        .iter()
        .map(|f| FormatDto {
            id: f.id.clone(),
            name: f.name.clone(),
            description: f.description.clone(),
            deck_size: f.deck_size,
            egg_max: f.egg_max,
            rarity_policy: match f.rarity_policy {
                RarityPolicy::All => "all",
                RarityPolicy::CommonUncommon => "common_uncommon",
                RarityPolicy::EdenAnomaly => "eden_anomaly",
            }
            .to_string(),
            singleton: f.singleton,
            default_max_copies: f.default_max_copies,
            playable: f.playable,
        })
        .collect();
    serde_json::to_string(&formats).unwrap_or_else(|_| "[]".to_string())
}

#[wasm_bindgen]
pub fn wasm_card_legality(card_id: &str, game_mode: &str) -> Result<String, JsValue> {
    let mode = if game_mode.is_empty() {
        "standard"
    } else {
        game_mode
    };
    let leg = engine_card_legality(card_id, mode).map_err(to_js_err)?;
    serde_json::to_string(&CardLegalityDto {
        legal: leg.legal,
        max_copies: leg.max_copies,
        reason: leg.reason,
    })
    .map_err(|e| to_js_err(e.to_string()))
}

#[wasm_bindgen]
pub fn wasm_card_legality_bulk(game_mode: &str) -> Result<String, JsValue> {
    let mode = if game_mode.is_empty() {
        "standard"
    } else {
        game_mode
    };
    let map = engine_card_legality_bulk(mode).map_err(to_js_err)?;
    let out: HashMap<String, CardLegalityDto> = map
        .into_iter()
        .map(|(k, leg)| {
            (
                k,
                CardLegalityDto {
                    legal: leg.legal,
                    max_copies: leg.max_copies,
                    reason: leg.reason,
                },
            )
        })
        .collect();
    serde_json::to_string(&out).map_err(|e| to_js_err(e.to_string()))
}

// ─── Action trace DTO (matches gameApi.ts ActionTraceDto) ────────────────

#[derive(Debug, Clone, Serialize)]
struct DecodedActionDto {
    action_id: u16,
    player_id: u8,
    phase: String,
    kind: ActionKind,
    label: String,
    source_zone: Option<ActionZone>,
    source_index: Option<u16>,
    target_zone: Option<ActionZone>,
    target_index: Option<u16>,
    card_id: Option<String>,
    card_name: Option<String>,
    effect_name: Option<String>,
}

impl From<ActionExplanation> for DecodedActionDto {
    fn from(exp: ActionExplanation) -> Self {
        Self {
            action_id: exp.action_id,
            player_id: exp.player_id + 1,
            phase: exp.phase,
            kind: exp.kind,
            label: exp.label,
            source_zone: exp.source_zone,
            source_index: exp.source_index,
            target_zone: exp.target_zone,
            target_index: exp.target_index,
            card_id: exp.card_id,
            card_name: exp.card_name,
            effect_name: exp.effect_name,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct ActionTraceDto {
    actor: String,
    player_id: u8,
    action_id: u16,
    decoded: DecodedActionDto,
}

// ─── WasmGame ────────────────────────────────────────────────────────────

/// A single live Digimon TCG match running inside WebAssembly.
#[wasm_bindgen]
pub struct WasmGame {
    runner: HeadlessRunner,
    deck1: Vec<String>,
    deck2: Vec<String>,
    seed: u64,
    human_seats: [bool; 2],
    /// History of `(decision_player_0based, action_id)` applied since game start.
    /// Used for deterministic undo by rebuilding from `(deck1, deck2, seed)`.
    history: Vec<(u8, u16)>,
}

fn parse_seed(seed_str: Option<String>) -> Result<u64, JsValue> {
    match seed_str {
        Some(ref s) if !s.trim().is_empty() => s
            .trim()
            .parse::<u64>()
            .map_err(|_| to_js_err("Seed must be an unsigned 64-bit integer")),
        _ => {
            let mut rng = rand::thread_rng();
            Ok(rng.next_u64())
        }
    }
}

#[wasm_bindgen]
impl WasmGame {
    /// Construct a new game from JSON-encoded deck card-ID arrays.
    #[wasm_bindgen(constructor)]
    pub fn new(
        deck1_json: &str,
        deck2_json: &str,
        seed_str: Option<String>,
        human_p1: bool,
        human_p2: bool,
    ) -> Result<WasmGame, JsValue> {
        let deck1: Vec<String> =
            serde_json::from_str(deck1_json).map_err(|e| to_js_err(e.to_string()))?;
        let deck2: Vec<String> =
            serde_json::from_str(deck2_json).map_err(|e| to_js_err(e.to_string()))?;
        let seed = parse_seed(seed_str)?;
        let card_data = cached_card_data();
        let runner = HeadlessRunner::new(
            deck1.clone(),
            deck2.clone(),
            card_data,
            false,
            false,
            false,
            Some(seed),
        )
        .map_err(to_js_err)?;

        Ok(Self {
            runner,
            deck1,
            deck2,
            seed,
            human_seats: [human_p1, human_p2],
            history: Vec::new(),
        })
    }

    pub fn seed_str(&self) -> String {
        self.seed.to_string()
    }

    /// Current decision player in frontend 1-based convention (`1` or `2`).
    pub fn current_player_id(&self) -> u8 {
        self.runner.current_decision_player() + 1
    }

    pub fn is_game_over(&self) -> bool {
        self.runner.is_game_over()
    }

    pub fn is_human_turn(&self) -> bool {
        if self.runner.is_game_over() {
            return false;
        }
        let pid = self.runner.current_decision_player() as usize;
        self.human_seats.get(pid).copied().unwrap_or(false)
    }

    /// Return the frontend camelCase `GameState` JSON string.
    pub fn state_json(&self) -> String {
        let val = to_ui_json(&self.runner.game);
        serde_json::to_string(&val).unwrap_or_else(|_| "{}".to_string())
    }

    /// Return the 2192-float legal action mask (`1.0` legal, `0.0` illegal).
    pub fn action_mask(&self) -> Vec<f32> {
        self.runner.get_action_mask()
    }

    /// Build the observation tensor for the current deciding player using the
    /// specified profile (`standard_v3`, `standard_lite_v2`, `standard_lite_deck_v2`, etc.).
    pub fn observation_tensor(&self, profile_id: &str) -> Result<Vec<f32>, JsValue> {
        let profile = parse_observation_profile(profile_id).map_err(to_js_err)?;
        let pid = self.runner.current_decision_player();
        let mask = build_action_mask(&self.runner.game, pid);
        Ok(build_observation_tensor_with_mask(
            &self.runner.game,
            pid,
            cached_registry(),
            profile,
            &mask,
        ))
    }

    /// Pick an action using the engine's built-in heuristic greedy policy.
    pub fn greedy_action(&self) -> u16 {
        let mask = self.runner.get_action_mask();
        greedy_action(&self.runner.game, &mask)
    }

    /// Decode all currently legal actions for tooltips / inspection.
    pub fn legal_actions_json(&self) -> String {
        let pid = self.runner.current_decision_player();
        let decoded: Vec<DecodedActionDto> = legal_decoded_actions(&self.runner.game, pid)
            .into_iter()
            .map(DecodedActionDto::from)
            .collect();
        serde_json::to_string(&decoded).unwrap_or_else(|_| "[]".to_string())
    }

    /// Execute a single action and return a JSON envelope matching `gameApi.ts`:
    /// `{ state, action_mask, is_game_over, is_human_turn, logs, events, action_traces, seed }`.
    pub fn step_action(&mut self, action_id: u16, actor_label: &str) -> Result<String, JsValue> {
        if self.runner.is_game_over() && self.runner.game.pending_selection.is_none() {
            return Err(to_js_err("Game is already over"));
        }
        let pid = self.runner.current_decision_player();
        let mask = build_action_mask(&self.runner.game, pid);
        let idx = action_id as usize;
        if idx >= mask.len() || mask[idx] < 0.5 {
            return Err(to_js_err(format!(
                "Illegal action {action_id} for player {}",
                pid + 1
            )));
        }

        let explanation = explain_action(&self.runner.game, pid, action_id);
        let trace = ActionTraceDto {
            actor: actor_label.to_string(),
            player_id: pid + 1,
            action_id,
            decoded: DecodedActionDto::from(explanation),
        };

        // Drain any stale pre-step events so only events from this action are returned.
        let _ = self.runner.game.drain_events();
        self.runner.step(action_id);
        self.history.push((pid, action_id));

        let events = self.runner.game.drain_events();
        let state = to_ui_json(&self.runner.game);
        let next_mask: Vec<u8> = self
            .runner
            .get_action_mask()
            .into_iter()
            .map(|v| if v > 0.5 { 1 } else { 0 })
            .collect();

        let payload = serde_json::json!({
            "seed": self.seed.to_string(),
            "state": state,
            "action_mask": next_mask,
            "is_game_over": self.runner.is_game_over(),
            "is_human_turn": self.is_human_turn(),
            "logs": Vec::<String>::new(),
            "events": events,
            "action_context": {},
            "action_traces": [trace],
        });
        serde_json::to_string(&payload).map_err(|e| to_js_err(e.to_string()))
    }

    /// Concede on behalf of `player_id` (1 or 2).
    pub fn surrender(&mut self, player_id: u8) -> Result<String, JsValue> {
        let rust_pid = player_id.saturating_sub(1).min(1);
        let _ = self.runner.game.drain_events();
        self.runner.concede(rust_pid);
        let events = self.runner.game.drain_events();
        let state = to_ui_json(&self.runner.game);
        let next_mask = vec![0u8; ACTION_SPACE_SIZE];
        let payload = serde_json::json!({
            "seed": self.seed.to_string(),
            "state": state,
            "action_mask": next_mask,
            "is_game_over": self.runner.is_game_over(),
            "surrendered_by": rust_pid + 1,
            "logs": vec![format!("Player {} surrendered.", rust_pid + 1)],
            "events": events,
        });
        serde_json::to_string(&payload).map_err(|e| to_js_err(e.to_string()))
    }

    /// Deterministically undo back to just before the most recent human action.
    /// Returns the restored state + whether the caller must reset AI LSTM hidden
    /// state (always true on undo since history was rewound).
    pub fn undo_last_human_action(&mut self) -> Result<String, JsValue> {
        let last_human_idx = self
            .history
            .iter()
            .rposition(|(pid, _)| self.human_seats.get(*pid as usize).copied().unwrap_or(false));
        let Some(cut_idx) = last_human_idx else {
            return Err(to_js_err("Nothing to undo"));
        };

        let replay_prefix: Vec<(u8, u16)> = self.history[..cut_idx].to_vec();
        let card_data = cached_card_data();
        let mut rebuilt = HeadlessRunner::new(
            self.deck1.clone(),
            self.deck2.clone(),
            card_data,
            false,
            false,
            false,
            Some(self.seed),
        )
        .map_err(to_js_err)?;

        for &(_, act) in &replay_prefix {
            rebuilt.step(act);
        }
        let _ = rebuilt.game.drain_events();

        self.runner = rebuilt;
        self.history = replay_prefix;

        let state = to_ui_json(&self.runner.game);
        let next_mask: Vec<u8> = self
            .runner
            .get_action_mask()
            .into_iter()
            .map(|v| if v > 0.5 { 1 } else { 0 })
            .collect();
        let payload = serde_json::json!({
            "seed": self.seed.to_string(),
            "state": state,
            "action_mask": next_mask,
            "is_game_over": self.runner.is_game_over(),
            "is_human_turn": self.is_human_turn(),
            "logs": ["Undid last action."],
            "events": Vec::<serde_json::Value>::new(),
            "reset_ai_state": true,
        });
        serde_json::to_string(&payload).map_err(|e| to_js_err(e.to_string()))
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    fn st1_deck() -> Vec<String> {
        let mut deck = vec!["ST1-01".to_string(); 4];
        let main: &[(&str, usize)] = &[
            ("ST1-02", 4), ("ST1-03", 4), ("ST1-04", 4), ("ST1-05", 4),
            ("ST1-06", 4), ("ST1-07", 2), ("ST1-08", 4), ("ST1-09", 4),
            ("ST1-10", 2), ("ST1-11", 2), ("ST1-12", 4), ("ST1-13", 4),
            ("ST1-14", 4), ("ST1-15", 2), ("ST1-16", 2),
        ];
        for (cid, count) in main {
            for _ in 0..*count {
                deck.push((*cid).to_string());
            }
        }
        deck
    }

    #[test]
    fn contracts_and_deck_tools_work_offline() {
        let contracts_raw = wasm_engine_contracts();
        let contracts: serde_json::Value = serde_json::from_str(&contracts_raw).unwrap();
        assert_eq!(contracts["action_space_size"], ACTION_SPACE_SIZE);
        assert!(contracts["profiles"].as_array().unwrap().len() >= 3);

        let formats: serde_json::Value = serde_json::from_str(&wasm_list_formats()).unwrap();
        assert!(!formats.as_array().unwrap().is_empty());

        let tested: serde_json::Value = serde_json::from_str(&wasm_list_tested_cards()).unwrap();
        assert!(tested["card_count"].as_u64().unwrap() > 100);
    }

    #[test]
    fn wasm_game_steps_tensors_undo_and_surrender() {
        let deck_json = serde_json::to_string(&st1_deck()).unwrap();
        let mut game =
            WasmGame::new(&deck_json, &deck_json, Some("42".into()), true, false).unwrap();
        assert_eq!(game.seed_str(), "42");
        assert!(!game.is_game_over());

        let mask = game.action_mask();
        assert_eq!(mask.len(), ACTION_SPACE_SIZE);
        assert!(mask.iter().any(|&v| v > 0.5));

        let v3_obs = game.observation_tensor("standard_v3").unwrap();
        assert_eq!(v3_obs.len(), 5890);

        let v2_obs = game.observation_tensor("standard_lite_v2").unwrap();
        assert_eq!(v2_obs.len(), 9434);

        // Advance until human has taken at least one action, then test undo.
        let mut human_acted = false;
        for _ in 0..6 {
            let is_human = game.is_human_turn();
            let act = game.greedy_action();
            let raw = game.step_action(act, if is_human { "Human" } else { "Bot" }).unwrap();
            let env: serde_json::Value = serde_json::from_str(&raw).unwrap();
            assert!(env["state"].is_object());
            if is_human {
                human_acted = true;
                break;
            }
        }
        assert!(human_acted, "human should get an opening mulligan/turn action");

        let undo_raw = game.undo_last_human_action().unwrap();
        let undo_env: serde_json::Value = serde_json::from_str(&undo_raw).unwrap();
        assert_eq!(undo_env["reset_ai_state"], true);

        let surr_raw = game.surrender(1).unwrap();
        let surr_env: serde_json::Value = serde_json::from_str(&surr_raw).unwrap();
        assert_eq!(surr_env["is_game_over"], true);
        assert!(game.is_game_over());
    }
}
