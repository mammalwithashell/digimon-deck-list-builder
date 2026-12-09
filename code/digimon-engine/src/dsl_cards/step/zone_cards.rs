//! Zone-card multi-pick: pick concrete CARDS across hand / trash / battle-area
//! stacks / link cards in one prompt, then act on the picked list.
//!
//! - `select_zone_cards` — BT26-081 Mervamon ("up to 8 play cost's total worth of
//!   [Iliad] trait cards from your hand or trash",
//!   G-ENGINE-PLAY-COST-BUDGET-FROM-HAND-OR-TRASH) and BT26-102 Seven Code PAD
//!   ("6 [Seven Code] trait Digimon cards from your battle area, link cards or
//!   trash", G-DSL-PLACE-MATERIALS-MULTI-ZONE); binds the picks as a card list.
//! - `return_top_stacked_to_deck` — BT26-060 Chronomon: Destroy Mode ("return the
//!   top 5 stacked cards of 3 of your opponent's Digimon to the top of the deck",
//!   G-ENGINE-RETURN-TOP-N-STACKED-TO-DECK); an ORDERED pick over the cards still
//!   on the field, then the ordered return.
//! - `play_cards_free` / `place_cards_as_bottom_sources` /
//!   `place_cards_as_top_sources` — the synchronous actions
//!   that consume a picked card list.
//!
//! ## Action space
//!
//! Every candidate is encoded in an EXISTING range, so the selection is fully in
//! the 2192-action space and needs no spec change:
//! - hand card `i`  → `PLAY_HAND_START + i`
//! - trash card `i` → `TRASH_EFFECT_START + i`
//! - a card at stack index `s` (top card included) of field `f`
//!   → `encode_source_select(f, s)`
//! - link card `k` of field `f` → `encode_source_select(f, stack_len + k)`
//!
//! `PendingSelection::zone_owner` names whose zones the ids index (absent = the
//! selecting player). The frontend's card-zone picker
//! (`code/frontend/src/utils/cardZoneSelection.ts`) decodes the same ranges.
//!
//! Clone-safe: each decision parks a [`ZoneCardPickState`] data frame
//! (`ResumeFrame::ZoneCardPickStep`); the `PendingSelection` callback is inert.

use std::sync::Arc;

use digimon_dsl::compiled::{CompiledDistinctBy, CompiledPredicate, CompiledStep};
use digimon_dsl::step::ZoneCardZone;

use crate::action::space::{
    encode_source_select, PASS, PLAY_HAND_END, PLAY_HAND_START, TRASH_EFFECT_END,
    TRASH_EFFECT_START,
};
use crate::card_source::CardHandle;
use crate::dsl_cards::binding_ref::{resolve_binding_ref, ResolvedBinding};
use crate::dsl_cards::bindings::Bindings;
use crate::dsl_cards::predicate::{eval_predicate_with_bindings, PredicateSubject};
use crate::dsl_cards::step::selections::run_outer_conts;
use crate::dsl_cards::step::selections::run_tail_preserving_trigger_context;
use crate::dsl_cards::step::StepRuntime;
use crate::effect_context::{DistinctByMode, EffectContext, EffectReadContext};
use crate::enums::{CardSourceRef, GamePhase, PlayerId, StackPosition};
use crate::permanent::PermanentHandle;

/// What a finished zone-card pick does with its picks.
#[derive(Debug, Clone)]
pub(crate) enum ZoneCardTerminal {
    /// Bind the picked cards (in pick order) as a card list, run the tail.
    Bind { bind_as: Option<String> },
    /// Return the picked cards to their owners' decks in pick order (pick 1
    /// ends up topmost of the returned group), then run the tail.
    ReturnToDeck { position: StackPosition },
}

/// In-flight state of a zone-card pick, as data (re-parked once per pick).
#[derive(Debug, Clone)]
pub(crate) struct ZoneCardPickState {
    pub prov: crate::resume::ResumeProvenance,
    pub selecting_player: PlayerId,
    pub previous_phase: GamePhase,
    pub zone_owner: Option<PlayerId>,
    /// Ordered pick (a permutation) rather than a set pick.
    pub ordered: bool,
    /// Candidate cards, fixed at install; each is re-located on every step
    /// (a card that has left its zone is no longer offered).
    pub candidates: Vec<CardHandle>,
    pub picked: Vec<CardHandle>,
    pub min: u8,
    pub max: u8,
    pub optional_zero: bool,
    pub distinct_by: Option<DistinctByMode>,
    /// Remaining "play cost's total worth" budget, if any.
    pub budget: Option<i32>,
    /// Exact total level sum required across picked cards (`BT20-098`).
    pub exact_level_sum: Option<u16>,
    pub prompt: String,
    pub terminal: ZoneCardTerminal,
    pub inner_tail: Arc<Vec<CompiledStep>>,
    pub bindings: Bindings,
    pub runtime: StepRuntime,
    pub trigger_context: Option<crate::trigger_context::TriggerContext>,
    pub outer_conts: Vec<crate::resume::OuterContinuation>,
}

/// The action id a card currently answers to, or `None` if it can't be
/// encoded (or isn't in a pickable zone any more).
pub(crate) fn encode_zone_card(game: &crate::game::Game, card: CardHandle) -> Option<u16> {
    match game.locate_card_source_ref(card)? {
        CardSourceRef::Hand(_, i) => {
            let id = PLAY_HAND_START + i as u16;
            (id < PLAY_HAND_END).then_some(id)
        }
        CardSourceRef::Trash(_, i) => {
            let id = TRASH_EFFECT_START + i as u16;
            (id < TRASH_EFFECT_END).then_some(id)
        }
        CardSourceRef::Material(h, s) if h.index != crate::action::space::BREEDING_TARGET as u8 => {
            encode_source_select(h.index as u16, s as u16)
        }
        CardSourceRef::Link(h, k) => {
            let stack_len = game
                .player(h.player)
                .battle_area
                .get(h.index as usize)?
                .card_sources
                .len();
            encode_source_select(h.index as u16, (stack_len + k) as u16)
        }
        _ => None,
    }
}

fn play_cost_of(game: &crate::game::Game, card: CardHandle) -> i32 {
    game.card_data_for_handle(card)
        .map(|d| d.play_cost as i32)
        .unwrap_or(0)
}

/// Candidate cards for a `select_zone_cards` over `player`'s `zones`.
#[allow(clippy::too_many_arguments)]
fn collect_zone_candidates(
    ctx: &EffectContext<'_>,
    player: PlayerId,
    zones: &[ZoneCardZone],
    filter: &CompiledPredicate,
    exclude: Option<PermanentHandle>,
    bindings: &Bindings,
) -> Vec<CardHandle> {
    let game = &*ctx.game;
    let rctx = EffectReadContext::new(game, ctx.source_card, ctx.source_permanent, ctx.player);
    let matches = |h: CardHandle| {
        eval_predicate_with_bindings(filter, &rctx, PredicateSubject::Card(h), Some(bindings))
    };
    let p = game.player(player);
    let mut out = Vec::new();
    for zone in zones {
        match zone {
            ZoneCardZone::Hand => {
                out.extend(p.hand.iter().map(|c| c.handle()).filter(|h| matches(*h)));
            }
            ZoneCardZone::Trash => {
                out.extend(p.trash.iter().map(|c| c.handle()).filter(|h| matches(*h)));
            }
            ZoneCardZone::BattleArea => {
                for (i, perm) in p.battle_area.iter().enumerate() {
                    let handle = PermanentHandle {
                        player,
                        index: i as u8,
                    };
                    if Some(handle) == exclude || perm.card_sources.is_empty() {
                        continue;
                    }
                    let top = perm.top_card().handle();
                    if matches(top) {
                        out.push(top);
                    }
                }
            }
            ZoneCardZone::LinkCards => {
                // `exclude` only removes the excluded permanent as a
                // battle-area pick; its LINK cards stay eligible (DCGO
                // BT26_102 CanSelectLinkPermanentCondition).
                for perm in p.battle_area.iter() {
                    out.extend(
                        perm.linked_cards
                            .iter()
                            .map(|c| c.handle())
                            .filter(|h| matches(*h)),
                    );
                }
            }
            ZoneCardZone::SelfMaterials => {
                if let Some(source) = ctx.source_permanent {
                    if let Some(perm) = game
                        .player(source.player)
                        .battle_area
                        .get(source.index as usize)
                    {
                        let n = perm.card_sources.len().saturating_sub(1);
                        for src in perm.card_sources.iter().take(n) {
                            if !src.face_down && matches(src.handle()) {
                                out.push(src.handle());
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

fn prov_of(ctx: &EffectContext<'_>) -> crate::resume::ResumeProvenance {
    crate::resume::ResumeProvenance {
        source_card: ctx.source_card,
        source_permanent: ctx.source_permanent,
        source_kind: ctx.source_kind,
        controller: ctx.player,
        override_pin: ctx.override_selecting_player(),
    }
}

/// Handle `select_zone_cards` / `return_top_stacked_to_deck`. Returns `true`
/// when `step` was one of them: the step either parked a selection or ran the
/// captured tail itself, so the caller must stop its loop.
pub(crate) fn try_install(
    step: &CompiledStep,
    tail: &[CompiledStep],
    ctx: &mut EffectContext<'_>,
    bindings: Bindings,
    runtime: &StepRuntime,
) -> bool {
    match step {
        CompiledStep::SelectZoneCards {
            of,
            zones,
            filter,
            min,
            max,
            optional_zero,
            distinct_by,
            play_cost_budget,
            exact_level_sum,
            exclude,
            bind_as,
            prompt,
        } => {
            let player = super::resolve_player(ctx, *of);
            let exclude =
                exclude
                    .as_ref()
                    .and_then(|r| match resolve_binding_ref(r, ctx, &bindings) {
                        Some(ResolvedBinding::Permanent(h)) => Some(h),
                        _ => None,
                    });
            let budget = play_cost_budget.as_ref().map(|f| {
                let target = ctx.source_permanent.unwrap_or(PermanentHandle {
                    player: ctx.player,
                    index: 0,
                });
                crate::dsl_cards::formula_eval::evaluate_with_bindings(
                    f,
                    ctx,
                    target,
                    Some(&bindings),
                )
            });
            let distinct_by = distinct_by.map(|mode| match mode {
                CompiledDistinctBy::CardNumber => DistinctByMode::CardNumber,
                CompiledDistinctBy::Level => DistinctByMode::Level,
                CompiledDistinctBy::Name => DistinctByMode::Name,
                CompiledDistinctBy::Color => DistinctByMode::Color,
            });
            let mut candidates =
                collect_zone_candidates(ctx, player, zones, filter, exclude, &bindings);
            // Distinctness is a matroid constraint: greedily admitting every
            // candidate computes its rank, including multicolor matching.
            // Do not offer an impossible required floor merely because enough
            // physical copies exist.
            let available = if let Some(mode) = distinct_by.filter(|_| *min > 0) {
                let mut unique: Vec<_> = candidates
                    .iter()
                    .copied()
                    .filter(|card| encode_zone_card(ctx.game, *card).is_some())
                    .collect();
                unique.sort_unstable_by_key(|card| card.0);
                unique.dedup();
                let mut admitted = Vec::new();
                for card in unique {
                    if let Some(data) = ctx.game.card_data_for_handle(card) {
                        if mode.admits(&admitted, data) {
                            admitted.push(data);
                        }
                    }
                }
                admitted.len()
            } else {
                candidates.len()
            };
            if available < *min as usize {
                candidates.clear();
            }
            let selecting_player = ctx.override_selecting_player().unwrap_or(ctx.player);
            let state = ZoneCardPickState {
                prov: prov_of(ctx),
                selecting_player,
                previous_phase: ctx.game.current_phase,
                zone_owner: (player != selecting_player).then_some(player),
                ordered: false,
                candidates,
                picked: Vec::new(),
                min: *min,
                max: *max,
                optional_zero: *optional_zero,
                distinct_by,
                budget,
                exact_level_sum: *exact_level_sum,
                prompt: prompt.clone(),
                terminal: ZoneCardTerminal::Bind {
                    bind_as: bind_as.clone(),
                },
                inner_tail: Arc::new(tail.to_vec()),
                bindings,
                runtime: runtime.clone(),
                trigger_context: ctx.game.current_trigger_context.clone(),
                outer_conts: Vec::new(),
            };
            step_or_finish(ctx.game, state);
            true
        }
        CompiledStep::ReturnTopStackedToDeck {
            targets,
            count,
            position,
            prompt,
        } => {
            let targets: Vec<PermanentHandle> = match resolve_binding_ref(targets, ctx, &bindings) {
                Some(ResolvedBinding::Permanent(h)) => vec![h],
                Some(ResolvedBinding::PermanentList(v)) => v,
                _ => Vec::new(),
            };
            let target = ctx.source_permanent.unwrap_or(PermanentHandle {
                player: ctx.player,
                index: 0,
            });
            let count = crate::dsl_cards::formula_eval::evaluate_with_bindings(
                count,
                ctx,
                target,
                Some(&bindings),
            )
            .max(0) as usize;
            let mut cards = Vec::new();
            let mut owner = None;
            for h in targets {
                if stack_return_blocked(ctx, h) {
                    continue;
                }
                let Some(perm) = ctx.game.player(h.player).battle_area.get(h.index as usize) else {
                    continue;
                };
                // Top card included; at least one card always stays.
                let n = count.min(perm.card_sources.len().saturating_sub(1));
                let len = perm.card_sources.len();
                cards.extend(
                    perm.card_sources[len - n..]
                        .iter()
                        .rev()
                        .map(|c| c.handle()),
                );
                owner.get_or_insert(h.player);
            }
            let selecting_player = ctx.override_selecting_player().unwrap_or(ctx.player);
            let state = ZoneCardPickState {
                prov: prov_of(ctx),
                selecting_player,
                previous_phase: ctx.game.current_phase,
                zone_owner: owner.filter(|o| *o != selecting_player),
                ordered: true,
                min: cards.len() as u8,
                max: cards.len() as u8,
                // DCGO asks for the order only when there are 2+ cards.
                picked: if cards.len() == 1 {
                    cards.clone()
                } else {
                    Vec::new()
                },
                candidates: cards,
                optional_zero: false,
                distinct_by: None,
                budget: None,
                exact_level_sum: None,
                prompt: prompt.clone(),
                terminal: ZoneCardTerminal::ReturnToDeck {
                    position: super::map_stack_position(*position),
                },
                inner_tail: Arc::new(tail.to_vec()),
                bindings,
                runtime: runtime.clone(),
                trigger_context: ctx.game.current_trigger_context.clone(),
                outer_conts: Vec::new(),
            };
            step_or_finish(ctx.game, state);
            true
        }
        _ => false,
    }
}

/// `ImmuneFromStackReturnToLibrary` / "can't be affected" (DCGO BT26_060):
/// a permanent that this effect can't affect, or whose cards can't be returned
/// to the deck by this effect's controller, is skipped.
fn stack_return_blocked(ctx: &EffectContext<'_>, target: PermanentHandle) -> bool {
    use crate::replacement::ReplacementCause;
    if !ctx.can_affect_permanent(target) || ctx.stack_return_blocked(target) {
        return true;
    }
    let from_opponent = ctx.player != target.player;
    ctx.game
        .modifiers
        .get(target, crate::enums::ModifierType::CannotBeReturnedToDeck)
        .iter()
        .any(|entry| match entry.cause_filter {
            None => true,
            Some(ReplacementCause::OpponentEffect) => from_opponent,
            Some(ReplacementCause::OwnEffect) => !from_opponent,
            Some(_) => false,
        })
}

fn level_of(game: &crate::game::Game, card: CardHandle) -> Option<u16> {
    game.card_data_for_handle(card)
        .and_then(|d| d.level)
        .map(u16::from)
}

fn can_reach_level_sum(levels: &[u16], target: u16, max_picks: usize) -> bool {
    if target == 0 {
        return true;
    }
    if max_picks == 0 || levels.is_empty() {
        return false;
    }
    let t = target as usize;
    let k = max_picks.min(levels.len());
    // dp[s] = bitmask of reachable counts (or min picks to reach sum s).
    let mut dp = vec![usize::MAX; t + 1];
    dp[0] = 0;
    for &lvl in levels {
        let w = lvl as usize;
        if w == 0 || w > t {
            continue;
        }
        for s in (w..=t).rev() {
            if dp[s - w] < k {
                let next = dp[s - w] + 1;
                if next < dp[s] {
                    dp[s] = next;
                }
            }
        }
    }
    dp[t] <= k
}

/// Live candidates: still locatable, encodable, not yet picked, within budget.
fn live_options(game: &crate::game::Game, state: &ZoneCardPickState) -> Vec<(u16, CardHandle)> {
    let picked_data: Vec<_> = state
        .picked
        .iter()
        .filter_map(|card| game.card_data_for_handle(*card))
        .collect();
    if let Some(target_sum) = state.exact_level_sum {
        let picked_sum: u16 = state
            .picked
            .iter()
            .filter_map(|c| level_of(game, *c))
            .sum();
        if picked_sum >= target_sum {
            return Vec::new();
        }
    }
    let mut options: Vec<_> = state
        .candidates
        .iter()
        .copied()
        .filter(|c| !state.picked.contains(c))
        .filter(|c| {
            state.distinct_by.is_none_or(|mode| {
                game.card_data_for_handle(*c)
                    .is_some_and(|data| mode.admits(&picked_data, data))
            })
        })
        .filter(|c| state.budget.is_none_or(|b| play_cost_of(game, *c) <= b))
        .filter_map(|c| encode_zone_card(game, c).map(|id| (id, c)))
        .collect();
    if let Some(target_sum) = state.exact_level_sum {
        let picked_sum: u16 = state
            .picked
            .iter()
            .filter_map(|c| level_of(game, *c))
            .sum();
        let rem = target_sum.saturating_sub(picked_sum);
        let max_more = usize::from(state.max).saturating_sub(state.picked.len());
        if max_more == 0 {
            return Vec::new();
        }
        let leveled: Vec<(u16, CardHandle, u16)> = options
            .iter()
            .filter_map(|&(id, card)| {
                let lvl = level_of(game, card)?;
                (lvl > 0 && lvl <= rem).then_some((id, card, lvl))
            })
            .collect();
        let mut feasible = Vec::with_capacity(leveled.len());
        for (i, &(id, card, lvl)) in leveled.iter().enumerate() {
            if lvl == rem {
                feasible.push((id, card));
                continue;
            }
            if max_more <= 1 {
                continue;
            }
            let rest: Vec<u16> = leveled
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, &(_, _, l))| l)
                .collect();
            if can_reach_level_sum(&rest, rem - lvl, max_more - 1) {
                feasible.push((id, card));
            }
        }
        return feasible;
    }
    let (Some(mode), Some(budget)) = (state.distinct_by, state.budget) else {
        return options;
    };
    let needed = usize::from(state.min).saturating_sub(state.picked.len());
    if needed <= 1 {
        return options;
    }

    // Restrict completion proofs to the same live, encodable, unpicked pool
    // used by the action mask. Fixed prefix + candidate contracts the
    // distinctness matroid; greedy augmentation by cost is its minimum-cost
    // completion to the required floor. No subset enumeration is needed.
    let mut by_cost: Vec<_> = options
        .iter()
        .filter_map(|(_, card)| {
            game.card_data_for_handle(*card)
                .map(|data| (*card, data, i32::from(data.play_cost)))
        })
        .collect();
    by_cost.sort_unstable_by_key(|(card, _, cost)| (*cost, card.0));
    // A repeated zone in an authored zone list is not a second physical card.
    by_cost.dedup_by_key(|(card, _, _)| *card);
    options.retain(|(_, candidate)| {
        let Some(data) = game.card_data_for_handle(*candidate) else {
            return false;
        };
        let mut prefix = picked_data.clone();
        prefix.push(data);
        let mut remaining = budget - i32::from(data.play_cost);
        let mut added = 1;
        for (card, data, cost) in &by_cost {
            if card == candidate || !mode.admits(&prefix, data) {
                continue;
            }
            if *cost > remaining {
                return false;
            }
            remaining -= *cost;
            prefix.push(*data);
            added += 1;
            if added >= needed {
                return true;
            }
        }
        false
    });
    options
}

/// Park the next decision, or run the terminal when the pick is complete.
fn step_or_finish(game: &mut crate::game::Game, state: ZoneCardPickState) {
    use crate::selection::{PendingSelection, SelectionKind};
    let options = live_options(game, &state);
    let picked = state.picked.len() as u8;
    let exact_met = state.exact_level_sum.is_none_or(|target| {
        let sum: u16 = state.picked.iter().filter_map(|c| level_of(game, *c)).sum();
        sum == target
    });
    let committable = (picked >= state.min && exact_met) || (state.optional_zero && picked == 0);
    if picked >= state.max || options.is_empty() {
        // An all-or-nothing count/sum that can no longer be met pays nothing.
        if !committable {
            let mut state = state;
            state.picked.clear();
            finish(game, state);
            return;
        }
        finish(game, state);
        return;
    }
    let is_optional = committable;
    let mut valid_action_ids: Vec<u16> = options.iter().map(|(id, _)| *id).collect();
    if is_optional {
        valid_action_ids.push(PASS);
    }
    let (phase, kind) = if state.ordered {
        (
            GamePhase::SelectPermutation,
            SelectionKind::OrderedPermutation {
                remaining: options.len() as u8,
            },
        )
    } else if let Some(remaining) = state.budget {
        (
            GamePhase::SelectBudgeted,
            SelectionKind::PlayCostBudget {
                remaining_play_cost: remaining,
                picked,
            },
        )
    } else {
        (
            GamePhase::SelectBudgeted,
            SelectionKind::CountCappedMultiSelect {
                min: state.min,
                max: state.max,
                picked,
                distinct: state.distinct_by.is_some(),
            },
        )
    };
    game.current_phase = phase;
    game.pending_selection = Some(PendingSelection {
        card_choice: None,
        zone_owner: state.zone_owner,
        kind,
        selecting_player: state.selecting_player,
        previous_phase: state.previous_phase,
        valid_action_ids,
        is_optional,
        prompt: state.prompt.clone(),
        effect_choices: None,
        source_card: state.prov.source_card,
        source_permanent: state.prov.source_permanent,
        source_kind: state.prov.source_kind,
        callback: Box::new(|_g, _a| {}),
        on_decline: None,
    });
    game.pending_selection_resume = Some(crate::resume::ResumeStack {
        frames: vec![crate::resume::ResumeFrame::ZoneCardPickStep(state)],
    });
}

/// Resume executor: one pick (or PASS).
pub(crate) fn run_zone_card_pick_step(
    game: &mut crate::game::Game,
    mut state: ZoneCardPickState,
    action_id: u16,
    is_pass: bool,
) {
    if is_pass {
        let picked = state.picked.len() as u8;
        let exact_met = state.exact_level_sum.is_none_or(|target| {
            let sum: u16 = state.picked.iter().filter_map(|c| level_of(game, *c)).sum();
            sum == target
        });
        if !(picked >= state.min && exact_met) && !(state.optional_zero && picked == 0) {
            // PASS is only offered when committable; stay defensive.
            step_or_finish(game, state);
            return;
        }
        finish(game, state);
        return;
    }
    let chosen = live_options(game, &state)
        .into_iter()
        .find(|(id, _)| *id == action_id)
        .map(|(_, c)| c);
    if let Some(card) = chosen {
        if let Some(b) = state.budget.as_mut() {
            *b -= play_cost_of(game, card);
        }
        state.picked.push(card);
    }
    step_or_finish(game, state);
}

fn finish(game: &mut crate::game::Game, state: ZoneCardPickState) {
    let mut ctx = EffectContext::new_with_source_kind_and_override(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
        state.prov.override_pin,
    );
    let mut b = state.bindings;
    match &state.terminal {
        ZoneCardTerminal::Bind { bind_as } => {
            // No picks → the name stays UNBOUND, so `binding_present` reads
            // "nothing was chosen" (an all-or-nothing cost that wasn't paid).
            if let (Some(name), false) = (bind_as, state.picked.is_empty()) {
                b.insert_card_list(name, state.picked.clone());
            }
        }
        ZoneCardTerminal::ReturnToDeck { position } => {
            return_cards_to_deck(&mut ctx, &state.picked, *position);
        }
    }
    run_tail_preserving_trigger_context(
        &mut ctx,
        state.trigger_context,
        &state.inner_tail,
        &mut b,
        &state.runtime,
    );
    run_outer_conts(game, state.outer_conts);
}

/// Move `ordered` cards (pick 1 first) from wherever they are to their
/// owners' decks; pick 1 ends up topmost of the returned group.
fn return_cards_to_deck(
    ctx: &mut EffectContext<'_>,
    ordered: &[CardHandle],
    position: StackPosition,
) {
    let iter: Box<dyn Iterator<Item = &CardHandle>> = match position {
        StackPosition::Top => Box::new(ordered.iter().rev()),
        _ => Box::new(ordered.iter()),
    };
    let mut moved = false;
    let mut added_to_main = false;
    for &card in iter {
        let Some(origin) = ctx.game.locate_card_source_ref(card) else { continue; };
        let Some(mut c) = ctx.game.take_card_by_handle(card) else {
            continue;
        };
        let owner = c.owner;
        let is_egg = c.card_kind(&ctx.game.card_data) == crate::enums::CardKind::DigiEgg;
        let zone = if is_egg { crate::determinize::beliefs::KnowledgeZone::Digitama }
            else { crate::determinize::beliefs::KnowledgeZone::Deck };
        let count = if is_egg { ctx.game.player(owner).digitama_deck.len() } else { ctx.game.player(owner).deck.len() };
        let pin = Some(if position == StackPosition::Top { 0 } else { count });
        match origin {
            CardSourceRef::Hand(viewer, _) => ctx.game.learn_belief_private_card(&c, viewer, zone, pin),
            CardSourceRef::Trash(..) | CardSourceRef::Reveal(..) => ctx.game.learn_belief_card(&c, zone, pin),
            CardSourceRef::Material(..) | CardSourceRef::Link(..) => {
                if c.face_down { ctx.game.learn_belief_private_card(&c, owner, zone, pin); }
                else { ctx.game.learn_belief_card(&c, zone, pin); }
            }
            // Other source kinds have no identity entitlement here. Forget
            // destination ordering conservatively rather than inspecting them.
            _ => ctx.game.shuffle_belief_knowledge(owner, zone),
        }
        let player = ctx.game.player_mut(owner);
        // CR 3-1-3-9-1: returning an egg to "the deck" uses its owner's
        // Digi-Egg deck in the specified order, never the main deck.
        player.put_in_deck_or_digi_egg_deck(c, is_egg, position != StackPosition::Top);
        moved = true;
        added_to_main |= !is_egg;
    }
    if moved {
        let controller = ctx.player;
        if added_to_main { ctx.game.note_effect_deck_add(controller); }
        ctx.game.tick_declarative_effects();
    }
}

/// `play_cards_free` — play the listed hand/trash cards simultaneously, free.
///
/// A single-card play routes through the standard effect-play pipeline
/// (`play_from_hand_free` / `play_from_trash_free_unsuspended`) so `<Assembly>`
/// (CR 4.3 7-3-2-10), `<DigiXros>`, and `WhenWouldPlay` replacements are
/// offered just as on any other effect play (DCGO `PlayCardClass.PlayCard`
/// `CardSources.Count == 1`, `CardController.cs:913-936` — e.g. `BT26-081`
/// Mervamon playing `BT26-073` Aegiochusmon: Dark from hand or trash with
/// Assembly -2). Multi-card plays preserve simultaneous physical entry before
/// play triggers fire (`play_cards_from_zones_free`).
pub(crate) fn play_cards_free(
    ctx: &mut EffectContext<'_>,
    cards: &[CardHandle],
    bindings: &mut Bindings,
) {
    let controller = ctx.player;
    if let [card] = cards {
        let card = *card;
        if !matches!(
            ctx.game.card_kind_for_handle(card),
            Some(crate::enums::CardKind::Digimon) | Some(crate::enums::CardKind::Tamer)
        ) {
            return;
        }
        match ctx.game.locate_card_source_ref(card) {
            Some(CardSourceRef::Hand(p, idx)) if p == controller => {
                if let Some(handle) = ctx.play_from_hand_free(controller, idx) {
                    bindings.record_played(handle);
                }
            }
            Some(CardSourceRef::Trash(p, _)) if p == controller => {
                if let Some(handle) = ctx.play_from_trash_free_unsuspended(card) {
                    bindings.record_played(handle);
                }
            }
            Some(CardSourceRef::Material(h, _)) if h.player == controller => {
                for handle in ctx.game.play_cards_from_zones_free_handles(controller, &[card]) {
                    bindings.record_played(handle);
                }
            }
            _ => {}
        }
        return;
    }
    for handle in ctx.game.play_cards_from_zones_free_handles(controller, cards) {
        bindings.record_played(handle);
    }
}

/// `place_cards_as_bottom_sources` — place each listed card under `target`.
/// Returns the host's handle afterwards (moving a whole battle-area Digimon
/// shifts later permanent indices), or `None` if it left the field.
pub(crate) fn place_cards_as_bottom_sources(
    ctx: &mut EffectContext<'_>, cards: &[CardHandle], target: PermanentHandle, target_binding: Option<String>,
) -> Option<PermanentHandle> {
    let target_anchor=ctx.game.source_move_anchor(target)?;
    let source_anchor=ctx.source_permanent.and_then(|h|ctx.game.source_move_anchor(h));
    let prov=crate::resume::ResumeProvenance {source_card:ctx.source_card,source_permanent:ctx.source_permanent,
        source_kind:ctx.source_kind,controller:ctx.player,override_pin:ctx.override_selecting_player()};
    continue_source_placement_batch(ctx.game,prov,source_anchor,target_anchor,cards.to_vec(),false,target_binding);
    ctx.game.resolve_source_move_anchor(target_anchor,false)
}

/// `place_cards_as_top_sources` — place the listed cards on `target` as its
/// TOP digivolution cards, the list's FIRST card topmost (EX12-018: DCGO
/// reverses the picks before `AddDigivolutionCardsTop`, which inserts each at
/// index 1 under the top card, EX12_018.cs:186-192 / Permanent.cs:1145).
/// Each card goes in directly under the top card, so they are placed LAST card
/// first. Returns the host's handle afterwards, or `None` if it left the field.
pub(crate) fn place_cards_as_top_sources(
    ctx: &mut EffectContext<'_>, cards: &[CardHandle], target: PermanentHandle, target_binding: Option<String>,
) -> Option<PermanentHandle> {
    let target_anchor=ctx.game.source_move_anchor(target)?;
    let source_anchor=ctx.source_permanent.and_then(|h|ctx.game.source_move_anchor(h));
    let prov=crate::resume::ResumeProvenance {source_card:ctx.source_card,source_permanent:ctx.source_permanent,
        source_kind:ctx.source_kind,controller:ctx.player,override_pin:ctx.override_selecting_player()};
    let last_first:Vec<CardHandle>=cards.iter().rev().copied().collect();
    continue_source_placement_batch(ctx.game,prov,source_anchor,target_anchor,last_first,true,target_binding);
    ctx.game.resolve_source_move_anchor(target_anchor,false)
}

pub(crate) fn continue_source_placement_batch(
    game:&mut crate::game::Game, prov:crate::resume::ResumeProvenance,
    source_anchor:Option<(PlayerId,u64)>, target:(PlayerId,u64), cards:Vec<CardHandle>, top:bool, target_binding:Option<String>,
) {
    let mut next=0;
    while game.pending_selection.is_none() && next<cards.len() {
        let Some(host)=game.resolve_source_move_anchor(target,false) else{return;};
        let card=cards[next];next+=1;
        let Some(src)=game.locate_card_source_ref(card) else{continue;};
        let source_permanent=source_anchor.and_then(|a|game.resolve_source_move_anchor(a,false));
        let mut ctx=EffectContext::new_with_source_kind_and_override(game,prov.source_card,source_permanent,
            prov.source_kind,prov.controller,prov.override_pin);
        let _=if top {ctx.place_as_top_source(src,host,false)} else {ctx.place_as_bottom_source(src,host,false)};
    }
    if game.pending_selection.is_some() {
        // Include an empty remainder: it still pins the named target for the outer tail.
        let inner=game.pending_selection_resume.take().expect("field-source movement selections are resumable");
        game.pending_selection_resume=Some(crate::resume::ResumeStack { frames:vec![crate::resume::ResumeFrame::FieldTopSourceBatch {
            inner:Box::new(inner),prov,source_anchor,target,remaining:cards[next..].to_vec(),top,target_binding,outer_conts:Vec::new(),
        }]});
    }
}
