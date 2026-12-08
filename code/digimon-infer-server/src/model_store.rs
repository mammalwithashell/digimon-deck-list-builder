//! Private ONNX model store and stateless forward-pass executor.
//!
//! Scans `INFER_MODELS_DIR` at startup, validates every `.onnx` file against
//! its embedded `digimon_contract` metadata, auto-detects MLP / LSTM /
//! EntityAttention (inline value head) architectures, and exposes ONLY public
//! metadata (never file paths or weights).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use digimon_engine::action::ACTION_SPACE_SIZE;
use digimon_engine::inference::contract::{validate_session_contract, ModelContract};
use digimon_engine::inference::masked_argmax;
use digimon_engine::observation::{observation_layout, parse_observation_profile};
use ndarray::{Array2, Array3};
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::Value;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelArch {
    Mlp,
    Lstm,
    EntityLstm,
}

impl ModelArch {
    pub fn is_recurrent(self) -> bool {
        matches!(self, Self::Lstm | Self::EntityLstm)
    }
}

/// Optional sidecar `<stem>.meta.json` placed alongside a private `.onnx` file
/// to attach display names, recommended decks, archetypes, or notes.
#[derive(Debug, Default, Clone, Deserialize)]
struct SidecarMeta {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    deck_name: Option<String>,
    #[serde(default)]
    archetype: Option<String>,
    #[serde(default)]
    starter_deck: Option<String>,
    #[serde(default)]
    deck_cards: Option<Vec<String>>,
    #[serde(default)]
    notes: Option<String>,
}

/// Public metadata returned by `GET /v1/models`. Intentionally omits filesystem
/// paths, storage keys, and download URLs so weights stay strictly private.
#[derive(Debug, Clone, Serialize)]
pub struct PublicModelInfo {
    pub id: String,
    pub name: String,
    pub model_type: ModelArch,
    pub has_value_head: bool,
    pub observation_profile: String,
    pub tensor_version: u16,
    pub feature_schema_version: String,
    pub tensor_layout_hash: String,
    pub tensor_size: usize,
    pub action_space_size: usize,
    pub action_schema_version: u32,
    pub num_layers: usize,
    pub hidden_size: usize,
    pub deck_name: Option<String>,
    pub archetype: Option<String>,
    pub starter_deck: Option<String>,
    /// Optional deck card IDs this bot is trained to pilot as opponent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deck_cards: Option<Vec<String>>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TopAction {
    pub action_id: usize,
    pub prob: f32,
}

pub struct InferResult {
    pub action_id: usize,
    pub value: Option<f32>,
    pub next_hidden: Option<(Vec<f32>, Vec<f32>)>,
    pub top_actions: Vec<TopAction>,
}

pub struct LoadedModel {
    pub info: PublicModelInfo,
    session: Mutex<Session>,
}

impl LoadedModel {
    pub fn infer(
        &self,
        obs: &[f32],
        mask: &[f32],
        prev_hidden: Option<(Vec<f32>, Vec<f32>)>,
        top_k: usize,
    ) -> Result<InferResult, String> {
        if obs.len() != self.info.tensor_size {
            return Err(format!(
                "obs length mismatch for '{}': expected {}, got {}",
                self.info.id,
                self.info.tensor_size,
                obs.len()
            ));
        }
        if mask.len() != ACTION_SPACE_SIZE {
            return Err(format!(
                "action_mask length mismatch: expected {ACTION_SPACE_SIZE}, got {}",
                mask.len()
            ));
        }
        if !mask.iter().any(|&v| v >= 0.5) {
            return Err("action_mask has no legal actions".to_string());
        }

        let obs_arr = Array2::from_shape_vec((1, obs.len()), obs.to_vec())
            .map_err(|e| format!("obs reshape failed: {e}"))?;
        let obs_val =
            Value::from_array(obs_arr).map_err(|e| format!("obs tensor error: {e}"))?;

        let mut session = self
            .session
            .lock()
            .map_err(|_| "model session lock poisoned".to_string())?;

        if self.info.model_type.is_recurrent() {
            let layers = self.info.num_layers;
            let hidden = self.info.hidden_size;
            let elems = layers * hidden;
            let (h_vec, c_vec) = match prev_hidden {
                Some((h, c)) if h.len() == elems && c.len() == elems => (h, c),
                Some((h, c)) => {
                    return Err(format!(
                        "hidden state size mismatch: expected {elems}, got h={} c={}",
                        h.len(),
                        c.len()
                    ))
                }
                None => (vec![0.0_f32; elems], vec![0.0_f32; elems]),
            };

            let h_arr = Array3::from_shape_vec((layers, 1, hidden), h_vec)
                .map_err(|e| format!("h_in reshape failed: {e}"))?;
            let c_arr = Array3::from_shape_vec((layers, 1, hidden), c_vec)
                .map_err(|e| format!("c_in reshape failed: {e}"))?;
            let h_val = Value::from_array(h_arr).map_err(|e| format!("h_in error: {e}"))?;
            let c_val = Value::from_array(c_arr).map_err(|e| format!("c_in error: {e}"))?;

            let outputs = session
                .run(ort::inputs![
                    "obs" => obs_val,
                    "h_in" => h_val,
                    "c_in" => c_val,
                ])
                .map_err(|e| format!("ONNX runtime error: {e}"))?;

            let (_, logits) = outputs
                .get("logits")
                .ok_or_else(|| "ONNX output missing 'logits'".to_string())?
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("extract logits failed: {e}"))?;

            let action_id = masked_argmax(logits, mask);
            let top_actions = compute_top_k(logits, mask, top_k);

            let value = if self.info.has_value_head {
                outputs
                    .get("value")
                    .and_then(|v| v.try_extract_tensor::<f32>().ok())
                    .and_then(|(_, data)| data.first().copied())
            } else {
                None
            };

            let (_, h_out) = outputs
                .get("h_out")
                .ok_or_else(|| "ONNX output missing 'h_out'".to_string())?
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("extract h_out failed: {e}"))?;
            let (_, c_out) = outputs
                .get("c_out")
                .ok_or_else(|| "ONNX output missing 'c_out'".to_string())?
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("extract c_out failed: {e}"))?;

            Ok(InferResult {
                action_id,
                value,
                next_hidden: Some((h_out.to_vec(), c_out.to_vec())),
                top_actions,
            })
        } else {
            let outputs = session
                .run(ort::inputs!["obs" => obs_val])
                .map_err(|e| format!("ONNX runtime error: {e}"))?;

            let (_, logits) = outputs
                .get("logits")
                .ok_or_else(|| "ONNX output missing 'logits'".to_string())?
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("extract logits failed: {e}"))?;

            let action_id = masked_argmax(logits, mask);
            let top_actions = compute_top_k(logits, mask, top_k);

            let value = if self.info.has_value_head {
                outputs
                    .get("value")
                    .and_then(|v| v.try_extract_tensor::<f32>().ok())
                    .and_then(|(_, data)| data.first().copied())
            } else {
                None
            };

            Ok(InferResult {
                action_id,
                value,
                next_hidden: None,
                top_actions,
            })
        }
    }
}

pub struct ModelStore {
    models: HashMap<String, LoadedModel>,
    ordered_ids: Vec<String>,
}

impl ModelStore {
    pub fn load_dir(dir: &Path, intra_threads: usize) -> Self {
        let mut models = HashMap::new();
        let mut ordered_ids = Vec::new();

        if !dir.exists() {
            eprintln!(
                "[infer-server] models directory '{}' does not exist yet; starting with 0 models",
                dir.display()
            );
            return Self {
                models,
                ordered_ids,
            };
        }

        let mut paths = Vec::new();
        collect_onnx_files(dir, &mut paths);
        paths.sort();

        for path in paths {
            // Skip companion critic-only `*.value.onnx` files — only policy
            // (and combined policy+value) graphs are playable endpoints.
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".value.onnx"))
            {
                continue;
            }
            match load_single_model(&path, dir, intra_threads) {
                Ok(loaded) => {
                    let id = loaded.info.id.clone();
                    eprintln!(
                        "[infer-server] loaded '{}' ({:?}, profile={}, tensor={}, hidden={}x{}, value_head={})",
                        id,
                        loaded.info.model_type,
                        loaded.info.observation_profile,
                        loaded.info.tensor_size,
                        loaded.info.num_layers,
                        loaded.info.hidden_size,
                        loaded.info.has_value_head
                    );
                    if models.insert(id.clone(), loaded).is_none() {
                        ordered_ids.push(id);
                    }
                }
                Err(err) => {
                    eprintln!(
                        "[infer-server] skipping '{}': {err}",
                        path.display()
                    );
                }
            }
        }

        Self {
            models,
            ordered_ids,
        }
    }

    pub fn list(&self) -> Vec<PublicModelInfo> {
        self.ordered_ids
            .iter()
            .filter_map(|id| self.models.get(id).map(|m| m.info.clone()))
            .collect()
    }

    pub fn get(&self, id: &str) -> Option<&LoadedModel> {
        self.models.get(id)
    }

    pub fn len(&self) -> usize {
        self.models.len()
    }
}

fn collect_onnx_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_onnx_files(&path, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("onnx"))
        {
            out.push(path);
        }
    }
}

fn load_sidecar(onnx_path: &Path) -> SidecarMeta {
    // Support `<stem>.meta.json` or sibling `meta.json` (the desktop layout).
    let stem_meta = onnx_path.with_extension("meta.json");
    if let Ok(raw) = std::fs::read_to_string(&stem_meta) {
        if let Ok(parsed) = serde_json::from_str::<SidecarMeta>(&raw) {
            return parsed;
        }
    }
    if let Some(parent) = onnx_path.parent() {
        let dir_meta = parent.join("meta.json");
        if let Ok(raw) = std::fs::read_to_string(&dir_meta) {
            if let Ok(parsed) = serde_json::from_str::<SidecarMeta>(&raw) {
                return parsed;
            }
        }
    }
    SidecarMeta::default()
}

fn derive_model_id(onnx_path: &Path, root: &Path) -> String {
    let rel = onnx_path.strip_prefix(root).unwrap_or(onnx_path);
    let stem = rel
        .with_extension("")
        .to_string_lossy()
        .replace(['\\', '/'], "__");
    stem.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect()
}

fn load_single_model(
    path: &Path,
    root: &Path,
    intra_threads: usize,
) -> Result<LoadedModel, String> {
    let session = Session::builder()
        .map_err(|e| format!("session builder error: {e}"))?
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(|e| format!("opt level error: {e}"))?
        .with_intra_threads(intra_threads.max(1))
        .map_err(|e| format!("intra_threads error: {e}"))?
        .with_inter_threads(1)
        .map_err(|e| format!("inter_threads error: {e}"))?
        .with_parallel_execution(false)
        .map_err(|e| format!("parallel_exec error: {e}"))?
        .commit_from_file(path)
        .map_err(|e| format!("commit_from_file failed: {e}"))?;

    let raw_contract = {
        let metadata = session
            .metadata()
            .map_err(|e| format!("failed to read ONNX metadata: {e}"))?;
        metadata
            .custom("digimon_contract")
            .ok_or_else(|| "missing embedded 'digimon_contract' ONNX metadata".to_string())?
    };
    let contract: ModelContract = serde_json::from_str(&raw_contract)
        .map_err(|e| format!("malformed digimon_contract: {e}"))?;

    let profile_id = parse_observation_profile(&contract.observation_profile)?;
    let layout = observation_layout(profile_id);
    validate_session_contract(&session, &layout).map_err(|e| e.to_string())?;

    let output_names: Vec<String> = session
        .outputs()
        .iter()
        .map(|o| o.name().to_string())
        .collect();
    let has_logits = output_names.iter().any(|n| n == "logits");
    let has_h_out = output_names.iter().any(|n| n == "h_out");
    let has_c_out = output_names.iter().any(|n| n == "c_out");
    let has_value = output_names.iter().any(|n| n == "value");

    if !has_logits {
        return Err(format!("ONNX outputs missing 'logits': {output_names:?}"));
    }

    let (model_type, num_layers, hidden_size) = if has_h_out && has_c_out {
        let (layers, hidden) = detect_lstm_dims(&session)?;
        let arch = if has_value {
            ModelArch::EntityLstm
        } else {
            ModelArch::Lstm
        };
        (arch, layers, hidden)
    } else {
        (ModelArch::Mlp, 0, 0)
    };

    let sidecar = load_sidecar(path);
    let default_id = derive_model_id(path, root);
    let id = sidecar.id.unwrap_or_else(|| default_id.clone());
    let name = sidecar.name.unwrap_or_else(|| default_id.replace("__", " / "));

    let info = PublicModelInfo {
        id,
        name,
        model_type,
        has_value_head: has_value,
        observation_profile: contract.observation_profile,
        tensor_version: contract.tensor_version,
        feature_schema_version: contract.feature_schema_version,
        tensor_layout_hash: contract.tensor_layout_hash,
        tensor_size: contract.tensor_size,
        action_space_size: contract.action_space_size,
        action_schema_version: contract.action_schema_version,
        num_layers,
        hidden_size,
        deck_name: sidecar.deck_name,
        archetype: sidecar.archetype,
        starter_deck: sidecar.starter_deck,
        deck_cards: sidecar.deck_cards,
        notes: sidecar.notes,
    };

    Ok(LoadedModel {
        info,
        session: Mutex::new(session),
    })
}

fn detect_lstm_dims(session: &Session) -> Result<(usize, usize), String> {
    let h_in = session
        .inputs()
        .iter()
        .find(|i| i.name() == "h_in")
        .ok_or_else(|| "recurrent ONNX model missing 'h_in' input".to_string())?;
    let shape = h_in
        .dtype()
        .tensor_shape()
        .ok_or_else(|| "'h_in' has no tensor shape".to_string())?;
    if shape.len() < 3 {
        return Err(format!("expected rank-3 'h_in' shape, got {shape:?}"));
    }
    let layers = if shape[0] > 0 { shape[0] as usize } else { 1 };
    let hidden = shape
        .last()
        .copied()
        .filter(|&d| d > 0)
        .ok_or_else(|| format!("'h_in' hidden dim must be positive, got {shape:?}"))?
        as usize;
    Ok((layers, hidden))
}

fn compute_top_k(logits: &[f32], mask: &[f32], top_k: usize) -> Vec<TopAction> {
    if top_k == 0 {
        return Vec::new();
    }
    let mut max_logit = f32::NEG_INFINITY;
    for (&l, &m) in logits.iter().zip(mask.iter()) {
        if m >= 0.5 && l > max_logit {
            max_logit = l;
        }
    }
    if !max_logit.is_finite() {
        return Vec::new();
    }
    let mut legal: Vec<(usize, f32)> = Vec::new();
    let mut sum_exp = 0.0_f32;
    for (i, (&l, &m)) in logits.iter().zip(mask.iter()).enumerate() {
        if m >= 0.5 {
            let e = (l - max_logit).exp();
            sum_exp += e;
            legal.push((i, e));
        }
    }
    if sum_exp <= 0.0 {
        return Vec::new();
    }
    legal.sort_by(|a, b| b.1.total_cmp(&a.1));
    legal
        .into_iter()
        .take(top_k)
        .map(|(action_id, e)| TopAction {
            action_id,
            prob: e / sum_exp,
        })
        .collect()
}
