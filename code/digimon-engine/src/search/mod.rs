//! Determinized neural MCTS (add-determinized-search Phase 2).
//!
//! PUCT tree search over cloneable `Game` states: node = a decision point
//! (`decision player` + action mask), edge = a masked `action_id`,
//! expansion = clone + `decode_action`, leaf evaluation = a policy+value
//! function over the observation tensor. See the change's `design.md` D3
//! and `specs/neural-mcts-search/spec.md`. The fork substrate is verified
//! by `tests/clone_fuzz/` (per-decision clone faithfulness on real decks).
//!
//! Layout:
//!   - [`evaluator`] — the [`PolicyValueFn`] abstraction (+ the stub
//!     [`UniformEvaluator`]); shared by serial and independent-tree batching.
//!   - [`mcts`] — the PUCT search core ([`Mcts`], [`SearchConfig`],
//!     [`SearchResult`]) with identity-keyed value backup and forced-node
//!     auto-advance (search-granularity decision documented there).
//!   - `mcts::batched` — cooperative independent-tree evaluation scheduling,
//!     preserving per-tree selection/evaluation/backup order.
//!   - `onnx_adapter` — `PolicyValueFn` for the task-0.3
//!     `inference::BatchedPolicyValueEvaluator` (kept separate so the core
//!     never touches `ort`).
//!   - `determinized` — PIMC / IS-MCTS aggregation over Phase 1's
//!     materialized worlds + the no-X-ray canonicalization (tasks 2.3/2.5).
//!   - `dirichlet` — seeded Dirichlet root noise (Marsaglia–Tsang gamma;
//!     no `rand_distr` dependency).
//!
//! Integration tests: `tests/search/` (perfect-information forced-win,
//! same-player sign handling, determinism, mid-game robustness).

mod determinized;
mod decision;
mod dirichlet;
mod evaluator;
mod mcts;
mod memoized;
#[cfg(feature = "native-inference")]
mod onnx_adapter;
pub mod opportunity;

pub use determinized::{
    determinized_search, determinized_search_batched, determinized_search_batched_observed,
    determinized_search_sampled, DeterminizationMode, DeterminizedConfig,
};
pub use evaluator::{EvalRequest, Evaluation, PolicyValueFn, RecurrentState, UniformEvaluator};
pub use mcts::{decision_player, Mcts, SearchConfig, SearchResult};
pub use memoized::MemoizedEvaluator;
#[cfg(feature = "native-inference")]
pub use onnx_adapter::load_search_evaluator_for_profile;

/// Opt-in native search timing diagnostics.
pub mod profiling;

#[cfg(test)]
mod abort_boundary_tests;
