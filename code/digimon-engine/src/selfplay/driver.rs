//! AlphaZero self-play driver (add-determinized-search task 3.1).
//!
//! Plays full games with [`determinized_search`] deciding BOTH seats —
//! each decision searches from the MOVER's infoset (viewer = mover), so
//! neither seat ever consumes the other's hidden information and the
//! P1-perspective bug that retired `opponent="self-play"` cannot arise by
//! construction (design D9).
//!
//! Per decision (design D10):
//! - **forced** (exactly one legal action): applied directly, no search,
//!   no record — a one-hot π on a choiceless node carries no signal;
//! - otherwise run the search, record `(obs, sparse π = root visit
//!   counts)` for the mover, then pick the action: visit-proportional
//!   sampling while `decisions_seen < temperature_decisions` (τ=1), argmax
//!   after (first-max tie-break, mask order);
//! - at game end, backfill `z = ±1` per record from its mover's side;
//!   games truncated by `decision_cap` get `z = 0` and are counted in the
//!   manifest (an honesty signal — see D10).
//!
//! Output: `shard-NNN/` directories of `.npy` arrays + one `manifest.json`
//! (schema `selfplay-shards-v1`), flushed on game boundaries whenever the
//! accumulated rows exceed `shard_rows`. π is sparse (offsets / actions /
//! visits) because a dense 2192-wide target would be ~25% extra bytes of
//! mostly zeros (design D9). Visit counts are RAW — the trainer
//! normalizes, keeping the total-simulation information available.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use rand::rngs::StdRng;
use rand::{Rng, RngCore, SeedableRng};

use crate::action::build_action_mask;
use crate::card_data::CardData;
use crate::card_registry::CardRegistry;
use crate::card_source::CardHandle;
use crate::enums::{GamePhase, PlayerId};
use crate::events::GameEvent;
use crate::game::Game;
use crate::observation::build_observation_tensor_with_mask;
use crate::rules::Rules;
use crate::search::{
    determinized_search_batched, DeterminizationMode, DeterminizedConfig, PolicyValueFn,
};

use super::npy;

/// Tunables for one self-play run. `search.search.seed` is ignored — the
/// driver derives a fresh deterministic seed per decision from `seed`, the
/// game index, and the decision index.
#[derive(Debug, Clone)]
pub struct SelfPlayConfig {
    /// Evaluation only: direct masked policy actions, no search targets.
    pub policy_only: bool,
    /// None is the explicit open-decklist compatibility regime.
    pub belief_prior: Option<crate::determinize::beliefs::PriorSnapshot>,
    /// Games to play.
    pub games: u32,
    /// Global first game index, independent of worker assignment.
    pub game_start: u32,
    /// Master seed: deck sampling, game shuffles, temperature sampling,
    /// and per-decision search seeds all derive from it.
    pub seed: u64,
    /// τ=1 visit-proportional action sampling for this many NON-FORCED
    /// decisions per game; argmax afterwards.
    pub temperature_decisions: u32,
    /// Hard cap on decisions per game (forced ones included). Truncated
    /// games are scored z = 0 and counted.
    pub decision_cap: u32,
    /// Flush a shard once at least this many rows have accumulated
    /// (checked on game boundaries so z backfill stays shard-local).
    pub shard_rows: usize,
    /// Maximum independent PIMC worlds evaluated together. One is the serial
    /// reference; IS-MCTS remains serial regardless of this setting.
    pub evaluation_batch_size: usize,
    /// Phase-dependent budget: TOTAL simulations for roots that are NOT an
    /// unconstrained Main-phase decision (pending selections, mulligan,
    /// breeding, block/counter/alliance windows). `None` searches every
    /// root with `search.search.simulations`. Never raises the budget.
    pub reduced_simulations: Option<u32>,
    /// Playout-cap randomization: probability that a non-forced decision
    /// receives the full search and becomes a policy target
    /// (`policy_weight` 1). `1.0` is the reference behaviour.
    pub full_search_fraction: f32,
    /// TOTAL simulations for the cheap searches drawn when
    /// `full_search_fraction < 1`. Cheap searches run without root noise
    /// and their rows carry `policy_weight` 0 (value target only).
    pub cheap_simulations: u32,
    /// Emit value-only rows (`policy_weight = 0.0`, `forced_selection = 1`) at
    /// choiceless (`legal.len() == 1`) `PendingSelection` decisions without
    /// advancing the non-forced temperature clock or mutating recurrent state.
    pub include_forced_selection_value: bool,
    /// When true, strategic binary decisions (Mulligan and genuine Breeding
    /// promote-vs-stay choices where both `MOVE_FROM_BREEDING` and `PASS` are
    /// legal) bypass `reduced_simulations` and `full_search_fraction`, always
    /// receiving full search with root noise and `policy_weight = 1.0`.
    pub full_search_strategic_phases: bool,
    /// The determinized-search settings (mode, worlds, sims, PUCT,
    /// Dirichlet, observation profile).
    pub search: DeterminizedConfig,
}

impl Default for SelfPlayConfig {
    fn default() -> Self {
        Self {
            policy_only: false,
            belief_prior: None,
            games: 16,
            game_start: 0,
            seed: 0,
            temperature_decisions: 16,
            decision_cap: 600,
            shard_rows: 4096,
            evaluation_batch_size: 1,
            reduced_simulations: None,
            full_search_fraction: 1.0,
            cheap_simulations: 64,
            include_forced_selection_value: false,
            full_search_strategic_phases: false,
            search: DeterminizedConfig::default(),
        }
    }
}

/// Aggregate statistics for a completed run (also serialized into the
/// manifest).
#[derive(Debug, Clone, Default)]
pub struct SelfPlayStats {
    pub games: u32,
    pub rows: usize,
    pub truncated_games: u32,
    pub wins: [u32; 2],
    pub decisions_total: u64,
    pub forced_decisions_total: u64,
    /// Searched decisions that received the full budget (policy targets).
    pub full_search_decisions: u64,
    /// Searched decisions that received the cheap value-only budget.
    pub cheap_search_decisions: u64,
    /// Searched decisions whose root was not an unconstrained Main-phase
    /// decision and therefore ran under `reduced_simulations`.
    pub reduced_budget_decisions: u64,
    pub shards: usize,
}

/// Per-root-phase search mix for the manifest: how many searches a phase
/// received, their wall seconds and simulations actually run. Observational
/// only — never fed back into the search.
#[derive(Debug, Clone, Default)]
struct PhaseStat {
    searched: u64,
    seconds: f64,
    simulations: u64,
}

/// One training row, pre-z.
struct PendingRecord {
    obs: Vec<f32>,
    actions: Vec<u16>,
    /// Sparse policy target parallel to `actions`: the root visit counts
    /// conditional on the chosen plan prefix (`SearchResult::training_visits`).
    policy: Vec<f32>,
    mover: PlayerId,
    game_id: u32,
    /// 1.0 when the row's search was a full search (policy target), 0.0 for
    /// a cheap value-only search or forced selection value target.
    policy_weight: f32,
    /// 1 when emitted on a choiceless (`legal.len() == 1`) `PendingSelection`.
    forced_selection: u8,
    /// Shard-local row index `j > i` of the post-resolution (or final-step)
    /// anchor for a single-mover, non-RNG `PendingSelection` chain, else `-1`.
    chain_anchor_idx: i64,
    /// MCTS visit-weighted root Q-value (`SearchResult::root_value`) from the
    /// mover's perspective on searched rows (`0.0` on unsearched/forced rows).
    root_q: f32,
    /// Turn counter when this decision was recorded (for `turns_remaining` backfill).
    turn: u16,
    /// Terminal security margin `(mover_sec - opp_sec) / 5.0` clamped to `[-1, 1]`.
    sec_margin: f32,
    /// `(final_turn - turn) / 20.0` clamped to `[0, 1]`.
    turns_remaining: f32,
    /// Ground-truth opponent archetype index (sorted unique archetypes in pool), else `-1`.
    opp_archetype_id: i32,
    /// Filled at game end.
    z: f32,
    terminated: bool,
}

struct PreStepRngSnapshot {
    before_seq: u64,
    before_rng_probe: u64,
    before_sec_shuf: [u64; 2],
    deck_handles: [Vec<CardHandle>; 2],
    egg_handles: [Vec<CardHandle>; 2],
    unseen_sec_handles: [Vec<CardHandle>; 2],
}

impl PreStepRngSnapshot {
    fn capture(game: &Game, mover: PlayerId) -> Self {
        let inspected_sec = game
            .pending_selection
            .as_ref()
            .and_then(|s| s.card_choice.as_ref())
            .and_then(|c| c.inspected_security_owner(mover));
        let unseen_for = |p: usize| -> Vec<CardHandle> {
            let pid = p as u8;
            game.players[p]
                .security
                .iter()
                .filter(|c| {
                    inspected_sec != Some(pid) && !game.security_card_is_public(pid, c.handle())
                })
                .map(|c| c.handle())
                .collect()
        };
        Self {
            before_seq: game.event_seq,
            before_rng_probe: game.rng.clone().next_u64(),
            before_sec_shuf: game.security_shuffle_generations,
            deck_handles: [
                game.players[0].deck.iter().map(|c| c.handle()).collect(),
                game.players[1].deck.iter().map(|c| c.handle()).collect(),
            ],
            egg_handles: [
                game.players[0]
                    .digitama_deck
                    .iter()
                    .map(|c| c.handle())
                    .collect(),
                game.players[1]
                    .digitama_deck
                    .iter()
                    .map(|c| c.handle())
                    .collect(),
            ],
            unseen_sec_handles: [unseen_for(0), unseen_for(1)],
        }
    }

    fn did_occur(&self, game: &Game, mover: PlayerId) -> bool {
        if game.rng.clone().next_u64() != self.before_rng_probe
            || game.security_shuffle_generations != self.before_sec_shuf
        {
            return true;
        }
        let delta = game.event_seq.saturating_sub(self.before_seq) as usize;
        let start = game.events.len().saturating_sub(delta);
        for ev in &game.events[start..] {
            if matches!(
                ev,
                GameEvent::Reveal { .. }
                    | GameEvent::Mill { .. }
                    | GameEvent::SecurityReveal { .. }
                    | GameEvent::TurnStart { .. }
            ) {
                return true;
            }
        }
        for p in 0..2 {
            let after_deck = &game.players[p].deck;
            if self.deck_handles[p]
                .iter()
                .any(|h| !after_deck.iter().any(|c| c.handle() == *h))
            {
                return true;
            }
            let after_egg = &game.players[p].digitama_deck;
            if self.egg_handles[p]
                .iter()
                .any(|h| !after_egg.iter().any(|c| c.handle() == *h))
            {
                return true;
            }
        }
        let after_inspected = game
            .pending_selection
            .as_ref()
            .and_then(|s| s.card_choice.as_ref())
            .and_then(|c| c.inspected_security_owner(mover));
        for p in 0..2 {
            let pid = p as u8;
            for &h in &self.unseen_sec_handles[p] {
                let still_concealed_in_sec = game.players[p]
                    .security
                    .iter()
                    .any(|c| c.handle() == h)
                    && after_inspected != Some(pid)
                    && !game.security_card_is_public(pid, h);
                if !still_concealed_in_sec {
                    let became_known = after_inspected == Some(pid)
                        || game.security_card_is_public(pid, h)
                        || game.players[mover as usize]
                            .hand
                            .iter()
                            .any(|c| c.handle() == h)
                        || game.revealed_cards.iter().any(|c| c.handle() == h)
                        || game.players.iter().any(|pl| {
                            pl.trash.iter().any(|c| c.handle() == h)
                                || pl.battle_area.iter().any(|perm| {
                                    perm.card_sources
                                        .iter()
                                        .chain(&perm.linked_cards)
                                        .any(|c| c.handle() == h && !c.face_down)
                                })
                        });
                    if became_known {
                        return true;
                    }
                }
            }
        }
        false
    }
}

fn close_chain_at_last_member(open_chain: &mut Vec<usize>, records: &mut [PendingRecord]) {
    if open_chain.len() >= 2 {
        let last = *open_chain.last().expect("len >= 2");
        for &idx in &open_chain[..open_chain.len() - 1] {
            if idx < last {
                records[idx].chain_anchor_idx = last as i64;
            }
        }
    }
    open_chain.clear();
}

fn anchor_chain_to(target_idx: usize, open_chain: &mut Vec<usize>, records: &mut [PendingRecord]) {
    for &idx in open_chain.iter() {
        if idx < target_idx {
            records[idx].chain_anchor_idx = target_idx as i64;
        }
    }
    open_chain.clear();
}

/// Rows accumulated toward the next shard flush.
struct ShardBuffer {
    records: Vec<PendingRecord>,
    obs_dim: usize,
    action_dim: usize,
    next_shard: usize,
    written: Vec<(String, usize)>,
}

impl ShardBuffer {
    fn flush(&mut self, out_dir: &Path) -> Result<(), String> {
        let _span = crate::search::profiling::span("shard_io");
        if self.records.is_empty() {
            return Ok(());
        }
        let rows = self.records.len();
        let dir = out_dir.join(format!("shard-{:03}", self.next_shard));
        std::fs::create_dir_all(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;

        let mut obs = Vec::with_capacity(rows * self.obs_dim);
        let mut offsets: Vec<i64> = Vec::with_capacity(rows + 1);
        let mut actions: Vec<i32> = Vec::new();
        let mut visits: Vec<f32> = Vec::new();
        let mut policy_weight: Vec<f32> = Vec::with_capacity(rows);
        let mut forced_selection: Vec<u8> = Vec::with_capacity(rows);
        let mut chain_anchor_idx: Vec<i64> = Vec::with_capacity(rows);
        let mut root_q: Vec<f32> = Vec::with_capacity(rows);
        let mut sec_margin: Vec<f32> = Vec::with_capacity(rows);
        let mut turns_remaining: Vec<f32> = Vec::with_capacity(rows);
        let mut opp_archetype_id: Vec<i32> = Vec::with_capacity(rows);
        let mut z: Vec<f32> = Vec::with_capacity(rows);
        let mut terminated: Vec<u8> = Vec::with_capacity(rows);
        let mut mover: Vec<u8> = Vec::with_capacity(rows);
        let mut game_id: Vec<i32> = Vec::with_capacity(rows);
        offsets.push(0);
        for r in &self.records {
            assert_eq!(r.obs.len(), self.obs_dim, "obs width drifted inside a run");
            obs.extend_from_slice(&r.obs);
            actions.extend(r.actions.iter().map(|&a| a as i32));
            visits.extend_from_slice(&r.policy);
            offsets.push(actions.len() as i64);
            policy_weight.push(r.policy_weight);
            forced_selection.push(r.forced_selection);
            chain_anchor_idx.push(r.chain_anchor_idx);
            root_q.push(r.root_q);
            sec_margin.push(r.sec_margin);
            turns_remaining.push(r.turns_remaining);
            opp_archetype_id.push(r.opp_archetype_id);
            z.push(r.z);
            terminated.push(u8::from(r.terminated));
            mover.push(r.mover);
            game_id.push(r.game_id as i32);
        }

        npy::write_f32_2d(&dir.join("obs.npy"), rows, self.obs_dim, &obs)?;
        npy::write_i64_1d(&dir.join("policy_offsets.npy"), &offsets)?;
        npy::write_i32_1d(&dir.join("policy_actions.npy"), &actions)?;
        npy::write_f32_1d(&dir.join("policy_visits.npy"), &visits)?;
        npy::write_f32_1d(&dir.join("policy_weight.npy"), &policy_weight)?;
        npy::write_u8_1d(&dir.join("forced_selection.npy"), &forced_selection)?;
        npy::write_i64_1d(&dir.join("chain_anchor_idx.npy"), &chain_anchor_idx)?;
        npy::write_f32_1d(&dir.join("root_q.npy"), &root_q)?;
        npy::write_f32_1d(&dir.join("sec_margin.npy"), &sec_margin)?;
        npy::write_f32_1d(&dir.join("turns_remaining.npy"), &turns_remaining)?;
        npy::write_i32_1d(&dir.join("opp_archetype_id.npy"), &opp_archetype_id)?;
        npy::write_f32_1d(&dir.join("z.npy"), &z)?;
        npy::write_u8_1d(&dir.join("terminated.npy"), &terminated)?;
        npy::write_u8_1d(&dir.join("mover.npy"), &mover)?;
        npy::write_i32_1d(&dir.join("game_id.npy"), &game_id)?;

        self.written
            .push((format!("shard-{:03}", self.next_shard), rows));
        self.next_shard += 1;
        self.records.clear();
        Ok(())
    }
}

/// Split-mix style seed derivation so every (game, decision) search and
/// every sampling stream is deterministic from the master seed alone.
pub(super) fn derive_seed(master: u64, stream: u64, index: u64) -> u64 {
    let mut x = master
        .wrapping_add(stream.wrapping_mul(0x9E3779B97F4A7C15))
        .wrapping_add(index.wrapping_mul(0xBF58476D1CE4E5B9));
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58476D1CE4E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D049BB133111EB);
    x ^ (x >> 31)
}

/// The mover a state is waiting on (same rule as the search core and the
/// clone-fuzz spike).
fn decision_player(game: &Game) -> PlayerId {
    crate::search::decision_player(game)
}

/// Play `config.games` self-play games and write `(obs, π, z)` shards +
/// `manifest.json` under `out_dir`. `decks` is the sampling pool (index
/// pairs drawn per game, mirror matches allowed); `deck_names` is parallel
/// (for the manifest) and may be empty. `model_desc` documents the
/// evaluator in the manifest (e.g. the ONNX path, or `"uniform"`).
pub fn run_self_play(
    card_data: &HashMap<String, CardData>,
    decks: &[Vec<String>],
    deck_names: &[String],
    evaluator: &mut dyn PolicyValueFn,
    config: &SelfPlayConfig,
    out_dir: &Path,
    model_desc: &str,
) -> Result<SelfPlayStats, String> {
    run_self_play_with_opponents(
        card_data, decks, deck_names, evaluator, config, out_dir, model_desc, None,
    )
}

/// Optional historical opponent seats; only the current actor emits training rows.
#[allow(clippy::too_many_arguments)]
pub fn run_self_play_with_opponents(
    card_data: &HashMap<String, CardData>,
    decks: &[Vec<String>],
    deck_names: &[String],
    evaluator: &mut dyn PolicyValueFn,
    config: &SelfPlayConfig,
    out_dir: &Path,
    model_desc: &str,
    mut opponents: Option<&mut super::opponents::HistoricalOpponents>,
) -> Result<SelfPlayStats, String> {
    if let Some(pool) = &opponents {
        pool.validate()?;
    }
    let belief_prior = config.belief_prior.clone()
        .map(crate::determinize::beliefs::WeightedDeckPrior::new).transpose()?;
    if let Some(prior) = &belief_prior {
        if prior.snapshot().population.iter().any(|id| !card_data.contains_key(id)) {
            return Err("belief population contains unloaded/unimplemented cards".into());
        }
    }
    crate::search::profiling::reset(std::env::var("DIGIMON_SEARCH_PROFILE").as_deref() == Ok("1"));
    let game_end = config
        .game_start
        .checked_add(config.games)
        .filter(|&end| end <= i32::MAX as u32)
        .ok_or("global game range exceeds signed shard game IDs")?;
    if config.evaluation_batch_size == 0 {
        return Err("evaluation batch size must be positive".into());
    }
    if !(0.0..=1.0).contains(&config.full_search_fraction) {
        return Err("full_search_fraction must lie in [0, 1]".into());
    }
    if config.full_search_fraction < 1.0 && config.cheap_simulations == 0 {
        return Err("cheap_simulations must be positive when full_search_fraction < 1".into());
    }
    if config.reduced_simulations == Some(0) {
        return Err("reduced_simulations must be positive".into());
    }
    if decks.is_empty() {
        return Err("empty deck pool".into());
    }
    std::fs::create_dir_all(out_dir).map_err(|e| format!("creating {}: {e}", out_dir.display()))?;

    // One registry for the whole run (registry construction is the deep /
    // expensive part; HeadlessRunner rebuilds it per game, we must not).
    let registry =
        crate::search::profiling::measure("registry", || CardRegistry::from_cards(card_data));
    let profile = config.search.search.observation_profile;

    let mut deck_rng = StdRng::seed_from_u64(derive_seed(config.seed, 0, 0));
    let mut stats = SelfPlayStats::default();
    let mut buffer = ShardBuffer {
        records: Vec::new(),
        obs_dim: 0,
        action_dim: 0,
        next_shard: 0,
        written: Vec::new(),
    };
    use std::io::Write;
    let mut belief_predictions = if belief_prior.is_some() { Some(std::fs::File::create(out_dir.join("belief_predictions.jsonl")).map_err(|e|e.to_string())?) } else {None};
    let mut belief_truth = if belief_prior.is_some() { Some(std::fs::File::create(out_dir.join("belief_scoring_truth.jsonl")).map_err(|e|e.to_string())?) } else {None};
    let mut game_decks: Vec<(usize, usize)> = Vec::with_capacity(config.games as usize);
    let mut phase_stats: BTreeMap<String, PhaseStat> = BTreeMap::new();
    let mut opponent_games = Vec::new();
    let started = std::time::Instant::now();
    let trace_decisions = std::env::var_os("DIGIMON_SELFPLAY_TRACE_DECISIONS").is_some();
    let mut opportunity_log = if std::env::var("DIGIMON_SEARCH_OPPORTUNITY_TELEMETRY").as_deref() == Ok("1") {
        Some(std::fs::OpenOptions::new().write(true).create_new(true)
            .open(out_dir.join("search_opportunities.jsonl")).map_err(|e|e.to_string())?)
    } else { None };

    // Preserve the original sequential deck-sampling stream exactly.
    for _ in 0..config.game_start {
        let _ = deck_rng.gen_range(0..decks.len());
        let _ = deck_rng.gen_range(0..decks.len());
    }
    let specialist = match &opponents {
        Some(pool) => pool.manifest.specialist_decks(deck_names)?,
        None => None,
    };
    let generalist_opp_decks: Option<Vec<Option<Vec<usize>>>> = match (&opponents, &specialist) {
        (Some(pool), None) => Some(pool.manifest.generalist_opponent_decks(deck_names)?),
        _ => None,
    };
    // Deterministic sorted archetype vocabulary for optional training-only
    // opponent-archetype belief supervision (`opp_archetype_id.npy`).
    let deck_archetype_ids: Vec<i32> = if deck_names.is_empty() {
        Vec::new()
    } else {
        let mut vocab: Vec<&str> = deck_names
            .iter()
            .map(|n| super::opponents::deck_archetype(n))
            .collect();
        vocab.sort_unstable();
        vocab.dedup();
        deck_names
            .iter()
            .map(|n| {
                let arch = super::opponents::deck_archetype(n);
                vocab.binary_search(&arch).map(|i| i as i32).unwrap_or(-1)
            })
            .collect()
    };
    for game_idx in config.game_start..game_end {
        let game_seed = derive_seed(config.seed, 1, game_idx as u64);
        let historical = opponents
            .as_ref()
            .and_then(|pool| pool.manifest.assignment(config.seed, game_idx));
        // Seeded 2-player games open with player `seed % 2` (game/setup.rs),
        // independent of the decks, so the learner seat is known up front.
        let expected_first = (game_seed % 2) as u8;
        let mut restricted_generalist_opp = false;
        let (di, dj) = match &specialist {
            None => {
                // Always advance `deck_rng` by 2 draws per game so `game_start`
                // worker sharding stays deterministic across mixed pools.
                let d0 = deck_rng.gen_range(0..decks.len());
                let d1 = deck_rng.gen_range(0..decks.len());
                let restricted = historical.and_then(|opp_idx| {
                    generalist_opp_decks
                        .as_ref()
                        .and_then(|v| v.get(opp_idx))
                        .and_then(|opt| opt.as_ref())
                });
                if let Some(opp_pool) = restricted {
                    restricted_generalist_opp = true;
                    // Paired games (same specialist opponent, opposite opening) share decks:
                    // learner pilots uniformly across all decks; opponent is locked to its
                    // trained archetype(s).
                    let mut pair_rng = StdRng::seed_from_u64(derive_seed(
                        config.seed,
                        3,
                        (game_idx / 2) as u64,
                    ));
                    let l = pair_rng.gen_range(0..decks.len());
                    let o = opp_pool[pair_rng.gen_range(0..opp_pool.len())];
                    if expected_first ^ (game_idx % 2) as u8 == 0 { (l, o) } else { (o, l) }
                } else {
                    (d0, d1)
                }
            }
            Some(sp) => {
                // Paired games (same opponent, opposite opening) share decks.
                let mut pair_rng = StdRng::seed_from_u64(derive_seed(
                    config.seed, 3, (game_idx / 2) as u64));
                let l = sp.learner[pair_rng.gen_range(0..sp.learner.len())];
                let pool = historical.map_or(&sp.selfplay, |i| &sp.per_opponent[i]);
                let o = pool[pair_rng.gen_range(0..pool.len())];
                if expected_first ^ (game_idx % 2) as u8 == 0 { (l, o) } else { (o, l) }
            }
        };
        game_decks.push((di, dj));

        let deck_lists = vec![decks[di].clone(), decks[dj].clone()];
        eprintln!("game {game_idx} start: seed {game_seed}, decks {di} vs {dj}");
        let mut game = Game::new(&deck_lists, card_data, Rules::standard(), Some(game_seed))
            .map_err(|e| format!("game {game_idx} ({di} vs {dj}): {e}"))?;
        if belief_prior.is_some() && !config.policy_only { game.enable_belief_knowledge()?; }
        // Same contract as HeadlessRunner: turn 1 is exposed during the
        // mulligan window.
        game.turn_count = 1;
        let first_player = game.turn_order[0];
        if (specialist.is_some() || restricted_generalist_opp) && first_player != expected_first {
            return Err(format!("game {game_idx}: first player is not seed % 2"));
        }
        let learner = if specialist.is_some() || historical.is_some() {
            Some(first_player ^ (game_idx % 2) as u8)
        } else {
            None
        };
        let mut searched_by_seat = [0u32; 2];
        let mut rows_by_seat = [0usize; 2];

        let mut temp_rng = StdRng::seed_from_u64(derive_seed(config.seed, 2, game_idx as u64));
        // Playout-cap stream: its own index space (high bit set) inside the
        // temperature stream so it can never alias the per-game temperature
        // seed, and it is only consumed when the fraction is below 1 — the
        // reference configuration's randomness is untouched.
        let mut cap_rng =
            StdRng::seed_from_u64(derive_seed(config.seed, 2, (game_idx as u64) | (1 << 63)));
        let mut belief_records:Vec<(serde_json::Value,serde_json::Value)>=Vec::new();
        let mut decisions = 0u32;
        let mut non_forced = 0u32;
        let game_first_record = buffer.records.len();
        let mut open_chain: Vec<usize> = Vec::new();
        let mut chain_mover: Option<PlayerId> = None;
        evaluator.reset_episode();
        if let (Some(pool), Some(index)) = (opponents.as_deref_mut(), historical) {
            pool.evaluators[index].reset_episode();
            if let Some(Some(policy)) = pool.policies.get_mut(index) {
                policy.reset();
            }
        }

        while !game.game_over && decisions < config.decision_cap {
            let pid = decision_player(&game);
            if chain_mover.is_some() && chain_mover != Some(pid) {
                close_chain_at_last_member(&mut open_chain, &mut buffer.records);
                chain_mover = None;
            }
            if trace_decisions {
                eprintln!(
                    "game {game_idx} decision {decisions}: player {pid}, phase {:?}, memory {}",
                    game.current_phase, game.memory
                );
                let trace = serde_json::json!({"game": game_idx, "game_seed": game_seed,
                    "decision": decisions, "search_seed": derive_seed(config.seed, 3 + game_idx as u64, decisions as u64),
                    "scenario": game.to_scenario()});
                std::fs::write(
                    out_dir.join("current-decision.json"),
                    serde_json::to_vec(&trace).unwrap(),
                )
                .map_err(|e| format!("writing decision trace: {e}"))?;
            }
            let mask = build_action_mask(&game, pid);
            if buffer.action_dim == 0 {
                buffer.action_dim = mask.len();
            }
            let legal: Vec<u16> = mask
                .iter()
                .enumerate()
                .filter(|(_, &v)| v > 0.5)
                .map(|(i, _)| i as u16)
                .collect();
            match legal.len() {
                0 => {
                    return Err(format!(
                        "game {game_idx} seed {game_seed}: empty action mask for player {pid} \
                         at decision {decisions} (phase {:?}) — mask/engine invariant broken",
                        game.current_phase
                    ));
                }
                1 => {
                    // Forced: apply without search, never advance temperature clock
                    // or recurrent state. Optionally emit value-only row on PendingSelection.
                    if config.include_forced_selection_value
                        && !config.policy_only
                        && game.pending_selection.is_some()
                        && learner.is_none_or(|current| current == pid)
                    {
                        let obs = build_observation_tensor_with_mask(
                            &game, pid, &registry, profile, &mask,
                        );
                        if buffer.obs_dim == 0 {
                            buffer.obs_dim = obs.len();
                        }
                        let rec_idx = buffer.records.len();
                        buffer.records.push(PendingRecord {
                            obs,
                            actions: vec![legal[0]],
                            policy: vec![1.0],
                            mover: pid,
                            game_id: game_idx,
                            policy_weight: 0.0,
                            forced_selection: 1,
                            chain_anchor_idx: -1,
                            root_q: 0.0,
                            turn: game.turn_count,
                            sec_margin: 0.0,
                            turns_remaining: 0.0,
                            opp_archetype_id: -1,
                            z: 0.0,
                            terminated: false,
                        });
                        rows_by_seat[pid as usize] += 1;
                        chain_mover = Some(pid);
                        open_chain.push(rec_idx);
                    }
                    if trace_decisions {
                        eprintln!(
                            "game {game_idx} decision {decisions}: forced action {}",
                            legal[0]
                        );
                    }
                    let rng_snap =
                        (!open_chain.is_empty()).then(|| PreStepRngSnapshot::capture(&game, pid));
                    game.decode_action(legal[0], pid);
                    if let Some(snap) = rng_snap {
                        if snap.did_occur(&game, pid) {
                            close_chain_at_last_member(&mut open_chain, &mut buffer.records);
                            chain_mover = None;
                        }
                    }
                    decisions += 1;
                    stats.forced_decisions_total += 1;
                    continue;
                }
                _ => {}
            }

            if let (Some(index), Some(current)) = (historical, learner) {
                if current != pid {
                    let opp_profile = opponents
                        .as_deref()
                        .map(|p| p.profile_for(index, profile))
                        .unwrap_or(profile);
                    if let Some(Some(policy)) =
                        opponents.as_deref_mut().and_then(|p| p.policies.get_mut(index))
                    {
                        let obs = build_observation_tensor_with_mask(
                            &game,
                            pid,
                            &registry,
                            opp_profile,
                            &mask,
                        );
                        let action = policy.predict(&obs, &mask).map_err(|e| {
                            format!("game {game_idx} decision {decisions} lstm opponent: {e}")
                        })? as u16;
                        if mask.get(action as usize).copied().unwrap_or(0.0) <= 0.5 {
                            return Err(format!(
                                "game {game_idx} decision {decisions}: lstm opponent chose illegal action {action}"
                            ));
                        }
                        if trace_decisions {
                            eprintln!(
                                "game {game_idx} decision {decisions}: lstm opponent action {action}"
                            );
                        }
                        non_forced += 1;
                        game.decode_action(action, pid);
                        decisions += 1;
                        continue;
                    }
                }
            }

            // Budget allocation (search-budget experiments). The full budget
            // belongs to unconstrained Main-phase roots; every other root —
            // a pending selection, the mulligan, breeding, a block/counter/
            // alliance window — runs under `reduced_simulations` when set,
            // EXCEPT when `full_search_strategic_phases` is enabled, in which
            // case Mulligan and genuine binary Breeding promote-vs-stay roots
            // always receive the full search budget with root exploration noise.
            let is_mulligan = game.mulligan_current_player().is_some();
            let is_breeding_choice = game.pending_selection.is_none()
                && !is_mulligan
                && game.current_phase == GamePhase::Breeding
                && mask
                    .get(crate::action::space::MOVE_FROM_BREEDING as usize)
                    .copied()
                    .unwrap_or(0.0)
                    > 0.5
                && mask
                    .get(crate::action::space::PASS as usize)
                    .copied()
                    .unwrap_or(0.0)
                    > 0.5;
            let is_strategic_phase =
                config.full_search_strategic_phases && (is_mulligan || is_breeding_choice);
            let main_root = game.pending_selection.is_none()
                && !is_mulligan
                && game.current_phase == GamePhase::Main;
            let full_search = is_strategic_phase
                || config.full_search_fraction >= 1.0
                || cap_rng.gen::<f32>() < config.full_search_fraction;
            let mut search_cfg = config.search.clone();
            search_cfg.search.seed =
                derive_seed(config.seed, 3 + game_idx as u64, decisions as u64);
            if !main_root && !is_strategic_phase {
                if let Some(reduced) = config.reduced_simulations {
                    search_cfg.search.simulations = search_cfg.search.simulations.min(reduced);
                    stats.reduced_budget_decisions += 1;
                }
            }
            if full_search {
                stats.full_search_decisions += 1;
            } else {
                search_cfg.search.simulations =
                    search_cfg.search.simulations.min(config.cheap_simulations);
                search_cfg.search.dirichlet_epsilon = 0.0;
                stats.cheap_search_decisions += 1;
            }
            let search_started = std::time::Instant::now();
            let active_profile = match (historical, learner) {
                (Some(index), Some(current)) if current != pid => opponents
                    .as_deref()
                    .map(|p| p.profile_for(index, profile))
                    .unwrap_or(profile),
                _ => profile,
            };
            search_cfg.search.observation_profile = active_profile;
            let acting_evaluator: &mut dyn PolicyValueFn = match (historical, learner) {
                (Some(index), Some(current)) if current != pid => {
                    opponents.as_mut().unwrap().evaluators[index].as_mut()
                }
                _ => &mut *evaluator,
            };
            if config.policy_only {
                let obs = build_observation_tensor_with_mask(
                    &game,
                    pid,
                    &registry,
                    active_profile,
                    &mask,
                );
                let eval = if acting_evaluator.is_recurrent() {
                    let st_in = acting_evaluator.root_recurrent_state(pid);
                    let (ev, _) = acting_evaluator.evaluate_batch_recurrent(
                        &[crate::search::EvalRequest {
                            obs: obs.clone(),
                            mask: mask.clone(),
                        }],
                        &[st_in],
                    );
                    acting_evaluator.observe_committed_step(pid, &obs, &mask);
                    ev
                } else {
                    acting_evaluator.evaluate_batch(&[crate::search::EvalRequest {
                        obs,
                        mask: mask.clone(),
                    }])
                };
                if eval.len() != 1
                    || eval[0].policy.len() != mask.len()
                    || eval[0].policy.iter().any(|v| !v.is_finite())
                {
                    return Err("invalid policy-only evaluator output".into());
                }
                let action = legal.iter().copied().fold(legal[0], |best, a| {
                    if eval[0].policy[a as usize] > eval[0].policy[best as usize] {
                        a
                    } else {
                        best
                    }
                });
                game.decode_action(action, pid);
                decisions += 1;
                continue;
            }
            searched_by_seat[pid as usize] += 1;
            let mut sample_counts:BTreeMap<String,usize>=BTreeMap::new();
            let mut sampled_worlds=0usize;let mut fallback_worlds=0usize;let mut sampling_seconds=0.;
            let result = if let Some(prior) = &belief_prior {
                let memory = game.belief_knowledge(pid)?;
                crate::search::determinized_search_sampled(
                    &registry,&game,pid,acting_evaluator,&search_cfg,config.evaluation_batch_size,
                    &mut |seed| {
                        let started=std::time::Instant::now();
                        let (world,fallback)=crate::determinize::closed::materialize_closed_with_diagnostics(&game,pid,memory,prior,seed)?;
                        sampling_seconds+=started.elapsed().as_secs_f64();sampled_worlds+=1;fallback_worlds+=usize::from(fallback);
                        for card in &world.players[(1-pid) as usize].hand { *sample_counts.entry(card.card_id(&world.card_data).into()).or_default()+=1; }
                        Ok(world)
                    })
                    .map_err(|e|format!("game {game_idx} decision {decisions} closed-list search: {e}"))?
            } else { determinized_search_batched(
                &registry,
                &game,
                pid,
                acting_evaluator,
                &search_cfg,
                config.evaluation_batch_size,
            ) };
            if let Some(prior)=&belief_prior {
                if !sample_counts.is_empty() {
                    let total:usize=sample_counts.values().sum();
                    let probabilities:BTreeMap<_,_>=sample_counts.iter().map(|(id,n)|(id.clone(),*n as f64/total as f64)).collect();
                    let evidence=crate::determinize::beliefs::BeliefEvidence::extract(&game,pid,game.belief_knowledge(pid)?)?;
                    let posterior=prior.posterior(&evidence)?;
                    let actual:Vec<_>=game.players[(1-pid) as usize].hand.iter().map(|c|c.card_id(&game.card_data).to_string()).collect();
                    belief_records.push((serde_json::json!({"game":game_idx,"decision":decisions,"viewer":pid,
                        "search_seed":search_cfg.search.seed,"probabilities":probabilities,"compatible_candidates":posterior.candidates.len(),
                        "fallback_mass":posterior.fallback_mass,"sampled_worlds":sampled_worlds,
                        "fallback_worlds":fallback_worlds,"sampling_seconds":sampling_seconds}),
                        serde_json::json!({"game":game_idx,"decision":decisions,"viewer":pid,"actual_hand":actual})));
                }
            }
            {
                let stat = phase_stats
                    .entry(format!("{:?}", game.current_phase))
                    .or_default();
                stat.searched += 1;
                stat.seconds += search_started.elapsed().as_secs_f64();
                stat.simulations += result.simulations_run as u64;
            }

            // Pick a complete physical commitment once. Navigation is only
            // its transport route; never re-search between its pages.
            let total_visits: u32 = result.root_plans.iter().map(|(_, v, _)| v).sum();
            let route = if total_visits == 0 {
                result.root_plans[temp_rng.gen_range(0..result.root_plans.len())]
                    .0
                    .clone()
            } else if non_forced < config.temperature_decisions {
                let mut ticket = temp_rng.gen_range(0..total_visits);
                let mut chosen = &result.root_plans[0].0;
                for (plan, visits, _) in &result.root_plans {
                    if ticket < *visits {
                        chosen = plan;
                        break;
                    }
                    ticket -= visits;
                }
                chosen.clone()
            } else {
                result
                    .best_plan()
                    .expect("search must return a legal plan")
                    .to_vec()
            };
            let mut opportunity = if opportunity_log.is_some() {
                let sampling = if total_visits == 0 { "uniform_zero_visits" }
                    else if non_forced < config.temperature_decisions { "visit_sample_tau1" } else { "argmax_tau0" };
                let mut row = crate::search::opportunity::describe(&game, pid, &result, &route, sampling)?;
                row["context"] = serde_json::json!({"game":game_idx,"game_seed":game_seed,
                    "decision":decisions,"non_forced_index":non_forced,"temperature_decisions":config.temperature_decisions,
                    "model":model_desc,"decks":[deck_names[di],deck_names[dj]],"learner_seat":learner,
                    "historical_opponent":historical.map(|i|opponents.as_ref().unwrap().manifest.opponents[i].id.as_str()),
                    "policy_training_actor":learner.is_none_or(|current|current==pid),
                    "full_search":full_search,"policy_weight":if full_search {1.} else {0.},
                    "worlds":search_cfg.worlds,"search_seed":search_cfg.search.seed,
                    "simulations_requested":search_cfg.search.simulations,
                    "dirichlet_epsilon":search_cfg.search.dirichlet_epsilon,"dirichlet_alpha":search_cfg.search.dirichlet_alpha});
                Some(row)
            } else { None };
            let mut executed_route = Vec::new();
            for (index, &action) in route.iter().enumerate() {
                if decisions >= config.decision_cap {
                    break;
                }
                assert_eq!(
                    decision_player(&game),
                    pid,
                    "search route changed player before commitment"
                );
                let next_mask;
                let step_mask = if index == 0 {
                    &mask
                } else {
                    next_mask = build_action_mask(&game, pid);
                    &next_mask
                };
                assert!(
                    step_mask[action as usize] > 0.5,
                    "search route must respect the live mask"
                );
                let in_pending = game.pending_selection.is_some();
                if step_mask.iter().filter(|&&m| m > 0.5).count() > 1 {
                    // The temperature clock covers BOTH actors even when only
                    // the current actor's rows are retained for training.
                    non_forced += 1;
                    let emit_row = learner.is_none_or(|current| current == pid);
                    let is_rec = match (historical, learner) {
                        (Some(idx), Some(current)) if current != pid => {
                            opponents.as_ref().unwrap().evaluators[idx].is_recurrent()
                        }
                        _ => evaluator.is_recurrent(),
                    };
                    if emit_row || is_rec {
                        let obs = build_observation_tensor_with_mask(
                            &game,
                            pid,
                            &registry,
                            active_profile,
                            step_mask,
                        );
                        if is_rec {
                            match (historical, learner) {
                                (Some(idx), Some(current)) if current != pid => {
                                    opponents.as_mut().unwrap().evaluators[idx]
                                        .observe_committed_step(pid, &obs, step_mask);
                                }
                                _ => evaluator.observe_committed_step(pid, &obs, step_mask),
                            }
                        }
                        if emit_row {
                            if buffer.obs_dim == 0 {
                                buffer.obs_dim = obs.len();
                            }
                            if !in_pending && !open_chain.is_empty() {
                                anchor_chain_to(
                                    buffer.records.len(),
                                    &mut open_chain,
                                    &mut buffer.records,
                                );
                                chain_mover = None;
                            }
                            // Shards also encode the complete engine legality mask.
                            // Rejected/backward page moves remain legal with ZERO
                            // target mass, so fitting can learn not to browse in circles.
                            let (actions, visits): (Vec<u16>, Vec<u32>) = result
                                .training_visits(&route[..index], step_mask)
                                .into_iter()
                                .unzip();
                            let rec_idx = buffer.records.len();
                            let root_q = if result.root_value.is_finite() {
                                result.root_value
                            } else {
                                0.0
                            };
                            buffer.records.push(PendingRecord {
                                obs,
                                actions,
                                policy: visits.into_iter().map(|v| v as f32).collect(),
                                mover: pid,
                                game_id: game_idx,
                                policy_weight: if full_search { 1.0 } else { 0.0 },
                                forced_selection: 0,
                                chain_anchor_idx: -1,
                                root_q,
                                turn: game.turn_count,
                                sec_margin: 0.0,
                                turns_remaining: 0.0,
                                opp_archetype_id: -1,
                                z: 0.0,
                                terminated: false,
                            });
                            rows_by_seat[pid as usize] += 1;
                            if in_pending {
                                chain_mover = Some(pid);
                                open_chain.push(rec_idx);
                            }
                        }
                    }
                } else {
                    stats.forced_decisions_total += 1;
                    if config.include_forced_selection_value
                        && !config.policy_only
                        && in_pending
                        && learner.is_none_or(|current| current == pid)
                    {
                        let obs = build_observation_tensor_with_mask(
                            &game, pid, &registry, profile, step_mask,
                        );
                        if buffer.obs_dim == 0 {
                            buffer.obs_dim = obs.len();
                        }
                        let rec_idx = buffer.records.len();
                        buffer.records.push(PendingRecord {
                            obs,
                            actions: vec![action],
                            policy: vec![1.0],
                            mover: pid,
                            game_id: game_idx,
                            policy_weight: 0.0,
                            forced_selection: 1,
                            chain_anchor_idx: -1,
                            root_q: 0.0,
                            turn: game.turn_count,
                            sec_margin: 0.0,
                            turns_remaining: 0.0,
                            opp_archetype_id: -1,
                            z: 0.0,
                            terminated: false,
                        });
                        rows_by_seat[pid as usize] += 1;
                        chain_mover = Some(pid);
                        open_chain.push(rec_idx);
                    }
                }
                if trace_decisions {
                    eprintln!("game {game_idx} decision {decisions}: search action {action}");
                }
                let rng_snap =
                    (!open_chain.is_empty()).then(|| PreStepRngSnapshot::capture(&game, pid));
                game.decode_action(action, pid);
                if let Some(snap) = rng_snap {
                    if snap.did_occur(&game, pid) {
                        close_chain_at_last_member(&mut open_chain, &mut buffer.records);
                        chain_mover = None;
                    }
                }
                executed_route.push(action);
                decisions += 1;
            }
            if let Some(row) = &mut opportunity {
                crate::search::opportunity::record_execution(row, &executed_route)?;
                writeln!(opportunity_log.as_mut().unwrap(), "{}", row).map_err(|e|e.to_string())?;
            }
        }
        if !open_chain.is_empty() {
            close_chain_at_last_member(&mut open_chain, &mut buffer.records);
        }

        // z backfill for this game's records.
        let truncated = !game.game_over
            || matches!(
                game.terminal_outcome_reason,
                Some(
                    crate::game::TerminalOutcomeReason::StepLimit
                        | crate::game::TerminalOutcomeReason::Crash
                )
            );
        // Truth is exported only after the game ends, to an isolated scorer
        // sidecar that no policy, sampler or trainer reads.
        for (mut prediction,mut truth) in belief_records {
            prediction["completed"]=(!truncated).into();truth["completed"]=(!truncated).into();
            writeln!(belief_predictions.as_mut().unwrap(),"{}",prediction).map_err(|e|e.to_string())?;
            writeln!(belief_truth.as_mut().unwrap(),"{}",truth).map_err(|e|e.to_string())?;
        }
        let final_turn = game.turn_count;
        let sec_p0 = game.player(0).security.len() as i32;
        let sec_p1 = game.player(1).security.len() as i32;
        let arch_p0 = deck_archetype_ids.get(di).copied().unwrap_or(-1);
        let arch_p1 = deck_archetype_ids.get(dj).copied().unwrap_or(-1);
        for r in &mut buffer.records[game_first_record..] {
            r.terminated = !truncated;
            r.opp_archetype_id = if r.mover == 0 { arch_p1 } else { arch_p0 };
            r.turns_remaining =
                (final_turn.saturating_sub(r.turn) as f32 / 20.0).clamp(0.0, 1.0);
            if !truncated {
                let diff = if r.mover == 0 {
                    sec_p0 - sec_p1
                } else {
                    sec_p1 - sec_p0
                };
                r.sec_margin = (diff as f32 / 5.0).clamp(-1.0, 1.0);
            }
        }
        if truncated {
            stats.truncated_games += 1; // z stays 0.0 (D10)
        } else if let Some(w) = game.winner {
            stats.wins[w as usize % 2] += 1;
            for r in &mut buffer.records[game_first_record..] {
                r.z = if r.mover == w { 1.0 } else { -1.0 };
            }
        }
        stats.games += 1;
        stats.decisions_total += decisions as u64;
        if let Some(pool) = &opponents {
            opponent_games.push(serde_json::json!({
                "game_id": game_idx, "game_seed": game_seed,
                "opponent_id": historical.map(|i| pool.manifest.opponents[i].id.as_str()).unwrap_or("current"),
                "learner_seat": learner, "first_player": first_player,
                "winner": game.winner, "truncated": truncated,
                "searched_decisions_by_seat": searched_by_seat, "training_rows_by_seat": rows_by_seat,
            }));
        }
        let progress = serde_json::json!({"games": stats.games, "requested_games": config.games,
            "truncated_games": stats.truncated_games, "wins": stats.wins,
            "elapsed_seconds": started.elapsed().as_secs_f64(), "decisions": stats.decisions_total});
        std::fs::write(
            out_dir.join("progress.json"),
            serde_json::to_vec_pretty(&progress).unwrap(),
        )
        .map_err(|e| format!("writing progress: {e}"))?;
        eprintln!("game {game_idx} complete: {} decisions, winner {:?}, truncated {truncated}, elapsed {:.1}s", decisions, game.winner, started.elapsed().as_secs_f64());

        if buffer.records.len() >= config.shard_rows {
            stats.rows += buffer.records.len();
            buffer.flush(out_dir)?;
        }
    }

    stats.rows += buffer.records.len();
    buffer.flush(out_dir)?;
    stats.shards = buffer.written.len();

    let mut manifest = serde_json::json!({
        "elapsed_seconds": started.elapsed().as_secs_f64(),
        "evaluation_only": config.policy_only,
        "information": {
            "regime": if belief_prior.is_some() { "closed_decklist" } else { "open_decklist" },
            "knowledge_schema": crate::determinize::beliefs::BELIEF_SCHEMA_VERSION,
            "prior_hash": belief_prior.as_ref().map(|p|p.snapshot_hash()),
            "legality_hash": config.belief_prior.as_ref().map(|p|p.legality_hash.as_str()),
            "prior_provenance": config.belief_prior.as_ref().map(|p|p.provenance.as_str())
        },
        "schema": "selfplay-shards-v1",
        "model": model_desc,
        "obs_dim": buffer.obs_dim,
        "action_dim": buffer.action_dim,
        "observation_profile": profile.as_str(),
        "model_contract": crate::inference::contract::ModelContract::for_profile(&crate::observation::observation_layout(profile)),
        "value_target": "terminal_outcome",
        "search": {
            "mode": format!("{:?}", config.search.mode),
            "worlds": config.search.worlds,
            "simulations": config.search.search.simulations,
            "c_puct": config.search.search.c_puct,
            "dirichlet_alpha": config.search.search.dirichlet_alpha,
            "dirichlet_epsilon": config.search.search.dirichlet_epsilon,
            "max_decisions": config.search.search.max_decisions,
            "macro_substeps": config.search.search.macro_substeps,
            "macro_substep_min_prior": config.search.search.macro_substep_min_prior,
            "evaluation_batch_size_requested": config.evaluation_batch_size,
            "evaluation_batch_size": if config.search.mode == DeterminizationMode::IsMcts { 1 }
                else { config.evaluation_batch_size.min(config.search.worlds.max(1).min(config.search.search.simulations.max(1)) as usize) },
            "reduced_simulations": config.reduced_simulations,
            "full_search_fraction": config.full_search_fraction,
            "cheap_simulations": config.cheap_simulations,
            "include_forced_selection_value": config.include_forced_selection_value,
            "full_search_strategic_phases": config.full_search_strategic_phases,
        },
        "temperature_decisions": config.temperature_decisions,
        "search_opportunity_telemetry": if opportunity_log.is_some() {serde_json::json!({"schema":"search-opportunities-v1","path":"search_opportunities.jsonl","scope":"nonforced searched roots; direct routes only; effect-sequence opportunities unmeasured"})} else {serde_json::Value::Null},
        "decision_cap": config.decision_cap,
        "profiling": crate::search::profiling::snapshot(),
        "phase_stats": phase_stats
            .iter()
            .map(|(phase, stat)| {
                (
                    phase.clone(),
                    serde_json::json!({
                        "searched": stat.searched,
                        "seconds": stat.seconds,
                        "simulations": stat.simulations,
                    }),
                )
            })
            .collect::<serde_json::Map<String, serde_json::Value>>(),
        "game_start": config.game_start,
        "seed": config.seed,
        "games": stats.games,
        "rows": stats.rows,
        "truncated_games": stats.truncated_games,
        "wins": { "player0": stats.wins[0], "player1": stats.wins[1] },
        "decisions_total": stats.decisions_total,
        "forced_decisions_total": stats.forced_decisions_total,
        "full_search_decisions": stats.full_search_decisions,
        "cheap_search_decisions": stats.cheap_search_decisions,
        "reduced_budget_decisions": stats.reduced_budget_decisions,
        "deck_names": deck_names,
        "game_decks": game_decks.iter().map(|(a, b)| vec![*a, *b]).collect::<Vec<_>>(),
        "shards": buffer
            .written
            .iter()
            .map(|(d, r)| serde_json::json!({ "dir": d, "rows": r }))
            .collect::<Vec<_>>(),
        "z_semantics": "±1 terminal outcome from mover perspective; 0 = draw or truncation; terminated.npy distinguishes them, exclude truncated rows from value training",
        "policy_semantics": "raw root visit counts over the page's legal actions, conditional on the chosen plan prefix (sparse via offsets); normalize before use",
        "policy_weight_semantics": "1.0 = full search, the row trains the policy head; 0.0 = cheap value-only search, exclude the row from the policy loss (its visits still define the legality mask)",
    });
    if let Some(pool) = &opponents {
        manifest["opponent_pool"] = serde_json::to_value(&pool.manifest).unwrap();
        manifest["opponent_games"] = serde_json::to_value(opponent_games).unwrap();
        manifest["training_actor_semantics"] =
            "both current actors in self-play; current actor only against history".into();
    }
    let manifest_path = out_dir.join("manifest.json");
    std::fs::write(
        &manifest_path,
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .map_err(|e| format!("writing {}: {e}", manifest_path.display()))?;

    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::UniformEvaluator;

    fn load_cards() -> HashMap<String, CardData> {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/cards.json");
        CardData::load_from_file(&p).expect("load cards.json")
    }

    fn groundramon_selection_deck() -> Vec<String> {
        let mut d = vec!["EX13-005".to_string(); 4];
        d.extend(vec!["ST1-02".to_string(); 26]);
        d.extend(vec!["EX13-041".to_string(); 24]);
        d
    }

    #[test]
    fn forced_selection_and_chain_anchor_sidecars_preserve_non_forced_trajectory() {
        std::thread::Builder::new()
            .stack_size(128 * 1024 * 1024)
            .spawn(|| {
                let card_data = load_cards();
                let deck = groundramon_selection_deck();
                let decks = vec![deck.clone(), deck];
                let names = vec!["groundramon-a".to_string(), "groundramon-b".to_string()];

                let root = std::env::temp_dir().join(format!(
                    "digimon_selfplay_forced_chain_{}",
                    std::process::id()
                ));
                let _ = std::fs::remove_dir_all(&root);
                let dir_off = root.join("off");
                let dir_on = root.join("on");

                let mut cfg_off = SelfPlayConfig {
                    games: 3,
                    seed: 19,
                    temperature_decisions: 8,
                    decision_cap: 80,
                    shard_rows: 100_000,
                    evaluation_batch_size: 2,
                    include_forced_selection_value: false,
                    ..Default::default()
                };
                cfg_off.search.worlds = 2;
                cfg_off.search.search.simulations = 4;

                let mut cfg_on = cfg_off.clone();
                cfg_on.include_forced_selection_value = true;

                let stats_off = run_self_play(
                    &card_data,
                    &decks,
                    &names,
                    &mut UniformEvaluator,
                    &cfg_off,
                    &dir_off,
                    "uniform",
                )
                .expect("selfplay off");
                let stats_on = run_self_play(
                    &card_data,
                    &decks,
                    &names,
                    &mut UniformEvaluator,
                    &cfg_on,
                    &dir_on,
                    "uniform",
                )
                .expect("selfplay on");

                assert_eq!(stats_off.decisions_total, stats_on.decisions_total);
                assert_eq!(stats_off.forced_decisions_total, stats_on.forced_decisions_total);
                assert_eq!(stats_off.wins, stats_on.wins);

                let s_off = dir_off.join("shard-000");
                let s_on = dir_on.join("shard-000");

                let fs_off = npy::read(&s_off.join("forced_selection.npy"))
                    .unwrap()
                    .as_u8()
                    .unwrap();
                let ca_off = npy::read(&s_off.join("chain_anchor_idx.npy"))
                    .unwrap()
                    .as_i64()
                    .unwrap();
                assert_eq!(fs_off.len(), stats_off.rows);
                assert_eq!(ca_off.len(), stats_off.rows);
                assert!(fs_off.iter().all(|&b| b == 0));

                let fs_on = npy::read(&s_on.join("forced_selection.npy"))
                    .unwrap()
                    .as_u8()
                    .unwrap();
                let ca_on = npy::read(&s_on.join("chain_anchor_idx.npy"))
                    .unwrap()
                    .as_i64()
                    .unwrap();
                let pw_on = npy::read(&s_on.join("policy_weight.npy"))
                    .unwrap()
                    .as_f32()
                    .unwrap();
                let offsets_on = npy::read(&s_on.join("policy_offsets.npy"))
                    .unwrap()
                    .as_i64()
                    .unwrap();
                let movers_on = npy::read(&s_on.join("mover.npy"))
                    .unwrap()
                    .as_u8()
                    .unwrap();
                let gids_on = npy::read(&s_on.join("game_id.npy"))
                    .unwrap()
                    .as_i32()
                    .unwrap();
                let z_on = npy::read(&s_on.join("z.npy")).unwrap().as_f32().unwrap();
                let z_off = npy::read(&s_off.join("z.npy")).unwrap().as_f32().unwrap();
                let movers_off = npy::read(&s_off.join("mover.npy"))
                    .unwrap()
                    .as_u8()
                    .unwrap();

                assert_eq!(fs_on.len(), stats_on.rows);
                assert_eq!(ca_on.len(), stats_on.rows);
                let forced_emitted = fs_on.iter().filter(|&&b| b == 1).count();
                assert!(
                    forced_emitted > 0,
                    "Groundramon single-target PendingSelection should emit forced_selection=1 rows"
                );
                assert_eq!(stats_on.rows - forced_emitted, stats_off.rows);

                // Non-forced rows in `on` must align 1:1 with `off`.
                let kept_movers: Vec<u8> = movers_on
                    .iter()
                    .zip(&fs_on)
                    .filter_map(|(&m, &f)| (f == 0).then_some(m))
                    .collect();
                let kept_z: Vec<f32> = z_on
                    .iter()
                    .zip(&fs_on)
                    .filter_map(|(&zv, &f)| (f == 0).then_some(zv))
                    .collect();
                assert_eq!(kept_movers, movers_off);
                assert_eq!(kept_z, z_off);

                let mut anchored_count = 0usize;
                for i in 0..stats_on.rows {
                    if fs_on[i] == 1 {
                        assert_eq!(pw_on[i], 0.0, "forced selection row must have policy_weight 0");
                        assert_eq!(
                            offsets_on[i + 1] - offsets_on[i],
                            1,
                            "forced selection row must carry exactly 1 legal action"
                        );
                    }
                    let anchor = ca_on[i];
                    assert!(anchor == -1 || (anchor > i as i64 && (anchor as usize) < stats_on.rows));
                    if anchor >= 0 {
                        anchored_count += 1;
                        let j = anchor as usize;
                        assert_eq!(gids_on[i], gids_on[j], "anchor must stay within same game");
                        assert_eq!(movers_on[i], movers_on[j], "anchor must stay within same mover");
                        assert_eq!(ca_on[j], -1, "anchor row itself must carry -1");
                    }
                }
                assert!(
                    anchored_count > 0,
                    "expected non-RNG Groundramon PendingSelection chains to record positive chain_anchor_idx"
                );

                let _ = std::fs::remove_dir_all(&root);
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn full_search_strategic_phases_gives_mulligan_and_breeding_full_budget() {
        std::thread::Builder::new()
            .stack_size(128 * 1024 * 1024)
            .spawn(|| {
                let card_data = load_cards();
                let deck = groundramon_selection_deck();
                let decks = vec![deck.clone(), deck];
                let names = vec!["groundramon-a".to_string(), "groundramon-b".to_string()];

                let root = std::env::temp_dir().join(format!(
                    "digimon_selfplay_strategic_phases_{}",
                    std::process::id()
                ));
                let _ = std::fs::remove_dir_all(&root);

                let mut cfg_off = SelfPlayConfig {
                    games: 1,
                    seed: 29,
                    temperature_decisions: 4,
                    decision_cap: 30,
                    shard_rows: 100_000,
                    evaluation_batch_size: 2,
                    reduced_simulations: Some(2),
                    full_search_fraction: 0.0,
                    cheap_simulations: 2,
                    full_search_strategic_phases: false,
                    ..Default::default()
                };
                cfg_off.search.worlds = 2;
                cfg_off.search.search.simulations = 8;

                let mut cfg_on = cfg_off.clone();
                cfg_on.full_search_strategic_phases = true;

                let stats_off = run_self_play(
                    &card_data,
                    &decks,
                    &names,
                    &mut UniformEvaluator,
                    &cfg_off,
                    &root.join("off"),
                    "uniform",
                )
                .expect("strategic off");
                let stats_on = run_self_play(
                    &card_data,
                    &decks,
                    &names,
                    &mut UniformEvaluator,
                    &cfg_on,
                    &root.join("on"),
                    "uniform",
                )
                .expect("strategic on");

                assert_eq!(stats_off.full_search_decisions, 0);
                assert!(
                    stats_on.full_search_decisions >= 2,
                    "expected at least 2 Mulligan decisions to receive full search, got {}",
                    stats_on.full_search_decisions
                );
                assert!(
                    stats_on.reduced_budget_decisions < stats_off.reduced_budget_decisions,
                    "strategic phases must bypass reduced_simulations (on={} vs off={})",
                    stats_on.reduced_budget_decisions,
                    stats_off.reduced_budget_decisions
                );

                let pw_on = npy::read(&root.join("on").join("shard-000").join("policy_weight.npy"))
                    .unwrap()
                    .as_f32()
                    .unwrap();
                let full_rows = pw_on.iter().filter(|&&w| w > 0.5).count() as u64;
                assert_eq!(full_rows, stats_on.full_search_decisions);

                let _ = std::fs::remove_dir_all(&root);
            })
            .unwrap()
            .join()
            .unwrap();
    }
}

