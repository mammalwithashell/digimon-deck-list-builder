//! Emit `selfplay-shards-v1` training shards from cleanly replayed DCGO / Aegis games.
//!
//! Only recordings that pass full parity replay (`ReplayOutcome::Pass`, non-truncated)
//! are admitted. Each non-forced decision captured immediately before
//! `Game::decode_action` becomes one row:
//!
//! - `obs.npy`: `(N, obs_dim)` float32 tensor for the configured profile (e.g. `standard_v3`).
//! - `policy_offsets.npy`: `(N + 1,)` int64 CSR offsets into `policy_actions`/`policy_visits`.
//! - `policy_actions.npy`: `(nnz,)` int32 engine-legal action IDs at that decision.
//! - `policy_visits.npy`: `(nnz,)` float32 human demonstration (one-hot or label-smoothed over legal actions).
//! - `policy_weight.npy`: `(N,)` float32 per-row policy loss weight (supports winner/loser split).
//! - `sec_margin.npy`: `(N,)` float32 `(my_sec - opp_sec) / 5.0` clamped to `[-1, 1]` for v3 aux head.
//! - `turns_remaining.npy`: `(N,)` float32 normalized remaining plies until terminal for v3 aux head.
//! - `z.npy`: `(N,)` float32 terminal outcome (`+1.0` mover won, `-1.0` mover lost).
//! - `terminated.npy`: `(N,)` uint8 (`1` for every emitted row).
//! - `mover.npy`: `(N,)` uint8 Rust `PlayerId` (`0` or `1`).
//! - `game_id.npy`: `(N,)` int32 contiguous `0..emitted_games` ID.
//!
//! These shards are consumable directly by `azero_trainer.py::load_shards` and
//! `azero_lstm_distill.py::load_sequence_shards` for Phase 0 bootstrap/warm-start
//! imitation (never pooled into MCTS search replay windows).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::ValueEnum;
use digimon_engine::action::ACTION_SPACE_SIZE;
use digimon_engine::enums::PlayerId;
use digimon_engine::game::CapturedDecision;
use digimon_engine::inference::contract::ModelContract;
use digimon_engine::observation::{observation_layout, ObservationProfileId};
use digimon_engine::selfplay::npy;
use serde::Serialize;

use crate::recording::RecordingV1;

/// Which seat(s)' decisions to emit from a clean replay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SeatFilter {
    /// Emit decisions from both players (default).
    Both,
    /// Emit decisions only from the recording's `my_player_id` seat.
    My,
    /// Emit decisions only from the winning seat.
    Winner,
}

impl SeatFilter {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Both => "both",
            Self::My => "my",
            Self::Winner => "winner",
        }
    }
}

/// Information-provenance contract written to `manifest.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum InformationRegime {
    /// Omit `information` (resolves to `legacy_exact` in `belief_contract.py`).
    LegacyExact,
    /// Emit the `open_decklist` (`knowledge_schema = 2`) provenance block,
    /// matching `digimon-engine-cli selfplay` and `run_v3_hybrid_campaign.py`.
    OpenDecklist,
}

impl InformationRegime {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LegacyExact => "legacy_exact",
            Self::OpenDecklist => "open_decklist",
        }
    }
}

/// Configuration for `ShardEmitter`.
#[derive(Debug, Clone)]
pub struct ShardEmitConfig {
    pub profile: ObservationProfileId,
    pub seats: SeatFilter,
    pub policy_weight: f32,
    /// Optional separate `policy_weight` for the losing seat's decisions (when
    /// `seats == Both`), letting both seats calibrate the value head while
    /// focusing policy imitation on winning moves.
    pub loser_policy_weight: Option<f32>,
    /// Optional uniform label smoothing `eps in [0, 0.5]` mixed across legal
    /// actions to prevent overly sharp one-hot priors before Gen-1 MCTS.
    pub policy_label_smoothing: f32,
    pub information_regime: InformationRegime,
    pub shard_rows: usize,
    pub allow_skipped_plays: bool,
}

impl Default for ShardEmitConfig {
    fn default() -> Self {
        Self {
            profile: ObservationProfileId::StandardLiteV2,
            seats: SeatFilter::Both,
            policy_weight: 1.0,
            loser_policy_weight: None,
            policy_label_smoothing: 0.0,
            information_regime: InformationRegime::LegacyExact,
            shard_rows: 4096,
            allow_skipped_plays: false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct EmittedGameMeta {
    pub game_id: u32,
    pub source_file: String,
    pub recording_game_id: String,
    pub winner: u8,
    pub end_reason: String,
    pub rows: usize,
    pub steps_consumed: u32,
    pub skipped_actions: u32,
    pub my_player_id: u8,
    pub is_ai: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ShardEmitSummary {
    pub out_dir: PathBuf,
    pub games: u32,
    pub rows: usize,
    pub shards: usize,
    pub wins: [u32; 2],
    pub skipped_games_due_to_skipped_plays: u32,
    pub skipped_empty_games: u32,
}

struct PendingRow {
    obs: Vec<f32>,
    actions: Vec<u16>,
    visits: Vec<f32>,
    policy_weight: f32,
    sec_margin: f32,
    turns_remaining: f32,
    z: f32,
    mover: PlayerId,
    game_id: u32,
}

pub struct ShardEmitter {
    out_dir: PathBuf,
    config: ShardEmitConfig,
    obs_dim: usize,
    action_dim: usize,
    records: Vec<PendingRow>,
    next_game_id: u32,
    next_shard: usize,
    written_shards: Vec<(String, usize)>,
    emitted_games: Vec<EmittedGameMeta>,
    wins: [u32; 2],
    total_rows: usize,
    skipped_games_due_to_skipped_plays: u32,
    skipped_empty_games: u32,
}

impl ShardEmitter {
    pub fn new(out_dir: impl AsRef<Path>, config: ShardEmitConfig) -> Result<Self, String> {
        if !config.policy_weight.is_finite() || config.policy_weight < 0.0 {
            return Err(format!(
                "invalid policy_weight {}: must be finite and >= 0",
                config.policy_weight
            ));
        }
        if let Some(lw) = config.loser_policy_weight {
            if !lw.is_finite() || lw < 0.0 {
                return Err(format!(
                    "invalid loser_policy_weight {lw}: must be finite and >= 0"
                ));
            }
        }
        if !config.policy_label_smoothing.is_finite()
            || !(0.0..=0.5).contains(&config.policy_label_smoothing)
        {
            return Err(format!(
                "invalid policy_label_smoothing {}: must lie in [0, 0.5]",
                config.policy_label_smoothing
            ));
        }
        if config.shard_rows == 0 {
            return Err("shard_rows must be > 0".to_string());
        }
        let out_dir = out_dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&out_dir)
            .map_err(|e| format!("creating {}: {e}", out_dir.display()))?;
        let layout = observation_layout(config.profile);
        Ok(Self {
            out_dir,
            config,
            obs_dim: layout.tensor_size,
            action_dim: ACTION_SPACE_SIZE,
            records: Vec::new(),
            next_game_id: 0,
            next_shard: 0,
            written_shards: Vec::new(),
            emitted_games: Vec::new(),
            wins: [0, 0],
            total_rows: 0,
            skipped_games_due_to_skipped_plays: 0,
            skipped_empty_games: 0,
        })
    }

    /// Admit one clean `ReplayOutcome::Pass` game into the shard buffer.
    pub fn push_game(
        &mut self,
        recording: &RecordingV1,
        source_file: &str,
        winner: u8,
        steps_consumed: u32,
        skipped_actions: u32,
        decisions: Vec<Arc<CapturedDecision>>,
    ) -> Result<usize, String> {
        if winner > 1 {
            return Err(format!(
                "{source_file}: cannot emit shard rows for non-binary winner {winner}"
            ));
        }
        if skipped_actions > 0 && !self.config.allow_skipped_plays {
            self.skipped_games_due_to_skipped_plays += 1;
            return Ok(0);
        }

        let filtered: Vec<Arc<CapturedDecision>> = decisions
            .into_iter()
            .filter(|d| match self.config.seats {
                SeatFilter::Both => true,
                SeatFilter::My => d.mover == recording.start.my_player_id,
                SeatFilter::Winner => d.mover == winner,
            })
            .collect();

        if filtered.is_empty() {
            self.skipped_empty_games += 1;
            return Ok(0);
        }

        let game_id = self.next_game_id;
        let rows_added = filtered.len();
        let eps = self.config.policy_label_smoothing;
        let denom = rows_added.max(1) as f32;
        for (row_idx, d) in filtered.iter().enumerate() {
            if d.obs.len() != self.obs_dim {
                return Err(format!(
                    "{source_file}: obs width {} != profile obs_dim {}",
                    d.obs.len(),
                    self.obs_dim
                ));
            }
            if d.legal_actions.len() <= 1 {
                return Err(format!(
                    "{source_file}: captured forced/empty decision ({} legal actions)",
                    d.legal_actions.len()
                ));
            }
            if !d.legal_actions.contains(&d.chosen_action) {
                return Err(format!(
                    "{source_file}: chosen action {} not in legal_actions",
                    d.chosen_action
                ));
            }
            let n_legal = d.legal_actions.len() as f32;
            let unif = eps / n_legal;
            let visits: Vec<f32> = d
                .legal_actions
                .iter()
                .map(|&a| {
                    if a == d.chosen_action {
                        (1.0 - eps) + unif
                    } else {
                        unif
                    }
                })
                .collect();
            let is_winner = d.mover == winner;
            let z = if is_winner { 1.0 } else { -1.0 };
            let pw = if is_winner {
                self.config.policy_weight
            } else {
                self.config.loser_policy_weight.unwrap_or(self.config.policy_weight)
            };
            let turns_remaining = ((rows_added - 1 - row_idx) as f32 / denom).clamp(0.0, 1.0);
            self.records.push(PendingRow {
                obs: d.obs.clone(),
                actions: d.legal_actions.clone(),
                visits,
                policy_weight: pw,
                sec_margin: d.sec_margin,
                turns_remaining,
                z,
                mover: d.mover,
                game_id,
            });
        }

        self.next_game_id += 1;
        self.wins[winner as usize] += 1;
        self.total_rows += rows_added;
        self.emitted_games.push(EmittedGameMeta {
            game_id,
            source_file: source_file.to_string(),
            recording_game_id: recording.start.game_id.clone(),
            winner,
            end_reason: recording.end.reason.clone(),
            rows: rows_added,
            steps_consumed,
            skipped_actions,
            my_player_id: recording.start.my_player_id,
            is_ai: recording.start.is_ai,
        });

        if self.records.len() >= self.config.shard_rows {
            self.flush()?;
        }
        Ok(rows_added)
    }

    fn flush(&mut self) -> Result<(), String> {
        if self.records.is_empty() {
            return Ok(());
        }
        let rows = self.records.len();
        let shard_name = format!("shard-{:03}", self.next_shard);
        let dir = self.out_dir.join(&shard_name);
        std::fs::create_dir_all(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;

        let mut obs = Vec::with_capacity(rows * self.obs_dim);
        let mut offsets: Vec<i64> = Vec::with_capacity(rows + 1);
        let mut actions: Vec<i32> = Vec::new();
        let mut visits: Vec<f32> = Vec::new();
        let mut policy_weight: Vec<f32> = Vec::with_capacity(rows);
        let mut sec_margin: Vec<f32> = Vec::with_capacity(rows);
        let mut turns_remaining: Vec<f32> = Vec::with_capacity(rows);
        let mut z: Vec<f32> = Vec::with_capacity(rows);
        let mut terminated: Vec<u8> = Vec::with_capacity(rows);
        let mut mover: Vec<u8> = Vec::with_capacity(rows);
        let mut game_id: Vec<i32> = Vec::with_capacity(rows);
        offsets.push(0);

        for r in &self.records {
            obs.extend_from_slice(&r.obs);
            actions.extend(r.actions.iter().map(|&a| a as i32));
            visits.extend_from_slice(&r.visits);
            offsets.push(actions.len() as i64);
            policy_weight.push(r.policy_weight);
            sec_margin.push(r.sec_margin);
            turns_remaining.push(r.turns_remaining);
            z.push(r.z);
            terminated.push(1u8);
            mover.push(r.mover);
            game_id.push(r.game_id as i32);
        }

        npy::write_f32_2d(&dir.join("obs.npy"), rows, self.obs_dim, &obs)?;
        npy::write_i64_1d(&dir.join("policy_offsets.npy"), &offsets)?;
        npy::write_i32_1d(&dir.join("policy_actions.npy"), &actions)?;
        npy::write_f32_1d(&dir.join("policy_visits.npy"), &visits)?;
        npy::write_f32_1d(&dir.join("policy_weight.npy"), &policy_weight)?;
        npy::write_f32_1d(&dir.join("sec_margin.npy"), &sec_margin)?;
        npy::write_f32_1d(&dir.join("turns_remaining.npy"), &turns_remaining)?;
        npy::write_f32_1d(&dir.join("z.npy"), &z)?;
        npy::write_u8_1d(&dir.join("terminated.npy"), &terminated)?;
        npy::write_u8_1d(&dir.join("mover.npy"), &mover)?;
        npy::write_i32_1d(&dir.join("game_id.npy"), &game_id)?;

        self.written_shards.push((shard_name, rows));
        self.next_shard += 1;
        self.records.clear();
        Ok(())
    }

    /// Flush remaining buffered rows and write `manifest.json`.
    pub fn finish(mut self) -> Result<ShardEmitSummary, String> {
        self.flush()?;
        let layout = observation_layout(self.config.profile);
        let contract = ModelContract::for_profile(&layout);

        let mut manifest = serde_json::json!({
            "schema": "selfplay-shards-v1",
            "source": "dcgo-replay",
            "evaluation_only": false,
            "observation_profile": self.config.profile.as_str(),
            "obs_dim": self.obs_dim,
            "action_dim": self.action_dim,
            "model_contract": contract,
            "value_target": "terminal_outcome",
            "seats": self.config.seats.as_str(),
            "policy_weight": self.config.policy_weight,
            "loser_policy_weight": self.config.loser_policy_weight,
            "policy_label_smoothing": self.config.policy_label_smoothing,
            "allow_skipped_plays": self.config.allow_skipped_plays,
            "games": self.next_game_id,
            "rows": self.total_rows,
            "truncated_games": 0,
            "wins": { "player0": self.wins[0], "player1": self.wins[1] },
            "skipped_games_due_to_skipped_plays": self.skipped_games_due_to_skipped_plays,
            "skipped_empty_games": self.skipped_empty_games,
            "shards": self.written_shards
                .iter()
                .map(|(d, r)| serde_json::json!({ "dir": d, "rows": r }))
                .collect::<Vec<_>>(),
            "emitted_games": self.emitted_games,
            "policy_semantics": "human DCGO/Aegis demonstrations over engine legal mask; Phase 0 warm-start only, NEVER pool into MCTS search replay",
            "z_semantics": "±1 terminal outcome from mover perspective; clean ReplayOutcome::Pass games only",
            "policy_weight_semantics": "per-row policy loss weight (optional winner/loser split)",
        });

        if self.config.information_regime == InformationRegime::OpenDecklist {
            manifest["information"] = serde_json::json!({
                "regime": "open_decklist",
                "knowledge_schema": digimon_engine::determinize::beliefs::BELIEF_SCHEMA_VERSION,
                "prior_hash": serde_json::Value::Null,
                "legality_hash": serde_json::Value::Null,
                "prior_provenance": serde_json::Value::Null,
            });
        }

        let manifest_path = self.out_dir.join("manifest.json");
        std::fs::write(
            &manifest_path,
            serde_json::to_string_pretty(&manifest).expect("serialize shard manifest"),
        )
        .map_err(|e| format!("writing {}: {e}", manifest_path.display()))?;

        Ok(ShardEmitSummary {
            out_dir: self.out_dir,
            games: self.next_game_id,
            rows: self.total_rows,
            shards: self.written_shards.len(),
            wins: self.wins,
            skipped_games_due_to_skipped_plays: self.skipped_games_due_to_skipped_plays,
            skipped_empty_games: self.skipped_empty_games,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::{GameEnd, GameStart};

    fn dummy_recording(my_player_id: u8) -> RecordingV1 {
        RecordingV1 {
            start: GameStart {
                v: 1,
                game_id: "g_unit".into(),
                timestamp: "2026-11-28T00:00:00Z".into(),
                my_player_id,
                first_player: Some(0),
                is_ai: false,
                my_deck_post_shuffle: vec![],
                opp_deck_post_shuffle: None,
                opp_decklist_composition: None,
                my_egg_deck: None,
                opp_egg_deck: None,
            },
            rows: vec![],
            end: GameEnd {
                winner: 1,
                reason: "win".into(),
                total_steps: 2,
            },
        }
    }

    fn decision(obs_dim: usize, mover: PlayerId, legal: Vec<u16>, chosen: u16) -> Arc<CapturedDecision> {
        Arc::new(CapturedDecision {
            obs: vec![0.25; obs_dim],
            legal_actions: legal,
            chosen_action: chosen,
            mover,
            sec_margin: 0.4,
        })
    }

    #[test]
    fn emits_valid_v3_npy_shards_sidecars_and_winner_loser_weights() {
        let dir = std::env::temp_dir().join(format!(
            "dcgo_replay_shards_v3_unit_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = ShardEmitConfig {
            profile: ObservationProfileId::StandardV3,
            seats: SeatFilter::Both,
            policy_weight: 2.0,
            loser_policy_weight: Some(0.5),
            policy_label_smoothing: 0.1,
            information_regime: InformationRegime::OpenDecklist,
            shard_rows: 10,
            allow_skipped_plays: false,
        };
        let obs_dim = observation_layout(cfg.profile).tensor_size;
        let mut emitter = ShardEmitter::new(&dir, cfg).expect("emitter");
        let rec = dummy_recording(0);
        let added = emitter
            .push_game(
                &rec,
                "game1.jsonl",
                1,
                10,
                0,
                vec![
                    decision(obs_dim, 0, vec![0, 1], 0),
                    decision(obs_dim, 1, vec![0, 1, 62], 62),
                ],
            )
            .expect("push_game");
        assert_eq!(added, 2);

        let summary = emitter.finish().expect("finish");
        assert_eq!(summary.games, 1);
        assert_eq!(summary.rows, 2);
        let manifest: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json")).unwrap())
                .unwrap();
        assert_eq!(manifest["observation_profile"], "standard_v3");
        assert_eq!(manifest["obs_dim"], obs_dim);
        let s0 = dir.join("shard-000");
        assert_eq!(npy::read(&s0.join("obs.npy")).unwrap().shape, vec![2, obs_dim]);
        assert_eq!(
            npy::read(&s0.join("policy_weight.npy")).unwrap().as_f32().unwrap(),
            vec![0.5, 2.0]
        );
        assert_eq!(
            npy::read(&s0.join("sec_margin.npy")).unwrap().as_f32().unwrap(),
            vec![0.4, 0.4]
        );
        assert_eq!(
            npy::read(&s0.join("turns_remaining.npy")).unwrap().as_f32().unwrap(),
            vec![0.5, 0.0]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
