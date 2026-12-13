//! PUCT-MCTS over cloneable `Game` states (task 2.1).
//!
//! Tree shape (design D3): a node is a DECISION POINT — the player the
//! state is waiting on (mulligan decider, `pending_selection.selecting_player`,
//! or the turn player) plus that player's action mask — and an edge is a
//! masked action, or a complete presentation route ending in a physical card
//! commitment. Mid-effect selections are ordinary nodes; there is no
//! turn-level abstraction and no board-symmetry augmentation.
//!
//! **Search granularity (design Open Question, resolved here): forced nodes
//! are auto-advanced.** When applying an edge's action lands in a state with
//! exactly ONE legal action (a PASS-only interrupt window, a forced breeding
//! pass, a single-candidate selection, ...), the expansion applies that
//! action immediately and keeps going instead of materializing a node for
//! it. Forced decision points therefore never consume a simulation and never
//! appear as tree nodes; the tree only branches where a real choice exists.
//! The chain is bounded by `SearchConfig::max_decisions` as a defensive cap
//! (a mis-masked no-op action could otherwise loop forever).
//!
//! **Value sign convention (the subtle part):** every value is stored from
//! the perspective of a specific PLAYER, never "the side to move at some
//! depth". A leaf evaluation (or terminal outcome) is produced for the leaf
//! node's mover; during backup each edge accumulates that value converted to
//! the edge's PARENT-node mover via [`signed_value`] — negated only when the
//! two movers are different players (two-player zero-sum). Consecutive
//! decisions by the SAME player — ubiquitous here via pending selections and
//! phase chains (breeding → main) — therefore back up WITHOUT a sign flip.
//! A depth-alternating negation would be wrong; see
//! `tests/search/perfect_information.rs`.
//!
//! `search` is the batch-one serial reference. `search_batch` cooperatively
//! batches the next leaf of independent trees without virtual loss or
//! speculative same-tree selection; each tree retains its serial order.

use crate::search::profiling::{measure, span};
use rand::rngs::StdRng;
use rand::SeedableRng;

use crate::action::build_action_mask;
use crate::card_registry::CardRegistry;
use crate::enums::PlayerId;
use crate::game::Game;
use crate::observation::{
    build_observation_tensor_with_mask, default_observation_profile, ObservationProfileId,
};

use super::decision::{apply_plan, evaluate_requests_recurrent, Surface};
use super::dirichlet::sample_dirichlet;
use super::evaluator::{EvalRequest, Evaluation, PolicyValueFn, RecurrentState};

#[path = "batched.rs"]
mod batched;

/// Tunables for one search. `Default` is a sensible AlphaZero-style setting
/// for interactive budgets.
#[derive(Debug, Clone)]
pub struct SearchConfig {
    /// Number of simulations (tree traversals). Each simulation expands at
    /// most one new node; forced (single-action) chains are free.
    pub simulations: u32,
    /// PUCT exploration constant.
    pub c_puct: f32,
    /// Dirichlet concentration for root exploration noise.
    pub dirichlet_alpha: f32,
    /// Mixing weight of the root noise: `(1-eps)*prior + eps*noise`.
    /// Set to 0.0 to disable noise entirely (pure network priors).
    pub dirichlet_epsilon: f32,
    /// Seed for ALL search randomness (root noise). Same seed + same root
    /// state + same evaluator => bit-identical `SearchResult`.
    pub seed: u64,
    /// Observation profile for the tensors fed to the evaluator. MUST match
    /// the profile the evaluator's network was trained/exported with — an
    /// exported model's `.meta.json` records it as `observation_profile`
    /// (parse with `observation::parse_observation_profile`). Defaults to
    /// the engine default (`standard_lite_deck_v2`).
    pub observation_profile: ObservationProfileId,
    /// Safety cap on decision depth: bounds both the forced-chain
    /// auto-advance loop and the selection path length. Rollouts truncated
    /// by the cap are scored by the evaluator (not as terminals).
    pub max_decisions: u32,
    /// Q assigned to an unvisited edge during PUCT selection (first-play
    /// urgency) when `fpu_reduction` is `None`. When `fpu_reduction` is
    /// `Some(r)`, FPU is computed dynamically relative to the parent node's
    /// network value estimate: `clamp(parent_value - r * sqrt(visited_prior), -1, 1)`.
    pub unvisited_q: f32,
    /// Parent-relative FPU reduction at interior nodes (KataGo/LC0 standard).
    /// `Some(0.20)` prevents a high parent value (+0.75) from imposing an
    /// accidental -0.75 wall against unvisited children (as fixed `0.0` does).
    /// Set to `None` to fall back to fixed `unvisited_q`.
    pub fpu_reduction: Option<f32>,
    /// Gentler parent-relative FPU reduction at the root node (`0.05` default)
    /// so alternative root lines are not starved when ahead.
    pub root_fpu_reduction: f32,
    /// Softening temperature applied to root priors (`p^(1/T)` renormalized)
    /// before Dirichlet noise. `1.0` disables scaling; `1.25` (default)
    /// mitigates collapsed 99.9999% network priors without touching `raw_prior`.
    pub root_policy_temp: f32,
    /// Deterministic uniform prior floor mixed at root (`(1 - m)*p + m/n`)
    /// before Dirichlet noise so collapsed priors (`~1e-8`) can still be
    /// reached by PUCT even when `dirichlet_epsilon == 0.0`.
    pub root_min_prior_mix: f32,
    /// Guarantee at least 1 forced playout per legal root action when
    /// `1 < |legal| <= root_forced_playouts_max_branch` and
    /// `simulations >= 2 * |legal|` (e.g. binary Accept/Decline or Breeding
    /// Move/Pass). Set to `0` to disable.
    pub root_forced_playouts_max_branch: usize,
    /// Opt-in interior effect-resolution lookahead: on interior expansions
    /// (`depth >= 1`), advance non-combat `pending_selection` states by
    /// greedily applying the highest-prior plan up to `macro_substeps` times
    /// before materializing the child node and scoring its leaf value.
    /// `0` (default) retains single-decision expansion byte-for-byte.
    pub macro_substeps: u32,
    /// Confidence gate for macro-substep bundling: only bundle an interior
    /// `pending_selection` when the top prior probability is `>= macro_substep_min_prior`.
    /// `0.0` (default) bundles unconditionally when `macro_substeps > 0`;
    /// setting e.g. `0.85` preserves UCT branching on uncertain multi-target
    /// choices (such as `<Training>` reveals) while still bundling near-forced steps.
    pub macro_substep_min_prior: f32,
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            simulations: 400,
            c_puct: 1.5,
            dirichlet_alpha: 0.3,
            dirichlet_epsilon: 0.25,
            seed: 0,
            observation_profile: default_observation_profile(),
            max_decisions: 512,
            unvisited_q: 0.0,
            fpu_reduction: Some(0.20),
            root_fpu_reduction: 0.05,
            root_policy_temp: 1.25,
            root_min_prior_mix: 0.02,
            root_forced_playouts_max_branch: 8,
            macro_substeps: 0,
            macro_substep_min_prior: 0.0,
        }
    }
}

/// Outcome of one search from a root state.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchResult {
    /// Complete-plan priors before and after root noise. PIMC averages over worlds.
    pub root_priors: Vec<(Vec<u16>, f32, f32)>,
    /// Complete routes to a game decision. Choose one route before navigating;
    /// root_visits projects these onto the first legal transport action.
    pub root_plans: Vec<(Vec<u16>, u32, f32)>,
    /// Visits projected onto the current page's legal actions, in mask order.
    /// Training targets may normalize these; actors must select a complete
    /// root_plan first, not repeatedly argmax this projection on each page.
    pub root_visits: Vec<(u16, u32)>,
    /// Per root edge: `(action_id, mean action-value Q)` from the ROOT
    /// mover's perspective (0.0 for unvisited edges). Diagnostic + review
    /// grading companion to `root_visits`.
    pub root_q: Vec<(u16, f32)>,
    /// Visit-weighted mean value of the root from the root mover's
    /// perspective (terminal outcome if the root is already terminal).
    pub root_value: f32,
    /// Simulations actually run (0 if the root was terminal / choiceless).
    pub simulations_run: u32,
}

impl SearchResult {
    pub(crate) fn with_priors(mut self, priors: Vec<(Vec<u16>, f32, f32)>) -> Self {
        self.root_priors = priors;
        self
    }
    pub(crate) fn from_plans(
        root_plans: Vec<(Vec<u16>, u32, f32)>,
        root_value: f32,
        simulations_run: u32,
    ) -> Self {
        let mut projected = std::collections::BTreeMap::<u16, (u32, f64)>::new();
        for (route, visits, q) in &root_plans {
            let entry = projected.entry(route[0]).or_default();
            entry.0 += visits;
            entry.1 += *visits as f64 * *q as f64;
        }
        Self {
            root_priors: Vec::new(),
            root_visits: projected.iter().map(|(&a, &(v, _))| (a, v)).collect(),
            root_q: projected
                .iter()
                .map(|(&a, &(v, w))| (a, if v > 0 { (w / v as f64) as f32 } else { 0. }))
                .collect(),
            root_plans,
            root_value,
            simulations_run,
        }
    }

    /// Conditional visit targets after a chosen presentation-route prefix.
    /// The full action space remains the engine's original paged contract.
    pub fn visits_after(&self, prefix: &[u16]) -> Vec<(u16, u32)> {
        let mut counts = std::collections::BTreeMap::<u16, u32>::new();
        for (route, visits, _) in &self.root_plans {
            if route.starts_with(prefix) && route.len() > prefix.len() {
                *counts.entry(route[prefix.len()]).or_default() += visits;
            }
        }
        counts.into_iter().collect()
    }

    /// Select the best root plan using Lower Confidence Bound (LCB) over
    /// `(visits, Q)`: `lcb = q - 1.5 / sqrt(visits)`.
    ///
    /// - When all `Q` values are equal (e.g., uniform evaluator), LCB is
    ///   strictly monotonic in `visits` and matches `argmax(visits)`.
    /// - When a late-discovered move proves a decisive win (`Q = +1.0` over
    ///   enough visits) against a losing high-visit move (`Q = -0.1`), LCB
    ///   selects the winning move instead of throwing it away to visit inertia.
    /// - Single-visit flukes are penalized by `-1.5`, preventing noisy upsets.
    pub fn best_plan(&self) -> Option<&[u16]> {
        if self.root_plans.is_empty() {
            return None;
        }
        let max_visits = self.root_plans.iter().map(|(_, v, _)| *v).max().unwrap_or(0);
        if max_visits < 2 {
            return self.best_plan_by_visits();
        }
        const LCB_Z: f32 = 1.5;
        self.root_plans
            .iter()
            .enumerate()
            .filter(|(_, (_, v, _))| *v > 0)
            .max_by(|(i_a, (_, v_a, q_a)), (i_b, (_, v_b, q_b))| {
                let lcb_a = *q_a - LCB_Z / (*v_a as f32).sqrt();
                let lcb_b = *q_b - LCB_Z / (*v_b as f32).sqrt();
                lcb_a
                    .total_cmp(&lcb_b)
                    .then_with(|| v_a.cmp(v_b))
                    .then_with(|| i_b.cmp(i_a))
            })
            .map(|(_, (route, _, _))| route.as_slice())
    }

    /// Pure visit-count argmax (tie-broken by earliest plan index).
    pub fn best_plan_by_visits(&self) -> Option<&[u16]> {
        self.root_plans
            .iter()
            .enumerate()
            .max_by_key(|(i, (_, v, _))| (*v, std::cmp::Reverse(*i)))
            .map(|(_, (route, _, _))| route.as_slice())
    }

    /// Shard action IDs encode legality as well as target mass. In particular,
    /// retain a legal backward page move with zero visits after choosing a route.
    pub fn training_visits(&self, prefix: &[u16], mask: &[f32]) -> Vec<(u16, u32)> {
        let conditional: std::collections::BTreeMap<_, _> =
            self.visits_after(prefix).into_iter().collect();
        assert!(
            conditional.keys().all(|&a| mask[a as usize] > 0.5),
            "stale route target"
        );
        mask.iter()
            .enumerate()
            .filter(|(_, m)| **m > 0.5)
            .map(|(a, _)| (a as u16, conditional.get(&(a as u16)).copied().unwrap_or(0)))
            .collect()
    }
}

/// The player whose decision a state is waiting on: the mulligan decider,
/// else the pending selection's `selecting_player`, else the turn player.
/// (Same resolution rule as the clone-fuzz spike and the RL runners.)
pub fn decision_player(game: &Game) -> PlayerId {
    if let Some(p) = game.mulligan_current_player() {
        return p;
    }
    if let Some(sel) = game.pending_selection.as_ref() {
        return sel.selecting_player;
    }
    game.turn_player()
}

/// Convert a value expressed for `value_player` into `perspective`'s
/// perspective under the two-player zero-sum assumption.
///
/// THE sign rule: flip on PLAYER IDENTITY, never on tree depth. Consecutive
/// decisions by the same player (pending selections, breeding → main) keep
/// the sign; only an actual change of mover negates.
#[inline]
pub(super) fn signed_value(value: f32, value_player: PlayerId, perspective: PlayerId) -> f32 {
    if value_player == perspective {
        value
    } else {
        -value
    }
}

/// Terminal outcome of a finished game from `perspective`'s side.
pub(super) fn terminal_value(game: &Game, perspective: PlayerId) -> f32 {
    match game.winner {
        Some(w) if w == perspective => 1.0,
        Some(_) => -1.0,
        None => 0.0, // draw / no winner recorded
    }
}

struct Edge {
    plan: Vec<u16>,
    prior: f32,
    raw_prior: f32,
    child: Option<usize>,
    visits: u32,
    /// Total backed-up value from the perspective of THIS node's mover
    /// (i.e. the player choosing among these edges).
    w: f32,
}

struct Node {
    game: Game,
    /// Decision player at this state (perspective for `Edge::w` and for the
    /// node's leaf evaluation).
    mover: PlayerId,
    /// `Some(v)` when the state is terminal; `v` is for `mover`.
    terminal_value: Option<f32>,
    /// Network (or terminal) value estimate for `mover` when this node was
    /// materialized — used as the anchor for parent-relative FPU.
    eval_value: f32,
    edges: Vec<Edge>,
    /// Per-player recurrent hidden states after evaluating this node.
    recurrent_states: [Option<RecurrentState>; 2],
}

enum PreparedNode {
    Ready(Node, f32),
    Evaluate {
        game: Game,
        mover: PlayerId,
        surface: Surface,
        incoming_states: [Option<RecurrentState>; 2],
    },
}

/// PUCT-MCTS searcher. Holds the card registry needed to build observation
/// tensors for the evaluator; one instance is reusable across searches.
pub struct Mcts<'a> {
    registry: &'a CardRegistry,
}

impl<'a> Mcts<'a> {
    pub fn new(registry: &'a CardRegistry) -> Self {
        Self { registry }
    }

    /// Run a full search from `root`. The root state itself is NEVER
    /// auto-advanced (the caller wants a policy over exactly this state's
    /// legal actions), even if it has a single legal action.
    pub fn search(
        &self,
        root: &Game,
        evaluator: &mut dyn PolicyValueFn,
        config: &SearchConfig,
    ) -> SearchResult {
        let _profile = span("search");
        debug_assert!(
            root.rules.player_count == 2,
            "search assumes two-player zero-sum backup"
        );
        let mut rng = StdRng::seed_from_u64(config.seed);
        let mut arena: Vec<Node> = Vec::new();
        let root_states = [
            evaluator.root_recurrent_state(0),
            evaluator.root_recurrent_state(1),
        ];

        let (root_node, _root_eval) = self.make_node(
            measure("clone", || root.clone()),
            false,
            root_states,
            evaluator,
            config,
        );
        if root_node.terminal_value.is_some() || root_node.edges.is_empty() {
            return SearchResult {
                root_priors: Vec::new(),
                root_plans: Vec::new(),
                root_visits: Vec::new(),
                root_q: Vec::new(),
                root_value: root_node.terminal_value.unwrap_or(0.0),
                simulations_run: 0,
            };
        }
        arena.push(root_node);
        apply_root_prior_shaping(&mut arena[0].edges, config, &mut rng);

        for _ in 0..config.simulations {
            // ── Selection ────────────────────────────────────────────────
            // Descend by PUCT until we hit a terminal node, an unexpanded
            // edge, or the depth cap. `path` holds (node, chosen edge).
            let mut path: Vec<(usize, usize)> = Vec::new();
            let mut cur = 0usize;
            let (leaf_value, leaf_mover) = loop {
                if let Some(tv) = arena[cur].terminal_value {
                    break (tv, arena[cur].mover);
                }
                if path.len() as u32 >= config.max_decisions {
                    // Depth cap: score this node as a leaf via the
                    // evaluator (its edges/priors already exist; we just
                    // refuse to descend further).
                    let node = &arena[cur];
                    let mask = measure("mask", || build_action_mask(&node.game, node.mover));
                    let obs = build_observation_tensor_with_mask(
                        &node.game,
                        node.mover,
                        self.registry,
                        config.observation_profile,
                        &mask,
                    );
                    let st_in = node
                        .recurrent_states
                        .get(node.mover as usize)
                        .and_then(|s| s.clone());
                    let (eval, _) =
                        evaluator.evaluate_batch_recurrent(&[EvalRequest { obs, mask }], &[st_in]);
                    break (eval[0].value, node.mover);
                }
                let edge_idx = select_edge(&arena[cur], config, cur == 0);
                path.push((cur, edge_idx));
                match arena[cur].edges[edge_idx].child {
                    Some(child) => cur = child,
                    None => {
                        // ── Expansion + evaluation ───────────────────────
                        let parent = &arena[cur];
                        let parent_states = parent.recurrent_states.clone();
                        let mut game = measure("clone", || parent.game.clone());
                        measure("step", || {
                            apply_plan(&mut game, parent.mover, &parent.edges[edge_idx].plan)
                        });
                        let (node, value) =
                            self.make_node(game, true, parent_states, evaluator, config);
                        let mover = node.mover;
                        let child_idx = arena.len();
                        arena.push(node);
                        arena[cur].edges[edge_idx].child = Some(child_idx);
                        break (value, mover);
                    }
                }
            };

            // ── Backup ───────────────────────────────────────────────────
            // Convert the leaf value (expressed for `leaf_mover`) to each
            // ancestor edge's parent-mover perspective by PLAYER IDENTITY.
            for &(node_idx, edge_idx) in &path {
                let node_mover = arena[node_idx].mover;
                let v = signed_value(leaf_value, leaf_mover, node_mover);
                let edge = &mut arena[node_idx].edges[edge_idx];
                edge.visits += 1;
                edge.w += v;
            }
        }

        // ── Result extraction ───────────────────────────────────────────
        let root = &arena[0];
        let total_visits: u32 = root.edges.iter().map(|e| e.visits).sum();
        let total_w: f32 = root.edges.iter().map(|e| e.w).sum();
        SearchResult::from_plans(
            root.edges
                .iter()
                .map(|e| {
                    (
                        e.plan.clone(),
                        e.visits,
                        if e.visits > 0 {
                            e.w / e.visits as f32
                        } else {
                            0.
                        },
                    )
                })
                .collect(),
            if total_visits > 0 {
                total_w / total_visits as f32
            } else {
                0.
            },
            config.simulations,
        )
        .with_priors(
            root.edges
                .iter()
                .map(|e| (e.plan.clone(), e.raw_prior, e.prior))
                .collect(),
        )
    }

    /// Materialize a node from a game state, optionally auto-advancing
    /// forced (single-legal-action) decision points first, and evaluate it.
    ///
    /// Returns the node plus its leaf value FOR THE NODE'S MOVER: the
    /// terminal outcome if the (possibly advanced) state is game-over —
    /// computed WITHOUT calling the evaluator — else the evaluator's value.
    fn make_node(
        &self,
        game: Game,
        auto_advance: bool,
        incoming_states: [Option<RecurrentState>; 2],
        evaluator: &mut dyn PolicyValueFn,
        config: &SearchConfig,
    ) -> (Node, f32) {
        let mut substeps_remaining = if auto_advance {
            config.macro_substeps
        } else {
            0
        };
        let mut prepared = self.prepare_node(game, auto_advance, incoming_states, config);
        loop {
            match prepared {
                PreparedNode::Ready(node, value) => return (node, value),
                mut next => {
                    let (requests, states_in) = self.node_requests(&mut next);
                    let (evaluations, states_out) =
                        evaluate_requests_recurrent(&requests, &states_in, evaluator, 1);
                    match self.step_or_finish_node(
                        next,
                        &evaluations,
                        &states_out,
                        &mut substeps_remaining,
                        config,
                    ) {
                        NodeStep::Done(node, value) => return (node, value),
                        NodeStep::Substep(advanced) => prepared = advanced,
                    }
                }
            }
        }
    }

    fn prepare_node(
        &self,
        mut game: Game,
        auto_advance: bool,
        incoming_states: [Option<RecurrentState>; 2],
        config: &SearchConfig,
    ) -> PreparedNode {
        let _profile = span("prepare_node");
        let mut mask = if auto_advance {
            advance_forced_chain(&mut game, config.max_decisions)
        } else {
            Vec::new()
        };

        let mover = decision_player(&game);
        if game.game_over {
            let tv = terminal_value(&game, mover);
            return PreparedNode::Ready(
                Node {
                    game,
                    mover,
                    terminal_value: Some(tv),
                    eval_value: tv,
                    edges: Vec::new(),
                    recurrent_states: incoming_states,
                },
                tv,
            );
        }

        if mask.is_empty() {
            mask = measure("mask", || build_action_mask(&game, mover));
        }
        if !mask.iter().any(|&m| m > 0.5) {
            // Defensive: a non-terminal state with an empty mask is
            // unreachable in a well-formed game. Treat as a drawn terminal
            // rather than poisoning the tree.
            debug_assert!(false, "non-terminal state with empty action mask");
            return PreparedNode::Ready(
                Node {
                    game,
                    mover,
                    terminal_value: Some(0.0),
                    eval_value: 0.0,
                    edges: Vec::new(),
                    recurrent_states: incoming_states,
                },
                0.0,
            );
        }

        let surface = Surface::new(
            &game,
            mover,
            self.registry,
            config.observation_profile,
            mask,
        );
        PreparedNode::Evaluate {
            game,
            mover,
            surface,
            incoming_states,
        }
    }

    fn node_requests(
        &self,
        prepared: &mut PreparedNode,
    ) -> (Vec<EvalRequest>, Vec<Option<RecurrentState>>) {
        let PreparedNode::Evaluate {
            mover,
            surface,
            incoming_states,
            ..
        } = prepared
        else {
            unreachable!("terminal nodes do not need inference");
        };
        let reqs = std::mem::take(&mut surface.requests);
        let st = incoming_states
            .get(*mover as usize)
            .and_then(|s| s.clone());
        let states_in = vec![st; reqs.len()];
        (reqs, states_in)
    }

    fn finish_node(
        &self,
        prepared: PreparedNode,
        evaluations: &[Evaluation],
        states_out: &[Option<RecurrentState>],
    ) -> (Node, f32) {
        let mut zero = 0u32;
        match self.step_or_finish_node(
            prepared,
            evaluations,
            states_out,
            &mut zero,
            &SearchConfig::default(),
        ) {
            NodeStep::Done(node, value) => (node, value),
            NodeStep::Substep(_) => unreachable!("zero substeps cannot substep"),
        }
    }

    fn step_or_finish_node(
        &self,
        prepared: PreparedNode,
        evaluations: &[Evaluation],
        states_out: &[Option<RecurrentState>],
        substeps_remaining: &mut u32,
        config: &SearchConfig,
    ) -> NodeStep {
        let _profile = span("finish_node");
        let PreparedNode::Evaluate {
            mut game,
            mover,
            surface,
            mut incoming_states,
        } = prepared
        else {
            unreachable!("terminal nodes are already complete");
        };
        let (priors, value) = surface.evaluate(evaluations);
        if let Some(next_st) = states_out.first().and_then(|s| s.clone()) {
            if let Some(slot) = incoming_states.get_mut(mover as usize) {
                *slot = Some(next_st);
            }
        }
        if *substeps_remaining > 0
            && !game.game_over
            && game.pending_selection.is_some()
            && !game.current_phase.is_combat_phase()
        {
            let mut best_idx = 0usize;
            let mut best_prior = f32::NEG_INFINITY;
            for (i, &p) in priors.iter().enumerate() {
                if p > best_prior {
                    best_prior = p;
                    best_idx = i;
                }
            }
            if best_prior >= config.macro_substep_min_prior {
                *substeps_remaining -= 1;
                let chosen_plan = &surface.plans[best_idx];
                measure("step", || apply_plan(&mut game, mover, chosen_plan));
                return match self.prepare_node(game, true, incoming_states, config) {
                    PreparedNode::Ready(node, ready_val) => NodeStep::Done(node, ready_val),
                    next_prepared => NodeStep::Substep(next_prepared),
                };
            }
        }
        let edges = surface
            .plans
            .into_iter()
            .zip(priors)
            .map(|(plan, prior)| Edge {
                plan,
                prior,
                raw_prior: prior,
                child: None,
                visits: 0,
                w: 0.,
            })
            .collect();
        NodeStep::Done(
            Node {
                game,
                mover,
                terminal_value: None,
                eval_value: value,
                edges,
                recurrent_states: incoming_states,
            },
            value,
        )
    }
}

enum NodeStep {
    Done(Node, f32),
    Substep(PreparedNode),
}

/// Apply forced (single-legal-action) decision points until the state
/// presents a real choice, terminates, or the defensive cap is hit — the
/// documented search-granularity decision (module docs). Returns the action
/// mask of the RESULTING state when it was the reason the chain stopped
/// (>= 2 or 0 legal actions), or an empty `Vec` when the state is terminal
/// or the cap fired (callers rebuild in that case).
pub(super) fn advance_forced_chain(game: &mut Game, cap: u32) -> Vec<f32> {
    let mut mask = Vec::new();
    let mut forced_steps = 0u32;
    while !game.game_over && forced_steps < cap {
        let pid = decision_player(game);
        if mask.len() != crate::action::ACTION_SPACE_SIZE {
            mask.resize(crate::action::ACTION_SPACE_SIZE, 0.0);
        }
        measure("mask", || {
            crate::action::build_action_mask_into(game, pid, &mut mask)
        });
        let mut only_action = None;
        let mut legal_count = 0u32;
        for (i, &m) in mask.iter().enumerate() {
            if m > 0.5 {
                legal_count += 1;
                if legal_count > 1 {
                    break;
                }
                only_action = Some(i as u16);
            }
        }
        if legal_count != 1 {
            return mask;
        }
        measure("step", || {
            game.decode_action(only_action.expect("single legal action"), pid)
        });
        forced_steps += 1;
    }
    mask.clear();
    mask
}

/// Shape root priors in-place (preserving `raw_prior`):
/// 1. Optional policy temperature (`root_policy_temp != 1.0`, `> 0.0`)
/// 2. Deterministic uniform floor mix (`root_min_prior_mix`)
/// 3. Optional Dirichlet exploration noise (`dirichlet_epsilon > 0.0`)
///
/// Shared identically by serial `Mcts::search` and batched `Mcts::search_batch`.
pub(super) fn apply_root_prior_shaping(
    edges: &mut [Edge],
    config: &SearchConfig,
    rng: &mut StdRng,
) {
    let n = edges.len();
    if n <= 1 {
        return;
    }
    if (config.root_policy_temp - 1.0).abs() > 1e-6 && config.root_policy_temp > 0.0 {
        let inv_t = 1.0 / config.root_policy_temp;
        let mut sum = 0.0f32;
        for edge in edges.iter_mut() {
            let p = edge.prior.max(0.0).powf(inv_t);
            edge.prior = p;
            sum += p;
        }
        if sum > 0.0 && sum.is_finite() {
            for edge in edges.iter_mut() {
                edge.prior /= sum;
            }
        }
    }
    let mix = config.root_min_prior_mix.clamp(0.0, 1.0);
    if mix > 0.0 {
        let uniform = 1.0 / n as f32;
        for edge in edges.iter_mut() {
            edge.prior = (1.0 - mix) * edge.prior + mix * uniform;
        }
    }
    if config.dirichlet_epsilon > 0.0 {
        let noise = sample_dirichlet(rng, config.dirichlet_alpha as f64, n);
        let eps = config.dirichlet_epsilon;
        for (edge, d) in edges.iter_mut().zip(noise) {
            edge.prior = (1.0 - eps) * edge.prior + eps * d;
        }
    }
}

/// Apply the exact same temperature + uniform-floor prior shaping to raw prior
/// slices (used by IS-MCTS root expansion).
pub(super) fn shape_root_prior_slice(
    priors: &mut [f32],
    config: &SearchConfig,
    rng: &mut StdRng,
) {
    let n = priors.len();
    if n <= 1 {
        return;
    }
    if (config.root_policy_temp - 1.0).abs() > 1e-6 && config.root_policy_temp > 0.0 {
        let inv_t = 1.0 / config.root_policy_temp;
        let mut sum = 0.0f32;
        for p in priors.iter_mut() {
            *p = p.max(0.0).powf(inv_t);
            sum += *p;
        }
        if sum > 0.0 && sum.is_finite() {
            for p in priors.iter_mut() {
                *p /= sum;
            }
        }
    }
    let mix = config.root_min_prior_mix.clamp(0.0, 1.0);
    if mix > 0.0 {
        let uniform = 1.0 / n as f32;
        for p in priors.iter_mut() {
            *p = (1.0 - mix) * *p + mix * uniform;
        }
    }
    if config.dirichlet_epsilon > 0.0 {
        let noise = sample_dirichlet(rng, config.dirichlet_alpha as f64, n);
        let eps = config.dirichlet_epsilon;
        for (p, d) in priors.iter_mut().zip(noise) {
            *p = (1.0 - eps) * *p + eps * d;
        }
    }
}

/// Compute parent-relative First Play Urgency for unvisited children of `node`.
pub(super) fn compute_fpu(
    parent_value: f32,
    visited_prior_sum: f32,
    config: &SearchConfig,
    is_root: bool,
) -> f32 {
    match config.fpu_reduction {
        Some(interior_r) => {
            let r = if is_root {
                config.root_fpu_reduction
            } else {
                interior_r
            };
            (parent_value - r * visited_prior_sum.clamp(0.0, 1.0).sqrt()).clamp(-1.0, 1.0)
        }
        None => config.unvisited_q,
    }
}

/// PUCT selection with:
/// - Small-branch root forced playouts (guarantee >= 1 visit per legal root
///   action when `1 < |legal| <= root_forced_playouts_max_branch` and
///   `simulations >= 2 * |legal|`, picked in descending prior order);
/// - Parent-relative FPU (`compute_fpu`) when `fpu_reduction` is `Some`;
/// - Standard `Q(s,a) + c_puct * P(s,a) * sqrt(N(s) + 1) / (1 + N(s,a))`.
fn select_edge(node: &Node, config: &SearchConfig, is_root: bool) -> usize {
    let n_edges = node.edges.len();
    if is_root
        && config.root_forced_playouts_max_branch > 0
        && n_edges > 1
        && n_edges <= config.root_forced_playouts_max_branch
        && config.simulations >= (2 * n_edges) as u32
    {
        let mut best_unvisited: Option<(usize, f32)> = None;
        for (i, e) in node.edges.iter().enumerate() {
            if e.visits == 0 {
                if best_unvisited.map_or(true, |(_, p)| e.prior > p) {
                    best_unvisited = Some((i, e.prior));
                }
            }
        }
        if let Some((idx, _)) = best_unvisited {
            return idx;
        }
    }

    let total: u32 = node.edges.iter().map(|e| e.visits).sum();
    let visited_prior: f32 = node
        .edges
        .iter()
        .filter(|e| e.visits > 0)
        .map(|e| e.prior)
        .sum();
    let fpu = compute_fpu(node.eval_value, visited_prior, config, is_root);
    let sqrt_total = ((total + 1) as f32).sqrt();
    let mut best = 0usize;
    let mut best_score = f32::NEG_INFINITY;
    for (i, e) in node.edges.iter().enumerate() {
        let q = edge_q(e.w, e.visits, fpu);
        let u = config.c_puct * e.prior * sqrt_total / (1.0 + e.visits as f32);
        let score = q + u;
        if score > best_score {
            best_score = score;
            best = i;
        }
    }
    best
}

/// Mean action value of an edge in its node mover's frame; `unvisited_q`
/// (first-play urgency) when the edge has never been visited.
pub(super) fn edge_q(w: f32, visits: u32, unvisited_q: f32) -> f32 {
    if visits > 0 {
        w / visits as f32
    } else {
        unvisited_q
    }
}

/// Pure PUCT argmax over `(prior, visits, Q)` edge stats — Q is the MEAN
/// action value already expressed in the selecting player's perspective
/// (IS-MCTS converts stored perspectives before calling). Split out so the
/// scoring math is unit-testable without constructing `Game`s and shareable
/// with the determinized aggregation layer.
pub(super) fn puct_argmax_q(stats: &[(f32, u32, f32)], c_puct: f32) -> usize {
    let total: u32 = stats.iter().map(|&(_, v, _)| v).sum();
    let sqrt_total = ((total + 1) as f32).sqrt();
    let mut best = 0usize;
    let mut best_score = f32::NEG_INFINITY;
    for (i, &(prior, visits, q)) in stats.iter().enumerate() {
        let u = c_puct * prior * sqrt_total / (1.0 + visits as f32);
        let score = q + u;
        if score > best_score {
            best_score = score;
            best = i;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The identity-keyed sign rule: no flip for the same player,
    /// negation for the opponent — regardless of any notion of depth.
    #[test]
    fn signed_value_flips_on_player_identity_not_depth() {
        // Same player: value passes through unchanged.
        assert_eq!(signed_value(1.0, 0, 0), 1.0);
        assert_eq!(signed_value(-0.25, 1, 1), -0.25);
        // Different player: negated.
        assert_eq!(signed_value(1.0, 0, 1), -1.0);
        assert_eq!(signed_value(-0.25, 1, 0), 0.25);
    }

    /// Simulated backup along a path with CONSECUTIVE same-player movers
    /// (p0 → p0 → p1): a win for p0 credits BOTH p0 edges positively (no
    /// per-level alternation) and the p1 edge negatively.
    #[test]
    fn backup_contributions_do_not_alternate_for_same_player_runs() {
        let path_movers: [PlayerId; 3] = [0, 0, 1];
        let (leaf_value, leaf_mover) = (1.0f32, 0 as PlayerId);
        let contributions: Vec<f32> = path_movers
            .iter()
            .map(|&m| signed_value(leaf_value, leaf_mover, m))
            .collect();
        assert_eq!(contributions, vec![1.0, 1.0, -1.0]);
    }

    #[test]
    fn puct_argmax_prefers_prior_when_unvisited_and_q_when_visited() {
        // Stats are (prior, visits, mean Q).
        // Unvisited: the higher prior wins.
        assert_eq!(puct_argmax_q(&[(0.7, 0, 0.0), (0.3, 0, 0.0)], 1.5), 0);
        // Once the high-prior edge accumulates terrible Q, the alternative
        // overtakes it.
        assert_eq!(puct_argmax_q(&[(0.7, 10, -1.0), (0.3, 1, 0.5)], 1.5), 1);
        // A clearly winning visited edge stays selected over an unvisited
        // low-prior one at modest c_puct.
        assert_eq!(puct_argmax_q(&[(0.5, 8, 0.94), (0.1, 0, 0.0)], 1.5), 0);
    }

    #[test]
    fn unvisited_q_sets_first_play_urgency() {
        // A visited, losing high-prior edge vs an unvisited low-prior one.
        // Scores at c=1.5, N=4: visited -0.3 + 0.604; unvisited fpu + 0.335.
        let stats = |fpu: f32| {
            vec![(0.9, 4, edge_q(-1.2, 4, fpu)), (0.1, 0, edge_q(0.0, 0, fpu))]
        };
        // Historical behaviour (unvisited Q = 0): the untried move wins.
        assert_eq!(puct_argmax_q(&stats(0.0), 1.5), 1);
        // A pessimistic first-play value keeps search on the visited move.
        assert_eq!(puct_argmax_q(&stats(-0.5), 1.5), 0);
        assert_eq!(edge_q(1.5, 3, -0.5), 0.5);
        assert_eq!(SearchConfig::default().unvisited_q, 0.0);
    }

    #[test]
    fn default_config_is_sane() {
        let c = SearchConfig::default();
        assert!(c.simulations > 0);
        assert!(c.c_puct > 0.0);
        assert!(c.dirichlet_alpha > 0.0);
        assert!((0.0..1.0).contains(&c.dirichlet_epsilon));
        assert!(c.max_decisions > 0);
        assert!(c.fpu_reduction.is_some());
        assert!(c.root_policy_temp >= 1.0);
        assert!(c.root_min_prior_mix > 0.0);
        assert!(c.root_forced_playouts_max_branch > 0);
    }

    #[test]
    fn best_plan_lcb_prefers_proven_win_over_losing_visit_leader() {
        // Reproduces the exact Jupitermon+Elecmon 960/6 failure mode:
        // Decline had 641 visits at Q = -0.106, Accept had 319 visits at Q = +1.000.
        let res = SearchResult::from_plans(
            vec![(vec![62], 641, -0.106), (vec![30], 319, 1.0)],
            0.26,
            960,
        );
        assert_eq!(res.best_plan(), Some(&[30u16][..]));
        assert_eq!(res.best_plan_by_visits(), Some(&[62u16][..]));

        // Single-visit fluke (+0.90) must NOT beat a heavily verified (+0.60) move.
        let fluke = SearchResult::from_plans(
            vec![(vec![1], 100, 0.60), (vec![2], 1, 0.90)],
            0.60,
            101,
        );
        assert_eq!(fluke.best_plan(), Some(&[1u16][..]));

        // Equal Q strictly prefers higher visits (preserving uniform-eval tie behavior).
        let eq_q = SearchResult::from_plans(
            vec![(vec![1], 20, 0.0), (vec![2], 40, 0.0)],
            0.0,
            60,
        );
        assert_eq!(eq_q.best_plan(), Some(&[2u16][..]));
    }

    #[test]
    fn root_prior_shaping_lifts_collapsed_prior_and_preserves_raw_prior() {
        let mut cfg = SearchConfig::default();
        cfg.dirichlet_epsilon = 0.0;
        let mut rng = StdRng::seed_from_u64(0);
        let mut edges = vec![
            Edge {
                plan: vec![62],
                prior: 0.999_999_94,
                raw_prior: 0.999_999_94,
                child: None,
                visits: 0,
                w: 0.0,
            },
            Edge {
                plan: vec![30],
                prior: 6e-8,
                raw_prior: 6e-8,
                child: None,
                visits: 0,
                w: 0.0,
            },
        ];
        apply_root_prior_shaping(&mut edges, &cfg, &mut rng);
        assert!(edges[1].prior >= 0.01, "collapsed prior lifted: {}", edges[1].prior);
        assert!((edges[1].raw_prior - 6e-8).abs() < 1e-12);
        assert!((edges[0].prior + edges[1].prior - 1.0).abs() < 1e-5);
    }

    #[test]
    fn compute_fpu_parent_relative_avoids_winning_wall() {
        let cfg = SearchConfig::default();
        // When winning (+0.75) at root, unvisited moves start near +0.70, NOT 0.0.
        let root_fpu = compute_fpu(0.75, 0.99, &cfg, true);
        assert!(root_fpu > 0.65, "root FPU={root_fpu}");
        let interior_fpu = compute_fpu(0.75, 1.0, &cfg, false);
        assert!((interior_fpu - 0.55).abs() < 1e-5, "interior FPU={interior_fpu}");
        // Opt-out falls back to fixed unvisited_q.
        let mut legacy = cfg.clone();
        legacy.fpu_reduction = None;
        legacy.unvisited_q = -0.25;
        assert_eq!(compute_fpu(0.75, 1.0, &legacy, true), -0.25);
    }
}
