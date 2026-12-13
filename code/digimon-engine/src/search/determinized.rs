//! Determinized aggregation over hidden information (task 2.3) + the
//! no-X-ray guard (task 2.5).
//!
//! Two modes behind one config knob (spec: "PIMC and IS-MCTS aggregation
//! modes"):
//!
//! - **PIMC** (design D1, the default): sample K concrete worlds via the
//!   Phase 1 materializer, run K INDEPENDENT [`Mcts`] searches (per-world
//!   budget = `simulations / worlds`, remainder dropped), and SUM root
//!   visit counts across worlds. `root_q` is the visit-weighted average of
//!   per-world Q per action; `root_value` is the plain mean of the K world
//!   root values. Known limitation (design D6): strategy fusion — each
//!   world is searched as if it will be revealed.
//! - **IS-MCTS** (single-observer): ONE tree keyed by the CHOSEN-action
//!   path, re-determinized every iteration. Each simulation materializes a
//!   fresh world, replays the descent's actions onto it, restricts PUCT
//!   selection to the actions legal IN THAT WORLD (subset-legality; edges
//!   for late-appearing legal actions are created lazily), expands and
//!   evaluates on the world, and backs up along the path. Statistics
//!   aggregate over worlds, which reduces strategy fusion at higher cost.
//!
//! **The no-X-ray invariant, strong form.** `determinized_search` is a
//! function of the viewer's INFOSET (+ seeds), never of the true hidden
//! arrangement. The Phase 1 materializer guarantees this in distribution
//! but not per seed: it re-deals the pooled hidden card INSTANCES in their
//! source order, so a hidden-to-hidden permutation of the true state would
//! permute the pool and change the sampled world for a fixed seed. We
//! therefore CANONICALIZE first: clone the root and sort each player's
//! pooled hidden collections (opponent hand ∪ deck ∪ face-down security;
//! viewer deck ∪ face-down security; both digitama decks) by
//! `(data_index, card_index)`, then materialize from the canonical clone.
//! A hidden-to-hidden permutation moves the same instances between hidden
//! zones, so the sorted union — and hence every sampled world — is
//! BITWISE IDENTICAL. Canonicalization is itself a hidden-to-hidden
//! rearrangement (infoset-preserving), and the materializer re-deals
//! everything pooled anyway, so it changes nothing about the sampling
//! distribution. Guarded by `tests/search/determinized.rs`.
//!
//! **Root sanity contracts** (assertions, loud on purpose):
//! - the root must be the VIEWER's decision point (materializing across an
//!   opponent-owned pending selection is meaningless — its valid indices
//!   referenced the re-dealt hand; Phase 1 module docs);
//! - the viewer's legal-action set at the root must be IDENTICAL in every
//!   materialized world (it is infoset-determined; a divergence is a
//!   determinization bug worth failing loudly on).
//!
//! **IS-MCTS corners cut (documented honestly — it is the configurable
//! alternative, not the default):**
//! - a node's priors come from the FIRST world that expanded it; revisits
//!   do not re-evaluate, and actions that only become legal in later worlds
//!   get a uniform `1/|legal-now|` default prior;
//! - each edge's Q is stored in the perspective of the mover who first
//!   created it and is converted (two-player zero-sum negation) when the
//!   current world's mover differs;
//! - the PUCT parent-visit term counts visits over the currently-legal
//!   subset only;
//! - the first simulation is spent evaluating the root (so root visit
//!   totals are `simulations - 1`).

use crate::search::profiling::{measure, span};
use std::collections::BTreeMap;

use rand::rngs::StdRng;
use rand::SeedableRng;

use crate::action::build_action_mask;
use crate::card_registry::CardRegistry;
use crate::card_source::CardSource;
use crate::determinize::materialize;
use crate::enums::PlayerId;
use crate::game::Game;
use crate::observation::build_observation_tensor_with_mask;
use crate::player::Player;

use super::decision::{apply_plan, evaluate_requests, Surface};
use super::evaluator::{EvalRequest, PolicyValueFn};
use super::mcts::{
    advance_forced_chain, compute_fpu, decision_player, puct_argmax_q, shape_root_prior_slice,
    signed_value, terminal_value, Mcts, SearchConfig, SearchResult,
};

/// How hidden-information uncertainty is aggregated (design D1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeterminizationMode {
    /// K independent world searches; root visits summed (the default).
    Pimc,
    /// One infoset-keyed tree, re-determinized every iteration.
    IsMcts,
}

/// Configuration for a determinized search.
#[derive(Debug, Clone)]
pub struct DeterminizedConfig {
    /// Number of sampled worlds K (PIMC only; IS-MCTS re-determinizes every
    /// iteration and ignores this).
    pub worlds: u32,
    pub mode: DeterminizationMode,
    /// The inner search settings. `simulations` is the TOTAL budget:
    /// PIMC gives each world `simulations / worlds` (remainder dropped);
    /// IS-MCTS runs `simulations` iterations on its single tree.
    pub search: SearchConfig,
}

impl Default for DeterminizedConfig {
    fn default() -> Self {
        Self {
            worlds: 8,
            mode: DeterminizationMode::Pimc,
            search: SearchConfig::default(),
        }
    }
}

/// Search `root` from `viewer`'s perspective without X-raying hidden
/// information: worlds are sampled from the viewer's infoset (canonicalized
/// — see module docs) and all rollout knowledge comes from those worlds'
/// committed piles. Deterministic per `config.search.seed`.
///
/// Panics (loudly, by contract) when the root is not the viewer's decision
/// point, on non-2-player/opaque games (Phase 1 scope), or when a
/// determinization bug makes the viewer's root action surface differ
/// between worlds.
pub fn determinized_search(
    registry: &CardRegistry,
    root: &Game,
    viewer: PlayerId,
    evaluator: &mut dyn PolicyValueFn,
    config: &DeterminizedConfig,
) -> SearchResult {
    determinized_search_batched(registry, root, viewer, evaluator, config, 1)
}

/// PIMC evaluation batching across independent worlds. Batch size one is the
/// serial reference; IS-MCTS remains serial. World seeds, individual tree
/// order and world-order aggregation do not depend on the batch size.
/// Existing exact-list/open-decklist entry point, retained unchanged.
pub fn determinized_search_batched(
    registry: &CardRegistry, root: &Game, viewer: PlayerId,
    evaluator: &mut dyn PolicyValueFn, config: &DeterminizedConfig,
    evaluation_batch_size: usize,
) -> SearchResult {
    determinized_search_batched_observed(registry, root, viewer, evaluator, config,
        evaluation_batch_size, &mut |_, _| {})
}

/// Read-only diagnostics for the exact sampled worlds supplied to search.
/// Observers receive an immutable world; probing a cloned branch cannot change
/// the search world or consume its RNG. The default entry point uses a no-op.
pub fn determinized_search_batched_observed(
    registry: &CardRegistry, root: &Game, viewer: PlayerId,
    evaluator: &mut dyn PolicyValueFn, config: &DeterminizedConfig,
    evaluation_batch_size: usize, observer: &mut dyn FnMut(&Game, u64),
) -> SearchResult {
    let canon = measure("canonicalize", || canonicalize_hidden(root, viewer));
    determinized_search_sampled(registry, &canon, viewer, evaluator, config,
        evaluation_batch_size, &mut |seed| {
            let world = sample_world(&canon, viewer, seed);
            observer(&world, seed);
            Ok(world)
        })
        .expect("open-decklist world sampling failed")
}

pub fn determinized_search_sampled(
    registry: &CardRegistry,
    root: &Game,
    viewer: PlayerId,
    evaluator: &mut dyn PolicyValueFn,
    config: &DeterminizedConfig,
    evaluation_batch_size: usize,
    sampler: &mut dyn FnMut(u64) -> Result<Game, String>,
) -> Result<SearchResult, String> {
    let _profile = span("determinized_search_batched");
    assert!(
        evaluation_batch_size > 0,
        "evaluation batch size must be positive"
    );
    assert_eq!(
        root.players.len(),
        2,
        "determinized search is 2-player only"
    );
    assert!((viewer as usize) < 2, "viewer out of range");
    if root.game_over {
        return Ok(SearchResult {
            root_priors: Vec::new(),
            root_plans: Vec::new(),
            root_visits: Vec::new(),
            root_q: Vec::new(),
            root_value: terminal_value(root, viewer),
            simulations_run: 0,
        });
    }
    assert_eq!(
        decision_player(root),
        viewer,
        "determinized search must root at the VIEWER's decision point \
         (an opponent-owned pending selection references their re-dealt hand)"
    );

    match config.mode {
        DeterminizationMode::Pimc => pimc_search(
            registry,
            root,
            viewer,
            evaluator,
            config,
            evaluation_batch_size,
            sampler,
        ),
        DeterminizationMode::IsMcts => ismcts_search(registry, root, viewer, evaluator, config, sampler),
    }
}

// ───────────────────────────── PIMC ─────────────────────────────

fn pimc_search(
    registry: &CardRegistry,
    canon: &Game,
    viewer: PlayerId,
    evaluator: &mut dyn PolicyValueFn,
    config: &DeterminizedConfig,
    evaluation_batch_size: usize,
    sampler: &mut dyn FnMut(u64) -> Result<Game, String>,
) -> Result<SearchResult, String> {
    // Respect the TOTAL simulation budget. A naive `(sims / worlds).max(1)`
    // per-world floor would overshoot (sims=1, worlds=8 → 8 sims), so clamp
    // the world count to the available budget instead; the integer-division
    // remainder is dropped as documented. `simulations == 0` runs a single
    // 0-sim world so the result still enumerates the root's legal actions
    // with zero visits (same semantic as the core searcher at 0 sims).
    let (worlds, per_world) = if config.search.simulations == 0 {
        (1, 0)
    } else {
        let w = config.worlds.max(1).min(config.search.simulations);
        (w, config.search.simulations / w)
    };
    let mcts = Mcts::new(registry);

    let mut ref_legal: Option<Vec<u16>> =
        Some(legal_set(&measure("mask", || build_action_mask(canon, viewer))));
    let mut visits: BTreeMap<Vec<u16>, u32> = BTreeMap::new();
    let mut prior_sums: BTreeMap<Vec<u16>, (f64, f64)> = BTreeMap::new();
    let mut weighted_q: BTreeMap<Vec<u16>, f64> = BTreeMap::new();
    let mut ref_plans: Option<Vec<Vec<u16>>> = None;
    let mut value_sum = 0.0f64;
    let mut sims_total = 0u32;

    let batch_size = evaluation_batch_size.min(worlds as usize);
    for first_world in (0..worlds as usize).step_by(batch_size) {
        let end = (first_world + batch_size).min(worlds as usize);
        let mut roots = Vec::with_capacity(end - first_world);
        let mut configs = Vec::with_capacity(end - first_world);
        for world_idx in first_world..end {
            let world_seed = derive_seed(config.search.seed, STREAM_WORLD, world_idx as u64);
            let world = sampler(world_seed)?;
            check_root_surface(&world, viewer, &mut ref_legal, world_idx as u32);
            roots.push(world);
            configs.push(SearchConfig {
                simulations: per_world,
                seed: derive_seed(world_seed, STREAM_SEARCH, world_idx as u64),
                ..config.search.clone()
            });
        }
        let results = if batch_size == 1 {
            vec![mcts.search(&roots[0], evaluator, &configs[0])]
        } else {
            mcts.search_batch(&roots, evaluator, &configs)
        };
        for result in results {
            let plans: Vec<_> = result
                .root_plans
                .iter()
                .map(|(route, _, _)| route.clone())
                .collect();
            if let Some(reference) = &ref_plans {
                assert_eq!(
                    &plans, reference,
                    "determinization changed off-page root choices"
                );
            } else {
                ref_plans = Some(plans);
            }
            sims_total += result.simulations_run;
            value_sum += result.root_value as f64;
            for (route, raw, effective) in result.root_priors {
                let sums = prior_sums.entry(route).or_default();
                sums.0 += raw as f64; sums.1 += effective as f64;
            }
            for (route, v, q) in result.root_plans {
                *visits.entry(route.clone()).or_insert(0) += v;
                *weighted_q.entry(route).or_insert(0.0) += q as f64 * v as f64;
            }
        }
    }

    let plans = visits
        .iter()
        .map(|(route, &v)| {
            (
                route.clone(),
                v,
                if v > 0 {
                    (weighted_q[route] / v as f64) as f32
                } else {
                    0.
                },
            )
        })
        .collect();
    Ok(SearchResult::from_plans(plans, (value_sum / worlds as f64) as f32, sims_total)
        .with_priors(prior_sums.into_iter().map(|(r,(a,b))| (r,(a/worlds as f64) as f32,(b/worlds as f64) as f32)).collect()))
}

struct IsEdge {
    raw_prior: f32,
    prior: f32,
    visits: u32,
    /// Total backed-up value in `perspective`'s frame.
    w: f32,
    /// The mover who created this edge (fixed; later worlds convert).
    perspective: PlayerId,
    child: Option<usize>,
}

#[derive(Default)]
struct IsNode {
    /// Whether some world has evaluated this node (set its priors).
    evaluated: bool,
    /// Value estimate (in `eval_mover`'s frame) from the first world that expanded it.
    eval_value: f32,
    eval_mover: PlayerId,
    /// BTreeMap for deterministic iteration order.
    edges: BTreeMap<Vec<u16>, IsEdge>,
}

fn ismcts_search(
    registry: &CardRegistry,
    canon: &Game,
    viewer: PlayerId,
    evaluator: &mut dyn PolicyValueFn,
    config: &DeterminizedConfig,
    sampler: &mut dyn FnMut(u64) -> Result<Game, String>,
) -> Result<SearchResult, String> {
    let search = &config.search;
    let mut noise_rng = StdRng::seed_from_u64(derive_seed(search.seed, STREAM_NOISE, 0));
    let mut arena: Vec<IsNode> = vec![IsNode::default()];
    let mut ref_legal: Option<Vec<u16>> = None;

    for iteration in 0..search.simulations {
        let world_seed = derive_seed(search.seed, STREAM_WORLD, iteration as u64);
        let mut world = sampler(world_seed)?;
        check_root_surface(&world, viewer, &mut ref_legal, iteration);

        // ── Descend on THIS world ────────────────────────────────────
        let mut cur = 0usize;
        let mut path: Vec<(usize, Vec<u16>)> = Vec::new();
        let (leaf_value, leaf_mover) = loop {
            if world.game_over {
                break (terminal_value(&world, viewer), viewer);
            }
            let pid = decision_player(&world);
            let mask = measure("mask", || build_action_mask(&world, pid));
            let surface = Surface::new(
                &world,
                pid,
                registry,
                search.observation_profile,
                mask.clone(),
            );
            let legal = &surface.plans;
            if legal.is_empty() {
                debug_assert!(false, "non-terminal state with empty action mask");
                break (0.0, pid);
            }

            if !arena[cur].evaluated {
                // Expansion: this world sets the node's priors.
                let evaluations = evaluate_requests(&surface.requests, evaluator, 1);
                let (priors, value) = surface.evaluate(&evaluations);
                let mut shaped = priors.clone();
                if cur == 0 {
                    shape_root_prior_slice(&mut shaped, search, &mut noise_rng);
                }
                let node = &mut arena[cur];
                for ((a, raw_p), shaped_p) in legal.iter().zip(priors).zip(shaped) {
                    node.edges.insert(
                        a.clone(),
                        IsEdge {
                            raw_prior: raw_p,
                            prior: shaped_p,
                            visits: 0,
                            w: 0.0,
                            perspective: pid,
                            child: None,
                        },
                    );
                }
                node.evaluated = true;
                node.eval_value = value;
                node.eval_mover = pid;
                break (value, pid);
            }

            if path.len() as u32 >= search.max_decisions {
                // Depth cap: score the current world here as a leaf.
                let (_, value) = evaluate(registry, evaluator, &world, pid, &mask, search);
                break (value, pid);
            }

            // Subset-legality: create lazy edges for actions this world
            // legalizes that earlier worlds never saw (uniform default
            // prior — documented corner).
            {
                let uniform = 1.0 / legal.len() as f32;
                let node = &mut arena[cur];
                for a in legal {
                    node.edges.entry(a.clone()).or_insert(IsEdge {
                        raw_prior: uniform,
                        prior: uniform,
                        visits: 0,
                        w: 0.0,
                        perspective: pid,
                        child: None,
                    });
                }
            }

            // PUCT over the CURRENT world's legal subset, Q converted into
            // the current mover's frame.
            let chosen = {
                let node = &arena[cur];
                let forced = if cur == 0
                    && search.root_forced_playouts_max_branch > 0
                    && legal.len() > 1
                    && legal.len() <= search.root_forced_playouts_max_branch
                    && search.simulations >= (2 * legal.len()) as u32
                {
                    legal
                        .iter()
                        .filter(|a| node.edges[*a].visits == 0)
                        .max_by(|a, b| {
                            node.edges[*a]
                                .prior
                                .total_cmp(&node.edges[*b].prior)
                                .then_with(|| b.cmp(a))
                        })
                        .cloned()
                } else {
                    None
                };
                if let Some(f) = forced {
                    f
                } else {
                    let visited_prior: f32 = legal
                        .iter()
                        .map(|a| &node.edges[a])
                        .filter(|e| e.visits > 0)
                        .map(|e| e.prior)
                        .sum();
                    let parent_v = signed_value(node.eval_value, node.eval_mover, pid);
                    let fpu = compute_fpu(parent_v, visited_prior, search, cur == 0);
                    let stats: Vec<(f32, u32, f32)> = legal
                        .iter()
                        .map(|a| {
                            let e = &node.edges[a];
                            let q = if e.visits > 0 {
                                signed_value(e.w / e.visits as f32, e.perspective, pid)
                            } else {
                                fpu
                            };
                            (e.prior, e.visits, q)
                        })
                        .collect();
                    legal[puct_argmax_q(&stats, search.c_puct)].clone()
                }
            };

            path.push((cur, chosen.clone()));
            apply_plan(&mut world, pid, &chosen);
            // Same granularity rule as the core: forced chains collapse.
            let _ = advance_forced_chain(&mut world, search.max_decisions);

            cur = match arena[cur].edges[&chosen].child {
                Some(child) => child,
                None => {
                    arena.push(IsNode::default());
                    let child = arena.len() - 1;
                    arena[cur]
                        .edges
                        .get_mut(&chosen)
                        .expect("edge exists")
                        .child = Some(child);
                    child
                }
            };
        };

        // ── Backup (identity-keyed sign, per stored edge perspective) ──
        for (node_idx, action) in &path {
            let edge = arena[*node_idx]
                .edges
                .get_mut(action)
                .expect("path edge exists");
            edge.visits += 1;
            edge.w += signed_value(leaf_value, leaf_mover, edge.perspective);
        }
    }

    // ── Result extraction (root edges' perspective is always the viewer) ──
    let root = &arena[0];
    let total_visits: u32 = root.edges.values().map(|e| e.visits).sum();
    let total_w: f32 = root.edges.values().map(|e| e.w).sum();
    let plans = root
        .edges
        .iter()
        .map(|(route, e)| {
            (
                route.clone(),
                e.visits,
                if e.visits > 0 {
                    e.w / e.visits as f32
                } else {
                    0.
                },
            )
        })
        .collect();
    Ok(SearchResult::from_plans(
        plans,
        if total_visits > 0 {
            total_w / total_visits as f32
        } else {
            0.
        },
        search.simulations,
    ).with_priors(root.edges.iter().map(|(route,e)| (route.clone(),e.raw_prior,e.prior)).collect()))
}

const STREAM_WORLD: u64 = 0xD1B54A32D192ED03;
const STREAM_SEARCH: u64 = 0x2545F4914F6CDD1D;
const STREAM_NOISE: u64 = 0x9E6C63D0876A9A47;

/// splitmix64 — decorrelated deterministic seed derivation.
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E3779B97F4A7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D049BB133111EB);
    x ^ (x >> 31)
}

fn derive_seed(base: u64, stream: u64, index: u64) -> u64 {
    splitmix64(base ^ splitmix64(stream.wrapping_add(splitmix64(index))))
}

fn legal_set(mask: &[f32]) -> Vec<u16> {
    mask.iter()
        .enumerate()
        .filter(|(_, &m)| m > 0.5)
        .map(|(i, _)| i as u16)
        .collect()
}

/// Materialize one world with the task-2.5 hygiene guards: no reveal source
/// (D1: chance frozen by world choice) and, in debug builds, the full
/// Phase 1 invariant checker on every sampled world.
fn sample_world(canon: &Game, viewer: PlayerId, seed: u64) -> Game {
    let _profile = span("sample_world");
    let world = materialize(canon, viewer, seed);
    debug_assert!(
        world.reveal_source.is_none(),
        "materialized world must carry no live reveal source"
    );
    #[cfg(debug_assertions)]
    if let Err(e) = crate::determinize::check_world_invariants(canon, viewer, &world) {
        panic!("world invariants violated (viewer {viewer}, seed {seed}): {e}");
    }
    world
}

/// Root sanity: the world is waiting on the viewer, and the viewer's root
/// legal-action set is identical across worlds (it is infoset-determined).
fn check_root_surface(
    world: &Game,
    viewer: PlayerId,
    ref_legal: &mut Option<Vec<u16>>,
    world_idx: u32,
) {
    assert_eq!(
        decision_player(world),
        viewer,
        "world {world_idx}: decision player diverged from the viewer"
    );
    let legal = legal_set(&measure("mask", || build_action_mask(world, viewer)));
    match ref_legal {
        None => *ref_legal = Some(legal),
        Some(reference) => assert_eq!(
            reference, &legal,
            "determinization bug: the viewer's root legal-action set must be \
             infoset-determined, but world {world_idx} disagrees"
        ),
    }
}

fn evaluate(
    registry: &CardRegistry,
    evaluator: &mut dyn PolicyValueFn,
    world: &Game,
    pid: PlayerId,
    mask: &[f32],
    search: &SearchConfig,
) -> (Vec<f32>, f32) {
    let obs =
        build_observation_tensor_with_mask(world, pid, registry, search.observation_profile, mask);
    let mut evaluations = evaluator.evaluate_batch(&[EvalRequest {
        obs,
        mask: mask.to_vec(),
    }]);
    let evaluation = evaluations.pop().expect("one evaluation per request");
    debug_assert_eq!(evaluation.policy.len(), mask.len());
    (evaluation.policy, evaluation.value)
}

// ───────────────────────── canonicalization ─────────────────────────

/// Clone `root` and rearrange each player's HIDDEN collections into a
/// canonical order, so the materializer's per-seed output depends only on
/// the viewer's infoset (see module docs — the strong no-X-ray form). A
/// pure hidden-to-hidden rearrangement: infoset-preserving by definition.
fn canonicalize_hidden(root: &Game, viewer: PlayerId) -> Game {
    let mut canon = measure("clone", || root.clone());
    let inspected = root
        .pending_selection
        .as_ref()
        .and_then(|s| s.card_choice.as_ref())
        .and_then(|choice| choice.inspected_security_owner(viewer));
    // Viewer: own hand is known (untouched); deck ∪ face-down security is
    // the hidden pool.
    let public_security: Vec<std::collections::HashSet<u16>> = root.players.iter().map(|p|
        p.security.iter().filter(|c| root.security_card_is_public(p.id, c.handle())).map(|c| c.card_index).collect()
    ).collect();
    canonicalize_player_hidden(
        &mut canon.players[viewer as usize],
        false,
        inspected == Some(viewer),
        &public_security[viewer as usize],
    );
    // Opponent: hand is hidden too.
    canonicalize_player_hidden(
        &mut canon.players[(1 - viewer) as usize],
        true,
        inspected == Some(1 - viewer),
        &public_security[(1 - viewer) as usize],
    );
    if let Some(mut selection) = canon.pending_selection.take() {
        if let Some(choice) = &mut selection.card_choice {
            choice.rebind_sampled_security(root, &canon);
        }
        canon.pending_selection = Some(selection);
    }
    canon.rebase_main_declare_guard_for_world(root);
    canon
}

/// Sort key: `data_index` orders by card id (the shared card store is
/// id-sorted), `card_index` breaks ties among copies deterministically.
fn card_key(c: &CardSource) -> (usize, u16) {
    (c.data_index, c.card_index)
}

/// Pool the player's hidden collections (deck [+ hand] + face-down
/// security), sort by [`card_key`], and redistribute deterministically
/// (hand → face-down security slots → deck). Pinned (face-up) security
/// cards keep their slots. The digitama deck is sorted in place.
fn canonicalize_player_hidden(p: &mut Player, include_hand: bool, security_inspected: bool, public_security: &std::collections::HashSet<u16>) {
    let mut pool: Vec<CardSource> = std::mem::take(&mut p.deck);
    let hand_count = p.hand.len();
    if include_hand {
        pool.append(&mut p.hand);
    }
    let old_security = std::mem::take(&mut p.security);
    let mut slots: Vec<Option<CardSource>> = Vec::with_capacity(old_security.len());
    for c in old_security {
        if security_inspected || public_security.contains(&c.card_index) {
            slots.push(Some(c));
        } else {
            pool.push(c);
            slots.push(None);
        }
    }

    pool.sort_by_key(card_key);

    let mut cards = pool.into_iter();
    if include_hand {
        p.put_all_in_hand(cards.by_ref().take(hand_count));
    }
    for slot in slots.iter_mut() {
        if slot.is_none() {
            *slot = Some(cards.next().expect("canonical refill underflow"));
        }
    }
    p.security = slots
        .into_iter()
        .map(|s| s.expect("all security slots filled"))
        .collect();
    p.deck = cards.collect();

    p.digitama_deck.sort_by_key(card_key);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derive_seed_is_deterministic_and_stream_separated() {
        assert_eq!(
            derive_seed(42, STREAM_WORLD, 3),
            derive_seed(42, STREAM_WORLD, 3)
        );
        assert_ne!(
            derive_seed(42, STREAM_WORLD, 3),
            derive_seed(42, STREAM_WORLD, 4)
        );
        assert_ne!(
            derive_seed(42, STREAM_WORLD, 3),
            derive_seed(42, STREAM_SEARCH, 3)
        );
        assert_ne!(
            derive_seed(42, STREAM_WORLD, 3),
            derive_seed(43, STREAM_WORLD, 3)
        );
    }

    #[test]
    fn default_config_is_pimc_k8() {
        let c = DeterminizedConfig::default();
        assert_eq!(c.worlds, 8);
        assert_eq!(c.mode, DeterminizationMode::Pimc);
        assert!(c.search.simulations > 0);
    }
}
