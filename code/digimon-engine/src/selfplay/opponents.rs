//! Frozen historical opponents. Assignment uses no game/search RNG state.
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::inference::OnnxPolicy;
use crate::observation::ObservationProfileId;
use crate::search::PolicyValueFn;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpponentMode {
    #[default]
    Search,
    PolicyLstm,
}

impl OpponentMode {
    pub fn is_default(&self) -> bool {
        matches!(self, Self::Search)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpponentEntry {
    pub id: String,
    pub path: PathBuf,
    pub sha256: String,
    /// Canonical sidecar is `<model>.onnx.meta.json`.
    pub metadata_sha256: String,
    pub weight: f64,
    /// Archetypes this opponent pilots (deck-name prefix before `:sha256:`).
    /// In specialist mode (`learner_decks` set), `None` means any non-learner
    /// archetype; in generalist mode (`learner_decks` unset), `None` means any
    /// archetype in the pool while `Some(...)` locks this opponent to those
    /// archetypes (e.g. specialist sparring models in a generalist league).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decks: Option<Vec<String>>,
    /// Execution mode when this opponent controls Seat B (`search` default, or
    /// `policy_lstm` for recurrent policy-only sparring opponents).
    #[serde(default, skip_serializing_if = "OpponentMode::is_default")]
    pub mode: OpponentMode,
    /// Optional explicit observation profile for cross-profile league opponents
    /// (e.g., frozen `standard_lite_v2` models sparring against a `standard_v3`
    /// learner). When omitted, auto-resolved from the opponent's metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation_profile: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpponentManifest {
    pub schema: String,
    pub selfplay_probability: f64,
    pub opponents: Vec<OpponentEntry>,
    /// Specialist mode: the learner seat always pilots one of these archetypes
    /// and the other seat never does (no mirrors). Self-play games then put the
    /// current model on both seats but train only on the learner seat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub learner_decks: Option<Vec<String>>,
}

/// Archetype of a deck-pool name: the part before `:sha256:`.
pub fn deck_archetype(name: &str) -> &str {
    name.split(":sha256:").next().unwrap_or(name)
}

pub fn file_sha256(path: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut digest = Sha256::new();
    std::io::copy(&mut file, &mut digest).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", digest.finalize()))
}

impl OpponentManifest {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != "search-opponent-pool-v1" {
            return Err("unsupported opponent pool schema".into());
        }
        if !self.selfplay_probability.is_finite()
            || !(0.0..=1.0).contains(&self.selfplay_probability)
        {
            return Err("selfplay_probability must be finite and in [0, 1]".into());
        }
        if self.opponents.is_empty() {
            return Err("requested opponent pool is empty".into());
        }
        let mut ids = HashSet::new();
        let mut hashes = HashSet::new();
        for entry in &self.opponents {
            if entry.id.trim().is_empty() || entry.id == "current" || !ids.insert(&entry.id) {
                return Err("opponent IDs must be unique, nonempty and not 'current'".into());
            }
            if !hashes.insert(&entry.sha256) {
                return Err("duplicate opponent model hash".into());
            }
            for hash in [&entry.sha256, &entry.metadata_sha256] {
                if hash.len() != 64
                    || !hash
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                {
                    return Err("opponent hashes must be lowercase SHA256 hex".into());
                }
            }
            if !entry.weight.is_finite() || entry.weight <= 0.0 {
                return Err("opponent weights must be finite and positive".into());
            }
        }
        if let Some(learner) = &self.learner_decks {
            if learner.is_empty() || learner.iter().any(|a| a.trim().is_empty()) {
                return Err("learner_decks must name nonempty archetypes".into());
            }
            for entry in &self.opponents {
                if let Some(decks) = &entry.decks {
                    if decks.is_empty()
                        || decks.iter().any(|a| a.trim().is_empty() || learner.contains(a))
                    {
                        return Err(format!(
                            "opponent {} decks must be nonempty and exclude the learner archetypes",
                            entry.id
                        ));
                    }
                }
            }
        } else {
            for entry in &self.opponents {
                if let Some(decks) = &entry.decks {
                    if decks.is_empty() || decks.iter().any(|a| a.trim().is_empty()) {
                        return Err(format!(
                            "opponent {} decks must name nonempty archetypes",
                            entry.id
                        ));
                    }
                }
            }
        }
        if !self
            .opponents
            .iter()
            .map(|e| e.weight)
            .sum::<f64>()
            .is_finite()
        {
            return Err("opponent weight sum must be finite".into());
        }
        Ok(())
    }

    /// Resolve paths against the manifest, validating every asset before workers play.
    pub fn load(path: &Path, current_model: &Path) -> Result<Self, String> {
        let raw = std::fs::read(path).map_err(|e| e.to_string())?;
        let mut manifest: Self = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
        manifest.validate()?;
        let current_hash = file_sha256(current_model)?;
        for entry in &mut manifest.opponents {
            entry.path = path.parent().unwrap_or(Path::new(".")).join(&entry.path);
            if entry.sha256 == current_hash {
                return Err(format!("opponent {} aliases the current model", entry.id));
            }
            let meta = PathBuf::from(format!("{}.meta.json", entry.path.display()));
            if file_sha256(&entry.path)? != entry.sha256
                || file_sha256(&meta)? != entry.metadata_sha256
            {
                return Err(format!("opponent {} artifact hash mismatch", entry.id));
            }
        }
        Ok(manifest)
    }

    /// None means current-current self-play. Paired indices share an opponent;
    /// the learner opens on even games and plays second on odd games.
    pub fn assignment(&self, seed: u64, game_index: u32) -> Option<usize> {
        let mut rng = StdRng::seed_from_u64(super::driver::derive_seed(
            seed,
            0x48495354,
            (game_index / 2) as u64,
        ));
        if rng.gen::<f64>() < self.selfplay_probability {
            return None;
        }
        let mut ticket = rng.gen::<f64>() * self.opponents.iter().map(|e| e.weight).sum::<f64>();
        for (index, entry) in self.opponents.iter().enumerate() {
            ticket -= entry.weight;
            if ticket < 0.0 {
                return Some(index);
            }
        }
        Some(self.opponents.len() - 1)
    }

    /// Specialist deck indices: (learner candidates, per-opponent candidates,
    /// self-play opponent candidates). None when not in specialist mode.
    pub fn specialist_decks(
        &self,
        deck_names: &[String],
    ) -> Result<Option<SpecialistDecks>, String> {
        let Some(learner) = &self.learner_decks else {
            return Ok(None);
        };
        let pick = |keep: &dyn Fn(&str) -> bool| -> Vec<usize> {
            (0..deck_names.len()).filter(|&i| keep(deck_archetype(&deck_names[i]))).collect()
        };
        let learner_idx = pick(&|a| learner.iter().any(|l| l == a));
        let others = pick(&|a| !learner.iter().any(|l| l == a));
        if learner_idx.is_empty() || others.is_empty() {
            return Err("specialist mode needs learner and non-learner decks in the pool".into());
        }
        let mut per_opponent = Vec::new();
        for entry in &self.opponents {
            let idx = match &entry.decks {
                None => others.clone(),
                Some(decks) => pick(&|a| decks.iter().any(|d| d == a)),
            };
            if idx.is_empty() {
                return Err(format!("opponent {} has no decks in the pool", entry.id));
            }
            per_opponent.push(idx);
        }
        Ok(Some(SpecialistDecks { learner: learner_idx, per_opponent, selfplay: others }))
    }

    /// Per-opponent restricted deck-pool indices for generalist mode (`learner_decks == None`).
    /// Entries with `decks == None` resolve to `None` (unrestricted across the full pool);
    /// entries with `decks == Some(...)` resolve to `Some(indices)` and error if no matching
    /// deck exists in `deck_names`.
    pub fn generalist_opponent_decks(
        &self,
        deck_names: &[String],
    ) -> Result<Vec<Option<Vec<usize>>>, String> {
        let mut per_opponent = Vec::with_capacity(self.opponents.len());
        for entry in &self.opponents {
            let resolved = match &entry.decks {
                None => None,
                Some(decks) => {
                    let idx: Vec<usize> = (0..deck_names.len())
                        .filter(|&i| {
                            let arch = deck_archetype(&deck_names[i]);
                            decks.iter().any(|d| d == arch)
                        })
                        .collect();
                    if idx.is_empty() {
                        return Err(format!("opponent {} has no decks in the pool", entry.id));
                    }
                    Some(idx)
                }
            };
            per_opponent.push(resolved);
        }
        Ok(per_opponent)
    }
}

/// Deck-pool indices each seat may pilot in specialist mode.
#[derive(Debug, Clone)]
pub struct SpecialistDecks {
    pub learner: Vec<usize>,
    pub per_opponent: Vec<Vec<usize>>,
    pub selfplay: Vec<usize>,
}

pub struct HistoricalOpponents {
    pub manifest: OpponentManifest,
    pub evaluators: Vec<Box<dyn PolicyValueFn>>,
    /// Parallel recurrent policy runners for `OpponentMode::PolicyLstm` entries.
    /// May be empty when all entries use `OpponentMode::Search`.
    pub policies: Vec<Option<Box<dyn OnnxPolicy>>>,
    /// Optional per-opponent observation profile for cross-profile league play
    /// (e.g., frozen `standard_lite_v2` opponents vs. `standard_v3` learner).
    /// Empty means every opponent uses the learner's active observation profile.
    pub profiles: Vec<ObservationProfileId>,
}

impl HistoricalOpponents {
    pub fn profile_for(
        &self,
        index: usize,
        fallback: ObservationProfileId,
    ) -> ObservationProfileId {
        self.profiles.get(index).copied().unwrap_or(fallback)
    }

    pub fn validate(&self) -> Result<(), String> {
        self.manifest.validate()?;
        if self.evaluators.len() != self.manifest.opponents.len() {
            return Err("opponent evaluator count mismatch".into());
        }
        if !self.profiles.is_empty() && self.profiles.len() != self.manifest.opponents.len() {
            return Err("opponent observation profile count mismatch".into());
        }
        if self.policies.is_empty() {
            if self
                .manifest
                .opponents
                .iter()
                .any(|e| e.mode != OpponentMode::Search)
            {
                return Err("policy_lstm opponent missing OnnxPolicy runner".into());
            }
        } else {
            if self.policies.len() != self.manifest.opponents.len() {
                return Err("opponent policy runner count mismatch".into());
            }
            for (entry, policy) in self.manifest.opponents.iter().zip(&self.policies) {
                match (entry.mode, policy.is_some()) {
                    (OpponentMode::Search, false) | (OpponentMode::PolicyLstm, true) => {}
                    (OpponentMode::PolicyLstm, false) => {
                        return Err(format!(
                            "opponent {} (policy_lstm) missing OnnxPolicy runner",
                            entry.id
                        ));
                    }
                    (OpponentMode::Search, true) => {
                        return Err(format!(
                            "opponent {} (search) unexpectedly supplied OnnxPolicy runner",
                            entry.id
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}
