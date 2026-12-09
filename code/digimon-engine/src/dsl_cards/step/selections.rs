//! Selection-step lowering: install a `PendingSelection` with the
//! remainder of the process-step slice as its callback.
//!
//! Phase 2b: `SelectHand`, `SelectTrash`, `SelectOwnPermanent`,
//! `SelectOpponentPermanent`.
//!
//! **Known limitation (Phase 2b):** the `EffectContext::select_*` filter
//! closure is `Fn(&Game, ...) -> bool`, not `Fn(&EffectReadContext, ...)`.
//! Evaluating a `CompiledPredicate` needs the full read-context tuple
//! (`source_card`, `source_permanent`, `player`), so Phase 2b accepts
//! all candidates at install time. Phase 2c widens the filter signature.

use std::sync::Arc;

#[path = "named_materials.rs"]
mod named_materials;

use digimon_dsl::compiled::{
    CompiledBindingRef, CompiledCountBound, CompiledFieldSelector, CompiledPlayerRef,
    CompiledPredicate, CompiledRemainderDestination, CompiledRevealBucket,
    CompiledRevealDestination, CompiledRevealRemainder, CompiledRevealSearchDest,
    CompiledStackPosition, CompiledStep, CompiledZone,
};

use crate::dsl_cards::binding_ref::{resolve_binding_ref, ResolvedBinding};
use crate::dsl_cards::bindings::Bindings;
use crate::dsl_cards::formula_eval;
use crate::dsl_cards::predicate::{eval_predicate, eval_predicate_with_bindings, PredicateSubject};
use crate::dsl_cards::step::{
    drain_or_rewrap_pending_tail, resolve_player, run_steps_with_runtime, StepRuntime,
};
use crate::effect_context::{
    CountCappedZone, DistinctByMode, EffectContext, EffectReadContext, RevealBucketSelection,
};
use crate::enums::{CardKind, GamePhase, PlayerId};
use crate::permanent::PermanentHandle;
use crate::selection::{PendingSelection, SelectionKind};
use crate::trigger_context::TriggerContext;

fn bind_selected_battle_permanent(
    game: &mut crate::game::Game,
    bindings: &mut Bindings,
    name: &str,
    handle: PermanentHandle,
) {
    if game
        .players
        .get(handle.player as usize)
        .and_then(|player| player.battle_area.get(handle.index as usize))
        .is_some()
    {
        let identity = game.capture_digivolve_host_identity(handle);
        bindings.insert_selected_permanent_with_identity(name, handle, identity);
    } else {
        bindings.clear_for_merge(name);
    }
}

fn bind_selected_breeding_permanent(
    game: &mut crate::game::Game, bindings: &mut Bindings, name: &str,
    selected: crate::selection::BreedingPermanentSelectionRef,
) {
    if !game
        .player(selected.player)
        .breeding_area
        .as_ref()
        .and_then(|p| p.card_sources.last())
        .is_some_and(|top| top.handle() == selected.card)
    {
        bindings.clear_for_merge(name);
        return;
    }
    let handle = PermanentHandle {
        player: selected.player, index: crate::action::space::BREEDING_TARGET as u8,
    };
    if let Some(identity) = game.capture_source_play_host_identity(handle) {
        bindings.insert_breeding_permanent_with_identity(name, selected, identity);
    } else {
        bindings.clear_for_merge(name);
    }
}

fn map_distinct_by(d: Option<digimon_dsl::compiled::CompiledDistinctBy>) -> Option<DistinctByMode> {
    use digimon_dsl::compiled::CompiledDistinctBy;
    d.map(|c| match c {
        CompiledDistinctBy::CardNumber => DistinctByMode::CardNumber,
        CompiledDistinctBy::Level => DistinctByMode::Level,
        CompiledDistinctBy::Name => DistinctByMode::Name,
        CompiledDistinctBy::Color => DistinctByMode::Color,
    })
}

fn formula_value(
    formula: &digimon_dsl::compiled::CompiledFormula,
    ctx: &EffectContext<'_>,
    bindings: &Bindings,
) -> i32 {
    let target = ctx.source_permanent.unwrap_or(PermanentHandle {
        player: ctx.player,
        index: u8::MAX,
    });
    formula_eval::evaluate_with_bindings(formula, ctx, target, Some(bindings))
}

fn collect_matching_permanents(
    ctx: &EffectContext<'_>,
    player: u8,
    filter: &CompiledPredicate,
    bindings: Option<&Bindings>,
) -> Vec<PermanentHandle> {
    let read = ctx.as_read();
    let mut handles = Vec::new();
    for index in 0..read.game.player(player).battle_area.len() {
        let handle = PermanentHandle {
            player,
            index: index as u8,
        };
        if eval_predicate_with_bindings(
            filter,
            &read,
            PredicateSubject::Permanent(handle),
            bindings,
        ) {
            handles.push(handle);
        }
    }
    handles
}

fn collect_matching_any_permanents(
    ctx: &EffectContext<'_>,
    excluded: Option<PermanentHandle>,
    filter: &CompiledPredicate,
    bindings: Option<&Bindings>,
) -> Vec<PermanentHandle> {
    let read = ctx.as_read();
    let mut handles = Vec::new();
    for player in 0..read.game.players.len() {
        let player = player as u8;
        for index in 0..read.game.player(player).battle_area.len() {
            let handle = PermanentHandle {
                player,
                index: index as u8,
            };
            if Some(handle) == excluded {
                continue;
            }
            if eval_predicate_with_bindings(
                filter,
                &read,
                PredicateSubject::Permanent(handle),
                bindings,
            ) {
                handles.push(handle);
            }
        }
    }
    handles
}

/// Read a permanent's value in the unit of the given field selector:
/// effective DP for DP selectors, printed play cost for play-cost selectors.
pub(crate) fn field_value(
    game: &crate::game::Game,
    handle: PermanentHandle,
    selector: CompiledFieldSelector,
) -> Option<i32> {
    match selector {
        CompiledFieldSelector::LowestDp | CompiledFieldSelector::HighestDp => {
            game.effective_dp(handle)
        }
        CompiledFieldSelector::LowestPlayCost | CompiledFieldSelector::HighestPlayCost => game
            .player(handle.player)
            .battle_area
            .get(handle.index as usize)
            // DCGO `IsMaxCost`: only a top card WITH a play cost counts (a
            // Token, a DUAL card or an Option has none), so it is neither a
            // highest- nor a lowest-play-cost candidate. Deck audit 2026-11-10.
            .filter(|perm| top_card_has_play_cost(perm, &game.card_data))
            .map(|perm| i32::from(perm.top_card().play_cost(&game.card_data))),
        CompiledFieldSelector::LowestMaterialCount
        | CompiledFieldSelector::LowestMaterialCountRedirection => game
            .player(handle.player)
            .battle_area
            .get(handle.index as usize)
            .map(|perm| perm.card_sources.len().saturating_sub(1) as i32),
    }
}

/// The permanent's top card has a printed play cost (not a Token, DUAL card
/// or Option) — DCGO `CardSource.HasPlayCost` as used by `IsMaxCost`. A Token
/// has none except the few that print one (Diaboromon 14, DCGO
/// `DiaboromonToken.PlayCost`; `TokenDef::play_cost`): a costless token stores
/// 0, a costed one its cost.
pub(crate) fn top_card_has_play_cost(
    perm: &crate::permanent::Permanent,
    card_data: &[crate::card_data::CardData],
) -> bool {
    let top = perm.top_card();
    top.has_play_cost(card_data)
        && (top.card_kind(card_data) != crate::enums::CardKind::Token
            || top.play_cost(card_data) > 0)
}

pub(crate) fn selected_field_extreme(
    game: &crate::game::Game,
    handles: &[PermanentHandle],
    selector: CompiledFieldSelector,
) -> Option<i32> {
    let values = handles
        .iter()
        .filter_map(|h| field_value(game, *h, selector));
    match selector {
        CompiledFieldSelector::LowestDp | CompiledFieldSelector::LowestPlayCost => values.min(),
        CompiledFieldSelector::HighestDp | CompiledFieldSelector::HighestPlayCost => values.max(),
        CompiledFieldSelector::LowestMaterialCount
        | CompiledFieldSelector::LowestMaterialCountRedirection => values.min(),
    }
}

/// Result of resolving an optional `CompiledFieldSelector` over a
/// candidate set. `Exact` carries the extreme value in the selector's
/// own unit (DP or play cost).
#[derive(Clone, Copy)]
enum SelectedField {
    Any,
    Exact(i32),
    None,
}

fn select_field_extreme(
    game: &crate::game::Game,
    handles: &[PermanentHandle],
    selector: Option<CompiledFieldSelector>,
) -> SelectedField {
    match selector {
        None => SelectedField::Any,
        Some(selector) => match selected_field_extreme(game, handles, selector) {
            Some(value) => SelectedField::Exact(value),
            None => SelectedField::None,
        },
    }
}

/// Exact data captured by the compiler's own/opponent field filter.
/// Private fields prevent callers from substituting an opaque predicate.
pub(crate) struct CompiledFieldFilter {
    predicate: CompiledPredicate,
    bindings: Bindings,
    selector: Option<CompiledFieldSelector>,
    selected: SelectedField,
    deletion_payment: bool,
    suspend_payment: bool,
}
impl CompiledFieldFilter {
    pub(crate) fn matches(&self, ctx: &EffectContext<'_>, handle: PermanentHandle) -> bool {
        crate::determinize::context_guard::check_compiled(ctx.game, "compiled_field_filter");
        let read = crate::effect_context::EffectReadContext::new_with_source_kind(
            ctx.game, ctx.source_card, ctx.source_permanent, ctx.source_kind, ctx.player);
        eval_predicate_with_bindings(&self.predicate, &read, PredicateSubject::Permanent(handle), Some(&self.bindings))
            && matches_selected_field(ctx.game, handle, self.selector, self.selected)
            && (!self.deletion_payment || super::deletion_payment::can_pay(&read, handle))
            && (!self.suspend_payment || super::permanent_mutations::can_pay_suspend(&ctx.as_read(), handle))
    }
}

pub(crate) fn is_eligible_field_selector_target(
    game: &crate::game::Game,
    handle: PermanentHandle,
    selector: CompiledFieldSelector,
) -> bool {
    if selector != CompiledFieldSelector::LowestMaterialCountRedirection {
        return true;
    }
    let Some(attacker) = game.live_attack_attacker() else {
        return false;
    };
    let (current, removed) = game.attack_target_for_switch();
    let target = crate::selection::AttackTarget::Digimon(handle);
    (removed || current != target) && game.validate_attack_redirect_target(attacker, target).is_ok()
}

fn matches_selected_field(
    game: &crate::game::Game,
    handle: PermanentHandle,
    selector: Option<CompiledFieldSelector>,
    selected: SelectedField,
) -> bool {
    match selected {
        SelectedField::Any => true,
        SelectedField::Exact(want) => selector
            .filter(|&selector| is_eligible_field_selector_target(game, handle, selector))
            .and_then(|selector| field_value(game, handle, selector))
            .is_some_and(|candidate| candidate == want),
        SelectedField::None => false,
    }
}

pub(crate) fn run_tail_preserving_trigger_context(
    cb_ctx: &mut EffectContext<'_>,
    trigger_context: Option<TriggerContext>,
    tail: &[CompiledStep],
    bindings: &mut Bindings,
    runtime: &StepRuntime,
) {
    crate::determinize::context_guard::check_world_continuation(cb_ctx.game, "run_tail_preserving_trigger_context");
    crate::determinize::context_guard::check_continuation_context(cb_ctx.game, trigger_context.as_ref(), "run_tail_preserving_trigger_context");
    let previous = cb_ctx.game.current_trigger_context.clone();
    let previous_source = (
        cb_ctx.game.effect_source_player,
        cb_ctx.game.effect_source_card,
        cb_ctx.game.effect_source_permanent,
        cb_ctx.game.current_effect_source_kind,
    );
    let previous_permanent = cb_ctx.source_permanent;
    // A typed selection resumes outside run_queued_effect's attribution scope.
    // Restore its captured controller and physical source for movement causes.
    cb_ctx.source_permanent = previous_permanent.and_then(|_| {
        match cb_ctx.game.resolve_provenance_token(cb_ctx.source_card.into()) {
            Some(crate::trigger_context::EventSubject::Permanent(handle)) => Some(handle),
            Some(crate::trigger_context::EventSubject::Card {
                zone: crate::enums::Zone::BattleArea,
                ..
            }) => cb_ctx.game.players.iter().enumerate().find_map(|(player, state)| {
                state.battle_area.iter().enumerate().find_map(|(index, permanent)| {
                    permanent.linked_cards.iter()
                        .any(|card| card.handle() == cb_ctx.source_card)
                        .then_some(PermanentHandle { player: player as u8, index: index as u8 })
                })
            }),
            _ => None,
        }
    });
    cb_ctx.game.effect_source_player = Some(cb_ctx.player);
    cb_ctx.game.effect_source_card = Some(cb_ctx.source_card);
    cb_ctx.game.effect_source_permanent = cb_ctx.source_permanent;
    cb_ctx.game.current_effect_source_kind = Some(cb_ctx.source_kind);
    cb_ctx.game.current_trigger_context = trigger_context;
    run_steps_with_runtime(tail, cb_ctx, bindings, runtime);
    // Overlay this resolution's bindings onto the parked outer tail so
    // binding-gated siblings after a nested select see the pick.
    if !cb_ctx.cost_unpayable {
        crate::dsl_cards::step::drain_dsl_outer_tail_with_bindings(cb_ctx, Some(bindings));
    }
    // Publish the freshest bindings of this resolution for any WRAPPED outer
    // tail (`wrap_pending_selection_with_tail` composed around this callback)
    // â€” its wrap-time snapshot predates the pick this resolution just made.
    // The wrapper clears the channel before invoking us and takes it right
    // after, so the value never leaks across resolutions.
    if cb_ctx.cost_unpayable {
        cb_ctx.game.dsl_clause_aborted = true;
        if let Some((tail, _, _)) = cb_ctx.game.dsl_outer_tail.take() {
            super::cleanup_aborted_steps(cb_ctx.game, &tail);
        }
    } else {
        cb_ctx.game.dsl_resolved_tail_bindings = Some(bindings.clone());
    }
    cb_ctx.game.effect_source_player = previous_source.0;
    cb_ctx.game.effect_source_card = previous_source.1;
    cb_ctx.game.effect_source_permanent = previous_source.2;
    cb_ctx.game.current_effect_source_kind = previous_source.3;
    cb_ctx.source_permanent = previous_permanent;
    cb_ctx.game.current_trigger_context = previous;
}

/// Abandon a failed physical choice without invoking any paid action/tail.
/// Only typed finalizers already present in this continuation release receipts.
pub(crate) fn abandon_owned_choice(game: &mut crate::game::Game, stack: crate::resume::ResumeStack) {
    crate::determinize::context_guard::check_world_continuation(game, "abandon_owned_choice");
    use crate::resume::ResumeFrame;
    fn outer(game: &mut crate::game::Game, conts: Vec<crate::resume::OuterContinuation>) {
        for cont in conts { super::cleanup_aborted_steps(game, &cont.tail); }
    }
    for frame in stack.frames.into_iter().rev() {
        match frame {
            ResumeFrame::RunTail { inner_tail, outer_conts, .. } => {
                super::cleanup_aborted_steps(game, &inner_tail); outer(game, outer_conts);
            }
            ResumeFrame::MultiPickStep(state) => {
                super::cleanup_aborted_steps(game, &state.inner_tail); outer(game, state.outer_conts);
            }
            ResumeFrame::SourceMultiStep(state) => {
                super::cleanup_aborted_steps(game, &state.inner_tail); outer(game, state.outer_conts);
            }
            ResumeFrame::NonDslCountCappedStep(state) => outer(game, state.outer_conts),
            ResumeFrame::FieldTopSourceBatch { inner, outer_conts, .. }
            | ResumeFrame::ReplacementBody { inner, outer_conts }
            | ResumeFrame::DelayCancelAfterSelection { inner, outer_conts, .. }
            | ResumeFrame::DelayHandDigivolveAfterSelection { inner, outer_conts, .. }
            | ResumeFrame::DelayDnaAfterSelection { inner, outer_conts, .. }
            | ResumeFrame::DelayFieldDnaAfterPayment { inner, outer_conts, .. }
            | ResumeFrame::DelayPlayFromHandAfterSelection { inner, outer_conts, .. }
            | ResumeFrame::DelayPlayFromUnionAfterSelection { inner, outer_conts, .. }
            | ResumeFrame::DelayBodyAfterCost { inner, outer_conts, .. } => {
                abandon_owned_choice(game, *inner); outer(game, outer_conts);
            }
            _ => {},
        }
    }
}

/// Coexistence-phase resumable-VM executor (make-engine-cloneable spike,
/// task 0.2). Runs a `ResumeStack` of plain-data frames in place of the legacy
/// `PendingSelection.callback`. Each arm mirrors the corresponding install
/// closure body exactly and reuses `run_tail_preserving_trigger_context`, so a
/// resolved data frame is behaviorally identical to the closure path. Invoked
/// by `resolve_generic_selection` when `Game::pending_selection_resume` is set.
pub(crate) fn run_resume(
    game: &mut crate::game::Game,
    mut stack: crate::resume::ResumeStack,
    action_id: u16,
    is_pass: bool,
) {
    crate::determinize::context_guard::check_world_continuation(game, "run_resume");
    use crate::resume::{ResumeFrame, ResumeSelectKind};
    let Some(frame) = stack.frames.pop() else {
        return;
    };
    match frame {
        ResumeFrame::RunTail {
            prov,
            select_kind,
            bind_as,
            inner_tail,
            outer_conts,
            bindings,
            runtime,
            trigger_context,
            decline,
        } => {
            if is_pass {
                // Decline mirrors each installer's on_decline:
                //   None       â†’ no on_decline installed (e.g. select_security): do nothing.
                //   RunTail{..} â†’ run the decline tail; aborts_clause first sets
                //                 dsl_clause_aborted (G-OPTIONAL-COST-DECLINE-ABORTS-CLAUSE).
                if let crate::resume::ResumeDecline::RunTail {
                    tail,
                    aborts_clause,
                } = decline
                {
                    if aborts_clause {
                        game.dsl_clause_aborted = true;
                    }
                    let mut ctx = EffectContext::new_with_source_kind_and_override(
                        game,
                        prov.source_card,
                        prov.source_permanent,
                        prov.source_kind,
                        prov.controller,
                        prov.override_pin,
                    );
                    let mut b = bindings.clone();
                    run_tail_preserving_trigger_context(
                        &mut ctx,
                        trigger_context,
                        &tail,
                        &mut b,
                        &runtime,
                    );
                    // Nested-composition: an interrupt's outer clause may have
                    // wrapped its tail onto this (resume-driven) select. Run it
                    // after the decline tail, exactly as the wrapped on_decline
                    // closure did (cost-declined â†’ dsl_clause_aborted is set, so
                    // drain_or_rewrap's run_steps short-circuits the outer tail).
                    run_outer_conts(ctx.game, outer_conts);
                }
                // ResumeDecline::None mirrors a select with no on_decline: PASS
                // runs nothing, so the outer conts are dropped (parity).
                return;
            }
            match select_kind {
                ResumeSelectKind::Hand { of_player } => {
                    let hand_index =
                        action_id.saturating_sub(crate::action::space::PLAY_HAND_START) as usize;
                    // Target tracking (mirrors `ctx.select_hand`'s wrapper).
                    if let Some(card) = game.player(of_player).hand.get(hand_index) {
                        let tid = card.card_id(&game.card_data).to_string();
                        let tname = card.card_name(&game.card_data).to_string();
                        crate::effect_context::selections::push_effect_target(
                            game,
                            prov.controller,
                            prov.source_card,
                            tid,
                            tname,
                        );
                    }
                    let mut ctx = EffectContext::new_with_source_kind_and_override(
                        game,
                        prov.source_card,
                        prov.source_permanent,
                        prov.source_kind,
                        prov.controller,
                        prov.override_pin,
                    );
                    let mut b = bindings;
                    if let Some(name) = &bind_as {
                        let pin = ctx
                            .game
                            .player(of_player)
                            .hand
                            .get(hand_index)
                            .map(|card| card.handle());
                        b.insert_hand_index_pinned(name, of_player, hand_index as u16, pin);
                    }
                    run_tail_preserving_trigger_context(
                        &mut ctx,
                        trigger_context,
                        &inner_tail,
                        &mut b,
                        &runtime,
                    );
                }
                ResumeSelectKind::Trash { of_player } => {
                    let trash_index =
                        action_id.saturating_sub(crate::action::space::TRASH_EFFECT_START) as usize;
                    // Target tracking (mirrors `ctx.select_trash`'s wrapper).
                    if let Some(card) = game.player(of_player).trash.get(trash_index) {
                        let tid = card.card_id(&game.card_data).to_string();
                        let tname = card.card_name(&game.card_data).to_string();
                        crate::effect_context::selections::push_effect_target(
                            game,
                            prov.controller,
                            prov.source_card,
                            tid,
                            tname,
                        );
                    }
                    let pinned = game
                        .player(of_player)
                        .trash
                        .get(trash_index)
                        .map(|c| c.handle());
                    let mut ctx = EffectContext::new_with_source_kind_and_override(
                        game,
                        prov.source_card,
                        prov.source_permanent,
                        prov.source_kind,
                        prov.controller,
                        prov.override_pin,
                    );
                    let mut b = bindings;
                    if let Some(name) = &bind_as {
                        b.insert_trash_index_pinned(name, of_player, trash_index as u16, pinned);
                    }
                    run_tail_preserving_trigger_context(
                        &mut ctx,
                        trigger_context,
                        &inner_tail,
                        &mut b,
                        &runtime,
                    );
                }
                ResumeSelectKind::FieldPermanent { of_player, post } => {
                    let offset = action_id.saturating_sub(crate::action::space::ATTACK_START);
                    let target_index = (offset % crate::action::space::TARGETS_PER_ATTACKER) as u8;
                    let h = crate::permanent::PermanentHandle {
                        player: of_player,
                        index: target_index,
                    };
                    // Target tracking (mirrors install_field_selection's wrapper).
                    if let Some(perm) = game
                        .player(of_player)
                        .battle_area
                        .get(target_index as usize)
                    {
                        let top = perm.top_card();
                        let tid = top.card_id(&game.card_data).to_string();
                        let tname = top.card_name(&game.card_data).to_string();
                        crate::effect_context::selections::push_effect_target(
                            game,
                            prov.controller,
                            prov.source_card,
                            tid,
                            tname,
                        );
                    }
                    // Mirror install_field_selection's effect_source_player scoping.
                    let previous_effect_source = game.effect_source_player;
                    game.effect_source_player = Some(prov.controller);
                    let mut ctx = EffectContext::new_with_source_kind_and_override(
                        game,
                        prov.source_card,
                        prov.source_permanent,
                        prov.source_kind,
                        prov.controller,
                        prov.override_pin,
                    );
                    let mut b = bindings;
                    if let Some(name) = &bind_as {
                        bind_selected_battle_permanent(ctx.game, &mut b, name, h);
                    }
                    match post {
                        None => {
                            run_tail_preserving_trigger_context(
                                &mut ctx,
                                trigger_context,
                                &inner_tail,
                                &mut b,
                                &runtime,
                            );
                        }
                        Some(
                            crate::resume::FieldPermanentPostAction::TrashBottomFaceDownSourcesPick {
                                remaining,
                                picked,
                            },
                        ) => {
                            // One pick of the multi-card face-down cost (mirrors
                            // install_trash_n_bottom_face_down_sources_under_tamers'
                            // callback): record it, then park the next pick or
                            // trash every chosen card as ONE event (Â§15-5-2) and
                            // run the cost-gated tail. A next pick is composed
                            // onto by `outer_conts` below, like the
                            // SelectAndTrashLinkCard second pick.
                            advance_trash_n_bottom_face_down_pick(
                                &mut ctx,
                                of_player,
                                remaining,
                                picked,
                                h,
                                inner_tail.clone(),
                                b,
                                runtime.clone(),
                                trigger_context,
                            );
                        }
                        Some(
                            crate::resume::FieldPermanentPostAction::TrashBottomFaceDownSource,
                        ) => {
                            // Cost post-action (mirrors
                            // install_trash_bottom_face_down_source_under_tamer's
                            // callback): trash the picked Tamer's bottom face-down
                            // source, then run the tail ONLY if the cost was paid.
                            // The trash's synchronous drain may park a nested
                            // selection; run_tail_preserving_trigger_context then
                            // re-parks the remainder via park_pending_selection_tail
                            // (identical to the closure path).
                            let trashed = ctx.trash_bottom_face_down_source(h);
                            debug_assert!(
                                trashed,
                                "trash_bottom_face_down_source_under_tamer: the pick \
                                 offered a Tamer with no face-down card it can trash \
                                 (face_down_cards_under) â€” filter and action have desynced"
                            );
                            if trashed {
                                run_tail_preserving_trigger_context(
                                    &mut ctx,
                                    trigger_context,
                                    &inner_tail,
                                    &mut b,
                                    &runtime,
                                );
                            }
                        }
                        Some(crate::resume::FieldPermanentPostAction::AbsorbStandingAsLink {
                            source,
                        }) => {
                            // Mirror try_run_relink's host callback: absorb the
                            // effect's own standing source permanent onto the
                            // picked host (`h`) as a link card. The absorb drains
                            // (OnDigivolutionCardTrashed/OnLinkedCardTrashed/OnLink)
                            // â€” NOT atomic; the empty inner_tail is a no-op and the
                            // dispatcher tail (wrapped as outer_conts) composes onto
                            // any nested park via run_outer_conts. No bind. At the
                            // host's link limit with a choice, the Â§4-9-5 pick parks
                            // first and the absorb runs after it (the outer conts
                            // compose onto that frame the same way).
                            let chooser = ctx.player;
                            ctx.game.link_standing_digimon_by_effect(chooser, source, h);
                            run_tail_preserving_trigger_context(
                                &mut ctx,
                                trigger_context,
                                &inner_tail,
                                &mut b,
                                &runtime,
                            );
                        }
                        Some(crate::resume::FieldPermanentPostAction::SelectAndTrashLinkCard {
                            optional,
                        }) => {
                            // G-DSL-LINK-TRASH-AS-COST (BT25-073): the first pick
                            // chose one of the controller's Digimon with â‰¥1 link
                            // card (`h`). Install the SECOND selection over ITS
                            // link cards, carrying `inner_tail` as the cost-gated
                            // tail. The installer parks a
                            // `TrashLinkCardOfDigimonSelection` frame; the frame's
                            // own `outer_conts` compose onto that nested park via
                            // `run_outer_conts` below (empty `outer_conts` passed
                            // here â€” identical to the closure path).
                            install_link_card_trash_second_selection(
                                &mut ctx,
                                h,
                                optional,
                                inner_tail.clone(),
                                b.clone(),
                                runtime.clone(),
                                trigger_context.clone(),
                                Vec::new(),
                            );
                        }
                        Some(
                            crate::resume::FieldPermanentPostAction::SelectAndTrashStackOption {
                                optional,
                            },
                        ) => {
                            // G-DSL-TRASH-OPTION-FROM-SOURCES-AS-COST (BT25-085):
                            // the first pick chose one of the controller's Digimon
                            // whose digivolution/link cards carry an Option (`h`).
                            // Install the SECOND selection over the UNION of ITS
                            // digivolution-source Options + link-card Options,
                            // carrying `inner_tail` as the cost-gated tail. Mirrors
                            // the `SelectAndTrashLinkCard` arm.
                            install_stack_option_trash_second_selection(
                                &mut ctx,
                                h,
                                optional,
                                inner_tail.clone(),
                                b.clone(),
                                runtime.clone(),
                                trigger_context.clone(),
                                Vec::new(),
                            );
                        }
                    }
                    ctx.game.effect_source_player = previous_effect_source;
                }
                ResumeSelectKind::Security { of_player, post } => {
                    let base = if of_player == prov.controller {
                        crate::action::space::SEL_MY_SECURITY_START
                    } else {
                        crate::action::space::SEL_OPP_SECURITY_START
                    };
                    let index = match game.resolved_card_choice.take() {
                        Some(crate::owned_card_choice::ResolvedCardChoice::Security {owner, index, ..})
                            if owner == of_player => index,
                        Some(_) => return,
                        None => action_id.saturating_sub(base) as usize,
                    };
                    // Target tracking (mirrors `ctx.select_security`'s wrapper).
                    if let Some(card) = game.player(of_player).security.get(index) {
                        let tid = card.card_id(&game.card_data).to_string();
                        let tname = card.card_name(&game.card_data).to_string();
                        crate::effect_context::selections::push_effect_target(
                            game,
                            prov.controller,
                            prov.source_card,
                            tid,
                            tname,
                        );
                    }
                    let mut ctx = EffectContext::new_with_source_kind_and_override(
                        game,
                        prov.source_card,
                        prov.source_permanent,
                        prov.source_kind,
                        prov.controller,
                        prov.override_pin,
                    );
                    let mut b = bindings;
                    match post {
                        None => {
                            if let Some(name) = &bind_as {
                                if let Some(card) = ctx.game.player(of_player).security.get(index) {
                                    b.insert_card(name, card.handle());
                                }
                            }
                        }
                        Some(crate::resume::SecurityPostAction::AddTopToHand) => {
                            // New owned pages resolve the pinned physical top only;
                            // their snapshot guard rejects stale pages before resume.
                            // Keep the historical data-only post action for old frames.
                            ctx.add_top_security_to_hand(of_player);
                        }
                    }
                    run_tail_preserving_trigger_context(
                        &mut ctx,
                        trigger_context,
                        &inner_tail,
                        &mut b,
                        &runtime,
                    );
                }
                ResumeSelectKind::BreedingPermanent { of_player, card } => {
                    let selection_ref = crate::selection::BreedingPermanentSelectionRef {
                        player: of_player,
                        card,
                    };
                    if let Some(cd) = game.card_data_for_handle(card) {
                        let (tid, tname) = (cd.card_id.clone(), cd.card_name.clone());
                        crate::effect_context::selections::push_effect_target(
                            game,
                            prov.controller,
                            prov.source_card,
                            tid,
                            tname,
                        );
                    }
                    let mut ctx = EffectContext::new_with_source_kind_and_override(
                        game,
                        prov.source_card,
                        prov.source_permanent,
                        prov.source_kind,
                        prov.controller,
                        prov.override_pin,
                    );
                    let mut b = bindings;
                    if let Some(name) = &bind_as {
                        bind_selected_breeding_permanent(ctx.game, &mut b, name, selection_ref);
                    }
                    run_tail_preserving_trigger_context(
                        &mut ctx,
                        trigger_context,
                        &inner_tail,
                        &mut b,
                        &runtime,
                    );
                }
                ResumeSelectKind::AnyPermanent { candidates } => {
                    // Both-battle-area domain: resolve by linear search over the
                    // captured candidates (mirrors install_select_any_permanent).
                    let Some((_, handle)) = candidates
                        .iter()
                        .find(|(candidate_action, _)| *candidate_action == action_id)
                        .copied()
                    else {
                        return;
                    };
                    let mut ctx = EffectContext::new_with_source_kind_and_override(
                        game,
                        prov.source_card,
                        prov.source_permanent,
                        prov.source_kind,
                        prov.controller,
                        prov.override_pin,
                    );
                    let mut b = bindings;
                    if let Some(name) = &bind_as {
                        bind_selected_battle_permanent(ctx.game, &mut b, name, handle);
                    }
                    run_tail_preserving_trigger_context(
                        &mut ctx,
                        trigger_context,
                        &inner_tail,
                        &mut b,
                        &runtime,
                    );
                }
                ResumeSelectKind::Reveal { route } => {
                    let index =
                        action_id.saturating_sub(crate::action::space::SEL_REVEAL_START) as usize;
                    // Resolve the picked handle BEFORE routing moves it out of the
                    // reveal pool (choose_from_reveal). Stale index â†’ skip bind +
                    // route, matching the legacy callbacks' 2b/2c convention.
                    let picked = game.revealed_cards.get(index).map(|c| c.handle());
                    // Target tracking (mirrors ctx.select_reveal's wrapper).
                    if let Some(card) = game.revealed_cards.get(index) {
                        let tid = card.card_id(&game.card_data).to_string();
                        let tname = card.card_name(&game.card_data).to_string();
                        crate::effect_context::selections::push_effect_target(
                            game,
                            prov.controller,
                            prov.source_card,
                            tid,
                            tname,
                        );
                    }
                    let mut ctx = EffectContext::new_with_source_kind_and_override(
                        game,
                        prov.source_card,
                        prov.source_permanent,
                        prov.source_kind,
                        prov.controller,
                        prov.override_pin,
                    );
                    let mut b = bindings;
                    if let Some(handle) = picked {
                        if let Some(name) = &bind_as {
                            b.insert_card(name, handle);
                        }
                        // choose_from_reveal: route the picked card to its
                        // destination (mirrors the closure's route_chosen_reveal).
                        if let Some(route) = &route {
                            route_chosen_reveal(
                                &mut ctx,
                                route.target_player,
                                handle,
                                &route.destination,
                                route.target_permanent,
                            );
                        }
                    }
                    run_tail_preserving_trigger_context(
                        &mut ctx,
                        trigger_context,
                        &inner_tail,
                        &mut b,
                        &runtime,
                    );
                }
                ResumeSelectKind::Material { perm } => {
                    let original_perm = perm;
                    let (perm, source_idx) = match game.resolved_card_choice.take() {
                        Some(crate::owned_card_choice::ResolvedCardChoice::Source {host, index, ..}) => (host, index),
                        Some(_) => return,
                        None => {
                            let Some((_, base)) = crate::effect_context::selections::material_zone_geometry(game, perm)
                                else { return; };
                            (perm, action_id.saturating_sub(base) as usize)
                        }
                    };
                    // Target tracking (mirrors ctx.select_material's battle-area lookup).
                    if let Some(card) = crate::effect_context::selections::material_carrier_permanent(game, perm)
                        .and_then(|p| p.card_sources.get(source_idx))
                    {
                        let tid = card.card_id(&game.card_data).to_string();
                        let tname = card.card_name(&game.card_data).to_string();
                        crate::effect_context::selections::push_effect_target(
                            game,
                            prov.controller,
                            prov.source_card,
                            tid,
                            tname,
                        );
                    }
                    let mut ctx = EffectContext::new_with_source_kind_and_override(
                        game,
                        prov.source_card,
                        if prov.source_permanent == Some(original_perm) { Some(perm) } else { prov.source_permanent },
                        prov.source_kind,
                        prov.controller,
                        prov.override_pin,
                    );
                    let mut b = bindings;
                    if prov.source_permanent == Some(original_perm) {
                        if let Some(identity) = ctx.game.capture_source_play_host_identity(perm) {
                            let key = crate::dsl_cards::binding_ref::source_carrier_pin_key(prov.source_card);
                            if perm.index == crate::action::space::BREEDING_TARGET as u8 {
                                if let Some(top) = ctx.game.player(perm.player).breeding_area.as_ref().map(|p|p.top_card().handle()) {
                                    b.insert_breeding_permanent_with_identity(&key,
                                        crate::selection::BreedingPermanentSelectionRef {player: perm.player, card: top}, identity);
                                }
                            } else { b.insert_selected_permanent_with_identity(&key, perm, identity); }
                        }
                    }
                    if let Some(name) = &bind_as {
                        // material_carrier_permanent branches battle vs breeding.
                        if let Some(card) =
                            crate::effect_context::selections::material_carrier_permanent(
                                ctx.game, perm,
                            )
                            .and_then(|p| p.card_sources.get(source_idx))
                        {
                            b.insert_card(name, card.handle());
                        }
                    }
                    run_tail_preserving_trigger_context(
                        &mut ctx,
                        trigger_context,
                        &inner_tail,
                        &mut b,
                        &runtime,
                    );
                }
                ResumeSelectKind::SourcePrefixHost(state) => {
                    let previous = std::mem::replace(
                        &mut game.current_trigger_context,
                        trigger_context.clone(),
                    );
                    {
                        let mut ctx = EffectContext::new_with_source_kind_and_override(
                            game,
                            prov.source_card,
                            prov.source_permanent,
                            prov.source_kind,
                            prov.controller,
                            prov.override_pin,
                        );
                        super::source_prefix_payment::select_host(
                            &mut ctx,
                            state,
                            action_id,
                            inner_tail.to_vec(),
                            bindings,
                            runtime,
                        );
                    }
                    game.current_trigger_context = previous;
                }
                ResumeSelectKind::SourcePrefixCount { mut page, state } => {
                    let Some(crate::count_choice::CountChoiceOperation::Commit(value)) =
                        page.resolve(action_id)
                    else {
                        game.dsl_clause_aborted = true;
                        return;
                    };
                    let previous = std::mem::replace(
                        &mut game.current_trigger_context,
                        trigger_context.clone(),
                    );
                    let success = {
                        let mut ctx = EffectContext::new_with_source_kind_and_override(
                            game,
                            prov.source_card,
                            prov.source_permanent,
                            prov.source_kind,
                            prov.controller,
                            prov.override_pin,
                        );
                        let success = super::source_prefix_payment::commit(&mut ctx, &state, value);
                        if !success {
                            ctx.cost_unpayable = true;
                            ctx.game.dsl_clause_aborted = true;
                        } else {
                            let mut b = bindings;
                            run_tail_preserving_trigger_context(
                                &mut ctx,
                                trigger_context,
                                &inner_tail,
                                &mut b,
                                &runtime,
                            );
                        }
                        success
                    };
                    game.current_trigger_context = previous;
                    if !success {
                        return;
                    }
                }
                ResumeSelectKind::DeDigivolveCount { mut page, state } => {
                    // Â§16-12-1: trash the declared number from the top, then
                    // continue the clause. G-DEDIGIVOLVE-NO-DECLARATION.
                    let Some(crate::count_choice::CountChoiceOperation::Commit(value)) =
                        page.resolve(action_id)
                    else {
                        game.dsl_clause_aborted = true;
                        return;
                    };
                    let previous = std::mem::replace(
                        &mut game.current_trigger_context,
                        trigger_context.clone(),
                    );
                    let previous_source = game.effect_source_player.replace(prov.controller);
                    game.de_digivolve_commit_declared(&state, value.declared);
                    game.effect_source_player = previous_source;
                    {
                        let mut ctx = EffectContext::new_with_source_kind_and_override(
                            game,
                            prov.source_card,
                            prov.source_permanent,
                            prov.source_kind,
                            prov.controller,
                            prov.override_pin,
                        );
                        let mut b = bindings;
                        run_tail_preserving_trigger_context(
                            &mut ctx,
                            trigger_context,
                            &inner_tail,
                            &mut b,
                            &runtime,
                        );
                    }
                    game.current_trigger_context = previous;
                }
                ResumeSelectKind::CountChoice(mut page) => {
                    let Some(crate::count_choice::CountChoiceOperation::Commit(value)) =
                        page.resolve(action_id)
                    else {
                        game.dsl_clause_aborted = true;
                        return;
                    };
                    let Ok(count) = i64::try_from(value.declared) else {
                        game.dsl_clause_aborted = true;
                        return;
                    };
                    let mut ctx = EffectContext::new_with_source_kind_and_override(
                        game,
                        prov.source_card,
                        prov.source_permanent,
                        prov.source_kind,
                        prov.controller,
                        prov.override_pin,
                    );
                    let mut b = bindings;
                    if let Some(name) = &bind_as {
                        b.insert_literal(name, count);
                    }
                    run_tail_preserving_trigger_context(
                        &mut ctx,
                        trigger_context,
                        &inner_tail,
                        &mut b,
                        &runtime,
                    );
                }
                ResumeSelectKind::EffectChoice { post } => {
                    // "choose one": action_id - HAND_EFFECT_START â†’ label index.
                    let choice_index =
                        action_id.saturating_sub(crate::action::space::HAND_EFFECT_START) as usize;
                    let mut ctx = EffectContext::new_with_source_kind_and_override(
                        game,
                        prov.source_card,
                        prov.source_permanent,
                        prov.source_kind,
                        prov.controller,
                        prov.override_pin,
                    );
                    let mut b = bindings;
                    match post {
                        None => {
                            // Plain choice: bind the index then run inner_tail
                            // (mirrors ctx.select_effect_choice's callback).
                            if let Some(name) = &bind_as {
                                b.insert_literal(name, choice_index as i64);
                            }
                            run_tail_preserving_trigger_context(
                                &mut ctx,
                                trigger_context,
                                &inner_tail,
                                &mut b,
                                &runtime,
                            );
                        }
                        Some(crate::resume::EffectChoicePostAction::OrderRemainder {
                            positions,
                            player,
                        }) => {
                            // Multi-destination order_remainder: map the chosen
                            // index â†’ deck position, then chain into the
                            // already-flipped permutation installer (which parks
                            // its own PermutationStep). Frame-installs-frame: we
                            // do NOT run inner_tail here â€” it becomes the
                            // permutation's tail. Mirrors install_order_remainder's
                            // select_effect_choice callback, including the
                            // scoped trigger context. outer_conts
                            // thread onto the permutation frame via the shared
                            // run_outer_conts below.
                            let Some(position) = positions.get(choice_index).copied() else {
                                return;
                            };
                            // The newly parked permutation must capture the authored
                            // event, while this choice restores its caller's scope.
                            let previous = std::mem::replace(
                                &mut ctx.game.current_trigger_context,
                                trigger_context,
                            );
                            let _ = install_remainder_permutation_with_tail(
                                &mut ctx,
                                player,
                                position,
                                (*inner_tail).clone(),
                                b,
                                runtime,
                            );
                            ctx.game.current_trigger_context = previous;
                        }
                        Some(crate::resume::EffectChoicePostAction::RunTailBranch { branches }) => {
                            let Some(branch) = branches.get(choice_index) else {
                                return;
                            };
                            run_tail_preserving_trigger_context(
                                &mut ctx,
                                trigger_context,
                                branch,
                                &mut b,
                                &runtime,
                            );
                        }
                    }
                }
                ResumeSelectKind::DnaPairLeft {
                    candidates,
                    right_filter,
                    bind_right_as,
                    right_prompt,
                    optional,
                } => {
                    // Resolve the LEFT pick (mirrors install_select_dna_pair's
                    // left callback), bind it, then chain into the already-flipped
                    // install_select_any_permanent for the RIGHT pick (excluding
                    // left). That parks an AnyPermanent frame whose tail is this
                    // frame's inner_tail. We do NOT run inner_tail here. The shared
                    // run_outer_conts after this match transfers any outer_conts
                    // onto the right frame (via drain_or_rewrap_pending_tail).
                    let Some((_, left)) = candidates
                        .iter()
                        .find(|(candidate_action, _)| *candidate_action == action_id)
                        .copied()
                    else {
                        return;
                    };
                    let mut ctx = EffectContext::new_with_source_kind_and_override(
                        game,
                        prov.source_card,
                        prov.source_permanent,
                        prov.source_kind,
                        prov.controller,
                        prov.override_pin,
                    );
                    let mut b = bindings;
                    if let Some(name) = &bind_as {
                        bind_selected_battle_permanent(ctx.game, &mut b, name, left);
                    }
                    install_select_any_permanent(
                        &mut ctx,
                        right_filter,
                        Some(left),
                        None,
                        Some(bind_right_as),
                        right_prompt,
                        optional,
                        false,
                        (*inner_tail).clone(),
                        b,
                        runtime,
                        false,
                    );
                }
                ResumeSelectKind::UnionZone {
                    of_player,
                    candidates,
                } => {
                    // The owner resolves physical identity and rebases its origin
                    // before the cloneable frame binds the card and runs its tail.
                    let resolved = game.resolved_card_choice.take().and_then(|choice| choice.union_ref())
                        .map(|(_, card, origin)| (card, origin))
                        // Directly-constructed legacy data frames remain supported;
                        // production installers always own a complete physical page.
                        .or_else(|| candidates.iter().find(|(id, _, _)| *id == action_id)
                            .map(|(_, card, origin)| (*card, *origin)));
                    let Some((handle, origin)) = resolved else { return; };
                    let mut ctx = EffectContext::new_with_source_kind_and_override(
                        game,
                        prov.source_card,
                        prov.source_permanent,
                        prov.source_kind,
                        prov.controller,
                        prov.override_pin,
                    );
                    let mut b = bindings;
                    if let Some(name) = &bind_as {
                        b.insert_union_card(name, handle, origin, of_player);
                    }
                    run_tail_preserving_trigger_context(
                        &mut ctx,
                        trigger_context,
                        &inner_tail,
                        &mut b,
                        &runtime,
                    );
                }
                ResumeSelectKind::AttackTarget { attacker } => {
                    // Mirror select_redirect_attack_target's callback: decode the
                    // chosen attack target, validate the redirect, and substitute
                    // it (reason EffectRedirect(source_card)). The substitution
                    // fires OnAttackTargetChange + drains (NOT atomic) â€” a nested
                    // park threads via the empty inner_tail + run_outer_conts
                    // (below), exactly as the wrapped accept closure did.
                    let (decoded_attacker, decoded_target) =
                        crate::action::space::decode_attack(action_id);
                    if decoded_attacker as u8 == attacker.index {
                        let opponent = game.next_clockwise(attacker.player);
                        let target = if decoded_target == crate::action::space::SECURITY_TARGET {
                            crate::selection::AttackTarget::Player(opponent)
                        } else {
                            crate::selection::AttackTarget::Digimon(
                                crate::permanent::PermanentHandle {
                                    player: opponent,
                                    index: decoded_target as u8,
                                },
                            )
                        };
                        if game
                            .validate_attack_redirect_target(attacker, target)
                            .is_ok()
                        {
                            game.apply_attack_target_substitution_with_reason(
                                target,
                                crate::trigger_context::AttackTargetChangeReason::EffectRedirect(
                                    Some(prov.source_card),
                                ),
                            );
                        }
                    }
                    let mut ctx = EffectContext::new_with_source_kind_and_override(
                        game,
                        prov.source_card,
                        prov.source_permanent,
                        prov.source_kind,
                        prov.controller,
                        prov.override_pin,
                    );
                    let mut b = bindings;
                    run_tail_preserving_trigger_context(
                        &mut ctx,
                        trigger_context,
                        &inner_tail,
                        &mut b,
                        &runtime,
                    );
                }
                ResumeSelectKind::BeginAttack {
                    attacker,
                    without_suspending,
                    ignore_summoning_sickness,
                    optional,
                    cost_upgrade,
                } => {
                    // Mirror may_attack_now_*'s callback: decode the chosen target,
                    // then begin_attack_open. That STARTS the attack sub-machine
                    // (counter/block/alliance interrupts), which may park a nested
                    // selection â€” threaded via the empty inner_tail + run_outer_conts
                    // (below), exactly as the wrapped accept closure did.
                    if let Some(target) = game.decode_effect_attack_target(attacker, action_id) {
                        let _ = game.begin_attack_open(crate::combat::AttackOpen {
                            attacker,
                            initiator: crate::combat::AttackInitiator::Effect {
                                source: Some(prov.source_card),
                                optional,
                            },
                            suspend_attacker: !without_suspending,
                            ignore_summoning_sickness,
                            target_constraint: crate::combat::TargetConstraint::Forced(target),
                            allow_cancel: optional,
                            cost_upgrade,
                        });
                    }
                    let mut ctx = EffectContext::new_with_source_kind_and_override(
                        game,
                        prov.source_card,
                        prov.source_permanent,
                        prov.source_kind,
                        prov.controller,
                        prov.override_pin,
                    );
                    let mut b = bindings;
                    run_tail_preserving_trigger_context(
                        &mut ctx,
                        trigger_context,
                        &inner_tail,
                        &mut b,
                        &runtime,
                    );
                }
            }
            // Nested-composition: run any outer-clause tails that were wrapped
            // onto this resume-driven select (see `OuterContinuation`). Runs
            // after the inner tail, mirroring the wrapped accept closure.
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::MultiPickStep(state) => {
            run_multipick_step(game, state, action_id, is_pass);
        }
        ResumeFrame::PermutationStep(state) => {
            run_permutation_step(game, state, action_id);
        }
        ResumeFrame::BudgetStep(state) => {
            run_budget_step(game, state, action_id, is_pass);
        }
        ResumeFrame::SourceMultiStep(state) => {
            run_source_multi_step(game, state, action_id, is_pass);
        }
        ResumeFrame::CountCappedPermanentsStep(state) => {
            run_count_capped_permanent_step(game, state, action_id, is_pass);
        }
        ResumeFrame::PerColorDeleteStep(state) => {
            run_per_color_delete_step(game, state, action_id, is_pass);
        }
        ResumeFrame::NonDslCountCappedStep(state) => {
            run_non_dsl_count_capped_step(game, state, action_id, is_pass);
        }
        ResumeFrame::RevealBucketStep(state) => {
            run_reveal_bucket_step(game, state, action_id, is_pass);
        }
        ResumeFrame::UseOptionFromHandStep(state) => {
            run_use_option_from_hand_step(game, state, action_id, is_pass);
        }
        ResumeFrame::UseOptionFromTrashStep(state) => {
            run_use_option_from_trash_step(game, state, action_id, is_pass);
        }
        ResumeFrame::LinkPickStep(state) => {
            crate::dsl_cards::step::link_cards::run_link_pick_step(game, state, action_id, is_pass);
        }
        ResumeFrame::ZoneCardPickStep(state) => {
            crate::dsl_cards::step::zone_cards::run_zone_card_pick_step(
                game, state, action_id, is_pass,
            );
        }
        ResumeFrame::DigivolveCostChoice(state) => {
            game.run_digivolve_cost_choice_step(state, action_id);
        }
        ResumeFrame::EffectDigivolveCostChoice(state) => {
            game.run_effect_digivolve_cost_choice_step(state, action_id);
        }
        ResumeFrame::EffectDnaHandRoute(state) => {
            game.run_effect_dna_hand_route(state, action_id);
        }
        ResumeFrame::DigivolveReducerPrompt(state) => {
            game.run_digivolve_reducer_prompt_step(state, action_id, is_pass);
        }
        ResumeFrame::DigivolveReducerSuspend(state) => {
            game.run_digivolve_reducer_suspend_step(state, action_id);
        }
        ResumeFrame::DnaDigivolveFirstMaterial(state) => {
            game.run_dna_digivolve_first_material_step(state, action_id);
        }
        ResumeFrame::DnaDigivolveSecondMaterial(state) => {
            game.run_dna_digivolve_second_material_step(state, action_id);
        }
        ResumeFrame::RefireEffectChoice(state) => {
            game.run_refire_effect_choice_step(state, action_id, is_pass);
        }
        ResumeFrame::OptionModeSelect(state) => {
            game.run_option_mode_select_step(state, action_id);
        }
        ResumeFrame::DigiXrosMaterialSelection(mut state) => {
            let outer_conts = std::mem::take(&mut state.outer_conts);
            game.run_digixros_material_selection_step(state, action_id, is_pass);
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::OuterOptionalTrigger(mut state) => {
            let outer_conts = std::mem::take(&mut state.outer_conts);
            game.run_outer_optional_trigger_step(state, is_pass);
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::TriggerOrderSelection(mut state) => {
            let outer_conts = std::mem::take(&mut state.outer_conts);
            game.run_trigger_order_selection_step(state, action_id, is_pass);
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::FieldTopSourceBatch {
            inner,
            prov,
            source_anchor,
            target,
            remaining,
            top,
            target_binding,
            mut outer_conts,
        } => {
            run_resume(game, *inner, action_id, is_pass);
            super::zone_cards::continue_source_placement_batch(
                game,
                prov,
                source_anchor,
                target,
                remaining,
                top,
                target_binding.clone(),
            );
            for cont in &mut outer_conts {
                if cont.source_card == prov.source_card {
                    cont.source_permanent =
                        source_anchor.and_then(|a| game.resolve_source_move_anchor(a, false));
                }
            }
            if let (Some(name), Some(host)) = (
                target_binding,
                game.resolve_source_move_anchor(target, false),
            ) {
                for cont in &mut outer_conts {
                    bind_selected_battle_permanent(game, &mut cont.bindings, &name, host);
                }
            }
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::ReplacementBody { inner, outer_conts } => {
            run_resume(game, *inner, action_id, is_pass);
            if game.pending_selection.is_some() {
                if let Some(inner) = game.pending_selection_resume.take() {
                    game.pending_selection_resume = Some(crate::resume::ResumeStack {
                        frames: vec![ResumeFrame::ReplacementBody {
                            inner: Box::new(inner),
                            outer_conts,
                        }],
                    });
                    return;
                }
            }
            // Receipt finalizers belong between their nested deletion and its
            // enclosing replacement. Draining every parked event here would
            // commit the parent before the paid-prevention outcome is applied.
            // Ordinary deletion-result continuations require the same boundary.
            let receipt = outer_conts.first().and_then(|c| c.tail.first()).and_then(|step| {
                match step {
                    CompiledStep::DeleteReceiptFinalize { receipt, .. }
                    | CompiledStep::PaidDeletionPreventionFinalize { receipt, .. }
                    | CompiledStep::PaidDeletionBatchPreventionFinalize { receipt, .. } => Some(*receipt),
                    _ => None,
                }
            });
            if let Some(receipt) = receipt {
                if let Some(owner) = game.parked_replacement.iter_mut().rev()
                    .find(|p| p.deletion_receipt == Some(receipt) && p.window.is_some()) {
                    // Attach to the owning event without bypassing children.
                    // Its commit runs these tails before the enclosing event.
                    owner.outer_conts.extend(outer_conts);
                    crate::replacement::try_drain_parked_replacement_with_guard(game);
                    return;
                }
            }
            crate::replacement::drain_parked_replacement_for_receipt(game, receipt);
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::OptionalReplacement(mut state) => {
            let outer_conts = std::mem::take(&mut state.outer_conts);
            let base = game.parked_replacement.len();
            crate::replacement::run_optional_replacement_step(game, state, action_id, is_pass);
            // An accepted replacement whose body parked commits later, when
            // its parked window drains. A tail composed behind this prompt
            // belongs after that commit (e.g. BT24-040's finalize after the
            // cost body's leave window), not between the body and the commit.
            if game.pending_selection.is_some() && !outer_conts.is_empty() {
                if let Some(parked) = game
                    .parked_replacement
                    .get_mut(base)
                    .filter(|p| p.window.is_some())
                {
                    parked.outer_conts.extend(outer_conts);
                    return;
                }
            }
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::DelayCancelAfterSelection {
            inner,
            continuation,
            outer_conts,
        } => {
            run_resume(game, *inner, action_id, is_pass);
            crate::dsl_cards::lower_replacement::continue_delay_cancel_after_selection(
                game,
                continuation,
            );
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::DelayHandDigivolveAfterSelection {
            inner,
            continuation,
            outer_conts,
        } => {
            run_resume(game, *inner, action_id, is_pass);
            crate::dsl_cards::lower_replacement::continue_delay_cost_after_selection(
                game,
                continuation,
            );
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::DelayDnaAfterSelection {
            inner,
            continuation,
            outer_conts,
        } => {
            run_resume(game, *inner, action_id, is_pass);
            crate::dsl_cards::lower_replacement::continue_delay_dna_after_selection(
                game,
                continuation,
            );
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::DelayHandDigivolveSelection(state) => {
            crate::dsl_cards::lower_replacement::run_delay_hand_digivolve_selection_step(
                game, state, action_id, is_pass,
            );
        }
        ResumeFrame::DelayDnaCardSelection(state) => {
            crate::dsl_cards::lower_replacement::run_delay_dna_card_selection_step(
                game, state, action_id, is_pass,
            );
        }
        ResumeFrame::DelayFieldDnaAfterPayment {
            inner,
            continuation,
            outer_conts,
        } => {
            run_resume(game, *inner, action_id, is_pass);
            crate::dsl_cards::lower_replacement::continue_delay_field_dna_payment(
                game,
                continuation,
            );
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::DelayFieldDnaSelection(state) => {
            crate::dsl_cards::lower_replacement::run_delay_field_dna_selection(
                game, state, action_id, is_pass,
            );
        }
        ResumeFrame::DelayPlayFromHandAfterSelection {
            inner,
            continuation,
            outer_conts,
        } => {
            run_resume(game, *inner, action_id, is_pass);
            crate::dsl_cards::lower_replacement::continue_delay_play_from_hand_after_selection(
                game,
                continuation,
            );
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::DelayPlayFromHandSelection(state) => {
            crate::dsl_cards::lower_replacement::run_delay_play_from_hand_selection_step(
                game, state, action_id, is_pass,
            );
        }
        ResumeFrame::DelayPlayFromUnionAfterSelection {
            inner,
            continuation,
            outer_conts,
        } => {
            run_resume(game, *inner, action_id, is_pass);
            crate::dsl_cards::lower_replacement::continue_delay_play_from_union_after_selection(
                game,
                continuation,
            );
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::DelayBodyAfterCost {
            inner,
            continuation,
            outer_conts,
        } => {
            run_resume(game, *inner, action_id, is_pass);
            crate::dsl_cards::lower_delay::continue_delay_body_after_selection(game, continuation);
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::AppFuseHostSelection(mut state) => {
            if is_pass && state.receipt.is_none() {
                return;
            }
            let outer_conts = std::mem::take(&mut state.outer_conts);
            if is_pass {
                crate::effect_context::publish_app_fuse_receipt(game, state.receipt.as_ref(), None);
            } else {
                crate::effect_context::run_app_fuse_host_selection_step(game, state, action_id);
            }
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::AppFuseResultSelection(mut state) => {
            if is_pass && state.receipt.is_none() {
                return;
            }
            let outer_conts = std::mem::take(&mut state.outer_conts);
            if is_pass {
                crate::effect_context::publish_app_fuse_receipt(game, state.receipt.as_ref(), None);
            } else {
                crate::effect_context::run_app_fuse_result_selection_step(game, state, action_id);
            }
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::ArtsDigivolveSelection(mut state) => {
            let outer_conts = std::mem::take(&mut state.outer_conts);
            game.run_arts_digivolve_selection_step(state, action_id, is_pass);
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::LinkOptionHostSelection(mut state) => {
            let outer_conts = std::mem::take(&mut state.outer_conts);
            game.run_link_option_host_selection_step(state, action_id, is_pass);
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::OptionHandLinkHostSelection(state) => {
            game.run_option_hand_link_host_selection_step(state, action_id);
        }
        ResumeFrame::DigimonLinkHostSelection(state) => {
            game.run_digimon_link_host_selection_step(state, action_id);
        }
        ResumeFrame::LinkCardTrashChoice(state) => {
            game.run_link_card_trash_choice_step(state, action_id);
        }
        ResumeFrame::PlayFromHandCostReductionPrompt(mut state) => {
            let outer_conts = std::mem::take(&mut state.outer_conts);
            game.run_play_from_hand_cost_reduction_prompt_step(state, action_id, is_pass);
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::InteractiveDigivolveCostReductionPrompt(mut state) => {
            let outer_conts = std::mem::take(&mut state.outer_conts);
            game.run_interactive_digivolve_cost_reduction_prompt_step(state, is_pass);
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::InteractiveOptionUseCostReductionPrompt(mut state) => {
            let outer_conts = std::mem::take(&mut state.outer_conts);
            game.run_interactive_option_use_cost_reduction_prompt_step(state, action_id, is_pass);
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::AllianceSelection(state) => {
            let crate::resume::CombatAllianceState {
                attacker,
                outer_conts,
            } = state;
            game.run_alliance_selection_step(attacker, action_id, is_pass);
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::BlockSelection(state) => {
            let crate::resume::CombatBlockState {
                attacker,
                defender_player,
                outer_conts,
            } = state;
            game.run_block_selection_step(attacker, defender_player, action_id, is_pass);
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::RaidSelection(state) => {
            let crate::resume::CombatRaidSelectionState {
                attacker,
                opponent_player,
                mode,
                outer_conts,
            } = state;
            game.run_raid_selection_step(attacker, opponent_player, mode, action_id, is_pass);
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::CounterSelection(state) => {
            let crate::resume::CombatCounterState {
                defender_player,
                valid_action_ids,
                candidates,
                outer_conts,
            } = state;
            game.run_counter_selection_step(
                defender_player,
                &valid_action_ids,
                &candidates,
                action_id,
                is_pass,
            );
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::CounterBlastDnaFieldMaterial(state) => {
            let crate::resume::CombatBlastDnaFieldMaterialState {
                defender,
                result_hand_index,
                source_card,
                previous_phase,
                outer_conts,
            } = state;
            game.run_counter_blast_dna_field_material_step(
                defender,
                result_hand_index,
                source_card,
                previous_phase,
                action_id,
            );
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::CounterBlastDnaHandMaterial(state) => {
            let crate::resume::CombatBlastDnaHandMaterialState {
                defender,
                result_hand_index,
                field_idx,
                outer_conts,
            } = state;
            game.run_counter_blast_dna_hand_material_step(
                defender,
                result_hand_index,
                field_idx,
                action_id,
            );
            run_outer_conts(game, outer_conts);
        }
        ResumeFrame::OverclockSelection(state) => {
            game.run_overclock_selection_step(state, action_id, is_pass);
        }
        ResumeFrame::AttackDeclarationDecision(state) => {
            // Â§16-16-3: the <Blitz> attack (or its decline) is processing of
            // the effect that contains it; that effect's remaining steps run
            // after the declaration.
            game.run_attack_declaration_decision_step(&state, action_id, is_pass);
            run_outer_conts(game, state.outer_conts);
        }
        ResumeFrame::PlayOrderSelection => {
            game.last_play_order_choice = Some(if action_id == crate::action::space::PLAY_FIRST {
                crate::selection::PlayOrder::First
            } else {
                crate::selection::PlayOrder::Second
            });
        }
        ResumeFrame::KeywordSaveSelection(state) => {
            run_keyword_save_selection_step(game, state, action_id, is_pass);
        }
        ResumeFrame::KeywordMaterialSaveTamerSelection(state) => {
            run_keyword_material_save_tamer_selection_step(game, state, action_id, is_pass);
        }
        ResumeFrame::KeywordScapegoatSelection(state) => {
            run_keyword_scapegoat_selection_step(game, state, action_id, is_pass);
        }
        ResumeFrame::KeywordMindLinkSelection(state) => {
            run_keyword_mind_link_selection_step(game, state, action_id, is_pass);
        }
        ResumeFrame::KeywordAscensionChoice(state) => {
            run_keyword_ascension_choice_step(game, state, action_id);
        }
        ResumeFrame::FamiliarTokenOnDeletionSelection(state) => {
            run_familiar_token_on_deletion_selection_step(game, state, action_id, is_pass);
        }
        ResumeFrame::LinkCardLeaveSelection(state) => {
            run_link_card_leave_selection_step(game, state, action_id, is_pass);
        }
        ResumeFrame::TrashLinkCardOfDigimonSelection(state) => {
            run_trash_link_card_of_digimon_selection_step(game, state, action_id, is_pass);
        }
        ResumeFrame::TrashOptionFromStackSelection(state) => {
            run_trash_option_from_stack_selection_step(game, state, action_id, is_pass);
        }
        ResumeFrame::PlayOrUseDualChoice(state) => {
            run_play_or_use_dual_choice_step(game, state, action_id, is_pass);
        }
        ResumeFrame::MayDnaPartnerSelection(state) => {
            run_may_dna_partner_selection_step(game, state, action_id, is_pass);
        }
        ResumeFrame::MayDnaResultSelection(state) => {
            run_may_dna_result_selection_step(game, state, action_id, is_pass);
        }
    }
}

fn field_handle_from_action(of_player: PlayerId, action_id: u16) -> PermanentHandle {
    let offset = action_id.saturating_sub(crate::action::space::ATTACK_START);
    PermanentHandle {
        player: of_player,
        index: (offset % crate::action::space::TARGETS_PER_ATTACKER) as u8,
    }
}

fn push_field_effect_target(
    game: &mut crate::game::Game,
    controller: PlayerId,
    source_card: crate::card_source::CardHandle,
    handle: PermanentHandle,
) {
    if let Some(perm) = game
        .player(handle.player)
        .battle_area
        .get(handle.index as usize)
    {
        let top = perm.top_card();
        let tid = top.card_id(&game.card_data).to_string();
        let tname = top.card_name(&game.card_data).to_string();
        crate::effect_context::selections::push_effect_target(
            game,
            controller,
            source_card,
            tid,
            tname,
        );
    }
}

fn count_capped_handle_for_action(
    game: &crate::game::Game,
    of_player: PlayerId,
    zone: CountCappedZone,
    action_id: u16,
) -> Option<crate::card_source::CardHandle> {
    match zone {
        CountCappedZone::Hand => {
            let idx = action_id.saturating_sub(crate::action::space::PLAY_HAND_START) as usize;
            game.player(of_player).hand.get(idx).map(|c| c.handle())
        }
        CountCappedZone::Trash => {
            let idx = action_id.saturating_sub(crate::action::space::TRASH_EFFECT_START) as usize;
            game.player(of_player).trash.get(idx).map(|c| c.handle())
        }
        CountCappedZone::Material(perm) => {
            let (_, range_start) =
                crate::effect_context::selections::material_zone_geometry(game, perm)?;
            let idx = action_id.saturating_sub(range_start) as usize;
            crate::effect_context::selections::material_zone_slice(game, perm)?
                .get(idx)
                .map(|c| c.handle())
        }
    }
}

fn count_capped_data_index_for_action(
    game: &crate::game::Game,
    of_player: PlayerId,
    zone: CountCappedZone,
    action_id: u16,
) -> Option<usize> {
    match zone {
        CountCappedZone::Hand => {
            let idx = action_id.saturating_sub(crate::action::space::PLAY_HAND_START) as usize;
            game.player(of_player).hand.get(idx).map(|c| c.data_index)
        }
        CountCappedZone::Trash => {
            let idx = action_id.saturating_sub(crate::action::space::TRASH_EFFECT_START) as usize;
            game.player(of_player).trash.get(idx).map(|c| c.data_index)
        }
        CountCappedZone::Material(perm) => {
            let (_, range_start) =
                crate::effect_context::selections::material_zone_geometry(game, perm)?;
            let idx = action_id.saturating_sub(range_start) as usize;
            crate::effect_context::selections::material_zone_slice(game, perm)?
                .get(idx)
                .map(|c| c.data_index)
        }
    }
}

fn count_capped_rejects_distinct(
    game: &crate::game::Game,
    mode: DistinctByMode,
    picked_data_indices: &[usize],
    candidate_data_index: usize,
) -> bool {
    let candidate = &game.card_data[candidate_data_index];
    let picked: Vec<&crate::card_data::CardData> = picked_data_indices
        .iter()
        .map(|&i| &game.card_data[i])
        .collect();
    !mode.admits(&picked, candidate)
}

fn park_non_dsl_count_capped_state(
    game: &mut crate::game::Game,
    mut state: crate::resume::NonDslCountCappedState,
) {
    let effective_min = state.min.max(if state.is_optional_zero { 0 } else { 1 });
    let mut picked = state.accum.len() as u8;
    let card_choice = if let Some(pins) = &state.source_candidates {
        // Prefix and all later candidates retain the original physical carrier.
        state.accum.retain(|card| pins.iter().any(|pin| pin.card() == *card && pin.resolve(game).is_some()));
        picked = state.accum.len() as u8;
        let data_index = |pin: &crate::card_choice_page::SourceChoicePin| {
            let (host, index) = pin.resolve(game)?;
            crate::effect_context::selections::material_zone_slice(game, host)?.get(index).map(|source| source.data_index)
        };
        let picked_data: Vec<_> = pins.iter().filter(|pin| state.accum.contains(&pin.card())).filter_map(data_index).collect();
        let remaining: Vec<_> = pins.iter().copied().filter(|pin| !state.accum.contains(&pin.card()))
            .filter(|pin| pin.resolve(game).is_some())
            .filter(|pin| state.distinct_by.is_none_or(|mode| data_index(pin).is_some_and(|index|
                !count_capped_rejects_distinct(game, mode, &picked_data, index))))
            .collect();
        if state.accum.len() + remaining.len() < usize::from(effective_min) { return; }
        let Some(mut owner) = crate::owned_card_choice::OwnedCardChoice::sources(game, remaining,
            picked >= effective_min || (state.is_optional_zero && picked == 0)) else {
            if picked >= effective_min { finish_non_dsl_count_capped(game, state); }
            return;
        };
        let prefix = pins.iter().copied().filter(|pin| state.accum.contains(&pin.card())).collect();
        owner.require_source_prefix(usize::from(effective_min), prefix, state.is_optional_zero);
        owner.require_source_constraints(state.distinct_by, None);
        if let crate::resume::NonDslCountCappedTerminal::KeywordPartitionSlots { subject, slots, picked_so_far } = &state.terminal {
            owner.set_source_completion_filter(crate::cards::keyword_effects::partition_role_completion_rule(
                game, state.prov, *subject, std::sync::Arc::clone(slots), picked_so_far.clone()));
        }
        state.candidate_actions = owner.valid_action_ids(game);
        Some(owner)
    } else { None };
    game.current_phase = GamePhase::SelectBudgeted;
    let chooser = state.prov.override_pin.unwrap_or(state.prov.controller);
    let zone_owner = (!matches!(state.zone, CountCappedZone::Material(_)) && state.of_player != chooser)
        .then_some(state.of_player);
    game.pending_selection = Some(PendingSelection {
        card_choice,
        zone_owner,
        kind: SelectionKind::CountCappedMultiSelect {
            min: effective_min,
            max: state.max,
            picked,
            distinct: state.distinct_by.is_some(),
        },
        selecting_player: state.prov.override_pin.unwrap_or(state.prov.controller),
        previous_phase: state.previous_phase,
        valid_action_ids: state.candidate_actions.clone(),
        // See G-DSL-COUNT-CAPPED-ANY-PLAYER-ZERO-OR-N: a zero-pick decline
        // stays legal under `optional_zero` even when `min > 0`.
        is_optional: picked >= effective_min || (state.is_optional_zero && picked == 0),
        prompt: state.prompt.clone(),
        effect_choices: None,
        source_card: state.prov.source_card,
        source_permanent: state.prov.source_permanent,
        source_kind: state.prov.source_kind,
        callback: Box::new(|_, _| {
            panic!("non-DSL count-capped selection must resolve through ResumeFrame")
        }),
        on_decline: Some(Box::new(|_| {
            panic!("non-DSL count-capped selection must resolve through ResumeFrame")
        })),
    });
    game.pending_selection_resume = Some(crate::resume::ResumeStack {
        frames: vec![crate::resume::ResumeFrame::NonDslCountCappedStep(state)],
    });
}

fn run_non_dsl_count_capped_step(
    game: &mut crate::game::Game,
    mut state: crate::resume::NonDslCountCappedState,
    action_id: u16,
    is_pass: bool,
) {
    if let Some(pins) = &state.source_candidates {
        state.accum.retain(|card| pins.iter().any(|pin| pin.card() == *card && pin.resolve(game).is_some()));
        if is_pass { finish_non_dsl_count_capped(game, state); return; }
        let Some(source) = game.resolved_card_choice.take().and_then(|choice| choice.source_ref()) else { return; };
        if !pins.iter().any(|pin| pin.card() == source.card && pin.resolve(game).is_some()) || state.accum.contains(&source.card) { return; }
        state.zone = CountCappedZone::Material(source.permanent);
        match &mut state.terminal {
            crate::resume::NonDslCountCappedTerminal::KeywordFragment { subject }
            | crate::resume::NonDslCountCappedTerminal::KeywordPartition { subject }
            | crate::resume::NonDslCountCappedTerminal::KeywordPartitionSlots { subject, .. } => *subject = source.permanent,
            _ => {}
        }
        state.accum.push(source.card);
        if state.accum.len() == usize::from(state.max) { finish_non_dsl_count_capped(game, state); }
        else { park_non_dsl_count_capped_state(game, state); }
        return;
    }
    if is_pass {
        finish_non_dsl_count_capped(game, state);
        return;
    }
    if !state.candidate_actions.contains(&action_id) {
        return;
    }
    let Some(card) = count_capped_handle_for_action(game, state.of_player, state.zone, action_id)
    else {
        return;
    };
    state.accum.push(card);
    if state.accum.len() == state.max as usize {
        finish_non_dsl_count_capped(game, state);
        return;
    }

    // EVERY pick so far (not just the latest): a set-level mode (`Color`)
    // needs the whole accumulated set. Earlier picks are no longer in
    // `candidate_actions`, so resolve each handle's data index directly.
    // G-ASSEMBLY-DISTINCT-BY-COLOR.
    let picked_data_indices: Vec<usize> = state
        .accum
        .iter()
        .filter_map(|&picked| {
            let slice: &[crate::card_source::CardSource] = match state.zone {
                CountCappedZone::Hand => &game.player(state.of_player).hand,
                CountCappedZone::Trash => &game.player(state.of_player).trash,
                CountCappedZone::Material(ph) => {
                    crate::effect_context::selections::material_zone_slice(game, ph)?
                }
            };
            slice
                .iter()
                .find(|c| c.handle() == picked)
                .map(|c| c.data_index)
        })
        .collect();

    state.candidate_actions = state
        .candidate_actions
        .into_iter()
        .filter(|&candidate| candidate != action_id)
        .filter(|&candidate| {
            let Some(mode) = state.distinct_by else {
                return true;
            };
            let Some(candidate_idx) =
                count_capped_data_index_for_action(game, state.of_player, state.zone, candidate)
            else {
                return false;
            };
            !count_capped_rejects_distinct(game, mode, &picked_data_indices, candidate_idx)
        })
        .collect();

    if state.candidate_actions.is_empty() {
        finish_non_dsl_count_capped(game, state);
    } else {
        park_non_dsl_count_capped_state(game, state);
    }
}

fn finish_non_dsl_count_capped(
    game: &mut crate::game::Game,
    state: crate::resume::NonDslCountCappedState,
) {
    let refs: Vec<crate::events::EventCardRef> = state
        .accum
        .iter()
        .filter_map(|h| {
            game.card_data_for_handle(*h)
                .map(|cd| crate::events::EventCardRef {
                    card_id: cd.card_id.clone(),
                    card_name: cd.card_name.clone(),
                })
        })
        .collect();
    crate::effect_context::selections::push_effect_target_multi(
        game,
        state.prov.controller,
        state.prov.source_card,
        refs,
    );

    let mut ctx = EffectContext::new_with_source_kind_and_override(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
        state.prov.override_pin,
    );
    match state.terminal {
        crate::resume::NonDslCountCappedTerminal::KeywordFragment { subject } => {
            // <Fragment> trashes its N cards at the same time: one event
            // (Â§15-5-2).
            let event = ctx.game.begin_source_move_event();
            let paid = state
                .accum
                .iter()
                .filter(|handle| ctx.trash_card_source(subject, **handle))
                .count();
            if paid == state.max as usize {
                ctx.cancel_leave();
            }
            // Closed after the replacement is applied: nothing activates
            // mid-<Fragment> (Â§15-8-3-2).
            ctx.game.end_source_move_event(event);
        }
        crate::resume::NonDslCountCappedTerminal::KeywordPartition { subject } => {
            crate::cards::keyword_effects::partition_extract_and_play(
                &mut ctx,
                subject,
                &state.accum,
            );
        }
        // Slot-enforced <Partition>: chain to the next pick (or play, once
        // one card is held for every printed slot).
        crate::resume::NonDslCountCappedTerminal::KeywordPartitionSlots {
            subject,
            slots,
            picked_so_far,
        } => {
            let mut picked = picked_so_far;
            picked.extend(state.accum.iter().copied());
            crate::cards::keyword_effects::drive_partition_picks(
                ctx.game, state.prov, subject, slots, picked,
            );
        }
        crate::resume::NonDslCountCappedTerminal::KeywordMaterialSave { tamer } => {
            for source in &state.accum {
                ctx.place_card_under_permanent_bottom(*source, tamer, false);
            }
        }
        crate::resume::NonDslCountCappedTerminal::TrashOpponentHandToCount {
            opponent,
            bind_count_as,
        } => {
            let mut trashed = 0usize;
            for card_handle in &state.accum {
                let idx = ctx
                    .game
                    .player(opponent)
                    .hand
                    .iter()
                    .position(|c| c.handle() == *card_handle);
                if let Some(i) = idx {
                    ctx.trash_from_hand_by_index(opponent, i);
                    trashed += 1;
                }
            }
            // Publish the count actually trashed into the freshness channel so
            // `run_outer_conts` merges it into the resolving DSL tail's bindings
            // (consumed by a downstream `binding_value`/`floor_div`).
            // G-DSL-TRASH-COUNT-RESULT-BINDING.
            if let Some(name) = &bind_count_as {
                let fresh = ctx
                    .game
                    .dsl_resolved_tail_bindings
                    .get_or_insert_with(crate::dsl_cards::bindings::Bindings::new);
                fresh.insert_literal(name, trashed as i64);
            }
        }
        crate::resume::NonDslCountCappedTerminal::Assembly {
            player,
            target_card,
            params,
            elements,
            element_idx,
            picked_so_far,
        } => {
            crate::game_actions::continue_assembly_after_material_picks(
                ctx.game,
                player,
                target_card,
                params,
                elements,
                element_idx,
                picked_so_far,
                state.accum.clone(),
            );
        }
    }
    run_outer_conts(ctx.game, state.outer_conts);
}

fn run_keyword_save_selection_step(
    game: &mut crate::game::Game,
    state: crate::resume::KeywordSaveSelectionState,
    action_id: u16,
    is_pass: bool,
) {
    if is_pass {
        return;
    }
    let tamer = field_handle_from_action(state.owner, action_id);
    push_field_effect_target(game, state.prov.controller, state.prov.source_card, tamer);
    let mut ctx = EffectContext::new_with_source_kind_and_override(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
        state.prov.override_pin,
    );
    ctx.place_card_under_permanent_bottom(state.self_card, tamer, false);
    run_outer_conts(ctx.game, state.outer_conts);
}

fn run_keyword_material_save_tamer_selection_step(
    game: &mut crate::game::Game,
    state: crate::resume::KeywordMaterialSaveTamerSelectionState,
    action_id: u16,
    is_pass: bool,
) {
    if is_pass {
        return;
    }
    let tamer = field_handle_from_action(state.owner, action_id);
    push_field_effect_target(game, state.prov.controller, state.prov.source_card, tamer);
    let mut ctx = EffectContext::new_with_source_kind_and_override(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
        state.prov.override_pin,
    );
    // Â§16-21-3: the Tamer pick was the optional decision; the card pick is
    // now exact (`min = max = min(N, eligible)`) over the carrier's live stack.
    crate::cards::keyword_effects::start_material_save_card_pick(
        &mut ctx,
        state.prov,
        state.owner,
        state.carrier,
        tamer,
        state.max,
    );
    run_outer_conts(ctx.game, state.outer_conts);
}

fn run_keyword_scapegoat_selection_step(
    game: &mut crate::game::Game,
    state: crate::resume::KeywordScapegoatSelectionState,
    action_id: u16,
    is_pass: bool,
) {
    if is_pass {
        return;
    }
    let picked = field_handle_from_action(state.owner, action_id);
    push_field_effect_target(game, state.prov.controller, state.prov.source_card, picked);
    let mut ctx = EffectContext::new_with_source_kind_and_override(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
        state.prov.override_pin,
    );
    if picked != state.self_perm {
        super::replacement_outcome::delete_selected_and_cancel_after_payment(&mut ctx, picked);
    }
    run_outer_conts(ctx.game, state.outer_conts);
}

fn run_keyword_mind_link_selection_step(
    game: &mut crate::game::Game,
    state: crate::resume::KeywordMindLinkSelectionState,
    action_id: u16,
    is_pass: bool,
) {
    // Unreachable since the pick became mandatory (Â§16-28-3); kept for the
    // sibling-step signature.
    if is_pass {
        return;
    }
    let picked = field_handle_from_action(state.owner, action_id);
    push_field_effect_target(game, state.prov.controller, state.prov.source_card, picked);
    let mut ctx = EffectContext::new_with_source_kind_and_override(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
        state.prov.override_pin,
    );
    ctx.attach_tamer_to_digimon(state.tamer, picked);
    run_outer_conts(ctx.game, state.outer_conts);
}

fn run_keyword_ascension_choice_step(
    game: &mut crate::game::Game,
    state: crate::resume::KeywordAscensionChoiceState,
    action_id: u16,
) {
    let choice = action_id.saturating_sub(crate::action::space::HAND_EFFECT_START) as usize;
    let mut ctx = EffectContext::new_with_source_kind_and_override(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
        state.prov.override_pin,
    );
    if choice == 0 {
        if let Some(idx) = ctx
            .game
            .player(state.owner)
            .trash
            .iter()
            .position(|c| c.handle() == state.self_card)
        {
            ctx.place_on_security(
                state.owner,
                crate::enums::CardSourceRef::Trash(state.owner, idx),
                crate::enums::StackPosition::Top,
                false,
            );
        }
    }
    run_outer_conts(ctx.game, state.outer_conts);
}

fn run_familiar_token_on_deletion_selection_step(
    game: &mut crate::game::Game,
    state: crate::resume::FamiliarTokenOnDeletionSelectionState,
    action_id: u16,
    is_pass: bool,
) {
    if is_pass {
        return;
    }
    let target = field_handle_from_action(state.target_player, action_id);
    push_field_effect_target(game, state.prov.controller, state.prov.source_card, target);
    let mut ctx = EffectContext::new_with_source_kind_and_override(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
        state.prov.override_pin,
    );
    ctx.add_dp_modifier(target, -3000, crate::enums::Expiry::EndOfTurn);
    run_outer_conts(ctx.game, state.outer_conts);
}

fn run_link_card_leave_selection_step(
    game: &mut crate::game::Game,
    state: crate::resume::LinkCardLeaveSelectionState,
    action_id: u16,
    is_pass: bool,
) {
    if is_pass {
        return;
    }
    let choice = action_id.saturating_sub(crate::action::space::HAND_EFFECT_START) as usize;
    let Some(card) = state.cards.get(choice).copied() else {
        return;
    };
    let mut ctx = EffectContext::new_with_source_kind_and_override(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
        state.prov.override_pin,
    );
    let paid = match state.mode {
        crate::resume::LinkCardLeaveMode::TrashAndCancel => {
            ctx.game.trash_specific_link_card(state.host, card)
        }
        crate::resume::LinkCardLeaveMode::PlaceAsBottomSourceAndCancel => {
            let cause = ctx.placing_effect_attribution();
            ctx.game
                .place_specific_link_card_as_bottom_source(state.host, card, cause)
        }
        crate::resume::LinkCardLeaveMode::TrashDigivolutionOptionAndCancel => {
            !ctx.source_card_trash_blocked(state.host, card)
                && ctx.game.trash_specific_source_card(state.host, card)
        }
    };
    if paid {
        ctx.cancel_leave();
    }
    run_outer_conts(ctx.game, state.outer_conts);
}

/// Resume the SECOND selection of the `trash_link_card_of_own_digimon` cost:
/// trash the chosen link card of `host`, then run the cost-gated tail only if a
/// card was trashed. On PASS (optional) nothing is trashed and the tail is
/// skipped. Mirrors `install_link_card_trash_second_selection`'s closure.
/// `G-DSL-LINK-TRASH-AS-COST`.
fn run_trash_link_card_of_digimon_selection_step(
    game: &mut crate::game::Game,
    state: crate::resume::TrashLinkCardOfDigimonSelectionState,
    action_id: u16,
    is_pass: bool,
) {
    if is_pass {
        // Declined link-card pick: no trash, tail skipped; still run outer conts.
        run_outer_conts(game, state.outer_conts);
        return;
    }
    let choice = action_id.saturating_sub(crate::action::space::HAND_EFFECT_START) as usize;
    let Some(card) = state.cards.get(choice).copied() else {
        run_outer_conts(game, state.outer_conts);
        return;
    };
    let mut ctx = EffectContext::new_with_source_kind_and_override(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
        state.prov.override_pin,
    );
    if ctx.game.trash_specific_link_card(state.host, card) {
        let mut b = state.bindings.clone();
        run_tail_preserving_trigger_context(
            &mut ctx,
            state.trigger_context,
            &state.tail,
            &mut b,
            &state.runtime,
        );
    }
    run_outer_conts(ctx.game, state.outer_conts);
}

fn run_play_or_use_dual_choice_step(
    game: &mut crate::game::Game,
    state: crate::resume::PlayOrUseDualChoiceState,
    action_id: u16,
    is_pass: bool,
) {
    if is_pass {
        return;
    }
    let choice = action_id.saturating_sub(crate::action::space::HAND_EFFECT_START) as usize;
    let mut ctx = EffectContext::new_with_source_kind_and_override(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
        state.prov.override_pin,
    );
    if let Some(source_ref) = state.source_ref {
        match choice {
            0 => {
                if source_ref.permanent.player == state.player {
                    let _ = ctx.play_from_materials(
                        source_ref.permanent,
                        source_ref.source_index as usize,
                        state.cost_delta,
                    );
                }
            }
            _ => {
                let _ = ctx.game.use_option_from(
                    state.player,
                    crate::game_actions::OptionSource::Source {
                        host: source_ref.permanent,
                        card: source_ref.card,
                    },
                    state.cost_delta,
                );
            }
        }
        run_outer_conts(ctx.game, state.outer_conts);
        return;
    }
    if ctx
        .game
        .player(state.player)
        .hand
        .get(state.hand_index)
        .is_none()
    {
        run_outer_conts(ctx.game, state.outer_conts);
        return;
    }
    match choice {
        0 => {
            let _ = ctx.play_from_hand_with_cost(state.player, state.hand_index, state.cost_delta);
        }
        _ => {
            let _ = ctx.use_option_from_hand_with_cost(
                state.player,
                state.hand_index,
                state.cost_delta,
            );
        }
    }
    run_outer_conts(ctx.game, state.outer_conts);
}

fn run_may_dna_partner_selection_step(
    game: &mut crate::game::Game,
    state: crate::resume::MayDnaPartnerSelectionState,
    action_id: u16,
    is_pass: bool,
) {
    if is_pass {
        return;
    }
    let partner = field_handle_from_action(state.controller, action_id);
    push_field_effect_target(game, state.prov.controller, state.prov.source_card, partner);

    let valid_action_ids: Vec<u16> = state
        .target_candidate_actions
        .iter()
        .copied()
        .filter(|&candidate| {
            let hand_idx = candidate.saturating_sub(crate::action::space::PLAY_HAND_START) as usize;
            if game.player(state.controller).hand.get(hand_idx).is_none() {
                return false;
            }
            state.ignore_requirements
                || crate::effect_context::dna_pair_can_reach_hand_card(
                    game,
                    state.controller,
                    state.anchor,
                    partner,
                    hand_idx,
                )
        })
        .collect();

    if valid_action_ids.is_empty() {
        run_outer_conts(game, state.outer_conts);
        return;
    }

    let previous_phase = game.current_phase;
    game.current_phase = GamePhase::SelectHand;
    game.pending_selection = Some(PendingSelection {
        card_choice: None,
        zone_owner: Some(state.controller),
        kind: SelectionKind::Hand,
        selecting_player: state.prov.override_pin.unwrap_or(state.prov.controller),
        previous_phase,
        valid_action_ids: valid_action_ids.clone(),
        is_optional: state.optional,
        prompt: state.target_prompt.clone(),
        effect_choices: None,
        source_card: state.prov.source_card,
        source_permanent: state.prov.source_permanent,
        source_kind: state.prov.source_kind,
        callback: Box::new(|_, _| {
            panic!("may-DNA result selection must resolve through ResumeFrame")
        }),
        on_decline: None,
    });
    game.pending_selection_resume = Some(crate::resume::ResumeStack {
        frames: vec![crate::resume::ResumeFrame::MayDnaResultSelection(
            crate::resume::MayDnaResultSelectionState {
                prov: state.prov,
                controller: state.controller,
                anchor: state.anchor,
                partner,
                cost: state.cost,
                ignore_requirements: state.ignore_requirements,
                valid_action_ids,
                outer_conts: state.outer_conts,
            },
        )],
    });
}

fn run_may_dna_result_selection_step(
    game: &mut crate::game::Game,
    state: crate::resume::MayDnaResultSelectionState,
    action_id: u16,
    is_pass: bool,
) {
    if is_pass {
        return;
    }
    if !state.valid_action_ids.contains(&action_id) {
        return;
    }
    let hand_idx = action_id.saturating_sub(crate::action::space::PLAY_HAND_START) as usize;
    if let Some(card) = game.player(state.controller).hand.get(hand_idx) {
        let tid = card.card_id(&game.card_data).to_string();
        let tname = card.card_name(&game.card_data).to_string();
        crate::effect_context::selections::push_effect_target(
            game,
            state.prov.controller,
            state.prov.source_card,
            tid,
            tname,
        );
    }
    let mut ctx = EffectContext::new_with_source_kind_and_override(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
        state.prov.override_pin,
    );
    let Some(card) = ctx
        .game
        .player(state.controller)
        .hand
        .get(hand_idx)
        .map(|c| c.handle())
    else {
        run_outer_conts(ctx.game, state.outer_conts);
        return;
    };
    let charge = if state.ignore_requirements {
        state.cost as i32
    } else {
        crate::effect_context::dna_pair_cost_for_hand_card(
            ctx.game,
            state.controller,
            state.anchor,
            state.partner,
            hand_idx,
        )
        .unwrap_or(state.cost as i32)
    };
    let result = ctx.effect_initiated_dna_digivolve(
        state.anchor,
        state.partner,
        card,
        charge,
        state.ignore_requirements,
    );
    let mut continuations = state.outer_conts;
    if let Some(result) = result {
        // Only the initiating clause earns the completed-evolution receipt.
        // A selected target or an unavailable/failed DNA operation is not success.
        // Match the synchronous EffectInitiatedDnaDigivolve lowering so guarded
        // follow-ups also work across these cloneable partner/result prompts.
        for continuation in &mut continuations {
            if continuation.source_card == state.prov.source_card
                && continuation.player == state.prov.controller
            {
                continuation.bindings.record_digivolved(result);
                super::pin_evolved_source_carrier(ctx.game, state.prov.source_card, result, &mut continuation.bindings);
            }
        }
    }
    run_outer_conts(ctx.game, continuations);
}

/// Executor for a `use_option_from_hand` selection (mirrors
/// `install_use_option_from_hand`'s accept/decline closures exactly).
///
/// ACCEPT: decode the hand index, emit the effect-target (as `select_hand`'s
/// wrapper does), play the option under the authored trigger context, then â€”
/// unless the play was Invalid â€” compose the tail via `drain_or_rewrap_pending_tail`
/// (which threads it onto any selection the option's effect parked, rather than
/// running it inline). DECLINE (optional only): run the SAME tail (continue-tail;
/// no `dsl_clause_aborted`). `outer_conts` run after, via `run_outer_conts`.
fn run_use_option_from_hand_step(
    game: &mut crate::game::Game,
    state: crate::resume::UseOptionFromHandState,
    action_id: u16,
    is_pass: bool,
) {
    let crate::resume::UseOptionFromHandState {
        prov,
        of_player,
        tail,
        bindings,
        runtime,
        trigger_context,
        outer_conts,
        optional: _optional,
    } = state;

    if is_pass {
        // Optional decline (reachable only when optional â€” resolve_generic_selection
        // rejects PASS otherwise): run the SAME tail. Mirrors the installer's
        // on_decline: set the authored trigger context, drain_or_rewrap, restore.
        let previous = game.current_trigger_context.clone();
        game.current_trigger_context = trigger_context.clone();
        drain_or_rewrap_pending_tail(
            game,
            prov.source_card,
            prov.source_permanent,
            prov.controller,
            (*tail).clone(),
            bindings,
            runtime,
            trigger_context,
        );
        game.current_trigger_context = previous;
        run_outer_conts(game, outer_conts);
        return;
    }

    let idx = action_id.saturating_sub(crate::action::space::PLAY_HAND_START) as usize;
    // Target tracking (mirrors ctx.select_hand's wrapper).
    if let Some(card) = game.player(of_player).hand.get(idx) {
        let tid = card.card_id(&game.card_data).to_string();
        let tname = card.card_name(&game.card_data).to_string();
        crate::effect_context::selections::push_effect_target(
            game,
            prov.controller,
            prov.source_card,
            tid,
            tname,
        );
    }
    // Play the option under the authored trigger context, then restore.
    let previous = game.current_trigger_context.clone();
    game.current_trigger_context = trigger_context.clone();
    let result = game.use_option_from_hand_without_paying_cost(of_player, idx);
    game.current_trigger_context = previous;
    if matches!(result, crate::selection::OptionPlayResult::Invalid) {
        // Parity with the closure's early-return: no tail, no outer_conts.
        return;
    }
    // The option play may have parked a nested selection; drain_or_rewrap
    // composes the tail onto it (else runs inline). tail_context = the authored
    // trigger context.
    drain_or_rewrap_pending_tail(
        game,
        prov.source_card,
        prov.source_permanent,
        prov.controller,
        (*tail).clone(),
        bindings,
        runtime,
        trigger_context,
    );
    run_outer_conts(game, outer_conts);
}

/// Data terminal for a multi-bucket reveal selection: bind each bucket's picked
/// list by its `bind_as`, then run the inner tail. Mirrors `select_reveal_buckets`'
/// final callback (no EffectTarget push).
fn run_reveal_bucket_terminal(
    game: &mut crate::game::Game,
    state: crate::resume::RevealBucketState,
) {
    let mut ctx = EffectContext::new_with_source_kind_and_override(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
        state.prov.override_pin,
    );
    let mut b = state.bindings;
    for (name, cards) in state.picked_buckets {
        b.insert_card_list(&name, cards);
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

/// Drive the multi-bucket reveal state machine: advance past `max==0`/no-candidate
/// buckets, park the first bucket that has candidates, or run the terminal when
/// all buckets are done. Mirrors `install_reveal_bucket_step` exactly, as data.
pub(crate) fn install_reveal_bucket_resume_step(
    game: &mut crate::game::Game,
    mut state: crate::resume::RevealBucketState,
) {
    use crate::action::space::{MAX_REVEALED, SEL_REVEAL_START};
    use crate::selection::{PendingSelection, SelectionKind};
    loop {
        let Some(bucket) = state.buckets.get(state.bucket_index).cloned() else {
            // All buckets resolved â†’ terminal.
            run_reveal_bucket_terminal(game, state);
            return;
        };
        if bucket.max == 0 {
            state.picked_buckets.push((bucket.bind_as, Vec::new()));
            state.bucket_index += 1;
            state.current_bucket_picks = Vec::new();
            continue;
        }
        let already_chosen: std::collections::HashSet<crate::card_source::CardHandle> = state
            .picked_buckets
            .iter()
            .flat_map(|(_, cards)| cards.iter().copied())
            .chain(state.current_bucket_picks.iter().copied())
            .collect();
        let cap = game.revealed_cards.len().min(MAX_REVEALED);
        let mut valid_action_ids = Vec::new();
        for idx in 0..cap {
            let handle = game.revealed_cards[idx].handle();
            if !bucket.candidates.contains(&handle) {
                continue;
            }
            if state.current_bucket_picks.contains(&handle) {
                continue;
            }
            if state.no_duplicate_cards && already_chosen.contains(&handle) {
                continue;
            }
            valid_action_ids.push(SEL_REVEAL_START + idx as u16);
        }
        if valid_action_ids.is_empty() {
            let current = std::mem::take(&mut state.current_bucket_picks);
            state.picked_buckets.push((bucket.bind_as, current));
            state.bucket_index += 1;
            continue;
        }
        let picked = state.current_bucket_picks.len() as u8;
        let is_optional = picked >= bucket.min;
        game.current_phase = crate::enums::GamePhase::SelectReveal;
        game.pending_selection = Some(PendingSelection {
            card_choice: None,
            zone_owner: None,
            kind: SelectionKind::RevealBucket {
                bucket_index: state.bucket_index as u8,
                min: bucket.min,
                max: bucket.max,
                picked,
            },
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
            frames: vec![crate::resume::ResumeFrame::RevealBucketStep(state)],
        });
        return;
    }
}

/// Executor for one reveal-bucket pick (or PASS). Mirrors the closure: a pick
/// reaching the bucket `max` (or PASS) completes the bucket and advances; a
/// sub-max pick re-parks the same bucket.
fn run_reveal_bucket_step(
    game: &mut crate::game::Game,
    mut state: crate::resume::RevealBucketState,
    action_id: u16,
    is_pass: bool,
) {
    let Some(bucket) = state.buckets.get(state.bucket_index).cloned() else {
        run_reveal_bucket_terminal(game, state);
        return;
    };
    if is_pass {
        let current = std::mem::take(&mut state.current_bucket_picks);
        state.picked_buckets.push((bucket.bind_as, current));
        state.bucket_index += 1;
        install_reveal_bucket_resume_step(game, state);
        return;
    }
    let reveal_index = action_id.saturating_sub(crate::action::space::SEL_REVEAL_START) as usize;
    let Some(card) = game.revealed_cards.get(reveal_index) else {
        return; // stale/invalid pick (defensive)
    };
    state.current_bucket_picks.push(card.handle());
    if state.current_bucket_picks.len() >= bucket.max as usize {
        let current = std::mem::take(&mut state.current_bucket_picks);
        state.picked_buckets.push((bucket.bind_as, current));
        state.bucket_index += 1;
    }
    // Re-enter the state machine: advance (bucket completed) or re-park the same
    // bucket with the updated current picks.
    install_reveal_bucket_resume_step(game, state);
}

/// Data terminal for a battle-area permanent multi-pick: bind the picked
/// permanents as a permanent list, then run the inner tail. (Mirrors the
/// closure `final_callback` â€” which does NOT push EffectTargets here.)
fn run_count_capped_permanent_terminal(
    game: &mut crate::game::Game,
    state: crate::resume::CountCappedPermanentsState,
) {
    let mut ctx = EffectContext::new_with_source_kind_and_override(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
        state.prov.override_pin,
    );
    let mut b = state.bindings;
    if let Some(name) = &state.bind_as {
        b.insert_permanent_list(name, state.accum);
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

/// Install (or re-park) a battle-area permanent multi-pick step over the carried
/// candidate snapshot. Mirrors `install_count_capped_permanent_step` (OppField/
/// OwnField kind, PASS gating at/above the effective floor).
pub(crate) fn install_count_capped_permanent_resume_step(
    game: &mut crate::game::Game,
    state: crate::resume::CountCappedPermanentsState,
) {
    use crate::selection::{PendingSelection, SelectionKind};
    let picked = state.accum.len() as u8;
    let effective_min = state.min.max(if state.optional_zero { 0 } else { 1 });
    // `optional_zero` with `min > 0` = "decline entirely, or pick at least
    // `min`" (DCGO canNoSelect:true + canEndNotMax:false) â€”
    // G-DSL-COUNT-CAPPED-ANY-PLAYER-ZERO-OR-N.
    let is_optional = picked >= effective_min || (state.optional_zero && picked == 0);
    let valid_action_ids: Vec<u16> = state.candidates.iter().map(|(a, _)| *a).collect();
    let zone_owner = match state.field_kind {
        SelectionKind::OwnField | SelectionKind::OppField => state
            .candidates
            .first()
            .map(|(_, handle)| handle.player)
            .filter(|owner| {
                state.candidates.iter().all(|(_, handle)| handle.player == *owner)
            }),
        _ => None,
    };
    game.current_phase = crate::enums::GamePhase::SelectBudgeted;
    game.pending_selection = Some(PendingSelection {
        card_choice: None,
        zone_owner,
        kind: state.field_kind,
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
        frames: vec![crate::resume::ResumeFrame::CountCappedPermanentsStep(state)],
    });
}

/// Executor for one battle-area permanent pick (or PASS). Mirrors
/// `install_count_capped_permanent_step`: decode against the snapshot, append,
/// shrink the snapshot (remove the picked action), then terminal (max / empty)
/// or re-park; PASS commits.
fn run_count_capped_permanent_step(
    game: &mut crate::game::Game,
    mut state: crate::resume::CountCappedPermanentsState,
    action_id: u16,
    is_pass: bool,
) {
    if is_pass {
        run_count_capped_permanent_terminal(game, state);
        return;
    }
    let Some((_, handle)) = state
        .candidates
        .iter()
        .find(|(candidate_action, _)| *candidate_action == action_id)
        .copied()
    else {
        return; // stale/invalid pick (defensive)
    };
    state.accum.push(handle);
    if state.accum.len() == state.max as usize {
        run_count_capped_permanent_terminal(game, state);
        return;
    }
    state.candidates.retain(|(a, _)| *a != action_id);
    if state.candidates.is_empty() {
        run_count_capped_permanent_terminal(game, state);
        return;
    }
    install_count_capped_permanent_resume_step(game, state);
}

// â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€
// delete_one_per_opponent_color â€” per-color mandatory pick + batch delete
// (G-DSL-DELETE-ONE-PER-DISTINCT-OPPONENT-COLOR, EX9-074 Kimeramon Branch B).
// â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

/// The fixed 7-color game order Branch B iterates (DCGO iterates
/// `DataBase.CardColorNameDictionary.Values`; the concrete order only affects the
/// per-color prompt sequence, never which Digimon end up deleted).
const ALL_CARD_COLORS: [crate::enums::CardColor; 7] = [
    crate::enums::CardColor::Red,
    crate::enums::CardColor::Blue,
    crate::enums::CardColor::Yellow,
    crate::enums::CardColor::Green,
    crate::enums::CardColor::White,
    crate::enums::CardColor::Black,
    crate::enums::CardColor::Purple,
];

/// Human name for a color, substituted into the per-color prompt (`{color}`).
fn color_name(c: crate::enums::CardColor) -> &'static str {
    use crate::enums::CardColor::*;
    match c {
        Red => "Red",
        Blue => "Blue",
        Yellow => "Yellow",
        Green => "Green",
        White => "White",
        Black => "Black",
        Purple => "Purple",
    }
}

/// Re-derive the current color's candidates `(action_id, handle)`: opponent
/// Digimon whose synth-identity colors CONTAIN `color`, matching `filter` (if
/// any), excluding any permanent already in `picked`. Data-pure (read borrow
/// released before returning), so the frame stays `Clone` (rule 28).
fn per_color_delete_candidates(
    game: &crate::game::Game,
    state: &crate::resume::PerColorDeleteState,
    color: crate::enums::CardColor,
) -> Vec<(u16, PermanentHandle)> {
    use crate::action::space::encode_attack;
    let read = EffectReadContext::new_with_source_kind(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
    );
    let mut out = Vec::new();
    for index in 0..game.player(state.opponent).battle_area.len() {
        let handle = PermanentHandle {
            player: state.opponent,
            index: index as u8,
        };
        if state.picked.contains(&handle) {
            continue;
        }
        let perm = &game.player(state.opponent).battle_area[index];
        // Digimon-only (DCGO `IsPermanentExistsOnOpponentBattleAreaDigimon`).
        if !perm.is_digimon(&game.card_data) {
            continue;
        }
        // Synth-aware color read (ChangeColor overlays respected) â€”
        // `TopCard.CardColors.Contains(color)`.
        let colors = perm
            .synth_identity(&game.card_data, &game.modifiers, handle)
            .colors;
        if !colors.contains(&color) {
            continue;
        }
        // Â§15-15-5-3: a Digimon the effect can't affect (e.g. a `<Progress>`
        // attacker, Â§16-39-1) is still a legal target; the processing then
        // skips it or records a modifier the read path hides
        // (`EffectContext::can_affect_permanent`,
        // `ModifierRegistry::progress_shield`).
        // Extra author restriction (default: none).
        if let Some(filter) = &state.filter {
            if !eval_predicate_with_bindings(
                filter,
                &read,
                PredicateSubject::Permanent(handle),
                Some(&state.filter_bindings),
            ) {
                continue;
            }
        }
        out.push((encode_attack(state.opponent as u16, index as u16), handle));
    }
    out
}

/// Advance `state.color_index` to the next color with â‰¥1 legal candidate,
/// filling `state.candidates`. Returns `true` if a pickable color was found
/// (caller parks the mandatory pick); `false` if the color list is exhausted
/// (caller runs the terminal). Colors with no legal target are skipped
/// (DCGO's `if (HasMatchConditionPermanent(...))` gate).
fn per_color_delete_advance(
    game: &crate::game::Game,
    state: &mut crate::resume::PerColorDeleteState,
) -> bool {
    while state.color_index < state.colors.len() {
        let color = state.colors[state.color_index];
        let candidates = per_color_delete_candidates(game, state, color);
        if !candidates.is_empty() {
            state.candidates = candidates;
            return true;
        }
        state.color_index += 1;
    }
    false
}

/// Terminal: batch-delete every accumulated pick as a single unit (DCGO
/// `DestroyPermanentsClass(permanentToDelete).Destroy()`), then run the tail.
/// A granted/effect-driven deletion is the controller's own effect.
fn run_per_color_delete_terminal(
    game: &mut crate::game::Game,
    state: crate::resume::PerColorDeleteState,
) {
    // Â§15-15-5-3 / Â§15-15-5-1: an unaffected Digimon (a `<Progress>`
    // attacker, a `CannotBeAffected` immunity) can be picked, but the delete
    // doesn't affect it; the other picks are still deleted together.
    let deletable: Vec<PermanentHandle> = state
        .picked
        .iter()
        .copied()
        .filter(|h| {
            game.effect_can_affect_from(*h, state.prov.controller, state.prov.source_kind, state.runtime.source_identity())
        })
        .collect();
    if !deletable.is_empty() {
        // Attribute the deletion to the controller's effect so the cause is the
        // opponent's-Digimon-deleted-by-your-effect one DCGO uses (`OpponentEffect`
        // from the target's perspective). Pin `effect_source_player` = controller
        // for the batch (the resume terminal runs outside the queued-effect scope
        // that normally sets it), then infer the cause exactly like
        // `delete_permanent_with_effects`.
        let prev_source = game.effect_source_player;
        game.effect_source_player = Some(state.prov.controller);
        let cause = game.infer_deletion_cause(deletable[0]);
        game.delete_permanents_batch(deletable, cause);
        game.effect_source_player = prev_source;
    }
    let mut ctx = EffectContext::new_with_source_kind_and_override(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
        state.prov.override_pin,
    );
    let mut b = state.bindings;
    run_tail_preserving_trigger_context(
        &mut ctx,
        state.trigger_context,
        &state.inner_tail,
        &mut b,
        &state.runtime,
    );
    run_outer_conts(ctx.game, state.outer_conts);
}

/// Park (or re-park) the current color's MANDATORY OppField pick.
fn install_per_color_delete_resume_step(
    game: &mut crate::game::Game,
    state: crate::resume::PerColorDeleteState,
) {
    let valid_action_ids: Vec<u16> = state.candidates.iter().map(|(a, _)| *a).collect();
    let color = state.colors[state.color_index];
    let prompt = state.prompt.replace("{color}", color_name(color));
    game.current_phase = GamePhase::SelectTarget;
    game.pending_selection = Some(PendingSelection {
        card_choice: None,
        zone_owner: Some(state.opponent),
        kind: SelectionKind::OppField,
        selecting_player: state.selecting_player,
        previous_phase: state.previous_phase,
        valid_action_ids,
        is_optional: false, // mandatory â€” DCGO `canNoSelect: false`
        prompt,
        effect_choices: None,
        source_card: state.prov.source_card,
        source_permanent: state.prov.source_permanent,
        source_kind: state.prov.source_kind,
        callback: Box::new(|_g, _a| {}),
        on_decline: None,
    });
    game.pending_selection_resume = Some(crate::resume::ResumeStack {
        frames: vec![crate::resume::ResumeFrame::PerColorDeleteStep(state)],
    });
}

/// Entry point for `delete_one_per_opponent_color`: build the initial
/// per-color-delete state and either park the FIRST color's mandatory pick or â€”
/// if no opponent color has a legal target â€” run the terminal immediately
/// (batch-delete an empty list = no-op, then the tail). See the frame docs on
/// `crate::resume::PerColorDeleteState` for the full flow.
fn install_delete_one_per_opponent_color(
    ctx: &mut EffectContext<'_>,
    filter: Option<CompiledPredicate>,
    prompt: Option<String>,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let opponent = ctx.game.next_clockwise(ctx.player);
    let mut state = crate::resume::PerColorDeleteState {
        prov: crate::resume::ResumeProvenance {
            source_card: ctx.source_card,
            source_permanent: ctx.source_permanent,
            source_kind: ctx.source_kind,
            controller: ctx.player,
            override_pin: ctx.override_selecting_player(),
        },
        opponent,
        selecting_player: ctx.override_selecting_player().unwrap_or(ctx.player),
        previous_phase: ctx.game.current_phase,
        colors: ALL_CARD_COLORS.to_vec(),
        color_index: 0,
        filter,
        filter_bindings: bindings.clone(),
        picked: Vec::new(),
        candidates: Vec::new(),
        prompt: prompt.unwrap_or_else(|| "Select 1 {color} Digimon to delete".to_string()),
        inner_tail: Arc::new(tail),
        bindings,
        runtime,
        trigger_context: ctx.game.current_trigger_context.clone(),
        outer_conts: Vec::new(),
    };
    if per_color_delete_advance(ctx.game, &mut state) {
        install_per_color_delete_resume_step(ctx.game, state);
    } else {
        run_per_color_delete_terminal(ctx.game, state);
    }
}

/// Executor for one per-color pick. Decode the picked handle against the current
/// color's snapshot, append to `picked`, advance to the next color-with-a-target,
/// then re-park or run the terminal (batch-delete + tail).
fn run_per_color_delete_step(
    game: &mut crate::game::Game,
    mut state: crate::resume::PerColorDeleteState,
    action_id: u16,
    is_pass: bool,
) {
    if is_pass {
        // Mandatory pick â€” PASS is rejected upstream (is_optional=false), but be
        // defensive: treat an unexpected PASS as "no more to do" and finalize.
        run_per_color_delete_terminal(game, state);
        return;
    }
    let Some((_, handle)) = state
        .candidates
        .iter()
        .find(|(candidate_action, _)| *candidate_action == action_id)
        .copied()
    else {
        return; // stale/invalid pick (defensive)
    };
    state.picked.push(handle);
    // Move past the color we just resolved and find the next pickable color.
    state.color_index += 1;
    if per_color_delete_advance(game, &mut state) {
        install_per_color_delete_resume_step(game, state);
    } else {
        run_per_color_delete_terminal(game, state);
    }
}

/// A source picker only pays a trash cost when its immediate terminal explicitly
/// says so. Ordinary source transfers and partial trash effects keep their semantics.
pub(crate) fn source_selection_pays_trash_cost(
    tail: &[CompiledStep],
    binding: Option<&str>,
) -> bool {
    matches!(tail.first(), Some(CompiledStep::TrashSelectedSourcesAsCost { source_refs, .. }) if Some(source_refs.as_str()) == binding)
}

/// Re-derive the source-multi candidates `(action_id, source_ref)` for a
/// `SourceMultiState`, mirroring `source_multi_candidates` + the DSL installers'
/// filter (target restriction + `target_resolution_failed` + the
/// `CompiledPredicate` on `Source`/`Card` per `eval_on_card`). Data-pure.
pub(crate) fn source_multi_candidates_data(
    game: &crate::game::Game,
    state: &crate::resume::SourceMultiState,
) -> Vec<crate::selection::SourceSelectionRef> {
    use crate::selection::SourceSelectionRef;
    if state.target_resolution_failed {
        return Vec::new();
    }
    // Phase 1: collect (field, source, card) tuples (releases battle_area borrow
    // before the predicate read context borrows the game).
    let mut raw: Vec<(u8, usize, crate::card_source::CardHandle)> = Vec::new();
    for field_index in 0..game.player(state.of_player).battle_area.len() {
        let n = game.player(state.of_player).battle_area[field_index]
            .card_sources
            .len();
        if n <= 1 {
            continue;
        }
        for source_index in 0..(n - 1) {
            let card = game.player(state.of_player).battle_area[field_index].card_sources
                [source_index]
                .handle();
            raw.push((field_index as u8, source_index, card));
        }
    }
    // Phase 2: filter + encode.
    let read = crate::effect_context::EffectReadContext::new_with_source_kind(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
    );
    let mut out = Vec::new();
    for (field_index, source_index, card) in raw {
        if state.picked.iter().any(|p| p.card == card) {
            continue;
        }
        let permanent = PermanentHandle {
            player: state.of_player,
            index: field_index,
        };
        let source = SourceSelectionRef {
            permanent,
            field_index,
            source_index,
            card,
        };
        if state
            .target_permanent
            .is_some_and(|handle| source.permanent != handle)
        {
            continue;
        }
        if state.target_permanent.is_none()
            && state.of_player != state.prov.controller
            && !state.include_tamers
            && !game.permanent_is_digimon_for_rules(permanent)
        {
            continue;
        }
        if source_selection_pays_trash_cost(&state.inner_tail, state.bind_as.as_deref())
            && game.source_card_trash_blocked(permanent, card, state.prov.controller)
        {
            continue;
        }
        // Always evaluate on the Source subject: it degrades to the card for
        // every card-identity leaf, and additionally makes the host-aware
        // leaves (`host_kind_is`, `is_face_down`, `is_bottom_source`) work
        // for OPPONENT stacks too (`eval_on_card` is kept only for frame
        // compatibility). G-ENGINE-OPP-SOURCES-HOST-KIND.
        let _ = state.eval_on_card;
        let passes = eval_predicate_with_bindings(
            &state.filter,
            &read,
            PredicateSubject::Source(source),
            Some(&state.filter_bindings),
        );
        if !passes {
            continue;
        }
        out.push(source);
    }
    out
}

/// Data terminal for a source multi-pick: bind the picked sources as a
/// source-ref list, then run the inner tail (the trampoline's `final_callback`).
fn refresh_source_multi_prefix(game: &crate::game::Game, state: &mut crate::resume::SourceMultiState) {
    if let (Some(old_host), Some(identity)) = (state.target_permanent, state.target_carrier_identity) {
        if let Some(host) = game.resolve_source_play_host_identity(old_host, identity) {
            state.target_permanent = Some(host);
            if state.prov.source_permanent == Some(old_host) { state.prov.source_permanent = Some(host); }
        } else { state.target_resolution_failed = true; }
    }
    state.picked_pins.retain(|pin| pin.resolve_ref(game).is_some());
    state.picked = state.picked_pins.iter().filter_map(|pin| pin.resolve_ref(game)).collect();
}

fn run_source_multi_terminal(game: &mut crate::game::Game, mut state: crate::resume::SourceMultiState) {
    refresh_source_multi_prefix(game, &mut state);
    if state.picked.len() < usize::from(state.min) { return; }
    let mut ctx = EffectContext::new_with_source_kind_and_override(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
        state.prov.override_pin,
    );
    let mut b = state.bindings;
    if let Some(name) = &state.bind_as {
        b.insert_source_refs(name, state.picked);
    }
    run_tail_preserving_trigger_context(
        &mut ctx,
        state.trigger_context,
        &state.inner_tail,
        &mut b,
        &state.runtime,
    );
    // Nested multi-pick: run any outer-clause tails wrapped onto this frame, now
    // that the accumulated list is bound + the inner tail ran (the multi-pick has
    // terminated). Empty for a top-level (un-nested) multi-pick.
    if !ctx.cost_unpayable {
        run_outer_conts(ctx.game, state.outer_conts);
    }
}

/// Install (or re-park) a source-multi step over the carried candidate snapshot.
/// Mirrors `install_source_multi_selection`'s PendingSelection (phase, kind,
/// optional + PASS gating at/above `min`).
pub(crate) fn install_source_multi_resume_step(
    game: &mut crate::game::Game,
    mut state: crate::resume::SourceMultiState,
) {
    use crate::selection::{PendingSelection, SelectionKind};
    refresh_source_multi_prefix(game, &mut state);
    let picked = state.picked.len() as u8;
    let is_optional = picked >= state.min;
    if state.picked.len() + state.candidates.len() < usize::from(state.min) { return; }
    let pins = state.candidates.iter().filter_map(|source| {
        crate::card_choice_page::SourceChoicePin::capture(game, source.permanent, source.card)
    }).collect();
    let Some(mut owner) = crate::owned_card_choice::OwnedCardChoice::sources(game, pins, is_optional)
        else { return; };
    owner.require_source_prefix(usize::from(state.min), state.picked_pins.clone(), state.min == 0);
    let valid_action_ids = owner.valid_action_ids(game);
    game.current_phase = crate::enums::GamePhase::SelectSource;
    game.pending_selection = Some(PendingSelection {
        card_choice: Some(owner),
        zone_owner: None,
        kind: SelectionKind::SourceMulti {
            min: state.min,
            max: state.max,
            picked,
        },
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
        frames: vec![crate::resume::ResumeFrame::SourceMultiStep(state)],
    });
}

/// Executor for one source-multi pick (or PASS). Mirrors the recursive
/// `install_source_multi_selection`: decode against the carried snapshot,
/// live-revalidate the picked card, recompute candidates, then terminal
/// (exhausted/max at/above min) or re-park; PASS commits.
fn run_source_multi_step(
    game: &mut crate::game::Game,
    mut state: crate::resume::SourceMultiState,
    action_id: u16,
    is_pass: bool,
) {
    refresh_source_multi_prefix(game, &mut state);
    if is_pass {
        // PASS is only offered at/above min (the install gates it).
        run_source_multi_terminal(game, state);
        return;
    }
    let Some(source_ref) = game.resolved_card_choice.take().and_then(|choice| choice.source_ref())
    else {
        return; // stale/invalid pick (defensive)
    };
    // DCGO-parity live revalidation: only add if the snapshot card is still
    // present under its carrier (an intervening observer may have removed it).
    let still_present = state.candidates.iter().any(|candidate| candidate.card == source_ref.card);
    if still_present {
        if let Some(pin) = crate::card_choice_page::SourceChoicePin::capture(game, source_ref.permanent, source_ref.card) {
            state.picked_pins.push(pin);
            state.picked.push(source_ref);
        }
    }
    // Recompute candidates from live state (the recursive install's enumeration).
    let next_candidates = source_multi_candidates_data(game, &state);
    if next_candidates.is_empty() || state.picked.len() == state.max as usize {
        if state.picked.len() >= state.min as usize {
            run_source_multi_terminal(game, state);
        }
        return;
    }
    state.candidates = next_candidates;
    install_source_multi_resume_step(game, state);
}

/// Re-derive the cost-budget candidates `(action_id, handle, cost)` for a
/// `BudgetState`, mirroring `dp_budget_candidates` / `play_cost_budget_candidates`
/// but evaluating the carried `CompiledPredicate` (data-pure). Cost is DP or
/// printed play cost per the budget kind.
fn budget_candidates_data(
    game: &crate::game::Game,
    state: &crate::resume::BudgetState,
) -> Vec<(u16, PermanentHandle, i32)> {
    use crate::action::space::encode_attack;
    use crate::resume::BudgetKind;
    let read_ctx = crate::effect_context::EffectReadContext::new_with_source_kind(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
    );
    let mut out = Vec::new();
    for index in 0..game.player(state.opponent).battle_area.len() {
        let handle = PermanentHandle {
            player: state.opponent,
            index: index as u8,
        };
        if state.picked.contains(&handle) {
            continue;
        }
        if !eval_predicate_with_bindings(
            &state.filter,
            &read_ctx,
            PredicateSubject::Permanent(handle),
            Some(&state.filter_bindings),
        ) {
            continue;
        }
        // A permanent with no play cost (a DUAL top â€” DCGO HasPlayCost) is
        // never a play-cost-budget candidate. G-ENGINE-PLAY-COST-BUDGET-DUAL-TOP.
        if state.kind == BudgetKind::PlayCost
            && !game.player(state.opponent).battle_area[index]
                .top_card()
                .has_play_cost(&game.card_data)
        {
            continue;
        }
        let cost = match state.kind {
            BudgetKind::Dp => game.effective_dp(handle).unwrap_or(0),
            BudgetKind::PlayCost => i32::from(
                game.player(state.opponent).battle_area[index]
                    .top_card()
                    .play_cost(&game.card_data),
            ),
        };
        if cost <= state.remaining {
            out.push((encode_attack(0, index as u16), handle, cost));
        }
    }
    out
}

/// Data terminal for a cost-budget multi-pick: push effect targets for the
/// picked permanents (mirrors the trampoline's `final_callback` wrapper), bind
/// them as a permanent list, then run the inner tail.
fn run_budget_terminal(game: &mut crate::game::Game, state: crate::resume::BudgetState) {
    // Mirror select_opponent_permanents_by_*_budget's final_callback wrapper:
    // emit EffectTarget for the picked permanents before the body runs.
    let refs = crate::effect_context::selections::permanents_to_refs(game, &state.picked);
    crate::effect_context::selections::push_effect_target_multi(
        game,
        state.prov.controller,
        state.prov.source_card,
        refs,
    );
    let mut ctx = EffectContext::new_with_source_kind_and_override(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
        state.prov.override_pin,
    );
    let mut b = state.bindings;
    if let Some(name) = &state.bind_as {
        b.insert_permanent_list(name, state.picked);
    }
    run_tail_preserving_trigger_context(
        &mut ctx,
        state.trigger_context,
        &state.inner_tail,
        &mut b,
        &state.runtime,
    );
    // Nested multi-pick: run any outer-clause tails wrapped onto this frame, now
    // that the accumulated list is bound + the inner tail ran (the multi-pick has
    // terminated). Empty for a top-level (un-nested) multi-pick.
    run_outer_conts(game, state.outer_conts);
}

/// Install (or re-park) a cost-budget step: build the `PendingSelection` over the
/// recomputed candidates and stash the data frame. Mirrors
/// `install_dp_budget_selection` / `install_play_cost_budget_selection`
/// (phase/kind/optional + PASS gating at/above `min_picks`).
pub(crate) fn install_budget_resume_step(
    game: &mut crate::game::Game,
    state: crate::resume::BudgetState,
    candidates: Vec<(u16, PermanentHandle, i32)>,
) {
    use crate::action::space::PASS;
    use crate::resume::BudgetKind;
    use crate::selection::{PendingSelection, SelectionKind};
    let picked = state.picked.len() as u8;
    let is_optional = picked >= state.min_picks;
    let mut valid_action_ids: Vec<u16> = candidates.iter().map(|(a, _, _)| *a).collect();
    if is_optional {
        valid_action_ids.push(PASS);
    }
    let kind = match state.kind {
        BudgetKind::Dp => SelectionKind::DpBudget {
            remaining_dp: state.remaining,
            picked,
        },
        BudgetKind::PlayCost => SelectionKind::PlayCostBudget {
            remaining_play_cost: state.remaining,
            picked,
        },
    };
    game.current_phase = crate::enums::GamePhase::SelectBudgeted;
    game.pending_selection = Some(PendingSelection {
        card_choice: None,
        zone_owner: None,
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
        frames: vec![crate::resume::ResumeFrame::BudgetStep(state)],
    });
}

/// Executor for one cost-budget pick (or PASS). Mirrors the recursive
/// `install_dp_budget_selection` as data: decode -> subtract cost -> recompute
/// candidates -> terminal (exhausted at/above min) or re-park; PASS commits.
fn run_budget_step(
    game: &mut crate::game::Game,
    mut state: crate::resume::BudgetState,
    action_id: u16,
    is_pass: bool,
) {
    if is_pass {
        // PASS is only offered at/above min_picks (the install gates it), so the
        // accumulated list is committable.
        run_budget_terminal(game, state);
        return;
    }
    let candidates = budget_candidates_data(game, &state);
    let Some((_, chosen, cost)) = candidates
        .iter()
        .find(|(candidate_action, _, _)| *candidate_action == action_id)
        .copied()
    else {
        return; // stale/invalid pick (defensive)
    };
    state.picked.push(chosen);
    state.remaining -= cost;
    // Recompute candidates with the new pick + reduced budget (the recursive
    // install's candidate computation).
    let next_candidates = budget_candidates_data(game, &state);
    if next_candidates.is_empty() {
        // Mirror install_dp_budget_selection's empty-candidates branch: terminal
        // only if the floor is met; otherwise the clause fizzles (no bind/tail).
        if state.picked.len() >= state.min_picks as usize {
            run_budget_terminal(game, state);
        }
        return;
    }
    install_budget_resume_step(game, state, next_candidates);
}

/// Data terminal for an ordered permutation: bind the accumulated handles as an
/// (ordered) card list, then run the inner tail. Mirrors the closure trampoline's
/// `final_callback` (and `run_multipick_terminal`).
fn run_permutation_terminal(game: &mut crate::game::Game, state: crate::resume::PermutationState) {
    let mut ctx = EffectContext::new_with_source_kind_and_override(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
        state.prov.override_pin,
    );
    let mut b = state.bindings;
    if let Some(placement) = &state.placement {
        // order_remainder / remainder_permutation: place the ordered list back on
        // the deck (mirrors place_remainder_in_order); does NOT bind.
        place_remainder_in_order(&mut ctx, placement.player, &state.accum, placement.position);
    } else if let Some(name) = &state.bind_as {
        b.insert_card_list(name, state.accum);
    }
    run_tail_preserving_trigger_context(
        &mut ctx,
        state.trigger_context,
        &state.inner_tail,
        &mut b,
        &state.runtime,
    );
    // Nested multi-pick: run any outer-clause tails wrapped onto this frame, now
    // that the accumulated list is bound/placed + the inner tail ran (the
    // multi-pick has terminated). Empty for a top-level (un-nested) multi-pick.
    run_outer_conts(game, state.outer_conts);
}

/// Install (or re-park) an ordered-permutation step: build the `PendingSelection`
/// over the remaining items and stash the data frame so `resolve_generic_selection`
/// resumes through `run_resume`. Mirrors `install_permutation_step`'s
/// PendingSelection (phase, kind, mandatory).
pub(crate) fn install_permutation_resume_step(
    game: &mut crate::game::Game,
    state: crate::resume::PermutationState,
) {
    use crate::action::space::SEL_REVEAL_START;
    use crate::selection::{PendingSelection, SelectionKind};
    let n = state.remaining.len() as u8;
    let valid_action_ids: Vec<u16> = (0..state.remaining.len())
        .map(|i| SEL_REVEAL_START + i as u16)
        .collect();
    game.current_phase = crate::enums::GamePhase::SelectPermutation;
    game.pending_selection = Some(PendingSelection {
        card_choice: None,
        zone_owner: None,
        kind: SelectionKind::OrderedPermutation { remaining: n },
        selecting_player: state.selecting_player,
        previous_phase: state.previous_phase,
        valid_action_ids,
        is_optional: false,
        prompt: state.prompt.clone(),
        effect_choices: None,
        source_card: state.prov.source_card,
        source_permanent: state.prov.source_permanent,
        source_kind: state.prov.source_kind,
        // Vestigial during coexistence: run_resume is authoritative.
        callback: Box::new(|_g, _a| {}),
        on_decline: None,
    });
    game.pending_selection_resume = Some(crate::resume::ResumeStack {
        frames: vec![crate::resume::ResumeFrame::PermutationStep(state)],
    });
}

/// Executor for one ordered-permutation pick. Mirrors `install_permutation_step`
/// as data: decode the pick index into `remaining`, append to `accum`, then run
/// the terminal (list exhausted) or re-park for the next pick.
fn run_permutation_step(
    game: &mut crate::game::Game,
    mut state: crate::resume::PermutationState,
    action_id: u16,
) {
    let pick_idx = action_id.saturating_sub(crate::action::space::SEL_REVEAL_START) as usize;
    if pick_idx >= state.remaining.len() {
        return; // stale/invalid pick (defensive)
    }
    let picked = state.remaining.remove(pick_idx);
    state.accum.push(picked);
    if state.remaining.is_empty() {
        run_permutation_terminal(game, state);
    } else {
        install_permutation_resume_step(game, state);
    }
}

/// Run the outer-tail continuations composed onto a resume-driven selection by
/// `wrap_pending_selection_with_tail` (the data analog of the wrapped
/// callback). Each is run via `drain_or_rewrap_pending_tail` â€” so a cont that
/// itself parks a further select re-wraps onto it (threading deep nesting) â€”
/// after merging the bindings the just-run tail published (the
/// `dsl_resolved_tail_bindings` freshness channel, exactly as the closure
/// wrapper did). Conts run in push order.
pub(crate) fn run_outer_conts(
    game: &mut crate::game::Game,
    conts: Vec<crate::resume::OuterContinuation>,
) {
    crate::determinize::context_guard::check_world_continuation(game, "run_outer_conts");
    crate::determinize::context_guard::check_continuation_context(game, None, "run_outer_conts");
    for cont in &conts {
        crate::determinize::context_guard::check_continuation_context(
            game, cont.trigger_context.as_ref(), "run_outer_conts",
        );
    }
    // Every enclosing continuation was captured before this selection resolved.
    // Retain its new bindings for the whole chain, not just its first sibling.
    let mut fresh: Option<Bindings> = None;
    for cont in conts {
        if let Some(published) = game.dsl_resolved_tail_bindings.take() {
            if let Some(latest) = fresh.as_mut() {
                latest.merge_slots_from(&published);
            } else {
                fresh = Some(published);
            }
        }
        let mut merged = cont.bindings;
        if let Some(latest) = fresh.as_ref() {
            merged.merge_slots_from(latest);
        }
        if let Some(updated) = super::drain_or_rewrap_pending_tail_with_bindings(
            game,
            cont.source_card,
            cont.source_permanent,
            cont.player,
            (*cont.tail).clone(),
            merged,
            cont.runtime,
            cont.trigger_context,
        ) {
            if let Some(latest) = fresh.as_mut() {
                latest.merge_slots_from(&updated);
            } else {
                fresh = Some(updated);
            }
        }
    }
}

/// Data terminal for a count_capped multi-pick: bind the accumulated handles as
/// a card list, then run the inner tail (the data form of the trampoline's
/// `final_callback`).
pub(crate) fn named_source_groups_can_complete(groups: &crate::resume::NamedSourceGroups,
    live: &[crate::card_source::CardHandle], picked: &[crate::card_source::CardHandle], floor: usize) -> bool {
    let mut groups = groups.clone(); groups.members.retain(|(card, _)| live.contains(card));
    named_materials::maximum_matching(&groups, picked).is_some_and(|rank| rank >= floor.max(picked.len()))
}

pub(super) fn capture_material_pool(
    game: &mut crate::game::Game, zone: CountCappedZone, indices: &[usize],
) -> Option<Vec<crate::card_choice_page::SourceChoicePin>> {
    let CountCappedZone::Material(host) = zone else { return None; };
    let cards: Vec<_> = crate::effect_context::selections::material_zone_slice(game, host)?
        .iter().enumerate().filter(|(index, _)| indices.contains(index))
        .map(|(_, source)| source.handle()).collect();
    Some(cards.into_iter().filter_map(|card| crate::card_choice_page::SourceChoicePin::capture(game, host, card)).collect())
}

fn refresh_material_pool(game: &mut crate::game::Game, state: &mut crate::resume::MultiPickState) {
    let CountCappedZone::Material(old_host) = state.zone else { return; };
    if state.source_pool.is_none() {
        state.source_pool = capture_material_pool(game, state.zone, &state.candidate_indices);
    }
    let live: Vec<_> = state.source_pool.as_ref().into_iter().flatten()
        .filter_map(|pin| pin.resolve_ref(game)).collect();
    let mut accum = Vec::new();
    for &card in &state.accum {
        if live.iter().any(|source| source.card == card) && !accum.contains(&card) { accum.push(card); }
    }
    state.accum = accum;
    if let Some(source) = live.first() {
        state.zone = CountCappedZone::Material(source.permanent);
        if state.prov.source_permanent == Some(old_host) { state.prov.source_permanent = Some(source.permanent); }
    }
    let live_groups = state.named_groups.as_ref().map(|groups| {
        let mut groups = groups.clone();
        groups.members.retain(|(card, _)| live.iter().any(|source| source.card == *card));
        groups
    });
    let picked: Vec<_> = state.accum.iter().filter_map(|&card| game.card_data_for_handle(card)).collect();
    state.candidate_indices = live.iter().filter(|source| !state.accum.contains(&source.card))
        .filter(|source| state.distinct_by.is_none_or(|mode| game.card_data_for_handle(source.card)
            .is_some_and(|candidate| mode.admits(&picked, candidate))))
        .filter(|source| live_groups.as_ref().is_none_or(|groups| {
            let mut required = state.accum.clone(); required.push(source.card);
            named_materials::maximum_matching(groups, &required)
                .is_some_and(|n| n >= (state.min as usize).max(required.len()))
        })).map(|source| source.source_index).collect();
}

fn run_multipick_terminal(game: &mut crate::game::Game, mut state: crate::resume::MultiPickState) {
    refresh_material_pool(game, &mut state);
    let floor = state.min;
    if state.accum.len() < usize::from(floor) && !(state.is_optional_zero && state.accum.is_empty()) { return; }
    // Mirror select_count_capped_multi_min's final_callback: emit EffectTarget for
    // the picked cards before the body runs.
    let refs: Vec<crate::events::EventCardRef> = state
        .accum
        .iter()
        .filter_map(|h| {
            game.card_data_for_handle(*h)
                .map(|cd| crate::events::EventCardRef {
                    card_id: cd.card_id.clone(),
                    card_name: cd.card_name.clone(),
                })
        })
        .collect();
    crate::effect_context::selections::push_effect_target_multi(
        game,
        state.prov.controller,
        state.prov.source_card,
        refs,
    );
    let mut ctx = EffectContext::new_with_source_kind_and_override(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
        state.prov.override_pin,
    );
    let mut b = state.bindings;
    if let Some(name) = &state.bind_as {
        b.insert_card_list(name, state.accum);
    }
    run_tail_preserving_trigger_context(
        &mut ctx,
        state.trigger_context,
        &state.inner_tail,
        &mut b,
        &state.runtime,
    );
    // Nested multi-pick: run any outer-clause tails wrapped onto this frame, now
    // that the accumulated list is bound + the inner tail ran (the multi-pick has
    // terminated). Empty for a top-level (un-nested) multi-pick.
    run_outer_conts(game, state.outer_conts);
}

/// Install (or re-park) a count_capped multi-pick step: build the
/// `PendingSelection` over the remaining candidates and stash the data frame so
/// `resolve_generic_selection` resumes through `run_resume`. Mirrors
/// `install_count_capped_step`'s PendingSelection (phase, kind, is_optional).
pub(crate) fn install_multipick_step(
    game: &mut crate::game::Game,
    mut state: crate::resume::MultiPickState,
) {
    use crate::selection::{PendingSelection, SelectionKind};
    refresh_material_pool(game, &mut state);
    let picked = state.accum.len() as u8;
    let effective_min = state.min.max(if state.is_optional_zero { 0 } else { 1 });
    // `optional_zero` with `min > 0` = "decline entirely, or pick at least
    // `min`" (DCGO canNoSelect:true + canEndNotMax:false) â€”
    // G-DSL-COUNT-CAPPED-ANY-PLAYER-ZERO-OR-N.
    let is_optional = picked >= effective_min || (state.is_optional_zero && picked == 0);
    if matches!(state.zone, CountCappedZone::Material(_)) && state.accum.len() + state.candidate_indices.len() < usize::from(effective_min) { return; }
    let owner = if let CountCappedZone::Material(host) = state.zone {
        let Some(mut owner) = crate::owned_card_choice::OwnedCardChoice::material(game, host, &state.candidate_indices, is_optional)
            else { return; };
        let prefix = state.source_pool.as_ref().into_iter().flatten().copied()
            .filter(|pin| state.accum.contains(&pin.card())).collect();
        owner.require_source_prefix(usize::from(effective_min), prefix, state.is_optional_zero);
        owner.require_source_constraints(state.distinct_by, state.named_groups.clone());
        Some(owner)
    } else { None };
    let valid_action_ids: Vec<u16> = owner.as_ref().map(|owner| owner.valid_action_ids(game))
        .unwrap_or_else(|| state.candidate_indices.iter().map(|&i| state.range_start + i as u16).collect());
    game.current_phase = crate::enums::GamePhase::SelectBudgeted;
    // Mirror `install_count_capped_step`: a hand/trash pick over another
    // player's zone records that zone's owner.
    let zone_owner = (!matches!(state.zone, CountCappedZone::Material(_))
        && state.of_player != state.selecting_player)
        .then_some(state.of_player);
    game.pending_selection = Some(PendingSelection {
        card_choice: owner,
        zone_owner,
        kind: SelectionKind::CountCappedMultiSelect {
            min: effective_min,
            max: state.max,
            picked,
            distinct: state.distinct_by.is_some(),
        },
        selecting_player: state.selecting_player,
        previous_phase: state.previous_phase,
        valid_action_ids,
        is_optional,
        prompt: String::new(),
        effect_choices: None,
        source_card: state.prov.source_card,
        source_permanent: state.prov.source_permanent,
        source_kind: state.prov.source_kind,
        // Vestigial during coexistence: the resume data path is authoritative,
        // so this closure is never invoked (resolve_generic_selection dispatches
        // to run_resume whenever pending_selection_resume is set).
        callback: Box::new(|_g, _a| {}),
        on_decline: None,
    });
    game.pending_selection_resume = Some(crate::resume::ResumeStack {
        frames: vec![crate::resume::ResumeFrame::MultiPickStep(state)],
    });
}

/// Executor for one count_capped pick (or PASS). Mirrors
/// `install_count_capped_step`'s per-pick logic as data: decode â†’ accumulate â†’
/// auto-commit at `max` or when candidates are exhausted, else re-park; PASS
/// commits with whatever is accumulated (gated at/above the floor upstream).
fn run_multipick_step(
    game: &mut crate::game::Game,
    mut state: crate::resume::MultiPickState,
    action_id: u16,
    is_pass: bool,
) {
    use crate::effect_context::selections::{material_zone_slice, CountCappedZone};
    refresh_material_pool(game, &mut state);
    if is_pass {
        run_multipick_terminal(game, state);
        return;
    }
    let pick_zone_idx = if let CountCappedZone::Material(old_host) = state.zone {
        let Some(source) = game.resolved_card_choice.take().and_then(|choice| choice.source_ref())
            else { return; };
        state.zone = CountCappedZone::Material(source.permanent);
        if state.prov.source_permanent == Some(old_host) {
            state.prov.source_permanent = Some(source.permanent);
        }
        source.source_index
    } else { action_id.saturating_sub(state.range_start) as usize };
    let card_handle = match state.zone {
        CountCappedZone::Hand => game
            .player(state.of_player)
            .hand
            .get(pick_zone_idx)
            .map(|c| c.handle()),
        CountCappedZone::Trash => game
            .player(state.of_player)
            .trash
            .get(pick_zone_idx)
            .map(|c| c.handle()),
        CountCappedZone::Material(ph) => material_zone_slice(game, ph)
            .and_then(|s| s.get(pick_zone_idx))
            .map(|c| c.handle()),
    };
    let Some(card_handle) = card_handle else {
        return; // stale/invalid pick (defensive)
    };
    if state.accum.contains(&card_handle) { return; }
    state.accum.push(card_handle);
    // Auto-commit when max reached.
    if state.accum.len() == state.max as usize {
        run_multipick_terminal(game, state);
        return;
    }
    if matches!(state.zone, CountCappedZone::Material(_)) {
        refresh_material_pool(game, &mut state);
        if state.candidate_indices.is_empty() {
            run_multipick_terminal(game, state);
        } else { install_multipick_step(game, state); }
        return;
    }
    // Recompute candidates: drop the picked index; with distinct_by, also drop
    // any remaining index sharing the constrained attribute with a pick.
    let old_candidates = std::mem::take(&mut state.candidate_indices);
    let new_candidates: Vec<usize> = if let Some(mode) = state.distinct_by {
        let accum_data_indices: Vec<usize> = state
            .accum
            .iter()
            .filter_map(|&h| {
                let slice: &[crate::card_source::CardSource] = match state.zone {
                    CountCappedZone::Hand => &game.player(state.of_player).hand,
                    CountCappedZone::Trash => &game.player(state.of_player).trash,
                    CountCappedZone::Material(ph) => match material_zone_slice(game, ph) {
                        Some(s) => s,
                        None => return None,
                    },
                };
                slice.iter().find(|c| c.handle() == h).map(|c| c.data_index)
            })
            .collect();
        old_candidates
            .into_iter()
            .filter(|&i| i != pick_zone_idx)
            .filter(|&i| {
                let cand_data_idx = match state.zone {
                    CountCappedZone::Hand => game.player(state.of_player).hand[i].data_index,
                    CountCappedZone::Trash => game.player(state.of_player).trash[i].data_index,
                    CountCappedZone::Material(ph) => match material_zone_slice(game, ph) {
                        Some(s) => s[i].data_index,
                        None => return false,
                    },
                };
                let cand_data = &game.card_data[cand_data_idx];
                let picked: Vec<&crate::card_data::CardData> = accum_data_indices
                    .iter()
                    .map(|&i| &game.card_data[i])
                    .collect();
                mode.admits(&picked, cand_data)
            })
            .collect()
    } else {
        old_candidates
            .into_iter()
            .filter(|&i| i != pick_zone_idx)
            .collect()
    };
    let new_candidates = if let Some(groups) = &state.named_groups {
        new_candidates
            .into_iter()
            .filter(|&i| {
                let CountCappedZone::Material(ph) = state.zone else {
                    return false;
                };
                let Some(card) = material_zone_slice(game, ph).and_then(|s| s.get(i)) else {
                    return false;
                };
                let mut required = state.accum.clone();
                required.push(card.handle());
                named_materials::maximum_matching(groups, &required)
                    .is_some_and(|n| n >= (state.min as usize).max(required.len()))
            })
            .collect()
    } else {
        new_candidates
    };
    // No candidates left â†’ commit with what we have.
    if new_candidates.is_empty() {
        run_multipick_terminal(game, state);
        return;
    }
    state.candidate_indices = new_candidates;
    install_multipick_step(game, state);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallResult {
    NotSelection,
    Continue,
    TailAlreadyRan,
    Parked,
}

fn selection_result(ctx: &EffectContext<'_>) -> InstallResult {
    if ctx.game.pending_selection.is_some() {
        InstallResult::Parked
    } else {
        InstallResult::Continue
    }
}

/// collapse Â§1 â€” compose a select step's explicit scoped `then` action-tail
/// with the implicit dispatcher `tail` into the single tail the install helper
/// captures: `then ++ tail`. `then` runs first (on accept, binding in scope),
/// then the rest of the process body. The install helper either parks (running
/// the composed tail via its callback on resolve) or no-ops when there are no
/// candidates (the outer loop then runs `tail` alone via `Continue`) â€” so the
/// implicit `tail` runs exactly once and `then` runs only on a pick. This
/// mirrors the `SelectOwnSources` exemplar and is closure-free (cloneable VM
/// `ResumeFrame::RunTail` data).
fn compose_then_tail(then: &[CompiledStep], tail: &[CompiledStep]) -> Vec<CompiledStep> {
    let mut inner = then.to_vec();
    inner.extend_from_slice(tail);
    inner
}

/// collapse §3.1/§3.2 — the binary top/bottom pick shared by every
/// place-on-security verb carrying `position: choice`. Install a top/bottom
/// EffectChoice, then re-run `make_step(<concrete end>)` followed by `tail`
/// through `run_steps`, so a tail that parks (and the resume frame that carries
/// it) is captured correctly. Closure-free data (`ResumeFrame::RunTail`), so
/// `Game: Clone` stays faithful.
fn install_security_position_choice(
    ctx: &mut EffectContext<'_>,
    tail: &[CompiledStep],
    bindings: Bindings,
    runtime: &StepRuntime,
    make_step: impl Fn(CompiledStackPosition) -> CompiledStep,
) -> InstallResult {
    let branch = |pos: CompiledStackPosition| {
        let mut t = vec![make_step(pos)];
        t.extend_from_slice(tail);
        Arc::new(t)
    };
    let tail_top = branch(CompiledStackPosition::Top);
    let tail_bottom = branch(CompiledStackPosition::Bottom);
    let trigger_context = ctx.game.current_trigger_context.clone();
    let runtime = runtime.clone();
    let branches_for_resume = vec![Arc::clone(&tail_top), Arc::clone(&tail_bottom)];
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player = ctx.player;
    let override_pin = ctx.override_selecting_player();
    ctx.select_effect_choice(
        "Place as the top or bottom security card",
        vec![
            "Top of security".to_string(),
            "Bottom of security".to_string(),
        ],
        move |cb_ctx, idx| {
            let branch = if idx == 0 { &tail_top } else { &tail_bottom };
            let mut b = bindings.clone();
            run_tail_preserving_trigger_context(cb_ctx, trigger_context, branch, &mut b, &runtime);
        },
    );
    if ctx.game.pending_selection.is_some() {
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::RunTail {
                prov: crate::resume::ResumeProvenance {
                    source_card,
                    source_permanent,
                    source_kind,
                    controller: player,
                    override_pin,
                },
                select_kind: crate::resume::ResumeSelectKind::EffectChoice {
                    post: Some(crate::resume::EffectChoicePostAction::RunTailBranch {
                        branches: branches_for_resume,
                    }),
                },
                bind_as: None,
                inner_tail: Arc::new(Vec::new()),
                outer_conts: Vec::new(),
                bindings: bindings_for_resume,
                runtime: runtime_for_resume,
                trigger_context: trigger_for_resume,
                decline: crate::resume::ResumeDecline::None,
            }],
        });
    }
    selection_result(ctx)
}

/// A card pick whose filter carries a play-legality leaf (`can_play_from_effect_without_cost` /
/// `can_play_or_use_from_effect`, authored or added by `digimon_dsl::play_candidates`) reads the
/// "can't play Digimon / Tamers by effects" and trash-play locks. Those locks are continuous effects
/// (Pillomon (BT9-033) "[All Turns] Players can't play Digimon by effects"), materialized by
/// `Game::tick_declarative_effects`, and an EARLIER step of the same effect can have removed their
/// source since the last tick: Eye of the Gorgon (BT9-108) deletes Pillomon and then offers the
/// trash pick. A continuous effect stops applying the moment its source leaves (DCGO evaluates
/// `CanPlayAsNewPermanent` live in `CanSelectCardCondition`, BT9_108.cs:47), and the sub-effects of
/// one effect resolve in order (judge quiz "Card resolution" Q7: the play succeeds), so the
/// candidates must be read against the current board, not the state of the last tick. Without this
/// the injected leaf filtered the card out and the printed play was never offered.
///
/// Called by the step dispatcher (`run_leaf_step`) before ANY step installs, so it covers every
/// selection the pass marks (`digimon_dsl::play_candidates::step_reads_play_legality`: hand, trash,
/// reveal, reveal buckets, security, union zones, materials, digivolution sources, zone cards), not
/// only the ones `try_install` dispatches. The tick is fingerprint-memoized, so it is a no-op when
/// nothing declarative-relevant changed. G-ENGINE-PLAY-PICK-STALE-CONTINUOUS-STATE.
pub(super) fn settle_continuous_state_for_play_pick(step: &CompiledStep, ctx: &mut EffectContext<'_>) {
    if digimon_dsl::play_candidates::step_reads_play_legality(step) {
        ctx.game.tick_declarative_effects();
    }
}

/// Installs a selection step or reports how the dispatcher should advance.
///
/// Most selection steps park by installing the remainder as their callback.
/// Some unsupported or empty selections no-op and let the dispatcher continue
/// with the next step. Reveal-bucket selections can complete synchronously and
/// run the captured tail from inside their callback.
pub fn try_install(
    step: &CompiledStep,
    tail: &[CompiledStep],
    ctx: &mut EffectContext<'_>,
    bindings: Bindings,
    runtime: &StepRuntime,
) -> InstallResult {
    match step {
        CompiledStep::PaySourcePrefix {
            host_filter,
            minimum,
            optional,
        } => {
            super::source_prefix_payment::install(
                ctx,
                host_filter.clone(),
                *minimum,
                *optional,
                tail.to_vec(),
                bindings,
                runtime.clone(),
            );
            if ctx.game.pending_selection.is_some() {
                InstallResult::Parked
            } else {
                InstallResult::TailAlreadyRan
            }
        }
        CompiledStep::SelectHand {
            of,
            filter,
            bind_as,
            prompt,
            optional,
            cost,
            then,
            ..
        } => {
            install_select_hand(
                ctx,
                *of,
                filter.clone(),
                bind_as.clone(),
                prompt.clone(),
                *optional,
                *cost,
                compose_then_tail(then, tail),
                bindings,
                runtime.clone(),
            );
            selection_result(ctx)
        }
        CompiledStep::SelectTrash {
            of,
            filter,
            bind_as,
            prompt,
            optional,
            cost,
            then,
            ..
        } => {
            install_select_trash(
                ctx,
                *of,
                filter.clone(),
                bind_as.clone(),
                prompt.clone(),
                *optional,
                *cost,
                compose_then_tail(then, tail),
                bindings,
                runtime.clone(),
            );
            selection_result(ctx)
        }
        CompiledStep::UseOptionFromHand {
            of,
            filter,
            use_cost_lte_opponent_memory,
            optional,
            prompt,
        } => {
            install_use_option_from_hand(
                ctx,
                *of,
                filter.clone(),
                *use_cost_lte_opponent_memory,
                *optional,
                prompt.clone(),
                tail.to_vec(),
                bindings,
                runtime.clone(),
            );
            selection_result(ctx)
        }
        CompiledStep::UseOptionFromTrash {
            of,
            filter,
            cost_delta,
            optional,
            prompt,
        } => {
            let delta = crate::dsl_cards::step::play_digivolve::lower_cost_delta(
                cost_delta.as_ref(),
                ctx,
                &bindings,
            );
            install_use_option_from_trash(
                ctx,
                *of,
                filter.clone(),
                delta,
                *optional,
                prompt.clone(),
                tail.to_vec(),
                bindings,
                runtime.clone(),
            );
            selection_result(ctx)
        }
        CompiledStep::SelectOwnPermanent {
            filter,
            bind_as,
            selector,
            prompt,
            optional,
            continue_on_decline,
            offer_unpayable_deletion_payers,
            then,
            ..
        } => {
            install_select_own_permanent(
                ctx,
                filter.clone(),
                *selector,
                bind_as.clone(),
                prompt.clone(),
                *optional,
                *continue_on_decline,
                compose_then_tail(then, tail),
                bindings,
                runtime.clone(),
                *offer_unpayable_deletion_payers,
            );
            selection_result(ctx)
        }
        CompiledStep::TrashBottomFaceDownSourceUnderTamer {
            of,
            optional,
            continue_on_decline,
            bind_as,
        } => {
            // Bundled activation cost: "pick one of `of`'s Tamers with a
            // face-down card under it â†’ trash its bottom (lowest) face-down
            // card". Payable iff the shared count
            // (`face_down_sources_under_tamers`, the Â§15-7-4 guard's own
            // count) is â‰¥1; the pick offers `{ kind: tamer }` permanents with
            // `face_down_cards_under` â‰¥1.
            let player = resolve_player(ctx, *of);
            let filter = CompiledPredicate {
                kind: Some(digimon_dsl::compiled::CompiledCardKind::Tamer),
                ..CompiledPredicate::default()
            };
            if face_down_sources_under_tamers(&ctx.as_read(), player) == 0 {
                // The cost is unpayable: no Tamer has a face-down stash. Abort
                // the clause â€” the dispatcher must stop and the tail (the rest
                // of the process) must NOT run. `TailAlreadyRan` here means
                // "dispatcher, stop; do not run the remaining steps".
                //
                // Flag the unpayable abort so the `cost_reduction` `pay_cost_fn`
                // lowering does NOT credit a reduction that was never paid for
                // (this clean abort maps to `RunOutcome::Synchronous`, otherwise
                // indistinguishable from a genuinely-paid synchronous cost).
                // `G-COST-REDUCTION-INTERACTIVE-PAY-COST`.
                ctx.cost_unpayable = true;
                return InstallResult::TailAlreadyRan;
            }
            // `continue_on_decline` (G-OPTIONAL-TRASH-FACE-DOWN-UNDER-TAMER-
            // DECLINE-TAIL): a PASS runs the same tail with `bind_as` unbound,
            // so the clause can tell a declined cost from a paid one (DCGO
            // `canNoSelect` + `RemoveUse()`, owner ruling 2026-11-23).
            let decline_tail = (*optional && *continue_on_decline).then(|| {
                (
                    Arc::new(tail.to_vec()),
                    bindings.clone(),
                    runtime.clone(),
                    ctx.game.current_trigger_context.clone(),
                )
            });
            install_trash_bottom_face_down_source_under_tamer(
                ctx,
                filter,
                *optional,
                bind_as.clone(),
                tail.to_vec(),
                bindings,
                runtime.clone(),
            );
            if let Some((d_tail, d_bindings, d_runtime, d_trigger)) = decline_tail {
                attach_any_permanent_continue_on_decline(
                    ctx, d_tail, d_bindings, d_runtime, d_trigger,
                );
            }
            // With â‰¥1 candidate, `select_own_permanent` always installs a
            // pending selection (even a single candidate is exposed as a
            // 1-option selection â€” no auto-resolve; `optional` adds a PASS), so
            // this parks. On a PASS decline (`optional`), the callback never
            // runs, so nothing is trashed and the tail is skipped.
            selection_result(ctx)
        }
        CompiledStep::TrashBottomFaceDownSourcesUnderTamers { of, count } => {
            // Multi-count / multi-Tamer activation cost: trash `count` bottom
            // face-down sources total, distributed across `of`'s Tamers. The
            // cost is unpayable (abort the clause) when fewer than `count`
            // face-down sources exist across all the controller's Tamers.
            // G-TRASH-N-BOTTOM-FACE-DOWN-UNDER-TAMER.
            let player = resolve_player(ctx, *of);
            let available = total_face_down_sources_under_tamers(ctx, player, &bindings);
            if (*count as usize) == 0 {
                // Degenerate count: nothing to pay, run the tail directly.
                let mut b = bindings.clone();
                let trigger_context = ctx.game.current_trigger_context.clone();
                run_tail_preserving_trigger_context(ctx, trigger_context, tail, &mut b, runtime);
                return InstallResult::TailAlreadyRan;
            }
            if available < *count as usize {
                // Fewer than `count` face-down sources â‡’ unpayable cost. Abort
                // the clause: stop the dispatcher and do NOT run the tail
                // (the digivolve). Mirrors the single-trash unpayable abort.
                ctx.cost_unpayable = true;
                return InstallResult::TailAlreadyRan;
            }
            // One Tamer pick per card; the cards are trashed together as one
            // event after the last pick (Â§15-5-2).
            let trigger_context = ctx.game.current_trigger_context.clone();
            install_trash_n_bottom_face_down_sources_under_tamers(
                ctx,
                player,
                *count,
                Vec::new(),
                Arc::new(tail.to_vec()),
                bindings,
                runtime.clone(),
                trigger_context,
            );
            // The first Tamer pick always installs (â‰¥`count`â‰¥1 face-down source
            // exists â‡’ â‰¥1 eligible Tamer), so this parks.
            selection_result(ctx)
        }
        CompiledStep::TrashLinkCardOfOwnDigimon { of, optional } => {
            // Link-card-trash ACTIVATION cost (BT25-073 Dragomon). Pre-filter the
            // controller's Digimon that carry â‰¥1 link card (DCGO
            // `CanSelectPermanentCondition = IsPermanentExistsOnOwnerBattleAreaDigimon
            // && !HasNoLinkCards`). When none qualify the cost is unpayable â€” abort
            // the clause (stop the dispatcher, do NOT run the tail).
            let player = resolve_player(ctx, *of);
            let candidates = own_digimon_with_link_cards(ctx, player);
            if candidates.is_empty() {
                // Same unpayable-abort contract as the face-down-trash cost:
                // flag it so an interactive cost-reduction pay_cost is not
                // credited for a cost that never resolved. G-DSL-LINK-TRASH-AS-COST
                // / G-COST-REDUCTION-INTERACTIVE-PAY-COST.
                ctx.cost_unpayable = true;
                return InstallResult::TailAlreadyRan;
            }
            install_trash_link_card_of_own_digimon(
                ctx,
                player,
                *optional,
                tail.to_vec(),
                bindings,
                runtime.clone(),
            );
            // With â‰¥1 candidate the first `select_own_permanent` always installs a
            // pending selection (single candidate is a 1-option select â€” no
            // auto-resolve; `optional` adds a PASS), so this parks. On PASS the
            // callback never runs â†’ nothing trashed â†’ tail skipped.
            selection_result(ctx)
        }
        CompiledStep::TrashOptionFromOwnStacks { of, optional } => {
            // Trash-Option-from-{digivolution|link}-cards ACTIVATION cost
            // (BT25-085 BeelStarmon). Pre-filter the controller's Digimon whose
            // digivolution cards (below the top) OR link cards carry â‰¥1 Option
            // (DCGO `PermanentWithTrashableCard = IsPermanentExistsOnOwnerBattle
            // AreaDigimon && DigivolutionOrLinkCards.Any(IsOption)`). When none
            // qualify the cost is unpayable â€” abort the clause (stop the
            // dispatcher, do NOT run the tail).
            let player = resolve_player(ctx, *of);
            let candidates = own_digimon_with_stack_options(ctx, player);
            if candidates.is_empty() {
                // Same unpayable-abort contract as the link-card-trash cost.
                // G-DSL-TRASH-OPTION-FROM-SOURCES-AS-COST /
                // G-COST-REDUCTION-INTERACTIVE-PAY-COST.
                ctx.cost_unpayable = true;
                return InstallResult::TailAlreadyRan;
            }
            install_trash_option_from_own_stacks(
                ctx,
                player,
                *optional,
                tail.to_vec(),
                bindings,
                runtime.clone(),
            );
            // With â‰¥1 candidate the first `select_own_permanent` always installs a
            // pending selection, so this parks. On PASS the callback never runs â†’
            // nothing trashed â†’ tail skipped.
            selection_result(ctx)
        }
        CompiledStep::SelectOpponentPermanent {
            filter,
            bind_as,
            selector,
            prompt,
            optional,
            continue_on_decline,
            offer_unpayable_deletion_payers,
            then,
            ..
        } => {
            install_select_opponent_permanent(
                ctx,
                filter.clone(),
                *selector,
                bind_as.clone(),
                prompt.clone(),
                *optional,
                *continue_on_decline,
                compose_then_tail(then, tail),
                bindings,
                runtime.clone(),
                *offer_unpayable_deletion_payers,
            );
            selection_result(ctx)
        }
        CompiledStep::SelectAnyPermanent {
            filter,
            bind_as,
            selector,
            prompt,
            optional,
            continue_on_decline,
            offer_unpayable_deletion_payers,
            then,
            ..
        } => {
            // `continue_on_decline` runs the OUTER tail on PASS (the binding
            // stays unresolved) â€” captured before the install consumes it.
            let decline_tail = (*optional && *continue_on_decline).then(|| {
                (
                    Arc::new(tail.to_vec()),
                    bindings.clone(),
                    runtime.clone(),
                    ctx.game.current_trigger_context.clone(),
                )
            });
            install_select_any_permanent(
                ctx,
                filter.clone(),
                None,
                *selector,
                bind_as.clone(),
                prompt.clone(),
                *optional,
                *continue_on_decline,
                compose_then_tail(then, tail),
                bindings,
                runtime.clone(),
                *offer_unpayable_deletion_payers,
            );
            if let Some((d_tail, d_bindings, d_runtime, d_trigger)) = decline_tail {
                attach_any_permanent_continue_on_decline(
                    ctx, d_tail, d_bindings, d_runtime, d_trigger,
                );
            }
            selection_result(ctx)
        }
        CompiledStep::SelectDnaPair {
            left_filter,
            right_filter,
            bind_left_as,
            bind_right_as,
            prompt,
            optional,
            ..
        } => {
            install_select_dna_pair(
                ctx,
                left_filter.clone(),
                right_filter.clone(),
                bind_left_as.clone(),
                bind_right_as.clone(),
                prompt.clone(),
                *optional,
                tail.to_vec(),
                bindings,
                runtime.clone(),
            );
            selection_result(ctx)
        }
        CompiledStep::SelectCountCappedMulti {
            of,
            zone,
            max,
            min,
            clamp_to_available,
            bind_as,
            prompt,
            optional_zero,
            distinct_by,
            filter,
            ..
        } => {
            let target_player = resolve_player(ctx, *of);
            let max_value = resolve_count_bound(ctx, max, &bindings);
            let Some(candidate_count) =
                count_capped_candidate_count(ctx, target_player, *zone, filter, Some(&bindings))
            else {
                return InstallResult::Continue;
            };
            // When fewer candidates exist than the required minimum, the step
            // installs nothing AND does not run the captured tail â€” the
            // required cost is unpayable. G-SELECT-MULTI-MIN. A
            // `clamp_to_available` (MP-30/31 effect-target) selection is never
            // unpayable: it affects `min(max, available)` instead.
            let min_unpayable = !*clamp_to_available && *min > 0 && candidate_count < *min as usize;
            let completes_synchronously =
                !min_unpayable && (candidate_count == 0 || max_value == 0);
            // MP-30/31 for card zones (hand/trash): a `clamp_to_available`
            // effect-target pick MUST take `min(max, available)` cards — the
            // battle-area path clamps inside `install_select_count_capped_
            // permanents`; card zones fold it into the pick floor here.
            // Driver BT13-033 ("returning them ... so that 8 remain": exactly
            // hand-8 picks, DCGO canEndNotMax:false).
            let effective_min = if *clamp_to_available
                && !matches!(zone, digimon_dsl::compiled::CompiledZone::BattleArea)
            {
                (*min).max((max_value as usize).min(candidate_count) as u8)
            } else {
                *min
            };
            install_select_count_capped_multi(
                ctx,
                *of,
                *zone,
                effective_min,
                max_value,
                *clamp_to_available,
                filter.clone(),
                bind_as.clone(),
                prompt.clone(),
                *optional_zero,
                map_distinct_by(*distinct_by),
                tail.to_vec(),
                bindings,
                runtime.clone(),
            );
            if ctx.game.pending_selection.is_some() {
                InstallResult::Parked
            } else if completes_synchronously {
                InstallResult::TailAlreadyRan
            } else {
                // min_unpayable: the required cost cannot be paid. Nothing was
                // installed and the captured tail (e.g. a later
                // `cancel_replacement`) must NOT run â€” report TailAlreadyRan so
                // the dispatcher stops the slice atomically. This is the
                // cost-then-cancel guard: an unpayable cost aborts the whole
                // process rather than letting the cancel fire for free.
                debug_assert!(min_unpayable);
                InstallResult::TailAlreadyRan
            }
        }
        CompiledStep::DeleteOnePerOpponentColor { filter, prompt } => {
            install_delete_one_per_opponent_color(
                ctx,
                filter.as_deref().cloned(),
                prompt.clone(),
                tail.to_vec(),
                bindings,
                runtime.clone(),
            );
            if ctx.game.pending_selection.is_some() {
                InstallResult::Parked
            } else {
                // No opponent color had a legal target: the terminal already ran
                // (batch-delete of an empty list is a no-op) and consumed the tail.
                InstallResult::TailAlreadyRan
            }
        }
        CompiledStep::SelectEffectChoice {
            labels,
            legal_when,
            bind_as,
            prompt,
            ..
        } => {
            // G-DSL-EFFECT-CHOICE-BRANCH-LEGALITY â€” evaluate per-branch
            // legality at install time (absent = every label legal).
            let legal: Vec<usize> = {
                let rctx = ctx.as_read();
                (0..labels.len())
                    .filter(|&i| match legal_when.as_ref().and_then(|c| c.get(i)) {
                        Some(cond) => eval_predicate_with_bindings(
                            cond,
                            &rctx,
                            PredicateSubject::None,
                            Some(&bindings),
                        ),
                        None => true,
                    })
                    .collect()
            };
            match legal.as_slice() {
                // No legal branch: nothing to choose. Bind nothing (branch
                // `if`s on the unbound index fail) and let the tail continue.
                [] => InstallResult::Continue,
                // Exactly one legal branch: a one-option choice is not a
                // choice (DCGO `SetBool(onlyLegalBranch)`, same collapse as
                // `select_union_zone` / single-destination remainder). Bind it
                // and run the tail inline â€” no prompt.
                [only] => {
                    let mut b = bindings;
                    if let Some(name) = bind_as {
                        b.insert_literal(name, *only as i64);
                    }
                    run_steps_with_runtime(tail, ctx, &mut b, runtime);
                    if ctx.game.pending_selection.is_some() {
                        InstallResult::Parked
                    } else {
                        InstallResult::TailAlreadyRan
                    }
                }
                _ => {
                    install_select_effect_choice(
                        ctx,
                        labels.clone(),
                        bind_as.clone(),
                        prompt.clone(),
                        tail.to_vec(),
                        bindings,
                        runtime.clone(),
                    );
                    // Mask illegal branches out of the prompt. Action ids stay
                    // `HAND_EFFECT_START + label_index`, so the resolve path's
                    // index mapping (closure + resume frame) is unchanged.
                    if legal.len() < labels.len() {
                        if let Some(sel) = ctx.game.pending_selection.as_mut() {
                            if sel.kind == SelectionKind::EffectChoice {
                                let allowed: Vec<u16> = legal
                                    .iter()
                                    .map(|&i| crate::action::space::HAND_EFFECT_START + i as u16)
                                    .collect();
                                sel.valid_action_ids.retain(|id| allowed.contains(id));
                                if let Some(choices) = sel.effect_choices.as_mut() {
                                    choices.retain(|c| allowed.contains(&c.action_id));
                                }
                            }
                        }
                    }
                    selection_result(ctx)
                }
            }
        }
        CompiledStep::SelectReveal {
            of,
            filter,
            bind_as,
            prompt,
            optional,
            then,
            ..
        } => {
            return if install_select_reveal(
                ctx,
                *of,
                filter.clone(),
                bind_as.clone(),
                prompt.clone(),
                *optional,
                compose_then_tail(then, tail),
                tail.to_vec(),
                bindings,
                runtime.clone(),
            ) {
                InstallResult::Parked
            } else {
                InstallResult::Continue
            };
        }
        CompiledStep::PlaceRemainderOnDeck { of, position }
            if *position != CompiledStackPosition::Choice =>
        {
            let player = resolve_player(ctx, *of);
            install_remainder_permutation_with_tail(
                ctx,
                player,
                super::map_stack_position(*position),
                tail.to_vec(),
                bindings,
                runtime.clone(),
            )
        }
        // collapse Â§3.1 â€” `place_remainder_on_deck` with `position: choice`.
        // Install a binary top/bottom pick; the chosen branch re-runs
        // place_remainder at the concrete end THROUGH run_steps, so the
        // remainder-ordering selection it installs and the outer tail are both
        // captured/parked correctly. Non-Choice positions are matched above so
        // fixed-position remainder placement also uses the resume-backed
        // permutation frame instead of the legacy callback helper.
        CompiledStep::PlaceRemainderOnDeck {
            of,
            position: CompiledStackPosition::Choice,
        } => {
            let branch = |pos: CompiledStackPosition| {
                let mut t = vec![CompiledStep::PlaceRemainderOnDeck {
                    of: *of,
                    position: pos,
                }];
                t.extend_from_slice(tail);
                Arc::new(t)
            };
            let tail_top = branch(CompiledStackPosition::Top);
            let tail_bottom = branch(CompiledStackPosition::Bottom);
            let trigger_context = ctx.game.current_trigger_context.clone();
            let runtime = runtime.clone();
            let branches_for_resume = vec![Arc::clone(&tail_top), Arc::clone(&tail_bottom)];
            let bindings_for_resume = bindings.clone();
            let runtime_for_resume = runtime.clone();
            let trigger_for_resume = trigger_context.clone();
            let source_card = ctx.source_card;
            let source_permanent = ctx.source_permanent;
            let source_kind = ctx.source_kind;
            let player = ctx.player;
            let override_pin = ctx.override_selecting_player();
            ctx.select_effect_choice(
                "Place the remaining cards on the top or bottom of the deck",
                vec!["Top of deck".to_string(), "Bottom of deck".to_string()],
                move |cb_ctx, idx| {
                    let branch = if idx == 0 { &tail_top } else { &tail_bottom };
                    let mut b = bindings.clone();
                    run_tail_preserving_trigger_context(
                        cb_ctx,
                        trigger_context,
                        branch,
                        &mut b,
                        &runtime,
                    );
                },
            );
            if ctx.game.pending_selection.is_some() {
                ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
                    frames: vec![crate::resume::ResumeFrame::RunTail {
                        prov: crate::resume::ResumeProvenance {
                            source_card,
                            source_permanent,
                            source_kind,
                            controller: player,
                            override_pin,
                        },
                        select_kind: crate::resume::ResumeSelectKind::EffectChoice {
                            post: Some(crate::resume::EffectChoicePostAction::RunTailBranch {
                                branches: branches_for_resume,
                            }),
                        },
                        bind_as: None,
                        inner_tail: Arc::new(Vec::new()),
                        outer_conts: Vec::new(),
                        bindings: bindings_for_resume,
                        runtime: runtime_for_resume,
                        trigger_context: trigger_for_resume,
                        decline: crate::resume::ResumeDecline::None,
                    }],
                });
            }
            selection_result(ctx)
        }
        // collapse Â§3.1/Â§3.2 â€” `place_on_security` (card source) with
        // `position: choice`. Same binary-pick pattern as place_remainder:
        // install a top/bottom EffectChoice, then re-run the placement at the
        // concrete end through run_steps so the tail parks correctly. Drives
        // BT25-038's hand path (collapsing its manual select_effect_choice +
        // two branches into one step). Non-Choice positions fall through to the
        // synchronous runner.
        CompiledStep::PlaceOnSecurity {
            of,
            source,
            position: CompiledStackPosition::Choice,
            face_up,
        } => install_security_position_choice(ctx, tail, bindings, runtime, |pos| {
            CompiledStep::PlaceOnSecurity {
                of: *of,
                source: source.clone(),
                position: pos,
                face_up: *face_up,
            }
        }),
        // The permanent-source sibling (BT25-044 / P-187 "by placing 1 other
        // Digimon or Tamer as the top or bottom security card"): the same
        // binary pick, then the placement re-runs at the concrete end. When the
        // clause binds `bind_placed_as`, the receipt expansion
        // (`security_placement_results::expand`) has already rewritten this into
        // `[operation, finalize]`, so the finalizer rides in `tail` and runs
        // after whichever end was picked.
        CompiledStep::PlacePermanentOnSecurity {
            of,
            target,
            position: CompiledStackPosition::Choice,
            face_up,
            to_owner,
            bind_placed_as,
            result_receipt,
        } => install_security_position_choice(ctx, tail, bindings, runtime, |pos| {
            CompiledStep::PlacePermanentOnSecurity {
                of: *of,
                target: target.clone(),
                position: pos,
                face_up: *face_up,
                to_owner: *to_owner,
                bind_placed_as: bind_placed_as.clone(),
                result_receipt: *result_receipt,
            }
        }),
        CompiledStep::SelectRevealBuckets {
            from,
            buckets,
            no_duplicate_cards,
            prompt,
        } => {
            return install_select_reveal_buckets(
                ctx,
                from,
                buckets,
                *no_duplicate_cards,
                prompt.clone(),
                tail.to_vec(),
                bindings,
                runtime.clone(),
            );
        }
        // collapse Â§2 â€” `reveal_search` composite. Expand into the existing
        // sequence at run time: reveal the top `count`, run ONE
        // `select_reveal_buckets` over all buckets (cross-bucket de-dup on), then
        // a per-bucket reveal-move + `place_remainder_on_deck` as the captured
        // tail. Reuses `install_select_reveal_buckets` wholesale, so it parks /
        // resumes exactly like the longhand idiom. Pure data â†’ deterministic
        // expansion (cloneable-aligned, reset-and-replay safe).
        CompiledStep::RevealSearch {
            of,
            count,
            buckets,
            remainder,
        } => {
            const POOL: &str = "__reveal_search_pool";
            let bucket_binding = |i: usize| format!("__reveal_search_bucket_{i}");

            let player = resolve_player(ctx, *of);
            // 1. Reveal the top `count` (populates `ctx.game.revealed_cards`).
            let pool = ctx.reveal_top_deck(player, *count);

            // 2. Bind the revealed pool for `select_reveal_buckets`' `from`.
            let mut bindings = bindings;
            bindings.insert_card_list(POOL, pool);

            // 3. One reveal-bucket selection over all buckets. A non-optional
            //    bucket forces `min == max` (the install advances when the
            //    candidate pool is exhausted, so this never soft-locks);
            //    `optional` keeps `min == 0`.
            let engine_buckets: Vec<CompiledRevealBucket> = buckets
                .iter()
                .enumerate()
                .map(|(i, bk)| CompiledRevealBucket {
                    bind_as: bucket_binding(i),
                    filter: Some(bk.filter.clone()),
                    min: if bk.optional { 0 } else { bk.max },
                    max: bk.max,
                })
                .collect();

            // 4. Captured tail: per-bucket reveal-move (consumes the bucket's
            //    bound CardList via the Â§2.1 multi-card move verbs), then place
            //    the remainder, then the outer dispatcher tail.
            let mut inner_tail: Vec<CompiledStep> =
                Vec::with_capacity(buckets.len() + 1 + tail.len());
            for (i, bk) in buckets.iter().enumerate() {
                let card = CompiledBindingRef::Named(bucket_binding(i));
                inner_tail.push(match bk.to {
                    CompiledRevealSearchDest::Hand => {
                        CompiledStep::AddToHandFromReveal { of: *of, card }
                    }
                    CompiledRevealSearchDest::Trash => {
                        CompiledStep::TrashFromReveal { of: *of, card }
                    }
                    CompiledRevealSearchDest::Deck => CompiledStep::ReturnToDeckFromReveal {
                        of: *of,
                        card,
                        position: CompiledStackPosition::Bottom,
                    },
                });
            }
            inner_tail.push(CompiledStep::PlaceRemainderOnDeck {
                of: *of,
                position: match remainder {
                    CompiledRevealRemainder::Top => CompiledStackPosition::Top,
                    CompiledRevealRemainder::Bottom => CompiledStackPosition::Bottom,
                    CompiledRevealRemainder::Choose => CompiledStackPosition::Choice,
                },
            });
            inner_tail.extend_from_slice(tail);

            let prompt = buckets.iter().find_map(|bk| bk.prompt.clone());
            return install_select_reveal_buckets(
                ctx,
                POOL,
                &engine_buckets,
                true,
                prompt,
                inner_tail,
                bindings,
                runtime.clone(),
            );
        }
        CompiledStep::SelectSecurity {
            of,
            filter,
            bind_as,
            prompt,
            optional,
            continue_on_decline,
            then,
            ..
        } => {
            install_select_security(
                ctx,
                *of,
                filter.clone(),
                bind_as.clone(),
                prompt.clone(),
                *optional,
                *continue_on_decline,
                tail.to_vec(),
                compose_then_tail(then, tail),
                bindings,
                runtime.clone(),
            );
            if *continue_on_decline && ctx.game.pending_selection.is_none() {
                InstallResult::TailAlreadyRan
            } else {
                selection_result(ctx)
            }
        }
        CompiledStep::SelectMaterial {
            of_permanent,
            filter,
            bind_as,
            prompt,
            optional,
            ..
        } => {
            use crate::dsl_cards::binding_ref::{resolve_binding_ref, ResolvedBinding};
            let perm = match resolve_binding_ref(of_permanent, ctx, &bindings) {
                Some(ResolvedBinding::Permanent(h)) => h,
                // Missing binding or wrong type: silent no-op (2b/2c convention).
                _ => return InstallResult::Continue,
            };
            if !has_material_candidates(ctx, perm, filter, Some(&bindings)) {
                return InstallResult::Continue;
            }
            install_select_material(
                ctx,
                perm,
                filter.clone(),
                bind_as.clone(),
                prompt.clone(),
                *optional,
                tail.to_vec(),
                bindings,
                runtime.clone(),
            );
            selection_result(ctx)
        }
        CompiledStep::SelectMaterials {
            named_groups,
            require_max,
            of_permanent,
            max,
            filter,
            uniqueness,
            bind_as,
            prompt,
            optional_zero,
            min,
            same_by,
            ..
        } => {
            let perm = match resolve_binding_ref(of_permanent, ctx, &bindings) {
                Some(ResolvedBinding::Permanent(h)) => h,
                // Missing binding or wrong type: silent no-op (2b/2c convention).
                _ => return InstallResult::Continue,
            };
            let max_value = resolve_count_bound(ctx, max, &bindings);
            if !named_groups.is_empty() {
                return named_materials::install(
                    ctx,
                    perm,
                    *min,
                    max_value,
                    filter,
                    named_groups,
                    *require_max,
                    bind_as.clone(),
                    prompt.clone(),
                    *optional_zero,
                    tail.to_vec(),
                    bindings,
                    runtime.clone(),
                );
            }
            // Whether the carrier yields any source matching the filter at
            // install time â€” drives the synchronous-completion accounting
            // (mirrors `SelectCountCappedMulti`). Battle-area AND breeding-area
            // (`BREEDING_TARGET` sentinel) carriers are both handled: the
            // engine multi-pick encodes breeding sources in the
            // `BREEDING_SOURCE_SELECT` action range (Task S1.3).
            let has_candidates = has_material_candidates(ctx, perm, filter, Some(&bindings));
            // `same_by: level` â†’ the SameLevel pick-set mode (mutually
            // exclusive with `uniqueness`, enforced by the validator).
            // G-ENGINE-SAME-LEVEL-SOURCE-PAIR-SELECTION.
            let mode = match same_by {
                Some(digimon_dsl::compiled::CompiledSameBy::Level) => {
                    Some(DistinctByMode::SameLevel)
                }
                None => map_distinct_by(*uniqueness),
            };
            // A required floor (`min > 0`) the pool can't reach is an
            // unpayable cost: nothing is picked and the rest of the body is
            // skipped (the closure install never fires its tail callback).
            // BT13-112 Q2367: all eligible distinct names, or no picks.
            // Preserve every physical duplicate as a choice; only the floor
            // counts names. Name uniqueness is a partition constraint, so
            // every legal prefix can still reach this floor.
            let min_value = if *require_max && matches!(mode, Some(DistinctByMode::Name)) {
                let indices = count_capped_card_candidate_indices(
                    ctx.game, perm.player, CountCappedZone::Material(perm),
                    filter, &bindings, ctx.source_card, ctx.source_permanent,
                    ctx.source_kind, ctx.player, mode, 0,
                );
                let names: std::collections::HashSet<_> =
                    crate::effect_context::selections::material_zone_slice(ctx.game, perm)
                        .into_iter().flat_map(|stack| indices.iter().filter_map(move |&i| stack.get(i)))
                        .filter_map(|card| ctx.game.card_data_for_handle(card.handle()))
                        .map(|data| data.card_name.as_str()).collect();
                names.len().min(max_value as usize) as u8
            } else if *require_max && matches!(mode, Some(DistinctByMode::Level)) {
                let indices = count_capped_card_candidate_indices(
                    ctx.game, perm.player, CountCappedZone::Material(perm),
                    filter, &bindings, ctx.source_card, ctx.source_permanent,
                    ctx.source_kind, ctx.player, mode, 0,
                );
                let levels: std::collections::HashSet<_> =
                    crate::effect_context::selections::material_zone_slice(ctx.game, perm)
                        .into_iter().flat_map(|stack| indices.iter().filter_map(move |&i| stack.get(i)))
                        .filter_map(|card| ctx.game.card_data_for_handle(card.handle()))
                        .filter_map(|data| data.level).collect();
                levels.len().min(max_value as usize) as u8
            } else {
                (*min).min(max_value)
            };
            let unpayable_min = min_value > 0
                && material_candidate_count(ctx, perm, filter, &bindings, mode, min_value)
                    < min_value as usize;
            let completes_synchronously = !has_candidates || max_value == 0 || unpayable_min;
            install_select_materials(
                ctx,
                perm,
                min_value,
                max_value,
                filter.clone(),
                mode,
                bind_as.clone(),
                prompt.clone(),
                *optional_zero,
                tail.to_vec(),
                bindings,
                runtime.clone(),
            );
            if ctx.game.pending_selection.is_some() {
                InstallResult::Parked
            } else if completes_synchronously {
                InstallResult::TailAlreadyRan
            } else {
                InstallResult::Continue
            }
        }
        CompiledStep::SelectOwnSources {
            target,
            filter,
            min,
            max,
            bind_as,
            prompt,
            then,
        } => {
            if min > max || *max == 0 {
                return InstallResult::Continue;
            }
            // A min-zero trash-cost picker must run its empty payment tail:
            // min_count may still require cards, aborting the outer continuation.
            // Preserve the existing no-source behavior of non-cost selections.
            if !has_own_source_candidates(ctx)
                && (*min > 0 || !source_selection_pays_trash_cost(then, bind_as.as_deref()))
            {
                return if *min > 0 {
                    InstallResult::TailAlreadyRan
                } else {
                    InstallResult::Continue
                };
            }
            let mut inner_tail = then.clone();
            inner_tail.extend_from_slice(tail);
            install_select_own_sources(
                ctx,
                filter.clone(),
                *min,
                *max,
                target.clone(),
                bind_as.clone(),
                prompt.clone(),
                inner_tail,
                bindings,
                runtime.clone(),
            );
            // The outer tail was captured inside `inner_tail` and passed
            // entirely into `install_select_own_sources`. The outer loop must
            // NOT advance into those same steps again. If a selection was
            // installed, `Parked` stops the loop. If no selection was
            // installed (callback ran synchronously for min=0, or filtered
            // candidates = 0 for min>0 so the callback was dropped), the
            // outer tail already ran or was intentionally discarded â€”
            // `TailAlreadyRan` stops the loop in both sub-cases.
            if ctx.game.pending_selection.is_some() {
                InstallResult::Parked
            } else {
                InstallResult::TailAlreadyRan
            }
        }
        CompiledStep::SelectOpponentSources {
            target,
            filter,
            min,
            max,
            clamp_to_available,
            include_tamers,
            bind_as,
            prompt,
            then,
        } => {
            // G-DSL-SELECT-SOURCES-FORMULA-COUNT: literal-or-formula bounds
            // resolve ONCE here (both against the same board snapshot).
            let mut min_value = resolve_count_bound(ctx, min, &bindings);
            let mut max_value = resolve_count_bound(ctx, max, &bindings);
            if *clamp_to_available {
                // DCGO TrashDigivolutionCards.cs parity:
                // `maxDigivolutionDiscardCount = Math.Min(digivolutionCardsSum,
                // maxCount)` â€” the pick affects min(N, available) and never
                // becomes an unpayable-cost abort. Zero candidates (or a
                // formula resolving to 0) fall through to the `max_value == 0`
                // skip below (`if maxCount <= 0 yield break`), letting the
                // rest of the clause run.
                let available = count_opponent_source_candidates(
                    ctx,
                    target,
                    filter,
                    *include_tamers,
                    &bindings,
                );
                max_value = max_value.min(available);
                min_value = min_value.min(available);
            }
            if min_value > max_value || max_value == 0 {
                return InstallResult::Continue;
            }
            // Mirror of SelectOwnSources early-abort logic: when no opponent
            // sources exist and min > 0, the cost cannot be paid â€” abort.
            // (Unreachable with `clamp_to_available` â€” min already clamped.)
            if !has_opponent_source_candidates(ctx, *include_tamers) {
                return if min_value > 0 {
                    InstallResult::TailAlreadyRan
                } else {
                    InstallResult::Continue
                };
            }
            let mut inner_tail = then.clone();
            inner_tail.extend_from_slice(tail);
            install_select_opponent_sources(
                ctx,
                filter.clone(),
                min_value,
                max_value,
                target.clone(),
                *include_tamers,
                bind_as.clone(),
                prompt.clone(),
                inner_tail,
                bindings,
                runtime.clone(),
            );
            // Same tail-capture semantics as SelectOwnSources: the outer tail
            // is embedded in inner_tail, so the outer loop must not advance
            // into those steps regardless of how the install resolved.
            if ctx.game.pending_selection.is_some() {
                InstallResult::Parked
            } else {
                InstallResult::TailAlreadyRan
            }
        }
        CompiledStep::SelectOpponentDpBudget {
            dp_budget,
            min_picks,
            filter,
            bind_as,
            prompt,
            then,
            deletion_cap,
        } => {
            let mut dp_budget = formula_value(dp_budget, ctx, &bindings);
            if *deletion_cap {
                // G-ENGINE-DP-DELETION-MAX-MODIFIER â€” the total-DP budget of a
                // deletion is a "DP deletion effect's maximum".
                dp_budget +=
                    crate::dsl_cards::predicate::deletion_max_bonus_for_source(&ctx.as_read());
            }
            if !has_opponent_dp_budget_candidates(ctx, dp_budget, filter, &bindings) {
                return InstallResult::Continue;
            }
            let mut inner_tail = then.clone();
            inner_tail.extend_from_slice(tail);
            install_select_opponent_dp_budget(
                ctx,
                dp_budget,
                *min_picks,
                filter.clone(),
                bind_as.clone(),
                prompt.clone(),
                inner_tail,
                bindings,
                runtime.clone(),
            );
            selection_result(ctx)
        }
        CompiledStep::SelectOpponentPlayCostBudget {
            play_cost_budget,
            min_picks,
            filter,
            bind_as,
            prompt,
            then,
        } => {
            // Evaluate the (possibly scaling) budget formula against the running
            // effect context, mirroring `SelectOpponentDpBudget` above. A bare
            // integer literal compiles to `CompiledFormula::Literal` and evaluates
            // to that constant, so scalar users (EX4-073) are unchanged. P-094
            // Destromon uses `{ base: 3, per: { source_stack_count: { filter: {
            // name_is: "Vemmon" } } }, delta: 1 }` â†’ 3 + 1 per [Vemmon] source.
            let play_cost_budget = formula_value(play_cost_budget, ctx, &bindings);
            if !has_opponent_play_cost_budget_candidates(ctx, play_cost_budget, filter, &bindings) {
                return InstallResult::Continue;
            }
            let mut inner_tail = then.clone();
            inner_tail.extend_from_slice(tail);
            install_select_opponent_play_cost_budget(
                ctx,
                play_cost_budget,
                *min_picks,
                filter.clone(),
                bind_as.clone(),
                prompt.clone(),
                inner_tail,
                bindings,
                runtime.clone(),
            );
            selection_result(ctx)
        }
        CompiledStep::SelectOwnBreedingPermanent {
            bind_as,
            prompt,
            filter,
            optional,
            then,
        } => {
            if !has_own_breeding_candidate_matching(ctx, filter, Some(&bindings)) {
                return InstallResult::Continue;
            }
            let mut inner_tail = then.clone();
            inner_tail.extend_from_slice(tail);
            install_select_own_breeding_permanent(
                ctx,
                bind_as.clone(),
                prompt.clone(),
                filter.clone(),
                *optional,
                inner_tail,
                tail.to_vec(),
                bindings,
                runtime.clone(),
            );
            selection_result(ctx)
        }
        CompiledStep::SelectUnionZone {
            of,
            zones,
            material_of,
            filter,
            zone_filters,
            material_carrier_filter,
            bind_as,
            prompt,
            optional,
            cost,
            then,
            ..
        } => {
            let zoneset = union_zone_set(zones);
            if zoneset.0 == 0 {
                // No supported zones: silent no-op; tail runs synchronously.
                return InstallResult::Continue;
            }
            let mut success_tail = then.clone();
            success_tail.extend_from_slice(tail);
            // A "by trashing 1 ..." cost pick: flagged `cost: true`, or a
            // mandatory pick whose card the very next step trashes (the same
            // shape `lower_triggered::leading_cost_guard` reads as
            // `CostGuard::UnionZoneTrash` when it leads the clause).
            let pays_cost = *cost
                || (!*optional
                    && bind_as.as_ref().is_some_and(|bound| {
                        matches!(
                            then.first().or_else(|| tail.first()),
                            Some(CompiledStep::TrashUnionBound { binding }) if binding == bound
                        )
                    }));
            install_select_union_zone(
                ctx,
                *of,
                zoneset,
                material_of.clone(),
                filter.clone(),
                zone_filters.clone(),
                material_carrier_filter.clone(),
                bind_as.clone(),
                prompt.clone(),
                *optional,
                *cost,
                success_tail,
                tail.to_vec(),
                bindings,
                runtime.clone(),
            );
            if pays_cost && ctx.game.pending_selection.is_none() {
                // No candidate: the cost was not carried out, so nothing
                // after "by ..." may run. CR 4.3 15-7-2: "If the content of
                // the optional processing conditions isn't executed, the
                // processing after the conditions can't be executed." The
                // install parks whenever at least one candidate exists (even
                // a single one is a real pick), so no pending selection here
                // means none did. Same unpayable-abort contract as the
                // face-down / link-card / stack-Option trash costs above:
                // stop the dispatcher, do NOT run the tail.
                ctx.cost_unpayable = true;
                return InstallResult::TailAlreadyRan;
            }
            selection_result(ctx)
        }
        CompiledStep::SelectOrderedPermutation {
            items,
            bind_as,
            prompt,
            ..
        } => {
            use crate::dsl_cards::binding_ref::{resolve_binding_ref, ResolvedBinding};
            let item_list = match resolve_binding_ref(items, ctx, &bindings) {
                Some(ResolvedBinding::CardList(v)) => v,
                // Missing binding or wrong type: silent no-op.
                _ => return InstallResult::Continue,
            };
            let completes_synchronously = item_list.is_empty();
            install_select_ordered_permutation(
                ctx,
                item_list,
                bind_as.clone(),
                prompt.clone(),
                tail.to_vec(),
                bindings,
                runtime.clone(),
            );
            if ctx.game.pending_selection.is_some() {
                InstallResult::Parked
            } else if completes_synchronously {
                InstallResult::TailAlreadyRan
            } else {
                InstallResult::Continue
            }
        }
        // Phase 2 Track E (2026-05-17): pick one revealed card, route to a
        // typed destination. Lowers as a single `select_reveal` install whose
        // callback dispatches to the destination's engine helper.
        CompiledStep::ChooseFromReveal {
            of,
            filter,
            destination,
            bind_as,
            prompt,
            optional,
            ..
        } => {
            if install_choose_from_reveal(
                ctx,
                *of,
                filter.clone(),
                destination.clone(),
                bind_as.clone(),
                prompt.clone(),
                *optional,
                tail.to_vec(),
                bindings,
                runtime.clone(),
            ) {
                InstallResult::Parked
            } else {
                InstallResult::Continue
            }
        }
        // Phase 2 Track E (2026-05-17): place reveal pool back onto deck. When
        // multiple destinations are listed, prompt the player to choose; the
        // permutation is always exposed (no auto-determinism, Working Rule Â§17).
        CompiledStep::OrderRemainder {
            of,
            destinations,
            prompt,
            ..
        } => install_order_remainder(
            ctx,
            *of,
            destinations.clone(),
            prompt.clone(),
            tail.to_vec(),
            bindings,
            runtime.clone(),
        ),
        _ => InstallResult::NotSelection,
    }
}

fn has_own_source_candidates(ctx: &EffectContext<'_>) -> bool {
    ctx.game
        .player(ctx.player)
        .battle_area
        .iter()
        .any(|perm| perm.card_sources.len() > 1)
}

/// Opponent-side mirror of `has_own_source_candidates`: true when at least one
/// of the controller's OPPONENT's battle-area permanents has a digivolution
/// source below its top card. G-SELECT-OPPONENT-SOURCES.
fn has_opponent_source_candidates(ctx: &EffectContext<'_>, include_tamers: bool) -> bool {
    let opponent = ctx.game.next_clockwise(ctx.player);
    ctx.game
        .player(opponent)
        .battle_area
        .iter()
        .enumerate()
        .any(|(index, perm)| {
            perm.card_sources.len() > 1
                && (include_tamers
                    || ctx.game.permanent_is_digimon_for_rules(PermanentHandle {
                        player: opponent,
                        index: index as u8,
                    }))
        })
}

/// Count of legal `select_opponent_sources` candidates at execution time:
/// every card below the top card of each opponent battle-area permanent,
/// restricted by the optional `target:` binding and the card `filter:` —
/// the same shape `install_select_opponent_sources`'s per-pick filter
/// closure enforces. Drives the `clamp_to_available` min(N, available)
/// clamp (DCGO TrashDigivolutionCards.cs `digivolutionCardsSum`).
/// G-DSL-SELECT-SOURCES-FORMULA-COUNT.
fn count_opponent_source_candidates(
    ctx: &EffectContext<'_>,
    target: &Option<CompiledBindingRef>,
    filter: &CompiledPredicate,
    include_tamers: bool,
    bindings: &Bindings,
) -> u8 {
    let target_permanent =
        target
            .as_ref()
            .and_then(|target| match resolve_binding_ref(target, ctx, bindings) {
                Some(ResolvedBinding::Permanent(handle)) => Some(handle),
                _ => None,
            });
    if target.is_some() && target_permanent.is_none() {
        // Target binding failed to resolve: the install-time filter rejects
        // every candidate, so the clamped count is 0.
        return 0;
    }
    let opponent = ctx.game.next_clockwise(ctx.player);
    let read = ctx.as_read();
    let mut count: usize = 0;
    for (index, perm) in ctx.game.player(opponent).battle_area.iter().enumerate() {
        let handle = PermanentHandle {
            player: opponent,
            index: index as u8,
        };
        if target_permanent.is_some_and(|target| target != handle) {
            continue;
        }
        if target_permanent.is_none()
            && !include_tamers
            && !ctx.game.permanent_is_digimon_for_rules(handle)
        {
            continue;
        }
        count += perm
            .card_sources
            .iter()
            .take(perm.card_sources.len().saturating_sub(1))
            .enumerate()
            .filter(|(source_index, card)| {
                let source = crate::selection::SourceSelectionRef {
                    permanent: handle,
                    field_index: index as u8,
                    source_index: *source_index,
                    card: card.handle(),
                };
                eval_predicate_with_bindings(
                    filter,
                    &read,
                    PredicateSubject::Source(source),
                    Some(bindings),
                )
            })
            .count();
    }
    count.min(usize::from(u8::MAX)) as u8
}

/// Number of offerable first-pick material candidates of `perm` under
/// `filter` + `mode` (incl. the `SameLevel` pool restriction for a `need`
/// floor). G-ENGINE-SAME-LEVEL-SOURCE-PAIR-SELECTION.
fn material_candidate_count(
    ctx: &EffectContext<'_>,
    perm: PermanentHandle,
    filter: &CompiledPredicate,
    bindings: &Bindings,
    mode: Option<DistinctByMode>,
    need: u8,
) -> usize {
    count_capped_card_candidate_indices(
        ctx.game,
        perm.player,
        CountCappedZone::Material(perm),
        filter,
        bindings,
        ctx.source_card,
        ctx.source_permanent,
        ctx.source_kind,
        ctx.player,
        mode,
        need as usize,
    )
    .len()
}

fn has_material_candidates(
    ctx: &EffectContext<'_>,
    perm: PermanentHandle,
    filter: &CompiledPredicate,
    bindings: Option<&Bindings>,
) -> bool {
    let read = ctx.as_read();
    // material_carrier_permanent branches battle-area vs. breeding-area
    // (BREEDING_TARGET sentinel) carriers â€” so a King Drasil breeding
    // carrier yields its real digivolution sources here, keeping the
    // `completes_synchronously` accounting correct for breeding carriers.
    crate::effect_context::material_carrier_permanent(ctx.game, perm)
        .map(|p| {
            p.card_sources
                .iter()
                .take(p.card_sources.len().saturating_sub(1))
                .any(|card| {
                    eval_predicate_with_bindings(
                        filter,
                        &read,
                        PredicateSubject::Card(card.handle()),
                        bindings,
                    )
                })
        })
        .unwrap_or(false)
}

fn has_opponent_dp_budget_candidates(
    ctx: &EffectContext<'_>,
    dp_budget: i32,
    filter: &CompiledPredicate,
    bindings: &Bindings,
) -> bool {
    let opponent = ctx.game.next_clockwise(ctx.player);
    let read = ctx.as_read();
    ctx.game
        .player(opponent)
        .battle_area
        .iter()
        .enumerate()
        .any(|(index, _)| {
            let handle = PermanentHandle {
                player: opponent,
                index: index as u8,
            };
            if ctx.game.effective_dp(handle).unwrap_or(0) > dp_budget {
                return false;
            }
            eval_predicate_with_bindings(
                filter,
                &read,
                PredicateSubject::Permanent(handle),
                Some(bindings),
            )
        })
}

/// True when at least one opponent permanent satisfies the filter AND has a
/// printed play cost within the budget â€” at least one pickable candidate
/// exists for a `select_opponent_play_cost_budget` step.
/// G-MULTI-SELECT-OPP-PLAY-COST-SUM.
fn has_opponent_play_cost_budget_candidates(
    ctx: &EffectContext<'_>,
    play_cost_budget: i32,
    filter: &CompiledPredicate,
    bindings: &Bindings,
) -> bool {
    let opponent = ctx.game.next_clockwise(ctx.player);
    let read = ctx.as_read();
    ctx.game
        .player(opponent)
        .battle_area
        .iter()
        .enumerate()
        .any(|(index, perm)| {
            // No play cost (a DUAL top) â†’ never a candidate.
            // G-ENGINE-PLAY-COST-BUDGET-DUAL-TOP.
            if !perm.top_card().has_play_cost(&ctx.game.card_data) {
                return false;
            }
            if i32::from(perm.top_card().play_cost(&ctx.game.card_data)) > play_cost_budget {
                return false;
            }
            let handle = PermanentHandle {
                player: opponent,
                index: index as u8,
            };
            eval_predicate_with_bindings(
                filter,
                &read,
                PredicateSubject::Permanent(handle),
                Some(bindings),
            )
        })
}

/// The breeding area must be non-empty AND the breeding permanent must
/// satisfy the predicate. An empty predicate passes everything,
/// matching the historical contract.
fn has_own_breeding_candidate_matching(
    ctx: &EffectContext<'_>,
    filter: &CompiledPredicate,
    bindings: Option<&Bindings>,
) -> bool {
    if ctx.game.player(ctx.player).breeding_area.is_none() {
        return false;
    }
    let read = ctx.as_read();
    eval_predicate_with_bindings(
        filter,
        &read,
        PredicateSubject::BreedingPermanent(ctx.player),
        bindings,
    )
}

fn resolve_count_bound(
    ctx: &EffectContext<'_>,
    max: &CompiledCountBound,
    bindings: &Bindings,
) -> u8 {
    let value = match max {
        CompiledCountBound::Literal(n) => i32::from(*n),
        CompiledCountBound::Formula(formula) => formula_value(formula, ctx, bindings),
    };
    // Count bounds are u8 values, not the old ten-card UI presentation cap.
    // The selector separately checks physical candidate/action reachability.
    value.clamp(0, i32::from(u8::MAX)) as u8
}

fn count_capped_candidate_count(
    ctx: &EffectContext<'_>,
    of_player: u8,
    zone: CompiledZone,
    filter: &CompiledPredicate,
    bindings: Option<&Bindings>,
) -> Option<usize> {
    match zone {
        CompiledZone::Hand => {
            let read = ctx.as_read();
            Some(
                ctx.game
                    .player(of_player)
                    .hand
                    .iter()
                    .filter(|card| {
                        eval_predicate_with_bindings(
                            filter,
                            &read,
                            PredicateSubject::Card(card.handle()),
                            bindings,
                        )
                    })
                    .count(),
            )
        }
        CompiledZone::Trash => {
            let read = ctx.as_read();
            Some(
                ctx.game
                    .player(of_player)
                    .trash
                    .iter()
                    .filter(|card| {
                        eval_predicate_with_bindings(
                            filter,
                            &read,
                            PredicateSubject::Card(card.handle()),
                            bindings,
                        )
                    })
                    .count(),
            )
        }
        CompiledZone::BattleArea => {
            Some(collect_matching_permanents(ctx, of_player, filter, bindings).len())
        }
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn install_select_hand(
    ctx: &mut EffectContext<'_>,
    of: CompiledPlayerRef,
    filter: CompiledPredicate,
    bind_as: Option<String>,
    prompt: String,
    optional: bool,
    cost: bool,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let target_player = resolve_player(ctx, of);
    let tail = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player = ctx.player;
    let filter_bindings = bindings.clone();
    let tail_for_decline = Arc::clone(&tail);
    let bindings_for_decline = bindings.clone();
    let runtime_for_decline = runtime.clone();
    let trigger_for_decline = trigger_context.clone();
    // Resumable-VM captures (mirrors `install_select_trash`): the RunTail
    // Hand decode arm needs its own copies since the closures move theirs.
    let bind_as_for_resume = bind_as.clone();
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    let override_pin = ctx.override_selecting_player();
    ctx.select_hand_compiled(
        target_player,
        &prompt,
        optional,
        filter,
        filter_bindings,
        move |cb_ctx, idx| {
            let mut b = bindings.clone();
            if let Some(name) = &bind_as {
                let pin = cb_ctx
                    .game
                    .player(target_player)
                    .hand
                    .get(idx)
                    .map(|card| card.handle());
                b.insert_hand_index_pinned(name, target_player, idx as u16, pin);
            }
            run_tail_preserving_trigger_context(cb_ctx, trigger_context, &tail, &mut b, &runtime);
        },
    );
    if optional {
        if let Some(pending) = ctx.game.pending_selection.as_mut() {
            pending.on_decline = Some(Box::new(move |game: &mut crate::game::Game| {
                // Cost-pay selects (`cost: true` in YAML) abort the clause
                // on decline: set `dsl_clause_aborted = true` so the step
                // runner short-circuits the captured tail AND any parked
                // outer tail. See `G-OPTIONAL-COST-DECLINE-ABORTS-CLAUSE`
                // and DCGO `ActivateClass.SetUpICardEffect`. Non-cost
                // optional picks keep the historical "decline runs the
                // tail" semantic so mandatory housekeeping steps (e.g.
                // `add_this_option_to_hand` after a "you may" trash play)
                // execute regardless. The captured tail is always invoked
                // â€” when `cost: true` it short-circuits via the flag; when
                // not, it runs the tail directly.
                if cost {
                    game.dsl_clause_aborted = true;
                }
                let mut decline_ctx = EffectContext::new_with_source_kind(
                    game,
                    source_card,
                    source_permanent,
                    source_kind,
                    player,
                );
                let mut b = bindings_for_decline.clone();
                run_tail_preserving_trigger_context(
                    &mut decline_ctx,
                    trigger_for_decline.clone(),
                    &tail_for_decline,
                    &mut b,
                    &runtime_for_decline,
                );
            }));
        }
    }
    // Park the data frame alongside the closure (coexistence): if a selection
    // was installed, `resolve_generic_selection` drives it via `run_resume`
    // (the Hand decode arm), bypassing the closure. The `ResumeDecline`
    // mirrors the optional on_decline above â€” same tail, `aborts_clause =
    // cost`. (This installer was the clone-fuzz spike's one closure-only
    // production finding â€” every other DSL step site was already flipped.)
    if ctx.game.pending_selection.is_some() {
        let decline = if optional {
            crate::resume::ResumeDecline::RunTail {
                tail: Arc::clone(&tail_for_resume),
                aborts_clause: cost,
            }
        } else {
            crate::resume::ResumeDecline::None
        };
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::RunTail {
                prov: crate::resume::ResumeProvenance {
                    source_card,
                    source_permanent,
                    source_kind,
                    controller: player,
                    override_pin,
                },
                select_kind: crate::resume::ResumeSelectKind::Hand {
                    of_player: target_player,
                },
                bind_as: bind_as_for_resume,
                inner_tail: tail_for_resume,
                outer_conts: Vec::new(),
                bindings: bindings_for_resume,
                runtime: runtime_for_resume,
                trigger_context: trigger_for_resume,
                decline,
            }],
        });
    }
}

fn install_use_option_from_hand(
    ctx: &mut EffectContext<'_>,
    of: CompiledPlayerRef,
    filter: CompiledPredicate,
    use_cost_lte_opponent_memory: bool,
    optional: bool,
    prompt: Option<String>,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let target_player = resolve_player(ctx, of);
    let prompt = prompt.unwrap_or_else(|| "Choose an Option card to use".to_string());
    // Resumable-VM: capture for the UseOptionFromHandStep data frame before the
    // accept/decline closures consume tail/runtime/trigger. of_player = the hand
    // owner (target_player); the option play + tail run at resume time.
    let of_player_for_resume = target_player;
    let override_pin_for_resume = ctx.override_selecting_player();
    let source_card_for_resume = ctx.source_card;
    let source_permanent_for_resume = ctx.source_permanent;
    let source_kind_for_resume = ctx.source_kind;
    let controller_for_resume = ctx.player;
    let tail_for_resume = Arc::new(tail.clone());
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = ctx.game.current_trigger_context.clone();
    let optional_for_resume = optional;

    let tail_for_accept = tail.clone();
    let tail_for_decline = tail;
    let runtime_for_accept = runtime.clone();
    let runtime_for_decline = runtime;
    let bindings_for_accept = bindings.clone();
    let bindings_for_decline = bindings.clone();
    let trigger_context = ctx.game.current_trigger_context.clone();
    let trigger_for_accept = trigger_context.clone();
    let trigger_for_decline = trigger_context;
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player = ctx.player;
    let filter_bindings = bindings.clone();

    ctx.select_option_hand_compiled(
        target_player,
        &prompt,
        optional,
        filter,
        filter_bindings,
        use_cost_lte_opponent_memory,
        move |cb_ctx, idx| {
            let previous = cb_ctx.game.current_trigger_context.clone();
            cb_ctx.game.current_trigger_context = trigger_for_accept.clone();
            let result = cb_ctx
                .game
                .use_option_from_hand_without_paying_cost(target_player, idx);
            cb_ctx.game.current_trigger_context = previous;
            if matches!(result, crate::selection::OptionPlayResult::Invalid) {
                return;
            }
            let tail_context = trigger_for_accept.clone();
            drain_or_rewrap_pending_tail(
                cb_ctx.game,
                source_card,
                source_permanent,
                player,
                tail_for_accept,
                bindings_for_accept,
                runtime_for_accept,
                tail_context,
            );
        },
    );

    if optional {
        if let Some(pending) = ctx.game.pending_selection.as_mut() {
            pending.on_decline = Some(Box::new(move |game: &mut crate::game::Game| {
                let previous = game.current_trigger_context.clone();
                game.current_trigger_context = trigger_for_decline.clone();
                let tail_context = trigger_for_decline.clone();
                drain_or_rewrap_pending_tail(
                    game,
                    source_card,
                    source_permanent,
                    player,
                    tail_for_decline,
                    bindings_for_decline,
                    runtime_for_decline,
                    tail_context,
                );
                game.current_trigger_context = previous;
            }));
        }
    }
    // Park the data frame alongside the closure (coexistence): driven by
    // run_resume's UseOptionFromHandStep arm. select_hand returns WITHOUT
    // installing when no eligible Option/Dual in hand, so guard on the install.
    if ctx.game.pending_selection.is_some() {
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::UseOptionFromHandStep(
                crate::resume::UseOptionFromHandState {
                    prov: crate::resume::ResumeProvenance {
                        source_card: source_card_for_resume,
                        source_permanent: source_permanent_for_resume,
                        source_kind: source_kind_for_resume,
                        controller: controller_for_resume,
                        override_pin: override_pin_for_resume,
                    },
                    of_player: of_player_for_resume,
                    tail: tail_for_resume,
                    bindings: bindings_for_resume,
                    runtime: runtime_for_resume,
                    trigger_context: trigger_for_resume,
                    outer_conts: Vec::new(),
                    optional: optional_for_resume,
                },
            )],
        });
    }
}

/// Trash analogue of [`install_use_option_from_hand`] (Gap 2,
/// `G-DSL-USE-OPTION-FROM-SOURCES`). Surfaces a `select_trash` prompt over the
/// controller's Option/Dual trash cards passing `filter`; the pick is USED via
/// `Game::use_option_from(Trash, cost_delta)` (full [Main] lifecycle +
/// disposal), then the tail composes onto any nested selection the Option
/// installed. Clone-safe: the pick parks through the resumable VM
/// (`UseOptionFromTrashStep` data frame) alongside the closure, and the
/// downstream Option-use itself parks through the data VM (`play_option_core`).
#[allow(clippy::too_many_arguments)]
fn install_use_option_from_trash(
    ctx: &mut EffectContext<'_>,
    of: CompiledPlayerRef,
    filter: CompiledPredicate,
    cost_delta: crate::enums::CostDelta,
    optional: bool,
    prompt: Option<String>,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let target_player = resolve_player(ctx, of);
    let prompt = prompt.unwrap_or_else(|| "Choose an Option card to use from trash".to_string());

    // Resume-frame capture (before the accept/decline closures consume state).
    let of_player_for_resume = target_player;
    let override_pin_for_resume = ctx.override_selecting_player();
    let source_card_for_resume = ctx.source_card;
    let source_permanent_for_resume = ctx.source_permanent;
    let source_kind_for_resume = ctx.source_kind;
    let controller_for_resume = ctx.player;
    let tail_for_resume = Arc::new(tail.clone());
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = ctx.game.current_trigger_context.clone();
    let optional_for_resume = optional;

    let tail_for_accept = tail.clone();
    let tail_for_decline = tail;
    let runtime_for_accept = runtime.clone();
    let runtime_for_decline = runtime;
    let bindings_for_accept = bindings.clone();
    let bindings_for_decline = bindings.clone();
    let trigger_context = ctx.game.current_trigger_context.clone();
    let trigger_for_accept = trigger_context.clone();
    let trigger_for_decline = trigger_context;
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player = ctx.player;
    let filter_bindings = bindings.clone();

    ctx.select_trash(
        target_player,
        &prompt,
        optional,
        move |game, idx| {
            let Some(card) = game.player(target_player).trash.get(idx) else {
                return false;
            };
            // G-ENGINE-CANNOT-USE-OPTION-CARDS /
            // G-ENGINE-EFFECT-OPTION-USE-COLOR-REQUIREMENT: no dead candidates
            // -- only an Option (or DUAL) the user can actually use: no "can't
            // use Option cards" lock and the colour requirement / <Use Req.>
            // met (CR 4.3 4-22-1..3); otherwise the use would be `Invalid`.
            if !game.option_use_available_from_effect(target_player, card) {
                return false;
            }
            let read_ctx = EffectReadContext::new_with_source_kind(
                game,
                source_card,
                source_permanent,
                source_kind,
                player,
            );
            eval_predicate_with_bindings(
                &filter,
                &read_ctx,
                PredicateSubject::Card(card.handle()),
                Some(&filter_bindings),
            )
        },
        move |cb_ctx, idx| {
            let previous = cb_ctx.game.current_trigger_context.clone();
            cb_ctx.game.current_trigger_context = trigger_for_accept.clone();
            let result = cb_ctx.game.use_option_from(
                target_player,
                crate::game_actions::OptionSource::Trash(idx),
                cost_delta,
            );
            cb_ctx.game.current_trigger_context = previous;
            if matches!(result, crate::selection::OptionPlayResult::Invalid) {
                return;
            }
            let tail_context = trigger_for_accept.clone();
            drain_or_rewrap_pending_tail(
                cb_ctx.game,
                source_card,
                source_permanent,
                player,
                tail_for_accept,
                bindings_for_accept,
                runtime_for_accept,
                tail_context,
            );
        },
    );

    if optional {
        if let Some(pending) = ctx.game.pending_selection.as_mut() {
            pending.on_decline = Some(Box::new(move |game: &mut crate::game::Game| {
                let previous = game.current_trigger_context.clone();
                game.current_trigger_context = trigger_for_decline.clone();
                let tail_context = trigger_for_decline.clone();
                drain_or_rewrap_pending_tail(
                    game,
                    source_card,
                    source_permanent,
                    player,
                    tail_for_decline,
                    bindings_for_decline,
                    runtime_for_decline,
                    tail_context,
                );
                game.current_trigger_context = previous;
            }));
        }
    }
    // Park the data frame alongside the closure (coexistence). select_trash
    // returns WITHOUT installing when no eligible Option/Dual in trash.
    if ctx.game.pending_selection.is_some() {
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::UseOptionFromTrashStep(
                crate::resume::UseOptionFromTrashState {
                    prov: crate::resume::ResumeProvenance {
                        source_card: source_card_for_resume,
                        source_permanent: source_permanent_for_resume,
                        source_kind: source_kind_for_resume,
                        controller: controller_for_resume,
                        override_pin: override_pin_for_resume,
                    },
                    of_player: of_player_for_resume,
                    cost_delta,
                    tail: tail_for_resume,
                    bindings: bindings_for_resume,
                    runtime: runtime_for_resume,
                    trigger_context: trigger_for_resume,
                    outer_conts: Vec::new(),
                    optional: optional_for_resume,
                },
            )],
        });
    }
}

/// Executor for a `use_option_from_trash` selection (Gap 2) â€” mirrors
/// [`run_use_option_from_hand_step`] with `TRASH`-space decoding + the trash
/// origin + `cost_delta`.
fn run_use_option_from_trash_step(
    game: &mut crate::game::Game,
    state: crate::resume::UseOptionFromTrashState,
    action_id: u16,
    is_pass: bool,
) {
    let crate::resume::UseOptionFromTrashState {
        prov,
        of_player,
        cost_delta,
        tail,
        bindings,
        runtime,
        trigger_context,
        outer_conts,
        optional: _optional,
    } = state;

    if is_pass {
        let previous = game.current_trigger_context.clone();
        game.current_trigger_context = trigger_context.clone();
        drain_or_rewrap_pending_tail(
            game,
            prov.source_card,
            prov.source_permanent,
            prov.controller,
            (*tail).clone(),
            bindings,
            runtime,
            trigger_context,
        );
        game.current_trigger_context = previous;
        run_outer_conts(game, outer_conts);
        return;
    }

    let idx = action_id.saturating_sub(crate::action::space::TRASH_EFFECT_START) as usize;
    if let Some(card) = game.player(of_player).trash.get(idx) {
        let tid = card.card_id(&game.card_data).to_string();
        let tname = card.card_name(&game.card_data).to_string();
        crate::effect_context::selections::push_effect_target(
            game,
            prov.controller,
            prov.source_card,
            tid,
            tname,
        );
    }
    let previous = game.current_trigger_context.clone();
    game.current_trigger_context = trigger_context.clone();
    let result = game.use_option_from(
        of_player,
        crate::game_actions::OptionSource::Trash(idx),
        cost_delta,
    );
    game.current_trigger_context = previous;
    if matches!(result, crate::selection::OptionPlayResult::Invalid) {
        return;
    }
    drain_or_rewrap_pending_tail(
        game,
        prov.source_card,
        prov.source_permanent,
        prov.controller,
        (*tail).clone(),
        bindings,
        runtime,
        trigger_context,
    );
    run_outer_conts(game, outer_conts);
}

/// Count how many hand cards of `of`'s player satisfy `filter` under the
/// supplied bindings. Used by the `- optional: [...]` substep guard to
/// detect an empty-candidate leading `select_hand` (G-SELECT-EMPTY-OUTER-TAIL):
/// when zero candidates exist the entire optional substep body is skipped
/// rather than silently falling through to subsequent mandatory steps.
pub(crate) fn select_hand_candidate_count(
    ctx: &EffectContext<'_>,
    of: CompiledPlayerRef,
    filter: &CompiledPredicate,
    bindings: &Bindings,
) -> usize {
    let target_player = resolve_player(ctx, of);
    let read_ctx = ctx.as_read();
    ctx.game
        .player(target_player)
        .hand
        .iter()
        .filter(|card| {
            eval_predicate_with_bindings(
                filter,
                &read_ctx,
                PredicateSubject::Card(card.handle()),
                Some(bindings),
            )
        })
        .count()
}

#[allow(clippy::too_many_arguments)]
fn install_select_trash(
    ctx: &mut EffectContext<'_>,
    of: CompiledPlayerRef,
    filter: CompiledPredicate,
    bind_as: Option<String>,
    prompt: String,
    optional: bool,
    cost: bool,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let target_player = resolve_player(ctx, of);
    let tail = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player = ctx.player;
    let filter_bindings = bindings.clone();
    // Clone state for the decline path before the success callback consumes
    // them. G-OPTIONAL-SELECTION-CONTINUE-TAIL â€” declining an optional
    // trash selection must still run the outer tail so subsequent
    // mandatory steps (e.g. `add_this_option_to_hand`) execute.
    let tail_for_decline = Arc::clone(&tail);
    let bindings_for_decline = bindings.clone();
    let runtime_for_decline = runtime.clone();
    let trigger_for_decline = trigger_context.clone();
    // Resumable-VM (make-engine-cloneable Batch 1): capture the same state the
    // success/decline closures close over so we can ALSO park a data frame. The
    // closures move `tail`/`bindings`/`runtime`/`trigger_context`/`bind_as`, so
    // clone first. `override_pin` mirrors `select_trash`'s captured value.
    let bind_as_for_resume = bind_as.clone();
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    let override_pin = ctx.override_selecting_player();
    ctx.select_trash_compiled(
        target_player,
        &prompt,
        optional,
        filter,
        filter_bindings,
        move |cb_ctx, idx| {
            let mut b = bindings.clone();
            if let Some(name) = &bind_as {
                let pinned = cb_ctx
                    .game
                    .player(target_player)
                    .trash
                    .get(idx as usize)
                    .map(|c| c.handle());
                b.insert_trash_index_pinned(name, target_player, idx as u16, pinned);
            }
            run_tail_preserving_trigger_context(cb_ctx, trigger_context, &tail, &mut b, &runtime);
        },
    );
    // Attach decline-tail callback for optional selections.
    if optional {
        if let Some(pending) = ctx.game.pending_selection.as_mut() {
            pending.on_decline = Some(Box::new(move |game: &mut crate::game::Game| {
                // See `install_select_hand` for the cost vs. continue-tail
                // distinction. `cost: true` sets the abort flag and the
                // captured tail short-circuits; otherwise the existing
                // mandatory-tail semantics for `G-OPTIONAL-SELECTION-CONTINUE-TAIL`
                // (e.g. `add_this_option_to_hand` after a "you may" trash
                // play) keep working.
                if cost {
                    game.dsl_clause_aborted = true;
                }
                let mut decline_ctx = EffectContext::new_with_source_kind(
                    game,
                    source_card,
                    source_permanent,
                    source_kind,
                    player,
                );
                let mut b = bindings_for_decline.clone();
                run_tail_preserving_trigger_context(
                    &mut decline_ctx,
                    trigger_for_decline.clone(),
                    &tail_for_decline,
                    &mut b,
                    &runtime_for_decline,
                );
            }));
        }
    }
    // Park the data frame alongside the closure (coexistence): if a selection
    // was installed, `resolve_generic_selection` will drive it via `run_resume`
    // (the Trash decode arm), bypassing the closure. The `ResumeDecline` mirrors
    // the optional on_decline above â€” same tail, `aborts_clause = cost`.
    if ctx.game.pending_selection.is_some() {
        let decline = if optional {
            crate::resume::ResumeDecline::RunTail {
                tail: Arc::clone(&tail_for_resume),
                aborts_clause: cost,
            }
        } else {
            crate::resume::ResumeDecline::None
        };
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::RunTail {
                prov: crate::resume::ResumeProvenance {
                    source_card,
                    source_permanent,
                    source_kind,
                    controller: player,
                    override_pin,
                },
                select_kind: crate::resume::ResumeSelectKind::Trash {
                    of_player: target_player,
                },
                bind_as: bind_as_for_resume,
                inner_tail: tail_for_resume,
                outer_conts: Vec::new(),
                bindings: bindings_for_resume,
                runtime: runtime_for_resume,
                trigger_context: trigger_for_resume,
                decline,
            }],
        });
    }
}

fn install_select_own_permanent(
    ctx: &mut EffectContext<'_>,
    filter: CompiledPredicate,
    selector: Option<CompiledFieldSelector>,
    bind_as: Option<String>,
    prompt: String,
    optional: bool,
    continue_on_decline: bool,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
    offer_unpayable_payers: bool,
) {
    // Pre-filter candidates using the compiled predicate so that an empty
    // result (e.g. "kind: token" with no tokens on field) short-circuits
    // without installing a PendingSelection. Mirrors install_select_any_permanent.
    let target_player = ctx.player;
    let candidates = collect_matching_permanents(ctx, target_player, &filter, Some(&bindings));
    let selected_field = select_field_extreme(ctx.game, &candidates, selector);
    let deletion_payment = super::deletion_payment::filters_unpayable_payers(
        bind_as.as_deref(), &[], &tail, offer_unpayable_payers);
    let suspend_payment =
        super::permanent_mutations::selection_pays_suspend(bind_as.as_deref(), &[], &tail);
    if candidates.is_empty() {
        ctx.cost_unpayable |= suspend_payment;
        return;
    }

    let tail = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player = ctx.player;
    let filter_bindings = bindings.clone();
    let tail_for_decline = tail.clone();
    let bindings_for_decline = bindings.clone();
    let runtime_for_decline = runtime.clone();
    let trigger_for_decline = trigger_context.clone();
    // Resumable-VM (Batch 2): capture for the data frame before the closures
    // consume them. selector/selected_field are NOT carried â€” the filter already
    // baked the matching slots into valid_action_ids, so the FieldPermanent
    // decode arm just maps the resolved action_id â†’ handle.
    let bind_as_for_resume = bind_as.clone();
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    let override_pin = ctx.override_selecting_player();
    ctx.select_field_compiled(
        target_player,
        &prompt,
        optional,
        CompiledFieldFilter { predicate: filter, bindings: filter_bindings, selector,
            selected: selected_field, deletion_payment,
            suspend_payment },
        move |cb_ctx, handle: PermanentHandle| {
            let mut b = bindings.clone();
            if let Some(name) = &bind_as {
                bind_selected_battle_permanent(cb_ctx.game, &mut b, name, handle);
            }
            run_tail_preserving_trigger_context(cb_ctx, trigger_context, &tail, &mut b, &runtime);
        },
    );
    if ctx.game.pending_selection.is_none() {
        ctx.cost_unpayable |= suspend_payment;
    }
    // `continue_on_decline: true` â€” PASS leaves the binding unresolved and the
    // clause CONTINUES (DCGO's declined SelectPermanentEffect resolves with an
    // empty list and the coroutine carries on), so binding-gated follow-ups
    // run. The default keeps the historical permanent-select semantic (decline
    // drops the tail) which existing cards use as a cost/accept gate.
    // G-OPT-REFUND-ON-DECLINE.
    if optional && continue_on_decline {
        if let Some(pending) = ctx.game.pending_selection.as_mut() {
            pending.on_decline = Some(Box::new(move |game: &mut crate::game::Game| {
                let mut decline_ctx = EffectContext::new_with_source_kind(
                    game,
                    source_card,
                    source_permanent,
                    source_kind,
                    player,
                );
                let mut b = bindings_for_decline.clone();
                run_tail_preserving_trigger_context(
                    &mut decline_ctx,
                    trigger_for_decline.clone(),
                    &tail_for_decline,
                    &mut b,
                    &runtime_for_decline,
                );
            }));
        }
    }
    // Park the data frame alongside the closure (coexistence): driven by
    // `run_resume`'s FieldPermanent arm. Decline mirrors the on_decline above â€”
    // `continue_on_decline` runs the same tail (no bind, no cost-abort).
    if ctx.game.pending_selection.is_some() {
        let decline = if optional && continue_on_decline {
            crate::resume::ResumeDecline::RunTail {
                tail: Arc::clone(&tail_for_resume),
                aborts_clause: false,
            }
        } else {
            crate::resume::ResumeDecline::None
        };
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::RunTail {
                prov: crate::resume::ResumeProvenance {
                    source_card,
                    source_permanent,
                    source_kind,
                    controller: player,
                    override_pin,
                },
                select_kind: crate::resume::ResumeSelectKind::FieldPermanent {
                    of_player: target_player,
                    post: None,
                },
                bind_as: bind_as_for_resume,
                inner_tail: tail_for_resume,
                outer_conts: Vec::new(),
                bindings: bindings_for_resume,
                runtime: runtime_for_resume,
                trigger_context: trigger_for_resume,
                decline,
            }],
        });
    }
}

/// Install the Tamer pick for `trash_bottom_face_down_source_under_tamer`.
///
/// Mirrors `install_select_own_permanent` but with a fixed predicate and no
/// `selector` / `bind_as` / `optional`. The empty-candidates short-circuit is
/// NOT here â€” the caller (`try_install`) already handled the no-eligible-Tamer
/// case by returning `TailAlreadyRan`. The pick is mandatory (`optional:
/// false`): once the player activates the clause, they must choose which
/// eligible Tamer pays the cost. Whether to activate/decline at all is the
/// clause's own `optional`, governed one level up.
///
/// A Tamer is offered when it has a face-down card under it
/// (`face_down_cards_under` â‰¥1); the callback trashes its bottom face-down
/// card -- the LOWEST one, face-up cards below it stay -- via
/// `EffectContext::trash_bottom_face_down_source`, which reads the same
/// `Permanent::face_down_source_indices`, so the pick and the trash agree by
/// construction. The captured tail runs ONLY if that trash succeeded (it
/// fails only for a trash-protected card): guarding the tail on the trash's
/// `bool` keeps the effect from running without paying the cost (a
/// no-approximations violation). The `debug_assert!` makes such a failure
/// loud in dev/test; production degrades gracefully by skipping the tail.
fn install_trash_bottom_face_down_source_under_tamer(
    ctx: &mut EffectContext<'_>,
    filter: CompiledPredicate,
    optional: bool,
    bind_as: Option<String>,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let tail = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player = ctx.player;
    let filter_bindings = bindings.clone();
    let bind_as_for_resume = bind_as.clone();
    // Resumable-VM: capture for the FieldPermanent{post:TrashBottomFaceDownSource}
    // frame before the closures consume tail/bindings/runtime/trigger. of_player =
    // ctx.player (select_own_permanent selects own field).
    let override_pin = ctx.override_selecting_player();
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    ctx.select_own_permanent(
        "Choose a Tamer to trash a face-down card from under",
        optional,
        move |game, handle| {
            let read_ctx = crate::effect_context::EffectReadContext::new_with_source_kind(
                game,
                source_card,
                source_permanent,
                source_kind,
                player,
            );
            eval_predicate_with_bindings(
                &filter,
                &read_ctx,
                PredicateSubject::Permanent(handle),
                Some(&filter_bindings),
            ) && face_down_cards_under(game, handle, player) > 0
        },
        move |cb_ctx, handle: PermanentHandle| {
            let trashed = cb_ctx.trash_bottom_face_down_source(handle);
            debug_assert!(
                trashed,
                "trash_bottom_face_down_source_under_tamer: the pick offered a Tamer \
                 with no face-down card it can trash (face_down_cards_under) â€” filter \
                 and action have desynced"
            );
            // No-approximations: the tail (the effect) runs ONLY if the cost was
            // actually paid. A `false` return means nothing was trashed, so the
            // tail must not run.
            if trashed {
                let mut b = bindings.clone();
                if let Some(name) = &bind_as {
                    bind_selected_battle_permanent(cb_ctx.game, &mut b, name, handle);
                }
                run_tail_preserving_trigger_context(
                    cb_ctx,
                    trigger_context,
                    &tail,
                    &mut b,
                    &runtime,
                );
            }
        },
    );
    // Park the data frame alongside the closure (coexistence): driven by
    // run_resume's FieldPermanent{post:Some(TrashBottomFaceDownSource)} arm
    // (trash the picked Tamer's bottom face-down source, then cost-gated tail).
    // install_field_selection sets on_decline:None â†’ ResumeDecline::None.
    if ctx.game.pending_selection.is_some() {
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::RunTail {
                prov: crate::resume::ResumeProvenance {
                    source_card,
                    source_permanent,
                    source_kind,
                    controller: player,
                    override_pin,
                },
                select_kind: crate::resume::ResumeSelectKind::FieldPermanent {
                    of_player: player,
                    post: Some(crate::resume::FieldPermanentPostAction::TrashBottomFaceDownSource),
                },
                bind_as: bind_as_for_resume,
                inner_tail: tail_for_resume,
                outer_conts: Vec::new(),
                bindings: bindings_for_resume,
                runtime: runtime_for_resume,
                trigger_context: trigger_for_resume,
                decline: crate::resume::ResumeDecline::None,
            }],
        });
    }
}

/// The controller's battle-area Digimon that carry â‰¥1 link card â€” the candidate
/// set for the `trash_link_card_of_own_digimon` cost's first selection (DCGO
/// `CanSelectPermanentCondition = IsPermanentExistsOnOwnerBattleAreaDigimon
/// && !HasNoLinkCards`). No compiled predicate is used: `linked_cards` is a
/// direct per-permanent field, so a manual scan is both simplest and avoids
/// widening the predicate surface for a single cost step.
fn own_digimon_with_link_cards(ctx: &EffectContext<'_>, player: PlayerId) -> Vec<PermanentHandle> {
    ctx.game
        .player(player)
        .battle_area
        .iter()
        .enumerate()
        .filter(|(_, perm)| perm.is_digimon(&ctx.game.card_data) && !perm.linked_cards.is_empty())
        .map(|(index, _)| PermanentHandle {
            player,
            index: index as u8,
        })
        .collect()
}

/// The UNION of a permanent's trashable-Option candidates for the
/// `trash_option_from_own_stacks` cost: every below-top digivolution SOURCE that
/// is an Option (tagged `Digivolution`) plus every LINK CARD that is an Option
/// (tagged `Link`). Mirrors DCGO `permanent.DigivolutionOrLinkCards.Where(IsOption)`
/// (`DigivolutionCards` excludes the top card, so only below-top sources qualify).
/// A DUAL card there is an Option card to this reference (DCGO
/// `CardSource.IsOption`; Â§4-6-6-2, official Q&A Q6395 / Q6404): only a
/// permanent's top card is a Digimon whatever the reference (Â§4-6-3).
fn stack_option_candidates(
    game: &crate::game::Game,
    host: PermanentHandle,
    controller: PlayerId,
) -> Vec<(
    crate::card_source::CardHandle,
    crate::resume::StackOptionZone,
)> {
    let mut out = Vec::new();
    let Some(perm) = game
        .player(host.player)
        .battle_area
        .get(host.index as usize)
    else {
        return out;
    };
    let data = &game.card_data;
    let n = perm.card_sources.len();
    if n > 1 {
        for source in perm.card_sources.iter().take(n - 1) {
            if source.is_option_card_for_search(data)
                && !game.source_card_trash_blocked(host, source.handle(), controller)
            {
                out.push((
                    source.handle(),
                    crate::resume::StackOptionZone::Digivolution,
                ));
            }
        }
    }
    for linked in perm.linked_cards.iter() {
        if linked.is_option_card_for_search(data) {
            out.push((linked.handle(), crate::resume::StackOptionZone::Link));
        }
    }
    out
}

/// The controller's battle-area Digimon whose digivolution cards (below the top)
/// OR link cards carry â‰¥1 Option â€” the candidate set for the
/// `trash_option_from_own_stacks` cost's first selection (DCGO
/// `PermanentWithTrashableCard = IsPermanentExistsOnOwnerBattleAreaDigimon
/// && DigivolutionOrLinkCards.Any(IsOption)`).
fn own_digimon_with_stack_options(
    ctx: &EffectContext<'_>,
    player: PlayerId,
) -> Vec<PermanentHandle> {
    ctx.game
        .player(player)
        .battle_area
        .iter()
        .enumerate()
        .filter(|(index, perm)| {
            perm.is_digimon(&ctx.game.card_data)
                && !stack_option_candidates(
                    ctx.game,
                    PermanentHandle {
                        player,
                        index: *index as u8,
                    },
                    ctx.player,
                )
                .is_empty()
        })
        .map(|(index, _)| PermanentHandle {
            player,
            index: index as u8,
        })
        .collect()
}

/// Install the FIRST selection of the `trash_option_from_own_stacks` activation
/// cost: pick one of `player`'s Digimon whose digivolution/link cards carry an
/// Option. On pick, [`install_stack_option_trash_second_selection`] installs the
/// SECOND selection (which Option among ITS digivolution + link cards to trash).
/// Clone-safe: the first pick parks a `RunTail`/`FieldPermanent{post:
/// SelectAndTrashStackOption}` frame, and the second pick a
/// `TrashOptionFromStackSelection` frame â€” no bespoke closure-only park.
/// `G-DSL-TRASH-OPTION-FROM-SOURCES-AS-COST`.
fn install_trash_option_from_own_stacks(
    ctx: &mut EffectContext<'_>,
    player: PlayerId,
    optional: bool,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let tail = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let override_pin = ctx.override_selecting_player();

    // Closure-path captures (non-cloned resolution).
    let tail_cb = Arc::clone(&tail);
    let bindings_cb = bindings.clone();
    let runtime_cb = runtime.clone();
    let trigger_cb = trigger_context.clone();

    // Resume-frame captures (cloned resolution).
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();

    ctx.select_own_permanent(
        "Choose 1 of your Digimon to trash an Option from",
        optional,
        move |game, handle| {
            game.player(handle.player)
                .battle_area
                .get(handle.index as usize)
                .is_some_and(|perm| {
                    perm.is_digimon(&game.card_data)
                        && !stack_option_candidates(game, handle, player).is_empty()
                })
        },
        move |cb_ctx, host: PermanentHandle| {
            install_stack_option_trash_second_selection(
                cb_ctx,
                host,
                optional,
                Arc::clone(&tail_cb),
                bindings_cb.clone(),
                runtime_cb.clone(),
                trigger_cb.clone(),
                Vec::new(),
            );
        },
    );
    // Park the first-selection data frame (clone-safe): driven by run_resume's
    // FieldPermanent{post: SelectAndTrashStackOption} arm.
    if ctx.game.pending_selection.is_some() {
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::RunTail {
                prov: crate::resume::ResumeProvenance {
                    source_card,
                    source_permanent,
                    source_kind,
                    controller: player,
                    override_pin,
                },
                select_kind: crate::resume::ResumeSelectKind::FieldPermanent {
                    of_player: player,
                    post: Some(
                        crate::resume::FieldPermanentPostAction::SelectAndTrashStackOption {
                            optional,
                        },
                    ),
                },
                bind_as: None,
                inner_tail: tail_for_resume,
                outer_conts: Vec::new(),
                bindings: bindings_for_resume,
                runtime: runtime_for_resume,
                trigger_context: trigger_for_resume,
                decline: crate::resume::ResumeDecline::None,
            }],
        });
    }
}

/// Install the SECOND selection of the `trash_option_from_own_stacks` cost: pick
/// which Option â€” among the UNION of `host`'s digivolution-source Options +
/// link-card Options â€” to trash, then run the cost-gated `tail` only if a card
/// was trashed. The correct per-zone trash primitive fires: a digivolution-
/// source Option via `trash_specific_source_card` (fires `OnDigivolutionCardTrashed`),
/// a link-card Option via `trash_specific_link_card` (fires `OnLinkedCardTrashed`).
/// Shared by the closure path and the resume path. Clone-safe: parks a
/// `TrashOptionFromStackSelection` frame alongside the closure.
/// `G-DSL-TRASH-OPTION-FROM-SOURCES-AS-COST`.
#[allow(clippy::too_many_arguments)]
fn install_stack_option_trash_second_selection(
    ctx: &mut EffectContext<'_>,
    host: PermanentHandle,
    optional: bool,
    tail: Arc<Vec<CompiledStep>>,
    bindings: Bindings,
    runtime: StepRuntime,
    trigger_context: Option<crate::trigger_context::TriggerContext>,
    outer_conts: Vec<crate::resume::OuterContinuation>,
) {
    let cards = stack_option_candidates(ctx.game, host, ctx.player);
    if cards.is_empty() {
        return;
    }
    let labels: Vec<String> = cards
        .iter()
        .map(|(h, _)| {
            ctx.game
                .card_data_for_handle(*h)
                .map(|d| d.card_name.clone())
                .unwrap_or_else(|| "Option".to_string())
        })
        .collect();

    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let override_pin = ctx.override_selecting_player();

    // Closure-path captures.
    let cards_cb = cards.clone();
    let tail_cb = Arc::clone(&tail);
    let bindings_cb = bindings.clone();
    let runtime_cb = runtime.clone();
    let trigger_cb = trigger_context.clone();
    let outer_cb = outer_conts.clone();

    ctx.select_effect_choice(
        "Choose 1 Option to trash (activation cost)",
        labels,
        move |cb_ctx, idx| {
            let Some((card, zone)) = cards_cb.get(idx).copied() else {
                return;
            };
            // No-approximations cost gate: the tail runs ONLY if the Option was
            // actually trashed. Route to the per-zone trash primitive so the
            // correct observer fires.
            let trashed = match zone {
                crate::resume::StackOptionZone::Digivolution => {
                    !cb_ctx.source_card_trash_blocked(host, card)
                        && cb_ctx.game.trash_specific_source_card(host, card)
                }
                crate::resume::StackOptionZone::Link => {
                    cb_ctx.game.trash_specific_link_card(host, card)
                }
            };
            if trashed {
                let mut b = bindings_cb.clone();
                run_tail_preserving_trigger_context(
                    cb_ctx,
                    trigger_cb.clone(),
                    &tail_cb,
                    &mut b,
                    &runtime_cb,
                );
            }
            run_outer_conts(cb_ctx.game, outer_cb.clone());
        },
    );
    // Optional decline: PASS on the Option pick skips the trash and the tail
    // (DCGO `canNoSelect: true`).
    if optional {
        if let Some(pending) = ctx.game.pending_selection.as_mut() {
            let outer_decline = outer_conts.clone();
            pending.on_decline = Some(Box::new(move |game: &mut crate::game::Game| {
                run_outer_conts(game, outer_decline.clone());
            }));
        }
    }
    // Park the data frame (clone-safe): driven by run_resume's
    // TrashOptionFromStackSelection arm.
    if ctx.game.pending_selection.is_some() {
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::TrashOptionFromStackSelection(
                crate::resume::TrashOptionFromStackSelectionState {
                    prov: crate::resume::ResumeProvenance {
                        source_card,
                        source_permanent,
                        source_kind,
                        controller: ctx.player,
                        override_pin,
                    },
                    host,
                    cards,
                    tail,
                    bindings,
                    runtime,
                    trigger_context,
                    outer_conts,
                },
            )],
        });
    }
}

/// Resume-path driver for the SECOND selection of `trash_option_from_own_stacks`
/// (`TrashOptionFromStackSelection` frame). Mirrors the closure callback in
/// [`install_stack_option_trash_second_selection`].
fn run_trash_option_from_stack_selection_step(
    game: &mut crate::game::Game,
    state: crate::resume::TrashOptionFromStackSelectionState,
    action_id: u16,
    is_pass: bool,
) {
    if is_pass {
        // Declined Option pick: no trash, tail skipped; still run outer conts.
        run_outer_conts(game, state.outer_conts);
        return;
    }
    let choice = action_id.saturating_sub(crate::action::space::HAND_EFFECT_START) as usize;
    let Some((card, zone)) = state.cards.get(choice).copied() else {
        run_outer_conts(game, state.outer_conts);
        return;
    };
    let mut ctx = EffectContext::new_with_source_kind_and_override(
        game,
        state.prov.source_card,
        state.prov.source_permanent,
        state.prov.source_kind,
        state.prov.controller,
        state.prov.override_pin,
    );
    let trashed = match zone {
        crate::resume::StackOptionZone::Digivolution => {
            !ctx.source_card_trash_blocked(state.host, card)
                && ctx.game.trash_specific_source_card(state.host, card)
        }
        crate::resume::StackOptionZone::Link => ctx.game.trash_specific_link_card(state.host, card),
    };
    if trashed {
        let mut b = state.bindings.clone();
        run_tail_preserving_trigger_context(
            &mut ctx,
            state.trigger_context,
            &state.tail,
            &mut b,
            &state.runtime,
        );
    }
    run_outer_conts(ctx.game, state.outer_conts);
}

/// Install the FIRST selection of the `trash_link_card_of_own_digimon`
/// activation cost: pick one of `player`'s Digimon with â‰¥1 link card. On pick,
/// [`install_link_card_trash_second_selection`] installs the SECOND selection
/// (which of ITS link cards to trash). The whole thing is clone-safe: the first
/// pick parks a `RunTail`/`FieldPermanent{post: SelectAndTrashLinkCard}` frame,
/// and the second pick a `TrashLinkCardOfDigimonSelection` frame â€” no bespoke
/// closure-only park. `G-DSL-LINK-TRASH-AS-COST`.
fn install_trash_link_card_of_own_digimon(
    ctx: &mut EffectContext<'_>,
    player: PlayerId,
    optional: bool,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let tail = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let controller = ctx.player;
    let override_pin = ctx.override_selecting_player();

    // Closure-path captures (non-cloned resolution).
    let tail_cb = Arc::clone(&tail);
    let bindings_cb = bindings.clone();
    let runtime_cb = runtime.clone();
    let trigger_cb = trigger_context.clone();

    // Resume-frame captures (cloned resolution).
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();

    ctx.select_own_permanent(
        "Choose 1 of your Digimon to trash a link card from",
        optional,
        move |game, handle| {
            game.player(handle.player)
                .battle_area
                .get(handle.index as usize)
                .is_some_and(|perm| {
                    perm.is_digimon(&game.card_data) && !perm.linked_cards.is_empty()
                })
        },
        move |cb_ctx, host: PermanentHandle| {
            install_link_card_trash_second_selection(
                cb_ctx,
                host,
                optional,
                Arc::clone(&tail_cb),
                bindings_cb.clone(),
                runtime_cb.clone(),
                trigger_cb.clone(),
                Vec::new(),
            );
        },
    );
    // Park the first-selection data frame alongside the closure (coexistence):
    // driven by run_resume's FieldPermanent{post: SelectAndTrashLinkCard} arm,
    // which installs the second selection identically to the closure above.
    if ctx.game.pending_selection.is_some() {
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::RunTail {
                prov: crate::resume::ResumeProvenance {
                    source_card,
                    source_permanent,
                    source_kind,
                    controller,
                    override_pin,
                },
                select_kind: crate::resume::ResumeSelectKind::FieldPermanent {
                    of_player: player,
                    post: Some(
                        crate::resume::FieldPermanentPostAction::SelectAndTrashLinkCard {
                            optional,
                        },
                    ),
                },
                bind_as: None,
                inner_tail: tail_for_resume,
                outer_conts: Vec::new(),
                bindings: bindings_for_resume,
                runtime: runtime_for_resume,
                trigger_context: trigger_for_resume,
                decline: crate::resume::ResumeDecline::None,
            }],
        });
    }
}

/// Install the SECOND selection of the `trash_link_card_of_own_digimon` cost:
/// pick which of `host`'s link cards to trash, then run the cost-gated `tail`
/// only if a card was trashed. Shared by the closure path
/// ([`install_trash_link_card_of_own_digimon`]'s callback) and the resume path
/// (the `SelectAndTrashLinkCard` post-action) so both drive it identically.
/// Clone-safe: the selection parks a `TrashLinkCardOfDigimonSelection` frame
/// (data-only) alongside the closure. `G-DSL-LINK-TRASH-AS-COST`.
#[allow(clippy::too_many_arguments)]
fn install_link_card_trash_second_selection(
    ctx: &mut EffectContext<'_>,
    host: PermanentHandle,
    optional: bool,
    tail: Arc<Vec<CompiledStep>>,
    bindings: Bindings,
    runtime: StepRuntime,
    trigger_context: Option<crate::trigger_context::TriggerContext>,
    outer_conts: Vec<crate::resume::OuterContinuation>,
) {
    let Some(perm) = ctx
        .game
        .player(host.player)
        .battle_area
        .get(host.index as usize)
    else {
        return;
    };
    if perm.linked_cards.is_empty() {
        return;
    }
    let cards: Vec<crate::card_source::CardHandle> =
        perm.linked_cards.iter().map(|c| c.handle()).collect();
    let labels: Vec<String> = cards
        .iter()
        .map(|h| {
            ctx.game
                .card_data_for_handle(*h)
                .map(|d| d.card_name.clone())
                .unwrap_or_else(|| "Link card".to_string())
        })
        .collect();

    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let controller = ctx.player;
    let override_pin = ctx.override_selecting_player();

    // Closure-path captures.
    let cards_cb = cards.clone();
    let tail_cb = Arc::clone(&tail);
    let bindings_cb = bindings.clone();
    let runtime_cb = runtime.clone();
    let trigger_cb = trigger_context.clone();
    let outer_cb = outer_conts.clone();

    ctx.select_effect_choice(
        "Choose 1 link card to trash (activation cost)",
        labels,
        move |cb_ctx, idx| {
            let Some(card) = cards_cb.get(idx).copied() else {
                return;
            };
            // No-approximations cost gate: the tail runs ONLY if a link card was
            // actually trashed. `trash_specific_link_card` fires OnLinkedCardTrashed.
            if cb_ctx.game.trash_specific_link_card(host, card) {
                let mut b = bindings_cb.clone();
                run_tail_preserving_trigger_context(
                    cb_ctx,
                    trigger_cb.clone(),
                    &tail_cb,
                    &mut b,
                    &runtime_cb,
                );
            }
            run_outer_conts(cb_ctx.game, outer_cb.clone());
        },
    );
    // Optional decline: PASS on the link-card pick skips the trash and the tail
    // (DCGO BT25_073.cs:99 `canNoSelect: () => true` on the SelectCardEffect).
    // `select_effect_choice` installs `is_optional: false` by default and
    // `resolve_generic_selection` rejects PASS on a non-optional selection, so
    // the flag must be flipped alongside `on_decline` or the pick is silently
    // mandatory (same bug class as the trash_option_from_own_stacks sibling).
    if optional {
        if let Some(pending) = ctx.game.pending_selection.as_mut() {
            pending.is_optional = true;
            let outer_decline = outer_conts.clone();
            pending.on_decline = Some(Box::new(move |game: &mut crate::game::Game| {
                run_outer_conts(game, outer_decline.clone());
            }));
        }
    }
    // Park the data frame (clone-safe): driven by run_resume's
    // TrashLinkCardOfDigimonSelection arm.
    if ctx.game.pending_selection.is_some() {
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::TrashLinkCardOfDigimonSelection(
                crate::resume::TrashLinkCardOfDigimonSelectionState {
                    prov: crate::resume::ResumeProvenance {
                        source_card,
                        source_permanent,
                        source_kind,
                        controller,
                        override_pin,
                    },
                    host,
                    cards,
                    tail,
                    bindings,
                    runtime,
                    trigger_context,
                    outer_conts,
                },
            )],
        });
    }
}

/// Total bottom face-down digivolution sources across `player`'s Tamers â€”
/// the eligibility gate for the multi-count trash cost
/// (`face_down_sources_under_tamers`).
fn total_face_down_sources_under_tamers(
    ctx: &EffectContext<'_>,
    player: PlayerId,
    _bindings: &Bindings,
) -> usize {
    face_down_sources_under_tamers(&ctx.as_read(), player)
}

/// Face-down cards under `player`'s Tamers (`{ kind: tamer }`): per Tamer
/// `face_down_cards_under`, i.e. every card the
/// `trash_bottom_face_down_source(s)_under_tamer(s)` costs can trash. "The
/// bottom face-down card" is the LOWEST face-down card under a Tamer, whether
/// or not face-up cards sit below it (card text of BT26-005 / BT25-035; DCGO
/// `BT26_005.cs` `LastOrDefault(IsFlipped)`; the rules manual is silent), so a
/// face-down card above a face-up one counts. The ONE count shared by both
/// steps' unpayable aborts, the read-only payability guard
/// (`dsl_cards::lower_triggered::CostGuard::FaceDownUnderTamers`, Â§15-7-4)
/// and the `face_down_sources_under_tamers_gte` predicate; the picks and the
/// trash read the same `Permanent::face_down_source_indices`, so the guard,
/// the pick and the trash agree by construction.
pub(crate) fn face_down_sources_under_tamers(
    read: &EffectReadContext<'_>,
    player: PlayerId,
) -> usize {
    let filter = CompiledPredicate {
        kind: Some(digimon_dsl::compiled::CompiledCardKind::Tamer),
        ..CompiledPredicate::default()
    };
    (0..read.game.player(player).battle_area.len())
        .map(|index| PermanentHandle {
            player,
            index: index as u8,
        })
        .filter(|handle| {
            eval_predicate_with_bindings(&filter, read, PredicateSubject::Permanent(*handle), None)
        })
        .map(|handle| face_down_cards_under(read.game, handle, read.player))
        .sum()
}

/// Install the next Tamer pick for the multi-count
/// `trash_bottom_face_down_sources_under_tamers` cost. `remaining` is the
/// number of cards still to choose; `picked` holds the Tamers already chosen
/// (a Tamer chosen twice gives up its two lowest face-down cards). Choosing WHICH Tamers
/// pay is a real decision, so every card is one surfaced Tamer pick (no
/// auto-selection): a Tamer is offered while it has more face-down cards
/// under it (`face_down_cards_under`) than it has already been chosen for, and
/// each pick takes its lowest face-down card left, so "2 from
/// one Tamer" and "1 from each of two Tamers" are both reachable.
///
/// Nothing is trashed until the last pick: the condition's cards are then
/// trashed together as ONE source-trash event
/// (`EffectContext::trash_bottom_face_down_sources`), so each observer
/// triggers once for the payment (Â§15-5-2), and the captured `tail` (the rest
/// of the clause, e.g. the free digivolve) runs only if the whole cost was
/// paid. The caller (`try_install`) has already verified `remaining` total
/// face-down cards exist (Â§15-7-4 `CostGuard::FaceDownUnderTamers`), so each
/// install finds an eligible Tamer and parks.
/// G-ENGINE-MULTI-CARD-COST-TRASH-SPLIT-INTO-PER-CARD-TRIGGER-EVENTS.
#[allow(clippy::too_many_arguments)]
fn install_trash_n_bottom_face_down_sources_under_tamers(
    ctx: &mut EffectContext<'_>,
    player: PlayerId,
    remaining: u8,
    picked: Vec<PermanentHandle>,
    tail: Arc<Vec<CompiledStep>>,
    bindings: Bindings,
    runtime: StepRuntime,
    trigger_context: Option<TriggerContext>,
) {
    let filter = CompiledPredicate {
        kind: Some(digimon_dsl::compiled::CompiledCardKind::Tamer),
        ..CompiledPredicate::default()
    };
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player_for_filter = ctx.player;
    let filter_bindings = bindings.clone();
    let picked_for_filter = picked.clone();
    // Resumable-VM (make-engine-cloneable): the data frame below carries the
    // picks made so far and the real tail; the closure is the legacy
    // coexistence path and does exactly the same through the shared
    // `advance_trash_n_bottom_face_down_pick`.
    let override_pin = ctx.override_selecting_player();
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    let picked_for_resume = picked.clone();
    ctx.select_own_permanent(
        "Choose a Tamer to trash a face-down card from under",
        false,
        move |game, handle| {
            let read_ctx = crate::effect_context::EffectReadContext::new_with_source_kind(
                game,
                source_card,
                source_permanent,
                source_kind,
                player_for_filter,
            );
            eval_predicate_with_bindings(
                &filter,
                &read_ctx,
                PredicateSubject::Permanent(handle),
                Some(&filter_bindings),
            ) && face_down_cards_under(game, handle, player_for_filter)
                > picked_for_filter.iter().filter(|h| **h == handle).count()
        },
        move |cb_ctx, handle: PermanentHandle| {
            advance_trash_n_bottom_face_down_pick(
                cb_ctx,
                player,
                remaining,
                picked.clone(),
                handle,
                Arc::clone(&tail),
                bindings.clone(),
                runtime.clone(),
                trigger_context.clone(),
            );
        },
    );
    // Park the data frame alongside the closure (coexistence): run_resume's
    // FieldPermanent{post:TrashBottomFaceDownSourcesPick} arm records the pick
    // and either parks the next one or pays the cost and runs the tail.
    // `select_own_permanent` installs a MANDATORY pick (the caller pre-gated
    // the face-down total, so an eligible Tamer exists), so on_decline is None
    // => ResumeDecline::None. Whether to perform the condition at all is
    // decided one level up (the clause's `optional` / a preceding optional
    // pick).
    if ctx.game.pending_selection.is_some() {
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::RunTail {
                prov: crate::resume::ResumeProvenance {
                    source_card,
                    source_permanent,
                    source_kind,
                    controller: player,
                    override_pin,
                },
                select_kind: crate::resume::ResumeSelectKind::FieldPermanent {
                    of_player: player,
                    post: Some(
                        crate::resume::FieldPermanentPostAction::TrashBottomFaceDownSourcesPick {
                            remaining,
                            picked: picked_for_resume,
                        },
                    ),
                },
                bind_as: None,
                inner_tail: tail_for_resume,
                outer_conts: Vec::new(),
                bindings: bindings_for_resume,
                runtime: runtime_for_resume,
                trigger_context: trigger_for_resume,
                decline: crate::resume::ResumeDecline::None,
            }],
        });
    }
}

/// One Tamer pick of the `trash_bottom_face_down_sources_under_tamers` cost
/// resolved (`handle`): record it, then park the next pick while cards remain
/// to be chosen, or trash every chosen card as ONE event (Â§15-5-2) and run the
/// cost-gated `tail`. Shared by the resume arm and the legacy closure.
#[allow(clippy::too_many_arguments)]
pub(crate) fn advance_trash_n_bottom_face_down_pick(
    ctx: &mut EffectContext<'_>,
    player: PlayerId,
    remaining: u8,
    mut picked: Vec<PermanentHandle>,
    handle: PermanentHandle,
    tail: Arc<Vec<CompiledStep>>,
    bindings: Bindings,
    runtime: StepRuntime,
    trigger_context: Option<TriggerContext>,
) {
    picked.push(handle);
    if remaining > 1 {
        install_trash_n_bottom_face_down_sources_under_tamers(
            ctx,
            player,
            remaining - 1,
            picked,
            tail,
            bindings,
            runtime,
            trigger_context,
        );
        return;
    }
    let paid = ctx.trash_bottom_face_down_sources(&picked);
    debug_assert!(
        paid,
        "trash_bottom_face_down_sources_under_tamers: the picks {picked:?} chose a Tamer \
         without that many bottom face-down cards; filter and action have desynced"
    );
    // No-approximations: the tail (the effect) runs ONLY if the cost was paid.
    if paid {
        let mut b = bindings;
        run_tail_preserving_trigger_context(ctx, trigger_context, &tail, &mut b, &runtime);
    }
}

/// Face-down cards under `handle`'s top card
/// (`Permanent::face_down_source_indices`) that an effect controlled by
/// `controller` can trash as "the bottom face-down card": how many bottom
/// face-down cards the face-down-under-Tamer costs can take from it, lowest
/// first. The per-Tamer unit of `face_down_sources_under_tamers` and of both
/// steps' Tamer picks.
///
/// The costs always take the LOWEST face-down card left
/// (`EffectContext::trash_bottom_face_down_source`), which refuses a card
/// protected from this effect's trash (`Game::source_card_trash_blocked`:
/// `ImmuneFromStackTrashing`, per-card `CannotTrash`). So the payable run
/// stops at the first protected face-down card from the bottom: a Tamer whose
/// lowest face-down card can't be trashed offers nothing. Â§15-7-4 (Ver. 4.3):
/// a cost whose contents can't be executed isn't offered; DCGO
/// `IsTamerWithFaceDownCard` (BT26_057.cs, BT26_005.cs) likewise excludes
/// `ImmuneFromStackTrashing(activateClass)`.
pub(crate) fn face_down_cards_under(
    game: &crate::game::Game,
    handle: PermanentHandle,
    controller: PlayerId,
) -> usize {
    game.player(handle.player)
        .battle_area
        .get(handle.index as usize)
        .map(|perm| {
            perm.face_down_source_indices()
                .take_while(|&i| {
                    !game.source_card_trash_blocked(
                        handle,
                        perm.card_sources[i].handle(),
                        controller,
                    )
                })
                .count()
        })
        .unwrap_or(0)
}

fn install_select_opponent_permanent(
    ctx: &mut EffectContext<'_>,
    filter: CompiledPredicate,
    selector: Option<CompiledFieldSelector>,
    bind_as: Option<String>,
    prompt: String,
    optional: bool,
    continue_on_decline: bool,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
    offer_unpayable_payers: bool,
) {
    // Pre-filter candidates using the compiled predicate so that an empty
    // result short-circuits without installing a PendingSelection.
    let opponent = ctx.game.next_clockwise(ctx.player);
    // Â§15-15-5-3: an unaffected Digimon (a `<Progress>` attacker) stays a
    // candidate; it is chosen and not affected.
    let candidates: Vec<_> = collect_matching_permanents(ctx, opponent, &filter, Some(&bindings));
    let selected_field = select_field_extreme(ctx.game, &candidates, selector);
    let deletion_payment = super::deletion_payment::filters_unpayable_payers(
        bind_as.as_deref(), &[], &tail, offer_unpayable_payers);
    let suspend_payment =
        super::permanent_mutations::selection_pays_suspend(bind_as.as_deref(), &[], &tail);
    if candidates.is_empty() {
        ctx.cost_unpayable |= suspend_payment;
        return;
    }

    let tail = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player = ctx.player;
    let filter_bindings = bindings.clone();
    let tail_for_decline = tail.clone();
    let bindings_for_decline = bindings.clone();
    let runtime_for_decline = runtime.clone();
    let trigger_for_decline = trigger_context.clone();
    // Resumable-VM (Batch 2): capture for the data frame; `of_player` is the
    // already-computed `opponent` (= next_clockwise(player)).
    let bind_as_for_resume = bind_as.clone();
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    let override_pin = ctx.override_selecting_player();
    ctx.select_field_compiled(
        opponent,
        &prompt,
        optional,
        CompiledFieldFilter { predicate: filter, bindings: filter_bindings, selector,
            selected: selected_field, deletion_payment,
            suspend_payment },
        move |cb_ctx, handle: PermanentHandle| {
            let mut b = bindings.clone();
            if let Some(name) = &bind_as {
                bind_selected_battle_permanent(cb_ctx.game, &mut b, name, handle);
            }
            run_tail_preserving_trigger_context(cb_ctx, trigger_context, &tail, &mut b, &runtime);
        },
    );
    if ctx.game.pending_selection.is_none() {
        ctx.cost_unpayable |= suspend_payment;
    }
    // `continue_on_decline: true` â€” PASS leaves the binding unresolved and
    // CONTINUES the clause (same semantic the hand/trash selects carry; DCGO's
    // declined SelectPermanentEffect resolves with an empty list and the
    // coroutine continues), so binding-gated follow-ups (`binding_exists` /
    // `binding_absent`) and independent legs still execute. The default keeps
    // the historical drop-the-tail semantic existing cards rely on as their
    // accept/decline cost gate. G-OPT-REFUND-ON-DECLINE.
    if optional && continue_on_decline {
        if let Some(pending) = ctx.game.pending_selection.as_mut() {
            pending.on_decline = Some(Box::new(move |game: &mut crate::game::Game| {
                let mut decline_ctx = EffectContext::new_with_source_kind(
                    game,
                    source_card,
                    source_permanent,
                    source_kind,
                    player,
                );
                let mut b = bindings_for_decline.clone();
                run_tail_preserving_trigger_context(
                    &mut decline_ctx,
                    trigger_for_decline.clone(),
                    &tail_for_decline,
                    &mut b,
                    &runtime_for_decline,
                );
            }));
        }
    }
    // Park the data frame alongside the closure (coexistence): driven by
    // `run_resume`'s FieldPermanent arm with `of_player: opponent`.
    if ctx.game.pending_selection.is_some() {
        let decline = if optional && continue_on_decline {
            crate::resume::ResumeDecline::RunTail {
                tail: Arc::clone(&tail_for_resume),
                aborts_clause: false,
            }
        } else {
            crate::resume::ResumeDecline::None
        };
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::RunTail {
                prov: crate::resume::ResumeProvenance {
                    source_card,
                    source_permanent,
                    source_kind,
                    controller: player,
                    override_pin,
                },
                select_kind: crate::resume::ResumeSelectKind::FieldPermanent {
                    of_player: opponent,
                    post: None,
                },
                bind_as: bind_as_for_resume,
                inner_tail: tail_for_resume,
                outer_conts: Vec::new(),
                bindings: bindings_for_resume,
                runtime: runtime_for_resume,
                trigger_context: trigger_for_resume,
                decline,
            }],
        });
    }
}

/// `select_any_permanent { optional: true, continue_on_decline: true }` â€”
/// PASS leaves the binding unresolved and CONTINUES the clause with `tail`
/// (DCGO's declined `SelectPermanentEffect` resolves with an empty list and the
/// coroutine continues; BT26-038 Kuwagamon "You may suspend 1 Digimon. Then,
/// â€¦"). Wires both the closure `on_decline` and the resumable-VM frame's
/// `ResumeDecline::RunTail`, mirroring `install_select_opponent_permanent`.
/// No-op when the install short-circuited (no candidates â†’ no pending).
fn attach_any_permanent_continue_on_decline(
    ctx: &mut EffectContext<'_>,
    tail: Arc<Vec<CompiledStep>>,
    bindings: Bindings,
    runtime: StepRuntime,
    trigger_context: Option<TriggerContext>,
) {
    if ctx.game.pending_selection.is_none() {
        return;
    }
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player = ctx.player;
    let tail_for_decline = Arc::clone(&tail);
    if let Some(pending) = ctx.game.pending_selection.as_mut() {
        pending.on_decline = Some(Box::new(move |game: &mut crate::game::Game| {
            let mut decline_ctx = EffectContext::new_with_source_kind(
                game,
                source_card,
                source_permanent,
                source_kind,
                player,
            );
            let mut b = bindings.clone();
            run_tail_preserving_trigger_context(
                &mut decline_ctx,
                trigger_context.clone(),
                &tail_for_decline,
                &mut b,
                &runtime,
            );
        }));
    }
    if let Some(stack) = ctx.game.pending_selection_resume.as_mut() {
        if let Some(crate::resume::ResumeFrame::RunTail { decline, .. }) = stack.frames.last_mut() {
            *decline = crate::resume::ResumeDecline::RunTail {
                tail,
                aborts_clause: false,
            };
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn install_select_any_permanent(
    ctx: &mut EffectContext<'_>,
    filter: CompiledPredicate,
    excluded: Option<PermanentHandle>,
    selector: Option<CompiledFieldSelector>,
    bind_as: Option<String>,
    prompt: String,
    optional: bool,
    continue_on_decline: bool,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
    offer_unpayable_payers: bool,
) {
    use crate::action::space::encode_attack;

    let handles = collect_matching_any_permanents(ctx, excluded, &filter, Some(&bindings));
    let selected_field = select_field_extreme(ctx.game, &handles, selector);
    let deletion_payment = super::deletion_payment::filters_unpayable_payers(
        bind_as.as_deref(), &[], &tail, offer_unpayable_payers);
    let suspend_payment = super::permanent_mutations::selection_pays_suspend(bind_as.as_deref(), &[], &tail);
    let candidates: Vec<(u16, PermanentHandle)> = handles
        .into_iter()
        .filter(|handle| matches_selected_field(ctx.game, *handle, selector, selected_field))
        .filter(|handle| !deletion_payment || super::deletion_payment::can_pay(&ctx.as_read(), *handle))
        .filter(|handle| !suspend_payment || super::permanent_mutations::can_pay_suspend(&ctx.as_read(), *handle))
        .map(|handle| {
            (
                encode_attack(handle.player as u16, handle.index as u16),
                handle,
            )
        })
        .collect();

    if candidates.is_empty() {
        ctx.cost_unpayable |= suspend_payment;
        return;
    }

    let valid_action_ids = candidates.iter().map(|(action, _)| *action).collect();
    let selecting_player = ctx.override_selecting_player().unwrap_or(ctx.player);
    let controller = ctx.player;
    let override_pin = ctx.override_selecting_player();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let tail = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    // Resumable-VM (Batch 2): clone for the data frame before the closure
    // consumes them. The AnyPermanent arm linear-searches the captured
    // candidates (heterogeneous both-player domain), so it carries the full vec.
    let candidates_for_resume = candidates.clone();
    let bind_as_for_resume = bind_as.clone();
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    // `continue_on_decline` (G-SELECT-ANY-PERMANENT-CONTINUE-ON-DECLINE):
    // PASS leaves the binding unresolved and the clause CONTINUES, mirroring
    // `install_select_own_permanent` (EX13-043 Leopardmon "You may suspend 1
    // Digimon. Then, you may return â€¦").
    let continue_tail = optional && continue_on_decline;
    let tail_for_decline = Arc::clone(&tail);
    let bindings_for_decline = bindings.clone();
    let runtime_for_decline = runtime.clone();
    let trigger_for_decline = trigger_context.clone();

    let previous_phase = ctx.game.current_phase;
    ctx.game.current_phase = GamePhase::SelectTarget;
    ctx.game.pending_selection = Some(PendingSelection {
        card_choice: None,
        zone_owner: None,
        // AnyField (not Target): candidates span BOTH battle areas and are
        // encoded `encode_attack(player, index)`, so the UI decodes the side
        // from the id. Routing this as `Target` left the board unable to map
        // clicks (its field helpers only handle OwnField/OppField) â€” the
        // EX8-028 "place 1 Digimon as bottom security" softlock.
        kind: SelectionKind::AnyField,
        selecting_player,
        previous_phase,
        valid_action_ids,
        is_optional: optional,
        prompt,
        effect_choices: None,
        source_card,
        source_permanent,
        source_kind,
        callback: Box::new(move |game, action_id| {
            let Some((_, handle)) = candidates
                .iter()
                .find(|(candidate_action, _)| *candidate_action == action_id)
                .copied()
            else {
                return;
            };

            let mut cb_ctx = EffectContext::new_with_source_kind_and_override(
                game,
                source_card,
                source_permanent,
                source_kind,
                controller,
                override_pin,
            );
            let mut b = bindings.clone();
            if let Some(name) = &bind_as {
                bind_selected_battle_permanent(cb_ctx.game, &mut b, name, handle);
            }
            run_tail_preserving_trigger_context(
                &mut cb_ctx,
                trigger_context,
                &tail,
                &mut b,
                &runtime,
            );
        }),
        on_decline: if continue_tail {
            Some(Box::new(move |game: &mut crate::game::Game| {
                let mut decline_ctx = EffectContext::new_with_source_kind_and_override(
                    game,
                    source_card,
                    source_permanent,
                    source_kind,
                    controller,
                    override_pin,
                );
                let mut b = bindings_for_decline.clone();
                run_tail_preserving_trigger_context(
                    &mut decline_ctx,
                    trigger_for_decline.clone(),
                    &tail_for_decline,
                    &mut b,
                    &runtime_for_decline,
                );
            }))
        } else {
            None
        },
    });
    // Park the data frame alongside the closure (coexistence): driven by
    // `run_resume`'s AnyPermanent arm (linear search over the candidates).
    if ctx.game.pending_selection.is_some() {
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::RunTail {
                prov: crate::resume::ResumeProvenance {
                    source_card,
                    source_permanent,
                    source_kind,
                    controller,
                    override_pin,
                },
                select_kind: crate::resume::ResumeSelectKind::AnyPermanent {
                    candidates: candidates_for_resume,
                },
                bind_as: bind_as_for_resume,
                inner_tail: Arc::clone(&tail_for_resume),
                outer_conts: Vec::new(),
                bindings: bindings_for_resume,
                runtime: runtime_for_resume,
                trigger_context: trigger_for_resume,
                decline: if continue_tail {
                    crate::resume::ResumeDecline::RunTail {
                        tail: tail_for_resume,
                        aborts_clause: false,
                    }
                } else {
                    crate::resume::ResumeDecline::None
                },
            }],
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn install_select_dna_pair(
    ctx: &mut EffectContext<'_>,
    left_filter: CompiledPredicate,
    right_filter: CompiledPredicate,
    bind_left_as: String,
    bind_right_as: String,
    prompt: String,
    optional: bool,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    use crate::action::space::encode_attack;

    let candidates: Vec<(u16, PermanentHandle)> = {
        let read = ctx.as_read();
        let mut candidates = Vec::new();
        for player in 0..read.game.players.len() {
            let player = player as u8;
            for index in 0..read.game.player(player).battle_area.len() {
                let handle = PermanentHandle {
                    player,
                    index: index as u8,
                };
                // Evaluate with the effect's bindings so a filter can reference
                // a prior pick (e.g. `dna_field_pair { result: <hand pick> }`,
                // G-DSL-DNA-FIELD-PAIR-CANDIDATE).
                if eval_predicate_with_bindings(
                    &left_filter,
                    &read,
                    PredicateSubject::Permanent(handle),
                    Some(&bindings),
                ) {
                    candidates.push((encode_attack(player as u16, index as u16), handle));
                }
            }
        }
        candidates
    };

    if candidates.is_empty() {
        return;
    }

    let valid_action_ids = candidates.iter().map(|(action, _)| *action).collect();
    let selecting_player = ctx.override_selecting_player().unwrap_or(ctx.player);
    let controller = ctx.player;
    let override_pin = ctx.override_selecting_player();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let previous_phase = ctx.game.current_phase;

    // Resumable-VM: capture for the RunTail{DnaPairLeft} data frame before the
    // LEFT closure moves these. The right pick chains into the already-flipped
    // install_select_any_permanent, so only the LEFT frame is new here.
    let candidates_for_resume = candidates.clone();
    let right_filter_for_resume = right_filter.clone();
    let bind_left_as_for_resume = bind_left_as.clone();
    let bind_right_as_for_resume = bind_right_as.clone();
    let right_prompt_for_resume = prompt.clone();
    let tail_for_resume = Arc::new(tail.clone());
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = ctx.game.current_trigger_context.clone();

    ctx.game.current_phase = GamePhase::SelectTarget;
    ctx.game.pending_selection = Some(PendingSelection {
        card_choice: None,
        zone_owner: None,
        // AnyField: the DNA-pair left pick spans both battle areas, same
        // `encode_attack(player, index)` encoding as select_any_permanent (the
        // right pick chains into install_select_any_permanent, also AnyField).
        kind: SelectionKind::AnyField,
        selecting_player,
        previous_phase,
        valid_action_ids,
        is_optional: optional,
        prompt: prompt.clone(),
        effect_choices: None,
        source_card,
        source_permanent,
        source_kind,
        callback: Box::new(move |game, action_id| {
            let Some((_, left)) = candidates
                .iter()
                .find(|(candidate_action, _)| *candidate_action == action_id)
                .copied()
            else {
                return;
            };

            let mut cb_ctx = EffectContext::new_with_source_kind_and_override(
                game,
                source_card,
                source_permanent,
                source_kind,
                controller,
                override_pin,
            );
            let mut b = bindings.clone();
            bind_selected_battle_permanent(cb_ctx.game, &mut b, &bind_left_as, left);
            install_select_any_permanent(
                &mut cb_ctx,
                right_filter,
                Some(left),
                None,
                Some(bind_right_as),
                prompt,
                optional,
                false,
                tail,
                b,
                runtime,
                false,
            );
        }),
        on_decline: None,
    });
    // Park the data frame alongside the closure (coexistence): driven by
    // run_resume's DnaPairLeft arm (resolve left â†’ bind via bind_as â†’ chain into
    // install_select_any_permanent for the right pick). The right pick parks its
    // own AnyPermanent frame; this frame's inner_tail becomes the right tail.
    // install_field_selection / the left install set on_decline:None â†’ decline None.
    if ctx.game.pending_selection.is_some() {
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::RunTail {
                prov: crate::resume::ResumeProvenance {
                    source_card,
                    source_permanent,
                    source_kind,
                    controller,
                    override_pin,
                },
                select_kind: crate::resume::ResumeSelectKind::DnaPairLeft {
                    candidates: candidates_for_resume,
                    right_filter: right_filter_for_resume,
                    bind_right_as: bind_right_as_for_resume,
                    right_prompt: right_prompt_for_resume,
                    optional,
                },
                bind_as: Some(bind_left_as_for_resume),
                inner_tail: tail_for_resume,
                outer_conts: Vec::new(),
                bindings: bindings_for_resume,
                runtime: runtime_for_resume,
                trigger_context: trigger_for_resume,
                decline: crate::resume::ResumeDecline::None,
            }],
        });
    }
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn install_select_count_capped_multi(
    ctx: &mut EffectContext<'_>,
    of: CompiledPlayerRef,
    zone: CompiledZone,
    min: u8,
    max: u8,
    clamp_to_available: bool,
    filter: CompiledPredicate,
    bind_as: Option<String>,
    prompt: String,
    optional_zero: bool,
    distinct_by: Option<DistinctByMode>,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let target_player = resolve_player(ctx, of);
    if max == 0 {
        let mut b = bindings.clone();
        if let Some(name) = &bind_as {
            match zone {
                CompiledZone::BattleArea => b.insert_permanent_list(name, Vec::new()),
                _ => b.insert_card_list(name, Vec::new()),
            }
        }
        run_tail_preserving_trigger_context(
            ctx,
            ctx.game.current_trigger_context.clone(),
            &tail,
            &mut b,
            &runtime,
        );
        return;
    }
    if matches!(zone, CompiledZone::BattleArea) {
        install_select_count_capped_permanents(
            ctx,
            target_player,
            matches!(of, CompiledPlayerRef::Any),
            min,
            max,
            clamp_to_available,
            filter,
            bind_as,
            prompt,
            optional_zero,
            tail,
            bindings,
            runtime,
        );
        return;
    }
    let engine_zone = match zone {
        CompiledZone::Hand => CountCappedZone::Hand,
        CompiledZone::Trash => CountCappedZone::Trash,
        // Phase 2d scope: only Hand/Trash supported. Other zones (Materials,
        // Security, Reveal, Source, Field, Deck, Breeding) silently no-op
        // here; Phase 2e+ adds the missing engine API hooks.
        _ => return,
    };
    let tail = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player = ctx.player;
    let filter_bindings = bindings.clone();
    // Resumable-VM (Batch 4): capture for the MultiPickStep frame (Hand/Trash
    // card-based count_capped). filter carried as a CompiledPredicate (data-pure).
    let filter_for_resume = filter.clone();
    let filter_bindings_for_resume = bindings.clone();
    let bind_as_for_resume = bind_as.clone();
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    let override_pin = ctx.override_selecting_player();
    ctx.select_count_capped_multi_min_compiled_with_bindings(
        target_player,
        engine_zone,
        min,
        max,
        &prompt,
        optional_zero,
        distinct_by,
        filter,
        filter_bindings,
        move |cb_ctx, picks| {
            let mut b = bindings.clone();
            if let Some(name) = &bind_as {
                b.insert_card_list(name, picks);
            }
            run_tail_preserving_trigger_context(cb_ctx, trigger_context, &tail, &mut b, &runtime);
        },
    );
    // Park the MultiPickStep data frame. Clobber guard: only park when OUR
    // candidate set is non-empty (empty â‡’ the closure ran the tail inline; and a
    // `candidates < min` short-circuit installs no pending so the `Some(pending)`
    // guard skips it too).
    let candidate_indices = count_capped_card_candidate_indices(
        ctx.game,
        target_player,
        engine_zone,
        &filter_for_resume,
        &filter_bindings_for_resume,
        source_card,
        source_permanent,
        source_kind,
        player,
        distinct_by,
        min.max(if optional_zero { 0 } else { 1 }) as usize,
    );
    if !candidate_indices.is_empty() {
        if let Some(pending) = ctx.game.pending_selection.as_ref() {
            let selecting_player = pending.selecting_player;
            let previous_phase = pending.previous_phase;
            let range_start = match engine_zone {
                CountCappedZone::Hand => crate::action::space::PLAY_HAND_START,
                CountCappedZone::Trash => crate::action::space::TRASH_EFFECT_START,
                CountCappedZone::Material(ph) => {
                    crate::effect_context::selections::material_zone_geometry(ctx.game, ph)
                        .map(|(_, rs)| rs)
                        .unwrap_or(0)
                }
            };
            ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
                frames: vec![crate::resume::ResumeFrame::MultiPickStep(
                    crate::resume::MultiPickState {
                        named_groups: None,
                        prov: crate::resume::ResumeProvenance {
                            source_card,
                            source_permanent,
                            source_kind,
                            controller: player,
                            override_pin,
                        },
                        of_player: target_player,
                        selecting_player,
                        previous_phase,
                        zone: engine_zone,
                        range_start,
                        min,
                        max,
                        is_optional_zero: optional_zero,
                        distinct_by,
                        source_pool: capture_material_pool(ctx.game, engine_zone, &candidate_indices),
                        candidate_indices,
                        accum: Vec::new(),
                        bind_as: bind_as_for_resume,
                        inner_tail: tail_for_resume,
                        bindings: bindings_for_resume,
                        runtime: runtime_for_resume,
                        trigger_context: trigger_for_resume,
                        outer_conts: Vec::new(),
                    },
                )],
            });
        }
    }
}

/// Re-derive the filter-passing zone indices for a card-based count_capped
/// (Hand/Trash/Material), mirroring `select_count_capped_multi_min`'s install-time
/// candidate scan with the `CompiledPredicate` on `PredicateSubject::Card`.
/// Data-pure. Of `distinct_by` only the empty-set admissibility is applied
/// here (a colorless card can never start a `Color` set â€” mirrors the closure's
/// install-time scan); the pairwise exclusions are applied by the executor on
/// re-park, matching the closure.
#[allow(clippy::too_many_arguments)]
pub(crate) fn count_capped_card_candidate_indices(
    game: &crate::game::Game,
    of_player: PlayerId,
    zone: CountCappedZone,
    filter: &CompiledPredicate,
    filter_bindings: &Bindings,
    source_card: crate::card_source::CardHandle,
    source_permanent: Option<PermanentHandle>,
    source_kind: crate::enums::EffectSourceKind,
    player: PlayerId,
    distinct_by: Option<DistinctByMode>,
    need: usize,
) -> Vec<usize> {
    use crate::action::space::{HAND_MAIN_LIMIT, TRASH_MAIN_LIMIT};
    let zone_len = match zone {
        CountCappedZone::Hand => game.player(of_player).hand.len().min(HAND_MAIN_LIMIT),
        CountCappedZone::Trash => game.player(of_player).trash.len().min(TRASH_MAIN_LIMIT),
        CountCappedZone::Material(ph) => {
            crate::effect_context::selections::material_zone_slice(game, ph)
                .map(|s| s.len().saturating_sub(1))
                .unwrap_or(0)
        }
    };
    // Collect handles first (release the zone borrow before the read context).
    let mut handles: Vec<crate::card_source::CardHandle> = Vec::with_capacity(zone_len);
    for i in 0..zone_len {
        let h = match zone {
            CountCappedZone::Hand => game.player(of_player).hand[i].handle(),
            CountCappedZone::Trash => game.player(of_player).trash[i].handle(),
            CountCappedZone::Material(ph) => {
                match crate::effect_context::selections::material_zone_slice(game, ph) {
                    Some(s) => s[i].handle(),
                    None => continue,
                }
            }
        };
        handles.push(h);
    }
    let read = crate::effect_context::EffectReadContext::new_with_source_kind(
        game,
        source_card,
        source_permanent,
        source_kind,
        player,
    );
    let mut out = Vec::new();
    for (i, h) in handles.into_iter().enumerate() {
        let admissible = distinct_by.is_none_or(|mode| {
            game.card_data_for_handle(h)
                .is_some_and(|data| mode.admits(&[], data))
        });
        if admissible
            && eval_predicate_with_bindings(
                filter,
                &read,
                PredicateSubject::Card(h),
                Some(filter_bindings),
            )
        {
            out.push((i, h));
        }
    }
    // Pool-level restriction, mirroring `select_count_capped_multi_min` so the
    // resume frame's candidates equal the closure install's.
    // G-ENGINE-SAME-LEVEL-SOURCE-PAIR-SELECTION.
    if let Some(mode) = distinct_by {
        let pool: Vec<&crate::card_data::CardData> = out
            .iter()
            .filter_map(|(_, h)| game.card_data_for_handle(*h))
            .collect();
        if pool.len() == out.len() {
            let keep = mode.prune_pool(&pool, need);
            let mut k = keep.into_iter();
            out.retain(|_| k.next().unwrap_or(true));
        }
    }
    out.into_iter().map(|(i, _)| i).collect()
}

#[allow(clippy::too_many_arguments)]
fn install_select_count_capped_permanents(
    ctx: &mut EffectContext<'_>,
    target_player: u8,
    // `of: any`: candidates span BOTH battle areas (G-DSL-COUNT-CAPPED-ANY-
    // PLAYER-ZERO-OR-N â€” BT26-050 "You may suspend 2 Digimon or Tamers").
    any_player: bool,
    min: u8,
    max: u8,
    clamp_to_available: bool,
    filter: CompiledPredicate,
    bind_as: Option<String>,
    prompt: String,
    optional_zero: bool,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    use crate::action::space::encode_attack;

    let candidates: Vec<(u16, PermanentHandle)> = if any_player {
        // Both sides: encode `encode_attack(player, index)` and route as
        // `AnyField`, exactly like the single-pick `select_any_permanent`.
        collect_matching_any_permanents(ctx, None, &filter, Some(&bindings))
            .into_iter()
            .map(|handle| {
                (
                    encode_attack(handle.player as u16, handle.index as u16),
                    handle,
                )
            })
            .collect()
    } else {
        collect_matching_permanents(ctx, target_player, &filter, Some(&bindings))
            .into_iter()
            .map(|handle| {
                // Encode opponent- AND own-field targets identically as
                // `encode_attack(0, slot)` = ATTACK_START + slot â€” the SAME
                // encoding the single-target `install_field_selection` path
                // uses. The frontend's field-click router disambiguates which
                // player's field by the `OppField`/`OwnField` selection kind
                // (set in `install_count_capped_permanent_step`), never by id
                // range. Passing the target's player id as the attacker pushed
                // opponent targets out of the field-click range and left
                // "delete an opponent's Digimon" prompts unclickable.
                (encode_attack(0, handle.index as u16), handle)
            })
            .collect()
    };
    let tail = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    // MP-30/31 (General Rules/FAQ): a mandatory "N of your opponent's Digimon"
    // effect-target selection affects `min(max, available)` â€” it is never
    // unpayable for "fewer than N in play", but it MUST NOT stop early when N
    // are available. Raise the required floor to `min(max, candidates)`.
    let min = if clamp_to_available {
        max.min(candidates.len() as u8)
    } else {
        min
    };
    // Fewer candidates than the required minimum â†’ unpayable required cost;
    // silently no-op without running the tail. G-SELECT-MULTI-MIN. (Unreachable
    // when `clamp_to_available`, since the floor was clamped to `candidates`.)
    if min > 0 && candidates.len() < min as usize {
        return;
    }
    if candidates.is_empty() {
        let mut b = bindings.clone();
        if let Some(name) = &bind_as {
            b.insert_permanent_list(name, Vec::new());
        }
        run_tail_preserving_trigger_context(ctx, trigger_context, &tail, &mut b, &runtime);
        return;
    }

    let selecting_player = ctx.override_selecting_player().unwrap_or(ctx.player);
    // Targets on a player OTHER than the one making the choice render on the
    // selecting player's opponent half; drives the OppField/OwnField kind so
    // the frontend's field-click router can map board clicks to these picks.
    let field_kind = if any_player {
        SelectionKind::AnyField
    } else if target_player != selecting_player {
        SelectionKind::OppField
    } else {
        SelectionKind::OwnField
    };
    let controller = ctx.player;
    let override_pin = ctx.override_selecting_player();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let previous_phase = ctx.game.current_phase;
    // Resumable-VM (Batch 4): capture for the CountCappedPermanentsStep frame
    // (snapshot-minus-picked; `min` is already clamped). candidates non-empty here
    // (the empty + `< min` cases returned above), so install always parks our
    // permanent select â€” no clobber risk.
    let candidates_for_resume = candidates.clone();
    let prompt_for_resume = prompt.clone();
    let bind_as_for_resume = bind_as.clone();
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    let final_callback: Box<
        dyn FnOnce(&mut crate::game::Game, Vec<PermanentHandle>) + Send + Sync,
    > = Box::new(move |game, picks| {
        let mut cb_ctx = EffectContext::new_with_source_kind_and_override(
            game,
            source_card,
            source_permanent,
            source_kind,
            controller,
            override_pin,
        );
        let mut b = bindings.clone();
        if let Some(name) = &bind_as {
            b.insert_permanent_list(name, picks);
        }
        run_tail_preserving_trigger_context(&mut cb_ctx, trigger_context, &tail, &mut b, &runtime);
    });

    install_count_capped_permanent_step(
        ctx.game,
        candidates,
        Vec::new(),
        min,
        max,
        optional_zero,
        prompt,
        source_card,
        source_permanent,
        source_kind,
        selecting_player,
        field_kind,
        previous_phase,
        final_callback,
    );
    if let Some(pending) = ctx.game.pending_selection.as_ref() {
        let selecting_player = pending.selecting_player;
        let previous_phase = pending.previous_phase;
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::CountCappedPermanentsStep(
                crate::resume::CountCappedPermanentsState {
                    prov: crate::resume::ResumeProvenance {
                        source_card,
                        source_permanent,
                        source_kind,
                        controller,
                        override_pin,
                    },
                    selecting_player,
                    previous_phase,
                    field_kind,
                    min,
                    max,
                    optional_zero,
                    candidates: candidates_for_resume,
                    accum: Vec::new(),
                    prompt: prompt_for_resume,
                    bind_as: bind_as_for_resume,
                    inner_tail: tail_for_resume,
                    bindings: bindings_for_resume,
                    runtime: runtime_for_resume,
                    trigger_context: trigger_for_resume,
                    outer_conts: Vec::new(),
                },
            )],
        });
    }
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn install_count_capped_permanent_step(
    game: &mut crate::game::Game,
    candidates: Vec<(u16, PermanentHandle)>,
    accum: Vec<PermanentHandle>,
    min: u8,
    max: u8,
    optional_zero: bool,
    prompt: String,
    source_card: crate::card_source::CardHandle,
    source_permanent: Option<PermanentHandle>,
    source_kind: crate::enums::EffectSourceKind,
    selecting_player: u8,
    field_kind: SelectionKind,
    previous_phase: GamePhase,
    final_callback: Box<dyn FnOnce(&mut crate::game::Game, Vec<PermanentHandle>) + Send + Sync>,
) {
    use std::sync::{Arc, Mutex};

    let picked = accum.len() as u8;
    // PASS gating: the player may commit early once `picked` reaches the
    // required floor. G-SELECT-MULTI-MIN.
    let effective_min = min.max(if optional_zero { 0 } else { 1 });
    // `optional_zero` with `min > 0` = "decline entirely, or pick at least
    // `min`" (DCGO canNoSelect:true + canEndNotMax:false) â€”
    // G-DSL-COUNT-CAPPED-ANY-PLAYER-ZERO-OR-N.
    let is_optional = picked >= effective_min || (optional_zero && picked == 0);
    let valid_action_ids = candidates.iter().map(|(action, _)| *action).collect();
    // Relative field prompts address one candidate board even when the
    // chooser differs. Derive that owner from the actual callback handles.
    let zone_owner = match field_kind {
        SelectionKind::OwnField | SelectionKind::OppField => candidates
            .first()
            .map(|(_, handle)| handle.player)
            .filter(|owner| candidates.iter().all(|(_, handle)| handle.player == *owner)),
        _ => None,
    };
    let shared_cb: Arc<
        Mutex<Option<Box<dyn FnOnce(&mut crate::game::Game, Vec<PermanentHandle>) + Send + Sync>>>,
    > = Arc::new(Mutex::new(Some(final_callback)));
    let shared_cb_decline = Arc::clone(&shared_cb);
    let accum_for_decline = accum.clone();

    game.current_phase = GamePhase::SelectBudgeted;
    game.pending_selection = Some(PendingSelection {
        card_choice: None,
        zone_owner,
        // Reuse the single-target field-selection kind so the frontend's
        // field-click router (which keys off `OppField`/`OwnField`, not the
        // phase or id range) can map board clicks to these picks. The
        // multi-select / accumulate-and-commit semantics are carried by the
        // re-installed step + `is_optional` PASS gating, not by the kind tag.
        kind: field_kind,
        selecting_player,
        previous_phase,
        valid_action_ids,
        is_optional,
        prompt: prompt.clone(),
        effect_choices: None,
        source_card,
        source_permanent,
        source_kind,
        callback: Box::new(move |game, action_id| {
            let Some((_, handle)) = candidates
                .iter()
                .find(|(candidate_action, _)| *candidate_action == action_id)
                .copied()
            else {
                return;
            };

            let mut new_accum = accum;
            new_accum.push(handle);
            if new_accum.len() == max as usize {
                if let Some(cb) = shared_cb.lock().unwrap().take() {
                    cb(game, new_accum);
                }
                return;
            }

            let new_candidates: Vec<(u16, PermanentHandle)> = candidates
                .into_iter()
                .filter(|(candidate_action, _)| *candidate_action != action_id)
                .collect();
            if new_candidates.is_empty() {
                if let Some(cb) = shared_cb.lock().unwrap().take() {
                    cb(game, new_accum);
                }
                return;
            }

            let next_cb: Box<
                dyn FnOnce(&mut crate::game::Game, Vec<PermanentHandle>) + Send + Sync,
            > = Box::new(move |game, picks| {
                if let Some(cb) = shared_cb.lock().unwrap().take() {
                    cb(game, picks);
                }
            });
            install_count_capped_permanent_step(
                game,
                new_candidates,
                new_accum,
                min,
                max,
                optional_zero,
                prompt,
                source_card,
                source_permanent,
                source_kind,
                selecting_player,
                field_kind,
                previous_phase,
                next_cb,
            );
        }),
        on_decline: Some(Box::new(move |game| {
            if let Some(cb) = shared_cb_decline.lock().unwrap().take() {
                cb(game, accum_for_decline);
            }
        })),
    });
}

fn install_select_effect_choice(
    ctx: &mut EffectContext<'_>,
    labels: Vec<String>,
    bind_as: Option<String>,
    prompt: String,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let tail = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    // Resumable-VM (post-Batch-4): capture for the RunTail/EffectChoice frame.
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player = ctx.player;
    let override_pin = ctx.override_selecting_player();
    let bind_as_for_resume = bind_as.clone();
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    ctx.select_effect_choice(&prompt, labels, move |cb_ctx, idx| {
        let mut b = bindings.clone();
        if let Some(name) = &bind_as {
            b.insert_literal(name, idx as i64);
        }
        run_tail_preserving_trigger_context(cb_ctx, trigger_context, &tail, &mut b, &runtime);
    });
    // Park the data frame (coexistence): driven by run_resume's EffectChoice arm.
    // Not optional (a branch must be picked) â†’ decline None.
    if ctx.game.pending_selection.is_some() {
        // The effect-text choose-one is how "you may X instead" is authored:
        // choosing the other branch is the ability to stop a loop (Â§18-3-3-3).
        ctx.game.mark_pending_selection_as_optional_decision();
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::RunTail {
                prov: crate::resume::ResumeProvenance {
                    source_card,
                    source_permanent,
                    source_kind,
                    controller: player,
                    override_pin,
                },
                select_kind: crate::resume::ResumeSelectKind::EffectChoice { post: None },
                bind_as: bind_as_for_resume,
                inner_tail: tail_for_resume,
                outer_conts: Vec::new(),
                bindings: bindings_for_resume,
                runtime: runtime_for_resume,
                trigger_context: trigger_for_resume,
                decline: crate::resume::ResumeDecline::None,
            }],
        });
    }
}

fn install_select_reveal(
    ctx: &mut EffectContext<'_>,
    of: CompiledPlayerRef,
    filter: CompiledPredicate,
    bind_as: Option<String>,
    prompt: String,
    optional: bool,
    tail: Vec<CompiledStep>,
    decline_tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) -> bool {
    let tail = Arc::new(tail);
    let decline_tail = Arc::new(decline_tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player = ctx.player;
    let filter_bindings = bindings.clone();
    // Resumable-VM (Batch 2): capture for the data frame. Ownership is enforced
    // in the install filter (revealed_owner_matches), so valid_action_ids is
    // already restricted; the Reveal arm just decodes + binds (stale â†’ skip).
    let bind_as_for_resume = bind_as.clone();
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    let override_pin = ctx.override_selecting_player();
    let tail_for_decline = Arc::clone(&decline_tail);
    let bindings_for_decline = bindings.clone();
    let runtime_for_decline = runtime.clone();
    let trigger_for_decline = trigger_context.clone();
    let parked = ctx.select_reveal_compiled(
        &prompt,
        optional,
        of,
        filter,
        filter_bindings,
        move |cb_ctx, idx| {
            let mut b = bindings.clone();
            if let Some(name) = &bind_as {
                // Resolve the picked reveal index into a stable CardHandle.
                if let Some(card) = cb_ctx.game.revealed_cards.get(idx) {
                    b.insert_card(name, card.handle());
                }
                // If the index has gone stale (the reveal pile mutated mid-
                // resolution â€” currently impossible but defensive), silently
                // skip the binding; downstream verbs that consume it no-op
                // per the 2b/2c missing-binding convention.
            }
            run_tail_preserving_trigger_context(cb_ctx, trigger_context, &tail, &mut b, &runtime);
        },
    );
    // Declining the optional pick skips its scoped `then`, but independent
    // following processes still run (notably trashing the revealed remainder).
    // Keep the legacy callback and cloneable VM continuation equivalent.
    if optional {
        if let Some(pending) = ctx.game.pending_selection.as_mut() {
            pending.on_decline = Some(Box::new(move |game: &mut crate::game::Game| {
                let mut decline_ctx = EffectContext::new_with_source_kind_and_override(
                    game, source_card, source_permanent, source_kind, player, override_pin,
                );
                let mut b = bindings_for_decline.clone();
                run_tail_preserving_trigger_context(
                    &mut decline_ctx, trigger_for_decline.clone(), &tail_for_decline,
                    &mut b, &runtime_for_decline,
                );
            }));
        }
    }
    // Park the data frame alongside the closure (coexistence): driven by
    // `run_resume`'s Reveal arm, including the same non-aborting decline tail.
    if ctx.game.pending_selection.is_some() {
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::RunTail {
                prov: crate::resume::ResumeProvenance {
                    source_card,
                    source_permanent,
                    source_kind,
                    controller: player,
                    override_pin,
                },
                select_kind: crate::resume::ResumeSelectKind::Reveal { route: None },
                bind_as: bind_as_for_resume,
                inner_tail: tail_for_resume,
                outer_conts: Vec::new(),
                bindings: bindings_for_resume,
                runtime: runtime_for_resume,
                trigger_context: trigger_for_resume,
                decline: if optional {
                    crate::resume::ResumeDecline::RunTail {
                        tail: decline_tail,
                        aborts_clause: false,
                    }
                } else {
                    crate::resume::ResumeDecline::None
                },
            }],
        });
    }
    parked
}

fn install_select_reveal_buckets(
    ctx: &mut EffectContext<'_>,
    from: &str,
    buckets: &[digimon_dsl::compiled::CompiledRevealBucket],
    no_duplicate_cards: bool,
    prompt: Option<String>,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) -> InstallResult {
    let source_handles = if let Some(list) = bindings.get_card_list(from) {
        list
    } else if let Some(card) = bindings.get_card(from) {
        vec![card]
    } else {
        return InstallResult::Continue;
    };

    let engine_buckets = {
        let read_ctx = ctx.as_read();
        buckets
            .iter()
            .map(|bucket| {
                let candidates = source_handles
                    .iter()
                    .copied()
                    .filter(|handle| {
                        ctx.game
                            .revealed_cards
                            .iter()
                            .any(|card| card.handle() == *handle)
                    })
                    .filter(|handle| {
                        bucket.filter.as_ref().is_none_or(|filter| {
                            eval_predicate_with_bindings(
                                filter,
                                &read_ctx,
                                PredicateSubject::RevealedCard(*handle),
                                Some(&bindings),
                            )
                        })
                    })
                    .collect::<Vec<_>>();
                RevealBucketSelection {
                    bind_as: bucket.bind_as.clone(),
                    min: bucket.min,
                    max: bucket.max,
                    candidates,
                }
            })
            .collect::<Vec<_>>()
    };

    let prompt = prompt.unwrap_or_else(|| "Choose revealed cards".to_string());
    let tail = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    // Resumable-VM (Batch 4): reveal-bucket is FULLY data-driven â€” no legacy
    // closure. The bucket-advance state machine IS install_reveal_bucket_resume_step;
    // it parks a RevealBucketStep frame (run by run_resume) or runs the terminal
    // synchronously (all buckets max==0 / no candidates). Buckets carry concrete
    // candidate handles (the per-bucket predicate was evaluated above), so the
    // state is pure data â€” ideal for clone (no closure to panic-stub).
    let selecting_player = ctx.override_selecting_player().unwrap_or(ctx.player);
    let state = crate::resume::RevealBucketState {
        prov: crate::resume::ResumeProvenance {
            source_card: ctx.source_card,
            source_permanent: ctx.source_permanent,
            source_kind: ctx.source_kind,
            controller: ctx.player,
            override_pin: ctx.override_selecting_player(),
        },
        selecting_player,
        previous_phase: ctx.game.current_phase,
        buckets: engine_buckets,
        bucket_index: 0,
        picked_buckets: Vec::new(),
        current_bucket_picks: Vec::new(),
        no_duplicate_cards,
        prompt,
        inner_tail: tail,
        bindings,
        runtime,
        trigger_context,
        outer_conts: Vec::new(),
    };
    install_reveal_bucket_resume_step(ctx.game, state);
    if ctx.game.pending_selection.is_some() {
        InstallResult::Parked
    } else {
        InstallResult::TailAlreadyRan
    }
}

fn revealed_owner_matches(
    of: CompiledPlayerRef,
    owner: u8,
    player: u8,
    game: &crate::game::Game,
) -> bool {
    match of {
        CompiledPlayerRef::You => owner == player,
        CompiledPlayerRef::Opponent => owner == game.next_clockwise(player),
        CompiledPlayerRef::Active => owner == game.turn_player(),
        CompiledPlayerRef::Any => true,
    }
}

pub(super) fn install_select_security(
    ctx: &mut EffectContext<'_>,
    of: CompiledPlayerRef,
    filter: CompiledPredicate,
    bind_as: Option<String>,
    prompt: String,
    optional: bool,
    continue_on_decline: bool,
    decline_tail: Vec<CompiledStep>,
    tail: Vec<CompiledStep>,
    mut bindings: Bindings,
    runtime: StepRuntime,
) {
    let target_player = resolve_player(ctx, of);
    // Tombstone stale picks across nested continuation overlays as well.
    if continue_on_decline {
        if let Some(name) = &bind_as {
            bindings.clear_for_merge(name);
        }
    }
    let decline_tail = Arc::new(decline_tail);
    let tail = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    // Preserve source provenance for the structured predicate and resume.
    // Without this the `filter` field on `SelectSecurity` was silently ignored â€” every security card matched.
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player = ctx.player;
    let filter_bindings = bindings.clone();
    // Resumable-VM (make-engine-cloneable Batch 1): capture for the data frame
    // before the success closure consumes them. Decline is opt-in and runs
    // only the unconditional dispatcher tail, never the accepted pick's `then`.
    let bind_as_for_resume = bind_as.clone();
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    let override_pin = ctx.override_selecting_player();
    ctx.select_security_compiled(
        target_player,
        &prompt,
        optional,
        filter,
        filter_bindings,
        move |cb_ctx, idx| {
            let mut b = bindings.clone();
            if let Some(name) = &bind_as {
                if let Some(card) = cb_ctx.game.player(target_player).security.get(idx) {
                    b.insert_card(name, card.handle());
                }
            }
            run_tail_preserving_trigger_context(cb_ctx, trigger_context, &tail, &mut b, &runtime);
        },
    );
    // No candidates: continue with the cleared binding, exactly once. The
    // caller returns TailAlreadyRan so it cannot replay the original tail.
    if continue_on_decline && ctx.game.pending_selection.is_none() {
        let mut b = bindings_for_resume;
        run_tail_preserving_trigger_context(
            ctx, trigger_for_resume, &decline_tail, &mut b, &runtime_for_resume,
        );
        return;
    }
    // The inert callback advertises an optional decline. The cloneable VM owns
    // execution and retains source provenance, selecting-player overrides and
    // nested continuation data without capturing another bespoke closure.
    if continue_on_decline {
        if let Some(pending) = ctx.game.pending_selection.as_mut() {
            pending.on_decline = Some(Box::new(|_| {}));
        }
    }
    if ctx.game.pending_selection.is_some() {
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::RunTail {
                prov: crate::resume::ResumeProvenance {
                    source_card,
                    source_permanent,
                    source_kind,
                    controller: player,
                    override_pin,
                },
                select_kind: crate::resume::ResumeSelectKind::Security {
                    of_player: target_player,
                    post: None,
                },
                bind_as: bind_as_for_resume,
                inner_tail: tail_for_resume,
                outer_conts: Vec::new(),
                bindings: bindings_for_resume,
                runtime: runtime_for_resume,
                trigger_context: trigger_for_resume,
                decline: if continue_on_decline {
                    crate::resume::ResumeDecline::RunTail {
                        tail: decline_tail,
                        aborts_clause: false,
                    }
                } else {
                    crate::resume::ResumeDecline::None
                },
            }],
        });
    }
}

fn install_select_material(
    ctx: &mut EffectContext<'_>,
    perm: PermanentHandle,
    filter: CompiledPredicate,
    bind_as: Option<String>,
    prompt: String,
    optional: bool,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let tail = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player = ctx.player;
    let filter_bindings = bindings.clone();
    // Resumable-VM (Batch 2): capture for the data frame. The Material arm
    // decodes via material_zone_geometry(perm) (battle-vs-breeding carrier).
    let bind_as_for_resume = bind_as.clone();
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    let override_pin = ctx.override_selecting_player();
    // Top-card exclusion is enforced by EffectContext::select_material itself
    // (matches CountCappedZone::Material).
    ctx.select_material_compiled(
        perm,
        &prompt,
        optional,
        filter,
        filter_bindings,
        move |cb_ctx, src_idx| {
            let mut b = bindings.clone();
            if let Some(name) = &bind_as {
                // material_carrier_permanent branches battle vs. breeding.
                if let Some(card) =
                    crate::effect_context::material_carrier_permanent(cb_ctx.game, perm)
                        .and_then(|p| p.card_sources.get(src_idx))
                {
                    b.insert_card(name, card.handle());
                }
            }
            run_tail_preserving_trigger_context(cb_ctx, trigger_context, &tail, &mut b, &runtime);
        },
    );
    // Park the data frame alongside the closure (coexistence): driven by
    // `run_resume`'s Material arm (material_zone_geometry decode). Decline None.
    if ctx.game.pending_selection.is_some() {
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::RunTail {
                prov: crate::resume::ResumeProvenance {
                    source_card,
                    source_permanent,
                    source_kind,
                    controller: player,
                    override_pin,
                },
                select_kind: crate::resume::ResumeSelectKind::Material { perm },
                bind_as: bind_as_for_resume,
                inner_tail: tail_for_resume,
                outer_conts: Vec::new(),
                bindings: bindings_for_resume,
                runtime: runtime_for_resume,
                trigger_context: trigger_for_resume,
                decline: crate::resume::ResumeDecline::None,
            }],
        });
    }
}

/// Install a count-capped / name-unique multi-pick over `perm`'s
/// digivolution-source stack. The batch sibling of `install_select_material`.
///
/// Lowers to `EffectContext::select_count_capped_multi` with
/// `CountCappedZone::Material(perm)` â€” REUSING the existing count-capped
/// selection mask/decoder (no `ACTION_SPACE_SIZE` change). `uniqueness`
/// is forwarded as the engine's `DistinctByMode`, which shapes the legal
/// action mask after each pick (no auto-selection â€” every pick is a
/// player choice, per CLAUDE.md Â§17).
///
/// The picked sources are bound as a `CardList`, so a follow-on
/// `play_from_materials` can consume the whole batch.
#[allow(clippy::too_many_arguments)]
fn install_select_materials(
    ctx: &mut EffectContext<'_>,
    perm: PermanentHandle,
    min: u8,
    max: u8,
    filter: CompiledPredicate,
    uniqueness: Option<DistinctByMode>,
    bind_as: Option<String>,
    prompt: String,
    optional_zero: bool,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    if max == 0 {
        // Zero-cap: bind an empty pick list and run the tail synchronously.
        let mut b = bindings.clone();
        if let Some(name) = &bind_as {
            b.insert_card_list(name, Vec::new());
        }
        run_tail_preserving_trigger_context(
            ctx,
            ctx.game.current_trigger_context.clone(),
            &tail,
            &mut b,
            &runtime,
        );
        return;
    }

    let tail = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player = ctx.player;
    let filter_bindings = bindings.clone();
    // Resumable-VM (Batch 4): capture for the MultiPickStep frame (Material-source
    // count_capped â€” same MultiPickState as Hand/Trash, zone = Material(perm),
    // of_player = perm.player, min = 0).
    let filter_for_resume = filter.clone();
    let filter_bindings_for_resume = bindings.clone();
    let bind_as_for_resume = bind_as.clone();
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    let override_pin = ctx.override_selecting_player();
    ctx.select_count_capped_multi_min_compiled_with_bindings(
        // The carrier's owner â€” `Material` candidates come from
        // `perm.player`'s battle area regardless of `of_player`.
        perm.player,
        CountCappedZone::Material(perm),
        min,
        max,
        &prompt,
        optional_zero,
        uniqueness,
        filter,
        filter_bindings,
        move |cb_ctx, picks| {
            let mut b = bindings.clone();
            if let Some(name) = &bind_as {
                b.insert_card_list(name, picks);
            }
            run_tail_preserving_trigger_context(cb_ctx, trigger_context, &tail, &mut b, &runtime);
        },
    );
    // Park the MultiPickStep frame (clobber guard: park only if our candidate set
    // is non-empty).
    let candidate_indices = count_capped_card_candidate_indices(
        ctx.game,
        perm.player,
        CountCappedZone::Material(perm),
        &filter_for_resume,
        &filter_bindings_for_resume,
        source_card,
        source_permanent,
        source_kind,
        player,
        uniqueness,
        min.max(if optional_zero { 0 } else { 1 }) as usize,
    );
    if !candidate_indices.is_empty() {
        if let Some(pending) = ctx.game.pending_selection.as_ref() {
            let selecting_player = pending.selecting_player;
            let previous_phase = pending.previous_phase;
            let range_start =
                crate::effect_context::selections::material_zone_geometry(ctx.game, perm)
                    .map(|(_, rs)| rs)
                    .unwrap_or(0);
            ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
                frames: vec![crate::resume::ResumeFrame::MultiPickStep(
                    crate::resume::MultiPickState {
                        named_groups: None,
                        prov: crate::resume::ResumeProvenance {
                            source_card,
                            source_permanent,
                            source_kind,
                            controller: player,
                            override_pin,
                        },
                        of_player: perm.player,
                        selecting_player,
                        previous_phase,
                        zone: CountCappedZone::Material(perm),
                        range_start,
                        min,
                        max,
                        is_optional_zero: optional_zero,
                        distinct_by: uniqueness,
                        source_pool: capture_material_pool(ctx.game, CountCappedZone::Material(perm), &candidate_indices),
                        candidate_indices,
                        accum: Vec::new(),
                        bind_as: bind_as_for_resume,
                        inner_tail: tail_for_resume,
                        bindings: bindings_for_resume,
                        runtime: runtime_for_resume,
                        trigger_context: trigger_for_resume,
                        outer_conts: Vec::new(),
                    },
                )],
            });
        }
    }
}

fn install_select_own_sources(
    ctx: &mut EffectContext<'_>,
    filter: CompiledPredicate,
    min: u8,
    max: u8,
    target: Option<CompiledBindingRef>,
    bind_as: Option<String>,
    prompt: String,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    if min > max || max == 0 {
        return;
    }

    let trash_cost = source_selection_pays_trash_cost(&tail, bind_as.as_deref());
    let tail = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    let target_permanent =
        target
            .as_ref()
            .and_then(|target| match resolve_binding_ref(target, ctx, &bindings) {
                Some(ResolvedBinding::Permanent(handle)) => Some(handle),
                _ => None,
            });
    let target_resolution_failed = target.is_some() && target_permanent.is_none();
    let player = ctx.player;
    let filter_bindings = bindings.clone();
    // Resumable-VM (Batch 4): capture for the SourceMultiStep frame (own â†’ eval
    // on PredicateSubject::Source; of_player = you).
    let filter_for_resume = filter.clone();
    let filter_bindings_for_resume = bindings.clone();
    let bind_as_for_resume = bind_as.clone();
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    let prompt_for_resume = prompt.clone();
    let override_pin = ctx.override_selecting_player();
    ctx.select_sources_compiled(
        player,
        &prompt,
        min,
        max,
        filter,
        filter_bindings,
        target_permanent,
        target_resolution_failed,
        trash_cost,
        true,
        move |cb_ctx, source_refs| {
            let mut b = bindings.clone();
            if let Some(name) = &bind_as {
                b.insert_source_refs(name, source_refs);
            }
            run_tail_preserving_trigger_context(cb_ctx, trigger_context, &tail, &mut b, &runtime);
        },
    );
    park_source_multi_resume_frame(
        ctx,
        player,
        false,
        min,
        max,
        target_permanent,
        target_resolution_failed,
        true,
        filter_for_resume,
        filter_bindings_for_resume,
        prompt_for_resume,
        bind_as_for_resume,
        tail_for_resume,
        bindings_for_resume,
        runtime_for_resume,
        trigger_for_resume,
        override_pin,
    );
}

/// Shared resume-frame park for the own/opponent source-multi DSL installers.
#[allow(clippy::too_many_arguments)]
fn park_source_multi_resume_frame(
    ctx: &mut EffectContext<'_>,
    of_player: PlayerId,
    eval_on_card: bool,
    min: u8,
    max: u8,
    target_permanent: Option<PermanentHandle>,
    target_resolution_failed: bool,
    include_tamers: bool,
    filter: CompiledPredicate,
    filter_bindings: Bindings,
    prompt: String,
    bind_as: Option<String>,
    inner_tail: Arc<Vec<CompiledStep>>,
    bindings: Bindings,
    runtime: StepRuntime,
    trigger_context: Option<TriggerContext>,
    override_pin: Option<PlayerId>,
) {
    let player = ctx.player;
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let mut state = crate::resume::SourceMultiState {
        prov: crate::resume::ResumeProvenance {
            source_card,
            source_permanent,
            source_kind,
            controller: player,
            override_pin,
        },
        of_player,
        // selecting_player / previous_phase are corrected from the parked
        // selection below (placeholders; the candidate scan doesn't use them).
        selecting_player: of_player,
        previous_phase: crate::enums::GamePhase::Main,
        min,
        max,
        picked: Vec::new(),
        picked_pins: Vec::new(),
        candidates: Vec::new(),
        filter,
        filter_bindings,
        target_carrier_identity: target_permanent.and_then(|host| ctx.game.capture_source_play_host_identity(host)),
        target_permanent,
        target_resolution_failed,
        include_tamers,
        eval_on_card,
        prompt,
        bind_as,
        inner_tail,
        bindings,
        runtime,
        trigger_context,
        outer_conts: Vec::new(),
    };
    // Compute the initial snapshot (matches the closure install's candidates).
    // If empty, the closure SHORT-CIRCUITED (it ran the tail inline, which may
    // have installed a NESTED selection + its own resume frame) â€” do NOT clobber
    // it. A non-empty snapshot means the closure parked OUR source-multi select.
    state.candidates = source_multi_candidates_data(ctx.game, &state);
    if state.candidates.is_empty() {
        return;
    }
    let Some(pending) = ctx.game.pending_selection.as_ref() else {
        return;
    };
    // CR 15-7-4: an impossible trash cost must not expose a mandatory pick.
    if source_selection_pays_trash_cost(&state.inner_tail, state.bind_as.as_deref())
        && state.candidates.len() < usize::from(state.min)
    {
        ctx.game.current_phase = pending.previous_phase;
        ctx.game.pending_selection = None;
        ctx.game.pending_selection_resume = None;
        ctx.cost_unpayable = true;
        return;
    }
    state.selecting_player = pending.selecting_player;
    state.previous_phase = pending.previous_phase;
    ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
        frames: vec![crate::resume::ResumeFrame::SourceMultiStep(state)],
    });
}

/// Opponent-side mirror of `install_select_own_sources`. The candidate set is
/// drawn from the controller's OPPONENT's battle-area stacks via
/// `EffectContext::select_opponent_sources`; `target` (when present) restricts
/// the picker to a single opponent permanent binding. G-SELECT-OPPONENT-SOURCES.
#[allow(clippy::too_many_arguments)]
fn install_select_opponent_sources(
    ctx: &mut EffectContext<'_>,
    filter: CompiledPredicate,
    min: u8,
    max: u8,
    target: Option<CompiledBindingRef>,
    include_tamers: bool,
    bind_as: Option<String>,
    prompt: String,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    if min > max || max == 0 {
        return;
    }

    let tail = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    let target_permanent =
        target
            .as_ref()
            .and_then(|target| match resolve_binding_ref(target, ctx, &bindings) {
                Some(ResolvedBinding::Permanent(handle)) => Some(handle),
                _ => None,
            });
    let target_resolution_failed = target.is_some() && target_permanent.is_none();
    let player = ctx.player;
    let filter_bindings = bindings.clone();
    // Resumable-VM (Batch 4): capture for the SourceMultiStep frame (opponent â†’
    // eval on PredicateSubject::Card; of_player = next_clockwise(player)).
    let opponent = ctx.game.next_clockwise(player);
    let filter_for_resume = filter.clone();
    let filter_bindings_for_resume = bindings.clone();
    let bind_as_for_resume = bind_as.clone();
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    let prompt_for_resume = prompt.clone();
    let override_pin = ctx.override_selecting_player();
    ctx.select_sources_compiled(
        opponent,
        &prompt,
        min,
        max,
        filter,
        filter_bindings,
        target_permanent,
        target_resolution_failed,
        false,
        include_tamers,
        move |cb_ctx, source_refs| {
            let mut b = bindings.clone();
            if let Some(name) = &bind_as {
                b.insert_source_refs(name, source_refs);
            }
            run_tail_preserving_trigger_context(cb_ctx, trigger_context, &tail, &mut b, &runtime);
        },
    );
    park_source_multi_resume_frame(
        ctx,
        opponent,
        true,
        min,
        max,
        target_permanent,
        target_resolution_failed,
        include_tamers,
        filter_for_resume,
        filter_bindings_for_resume,
        prompt_for_resume,
        bind_as_for_resume,
        tail_for_resume,
        bindings_for_resume,
        runtime_for_resume,
        trigger_for_resume,
        override_pin,
    );
}

#[allow(clippy::too_many_arguments)]
fn install_select_opponent_dp_budget(
    ctx: &mut EffectContext<'_>,
    dp_budget: i32,
    min_picks: u8,
    filter: CompiledPredicate,
    bind_as: Option<String>,
    prompt: String,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let tail = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player = ctx.player;
    let filter_bindings = bindings.clone();
    // Resumable-VM (Batch 4): capture for the BudgetStep frame. The filter is
    // carried as a CompiledPredicate (re-evaluated each step â€” data-pure), not a
    // closure. opponent = next_clockwise(player).
    let opponent = ctx.game.next_clockwise(player);
    let filter_for_resume = filter.clone();
    let filter_bindings_for_resume = bindings.clone();
    let bind_as_for_resume = bind_as.clone();
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    let prompt_for_resume = prompt.clone();
    let override_pin = ctx.override_selecting_player();
    ctx.select_opponent_permanents_by_dp_budget(
        &prompt,
        dp_budget,
        min_picks,
        move |game, handle| {
            let read_ctx = crate::effect_context::EffectReadContext::new_with_source_kind(
                game,
                source_card,
                source_permanent,
                source_kind,
                player,
            );
            eval_predicate_with_bindings(
                &filter,
                &read_ctx,
                PredicateSubject::Permanent(handle),
                Some(&filter_bindings),
            )
        },
        move |cb_ctx, handles| {
            let mut b = bindings.clone();
            if let Some(name) = &bind_as {
                b.insert_permanent_list(name, handles);
            }
            run_tail_preserving_trigger_context(cb_ctx, trigger_context, &tail, &mut b, &runtime);
        },
    );
    park_budget_resume_frame(
        ctx,
        crate::resume::BudgetKind::Dp,
        opponent,
        dp_budget,
        min_picks,
        filter_for_resume,
        filter_bindings_for_resume,
        prompt_for_resume,
        bind_as_for_resume,
        tail_for_resume,
        bindings_for_resume,
        runtime_for_resume,
        trigger_for_resume,
        override_pin,
    );
}

/// Shared resume-frame park for the dp/play-cost budget DSL installers: if the
/// closure path installed a selection, park a `BudgetStep` frame mirroring it.
#[allow(clippy::too_many_arguments)]
fn park_budget_resume_frame(
    ctx: &mut EffectContext<'_>,
    kind: crate::resume::BudgetKind,
    opponent: PlayerId,
    remaining: i32,
    min_picks: u8,
    filter: CompiledPredicate,
    filter_bindings: Bindings,
    prompt: String,
    bind_as: Option<String>,
    inner_tail: Arc<Vec<CompiledStep>>,
    bindings: Bindings,
    runtime: StepRuntime,
    trigger_context: Option<TriggerContext>,
    override_pin: Option<PlayerId>,
) {
    let player = ctx.player;
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let mut state = crate::resume::BudgetState {
        prov: crate::resume::ResumeProvenance {
            source_card,
            source_permanent,
            source_kind,
            controller: player,
            override_pin,
        },
        kind,
        opponent,
        // Corrected from the parked selection below (placeholders).
        selecting_player: player,
        previous_phase: crate::enums::GamePhase::Main,
        remaining,
        min_picks,
        picked: Vec::new(),
        filter,
        filter_bindings,
        prompt,
        bind_as,
        inner_tail,
        bindings,
        runtime,
        trigger_context,
        outer_conts: Vec::new(),
    };
    // If the closure found no candidates it SHORT-CIRCUITED (ran the tail inline,
    // possibly installing a nested selection + frame) â€” don't clobber it.
    if budget_candidates_data(ctx.game, &state).is_empty() {
        return;
    }
    let Some(pending) = ctx.game.pending_selection.as_ref() else {
        return;
    };
    state.selecting_player = pending.selecting_player;
    state.previous_phase = pending.previous_phase;
    ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
        frames: vec![crate::resume::ResumeFrame::BudgetStep(state)],
    });
}

#[allow(clippy::too_many_arguments)]
fn install_select_opponent_play_cost_budget(
    ctx: &mut EffectContext<'_>,
    play_cost_budget: i32,
    min_picks: u8,
    filter: CompiledPredicate,
    bind_as: Option<String>,
    prompt: String,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let tail = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player = ctx.player;
    let filter_bindings = bindings.clone();
    // Resumable-VM (Batch 4): capture for the BudgetStep frame (play-cost kind).
    let opponent = ctx.game.next_clockwise(player);
    let filter_for_resume = filter.clone();
    let filter_bindings_for_resume = bindings.clone();
    let bind_as_for_resume = bind_as.clone();
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    let prompt_for_resume = prompt.clone();
    let override_pin = ctx.override_selecting_player();
    ctx.select_opponent_permanents_by_play_cost_budget(
        &prompt,
        play_cost_budget,
        min_picks,
        move |game, handle| {
            let read_ctx = crate::effect_context::EffectReadContext::new_with_source_kind(
                game,
                source_card,
                source_permanent,
                source_kind,
                player,
            );
            eval_predicate_with_bindings(
                &filter,
                &read_ctx,
                PredicateSubject::Permanent(handle),
                Some(&filter_bindings),
            )
        },
        move |cb_ctx, handles| {
            let mut b = bindings.clone();
            if let Some(name) = &bind_as {
                b.insert_permanent_list(name, handles);
            }
            run_tail_preserving_trigger_context(cb_ctx, trigger_context, &tail, &mut b, &runtime);
        },
    );
    park_budget_resume_frame(
        ctx,
        crate::resume::BudgetKind::PlayCost,
        opponent,
        play_cost_budget,
        min_picks,
        filter_for_resume,
        filter_bindings_for_resume,
        prompt_for_resume,
        bind_as_for_resume,
        tail_for_resume,
        bindings_for_resume,
        runtime_for_resume,
        trigger_for_resume,
        override_pin,
    );
}

fn install_select_own_breeding_permanent(
    ctx: &mut EffectContext<'_>,
    bind_as: Option<String>,
    prompt: String,
    filter: CompiledPredicate,
    optional: bool,
    success_tail: Vec<CompiledStep>,
    decline_tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let Some(card) = ctx
        .game
        .player(ctx.player)
        .breeding_area
        .as_ref()
        .and_then(|p| p.card_sources.last())
        .map(|top| top.handle())
    else {
        return;
    };
    let success_tail = Arc::new(success_tail);
    let decline_tail = Arc::new(decline_tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player = ctx.player;
    let filter_bindings = bindings.clone();
    let tail_for_decline = Arc::clone(&decline_tail);
    let bindings_for_decline = bindings.clone();
    let runtime_for_decline = runtime.clone();
    let trigger_for_decline = trigger_context.clone();
    // Resumable-VM (make-engine-cloneable Batch 1): capture for the dual-tail
    // data frame. success â†’ `inner_tail`, decline â†’ `ResumeDecline::RunTail`
    // over `decline_tail` (no cost, so `aborts_clause = false`).
    let bind_as_for_resume = bind_as.clone();
    let success_tail_for_resume = Arc::clone(&success_tail);
    let decline_tail_for_resume = Arc::clone(&decline_tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    let override_pin = ctx.override_selecting_player();
    ctx.select_own_breeding_permanent_compiled(
        &prompt,
        optional,
        &filter,
        &filter_bindings,
        move |cb_ctx, target| {
            let mut b = bindings.clone();
            if let Some(name) = &bind_as {
                bind_selected_breeding_permanent(cb_ctx.game, &mut b, name, target);
            }
            run_tail_preserving_trigger_context(
                cb_ctx,
                trigger_context,
                &success_tail,
                &mut b,
                &runtime,
            );
        },
    );
    if optional {
        if let Some(pending) = ctx.game.pending_selection.as_mut() {
            pending.on_decline = Some(Box::new(move |game: &mut crate::game::Game| {
                let mut decline_ctx = EffectContext::new_with_source_kind(
                    game,
                    source_card,
                    source_permanent,
                    source_kind,
                    player,
                );
                let mut b = bindings_for_decline.clone();
                run_tail_preserving_trigger_context(
                    &mut decline_ctx,
                    trigger_for_decline.clone(),
                    &tail_for_decline,
                    &mut b,
                    &runtime_for_decline,
                );
            }));
        }
    }
    // Park the data frame alongside the closure (coexistence): driven by
    // `run_resume`'s BreedingPermanent arm. Dual-tail â€” decline runs the
    // separate `decline_tail` (only when optional; no cost â†’ no clause abort).
    if ctx.game.pending_selection.is_some() {
        let decline = if optional {
            crate::resume::ResumeDecline::RunTail {
                tail: decline_tail_for_resume,
                aborts_clause: false,
            }
        } else {
            crate::resume::ResumeDecline::None
        };
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::RunTail {
                prov: crate::resume::ResumeProvenance {
                    source_card,
                    source_permanent,
                    source_kind,
                    controller: player,
                    override_pin,
                },
                select_kind: crate::resume::ResumeSelectKind::BreedingPermanent {
                    of_player: player,
                    card,
                },
                bind_as: bind_as_for_resume,
                inner_tail: success_tail_for_resume,
                outer_conts: Vec::new(),
                bindings: bindings_for_resume,
                runtime: runtime_for_resume,
                trigger_context: trigger_for_resume,
                decline,
            }],
        });
    }
}

fn install_select_ordered_permutation(
    ctx: &mut EffectContext<'_>,
    items: Vec<crate::card_source::CardHandle>,
    bind_as: Option<String>,
    prompt: String,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let tail = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    // Resumable-VM (Batch 4): capture for the PermutationStep data frame before
    // the closure consumes them. The first `install_permutation_step` parks over
    // the full `items` (accum empty); the frame mirrors that, then re-parks via
    // the data path on each pick.
    let items_for_resume = items.clone();
    let bind_as_for_resume = bind_as.clone();
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player = ctx.player;
    let override_pin = ctx.override_selecting_player();
    ctx.select_ordered_permutation(items, &prompt, move |cb_ctx, ordered| {
        let mut b = bindings.clone();
        if let Some(name) = &bind_as {
            b.insert_card_list(name, ordered);
        }
        run_tail_preserving_trigger_context(cb_ctx, trigger_context, &tail, &mut b, &runtime);
    });
    // Park the data frame alongside the closure (coexistence): driven by
    // `run_resume`'s PermutationStep arm. `selecting_player`/`previous_phase` are
    // read back from the installed selection so the re-park matches exactly.
    // EMPTY items â†’ select_ordered_permutation ran the tail INLINE (which may have
    // installed a nested selection + its own resume frame) â€” don't clobber it.
    // Cap to 10 to match select_ordered_permutation's truncation.
    let capped_items: Vec<_> = items_for_resume.into_iter().take(10).collect();
    if !capped_items.is_empty() {
        if let Some(pending) = ctx.game.pending_selection.as_ref() {
            let selecting_player = pending.selecting_player;
            let previous_phase = pending.previous_phase;
            ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
                frames: vec![crate::resume::ResumeFrame::PermutationStep(
                    crate::resume::PermutationState {
                        prov: crate::resume::ResumeProvenance {
                            source_card,
                            source_permanent,
                            source_kind,
                            controller: player,
                            override_pin,
                        },
                        selecting_player,
                        previous_phase,
                        remaining: capped_items,
                        accum: Vec::new(),
                        prompt,
                        bind_as: bind_as_for_resume,
                        inner_tail: tail_for_resume,
                        bindings: bindings_for_resume,
                        runtime: runtime_for_resume,
                        trigger_context: trigger_for_resume,
                        placement: None,
                        outer_conts: Vec::new(),
                    },
                )],
            });
        }
    }
}

/// The `UnionZoneSet` a `select_union_zone` step's `zones:` names. Zones the
/// bitfield does not expose are skipped. Shared by the step's installer and
/// the Â§15-7-4 guard `CostGuard::UnionZoneTrash` (`lower_triggered.rs`), so
/// the guard asks about exactly the zones the pick offers.
pub(crate) fn union_zone_set(zones: &[CompiledZone]) -> crate::selection::UnionZoneSet {
    use crate::selection::UnionZoneSet;
    let mut set = UnionZoneSet(0);
    for zone in zones {
        match zone {
            CompiledZone::Hand => set |= UnionZoneSet::HAND,
            CompiledZone::Trash => set |= UnionZoneSet::TRASH,
            CompiledZone::Material => set |= UnionZoneSet::MATERIAL,
            // Other zones not yet exposed by UnionZoneSet bitfield.
            // Silently skip â€” future tasks widen engine API as needed.
            _ => {}
        }
    }
    set
}

/// Whether `card`, a candidate from origin `zone`, matches a
/// `select_union_zone` step's filter: the per-zone override
/// (`zone_filters.{hand,trash,material}`, G-UNION-TRASH-OR-BREEDING-SOURCES-PLAY)
/// or else the shared `filter`, read as a card subject (PUPPETS-G021: so DP
/// constraints work for hand / trash candidates; a DUAL digivolution card is
/// read by what the reference names, Â§4-6-6-2). The ONE definition used by
/// the pick (`install_select_union_zone`) and by the Â§15-7-4 guard
/// `CostGuard::UnionZoneTrash`, so the two can't read a card differently.
pub(crate) fn union_zone_card_matches(
    rctx: &crate::effect_context::EffectReadContext<'_>,
    filter: &CompiledPredicate,
    zone_filters: &digimon_dsl::compiled::CompiledUnionZoneFilters,
    card: crate::card_source::CardHandle,
    zone: crate::selection::UnionZoneSet,
    bindings: Option<&Bindings>,
) -> bool {
    use crate::selection::UnionZoneSet;
    let active = if zone == UnionZoneSet::HAND {
        zone_filters.hand.as_ref()
    } else if zone == UnionZoneSet::TRASH {
        zone_filters.trash.as_ref()
    } else {
        zone_filters.material.as_ref()
    }
    .unwrap_or(filter);
    eval_predicate_with_bindings(active, rctx, PredicateSubject::Card(card), bindings)
}

#[allow(clippy::too_many_arguments)]
/// Install a complete owned physical union menu and cloneable success/decline tails.
fn install_select_union_zone(
    ctx: &mut EffectContext<'_>,
    of: CompiledPlayerRef,
    zoneset: crate::selection::UnionZoneSet,
    material_of: Option<CompiledBindingRef>,
    filter: CompiledPredicate,
    zone_filters: digimon_dsl::compiled::CompiledUnionZoneFilters,
    material_carrier_filter: Option<CompiledPredicate>,
    bind_as: Option<String>,
    prompt: String,
    optional: bool,
    cost: bool,
    success_tail: Vec<CompiledStep>,
    decline_tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let target_player = resolve_player(ctx, of);
    let material_target = material_of.as_ref().and_then(|binding| {
        match resolve_binding_ref(binding, ctx, &bindings) {
            Some(ResolvedBinding::Permanent(handle)) => Some(handle),
            _ => None,
        }
    });
    let success_tail = Arc::new(success_tail);
    let decline_tail = Arc::new(decline_tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player = ctx.player;
    let filter_bindings = bindings.clone();
    // Clone state for the decline path before the success callback consumes
    // them. G-OPTIONAL-SELECTION-CONTINUE-TAIL â€” declining an optional
    // union-zone selection must still run the outer tail so subsequent
    // mandatory steps (e.g. `play_union_bound_free`'s neighboring steps, or
    // a mandatory `gain_memory`) execute. Mirrors `install_select_trash`.
    let tail_for_decline = Arc::clone(&decline_tail);
    let bindings_for_decline = bindings.clone();
    let runtime_for_decline = runtime.clone();
    let trigger_for_decline = trigger_context.clone();
    // Resumable-VM (Batch 3): capture for the dual-tail data frame. success â†’
    // `inner_tail` (success_tail), decline â†’ `ResumeDecline::RunTail` over
    // decline_tail with `aborts_clause = cost`. Candidates are reconstructed
    // by the physical owner, independently of the current visible page.
    let bind_as_for_resume = bind_as.clone();
    let success_tail_for_resume = Arc::clone(&success_tail);
    let decline_tail_for_resume = Arc::clone(&decline_tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    let override_pin = ctx.override_selecting_player();
    ctx.select_union_zone_compiled(
        target_player,
        zoneset,
        material_target,
        filter,
        zone_filters,
        material_carrier_filter,
        filter_bindings,
        &prompt,
        optional,
        move |cb_ctx, handle, origin| {
            let mut b = bindings.clone();
            if let Some(name) = &bind_as {
                // PUPPETS-G014: record the origin zone alongside the handle
                // so a `play_union_bound_free` tail step can replay the card
                // from its true zone (hand, trash, or material).
                b.insert_union_card(name, handle, origin, target_player);
            }
            run_tail_preserving_trigger_context(
                cb_ctx,
                trigger_context,
                &success_tail,
                &mut b,
                &runtime,
            );
        },
    );
    // Attach decline-tail callback for optional selections â€” carry-over from
    // Task 6 code review. Mirrors `install_select_trash`.
    if optional {
        if let Some(pending) = ctx.game.pending_selection.as_mut() {
            pending.on_decline = Some(Box::new(move |game: &mut crate::game::Game| {
                // See `install_select_hand` for the cost vs. continue-tail
                // distinction. `cost: true` sets the abort flag and the
                // captured decline_tail short-circuits.
                if cost {
                    game.dsl_clause_aborted = true;
                }
                let mut decline_ctx = EffectContext::new_with_source_kind(
                    game,
                    source_card,
                    source_permanent,
                    source_kind,
                    player,
                );
                let mut b = bindings_for_decline.clone();
                run_tail_preserving_trigger_context(
                    &mut decline_ctx,
                    trigger_for_decline.clone(),
                    &tail_for_decline,
                    &mut b,
                    &runtime_for_decline,
                );
            }));
        }
    }
    // Park the dual-tail data frame alongside the closure (coexistence): driven
    // by `run_resume`'s UnionZone arm using the resolved physical card.
    // Decline runs the separate decline_tail with
    // `aborts_clause = cost`, mirroring the on_decline above.
    if ctx.game.pending_selection.is_some() {
        // The physical owner carries all candidates, including off-page cards.
        let candidates = Vec::new();
        let decline = if optional {
            crate::resume::ResumeDecline::RunTail {
                tail: decline_tail_for_resume,
                aborts_clause: cost,
            }
        } else {
            crate::resume::ResumeDecline::None
        };
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::RunTail {
                prov: crate::resume::ResumeProvenance {
                    source_card,
                    source_permanent,
                    source_kind,
                    controller: player,
                    override_pin,
                },
                select_kind: crate::resume::ResumeSelectKind::UnionZone {
                    of_player: target_player,
                    candidates,
                },
                bind_as: bind_as_for_resume,
                inner_tail: success_tail_for_resume,
                outer_conts: Vec::new(),
                bindings: bindings_for_resume,
                runtime: runtime_for_resume,
                trigger_context: trigger_for_resume,
                decline,
            }],
        });
    }
}

// â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€
// Phase 2 Track E (2026-05-17): reveal-ordering DSL verbs.
//
// `choose_from_reveal` and `order_remainder` are the author-facing combo for
// the "reveal N, pick one matching to <destination>, place rest top-or-bottom
// in any order" pattern that recurs across Rocks searchers (P-167 et al) and
// every Training / Memory Boost / search effect. Both lower as selection
// installs that consume the existing `select_reveal` / `select_effect_choice`
// / `select_ordered_permutation` engine surface â€” no new substrate hooks.
//
// AUTHOR NOTE â€” `optional: true` semantics:
// `choose_from_reveal { optional: true }` is permissible ONLY when the
// printed card text explicitly grants the player a "may" at THAT specific
// pick (e.g. "you may add 1 ... to your hand"). When the printed text says
// "Add 1 card ..." without "may", the pick is mandatory and `optional`
// MUST be `false` (or omitted â€” `false` is the default). The "no eligible
// candidates" case is handled by the engine's natural fizzle path
// (`install_choose_from_reveal` returns `false` and skips the pending
// install), NOT by a player-driven decline.
//
// For the canonical "Add 1 X and 1 Y" two-pick reveal-search pattern,
// prefer `select_reveal_buckets` (see BT24-031 Elecmon's YAML for the
// reference): one combined bucket prompt, `min: 1, max: 1` per bucket,
// `no_duplicate_cards: true`, mandatory by construction.
//
// See `openspec/specs/dsl-card-scripting-vocabulary/spec.md` for the
// requirement ("`choose_from_reveal { optional: true }` requires
// printed-text 'may'") added by `fix-qa-bugs-aura-tick-reveal-picks`.
// â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€


/// Install a `select_reveal`-style pick that routes the chosen revealed card
/// to a typed destination on success.
///
/// Returns `true` iff a `PendingSelection` was installed (i.e. the install
/// did NOT short-circuit because no candidate revealed cards matched the
/// filter / `of`-owner constraint).
#[allow(clippy::too_many_arguments)]
fn install_choose_from_reveal(
    ctx: &mut EffectContext<'_>,
    of: CompiledPlayerRef,
    filter: CompiledPredicate,
    destination: CompiledRevealDestination,
    bind_as: Option<String>,
    prompt: String,
    optional: bool,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) -> bool {
    let target_player = resolve_player(ctx, of);
    // For BottomSourceOf, resolve the target permanent now so we can short-
    // circuit later. If resolution fails (binding missing or wrong kind),
    // routing silently no-ops on the destination â€” matching the 2b/2c missing-
    // binding convention used elsewhere in this module.
    let target_permanent = match &destination {
        CompiledRevealDestination::BottomSourceOf(binding_ref) => {
            match resolve_binding_ref(binding_ref, ctx, &bindings) {
                Some(ResolvedBinding::Permanent(h)) => Some(h),
                _ => None,
            }
        }
        _ => None,
    };
    let tail = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player = ctx.player;
    let filter_bindings = bindings.clone();
    let destination_for_callback = destination;
    // Resumable-VM: capture for the Reveal{route:Some} data frame. The filter
    // restricts valid_action_ids at install, so the resume arm just decodes +
    // binds + routes (no re-eval of the filter).
    let override_pin = ctx.override_selecting_player();
    let bind_as_for_resume = bind_as.clone();
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    let route_for_resume = crate::resume::RevealRoute {
        destination: destination_for_callback.clone(),
        target_player,
        target_permanent,
    };
    let parked = ctx.select_reveal_compiled(
        &prompt,
        optional,
        of,
        filter,
        filter_bindings,
        move |cb_ctx, idx| {
            let mut b = bindings.clone();
            // Resolve the picked reveal index to a stable CardHandle and
            // route it to the destination. If the index has gone stale
            // (reveal pool mutated mid-resolution), silently skip routing â€”
            // bindings are best-effort per the 2b/2c convention.
            let picked = cb_ctx.game.revealed_cards.get(idx).map(|c| c.handle());
            if let Some(handle) = picked {
                if let Some(name) = &bind_as {
                    b.insert_card(name, handle);
                }
                route_chosen_reveal(
                    cb_ctx,
                    target_player,
                    handle,
                    &destination_for_callback,
                    target_permanent,
                );
            }
            run_tail_preserving_trigger_context(cb_ctx, trigger_context, &tail, &mut b, &runtime);
        },
    );
    // Declining this optional pick skips its route/binding, then continues
    // the remaining clause. Preserve the same context in closure and VM paths.
    if optional && parked {
        let decline_tail = Arc::clone(&tail_for_resume);
        let decline_bindings = bindings_for_resume.clone();
        let decline_runtime = runtime_for_resume.clone();
        let decline_trigger = trigger_for_resume.clone();
        if let Some(pending) = ctx.game.pending_selection.as_mut() {
            pending.on_decline = Some(Box::new(move |game| {
                let mut decline_ctx = EffectContext::new_with_source_kind_and_override(
                    game,
                    source_card,
                    source_permanent,
                    source_kind,
                    player,
                    override_pin,
                );
                let mut b = decline_bindings;
                run_tail_preserving_trigger_context(
                    &mut decline_ctx,
                    decline_trigger,
                    &decline_tail,
                    &mut b,
                    &decline_runtime,
                );
            }));
        }
    }
    // Park the data frame alongside the closure (coexistence): driven by
    // run_resume's Reveal{route:Some} arm.
    if ctx.game.pending_selection.is_some() {
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::RunTail {
                prov: crate::resume::ResumeProvenance {
                    source_card,
                    source_permanent,
                    source_kind,
                    controller: player,
                    override_pin,
                },
                select_kind: crate::resume::ResumeSelectKind::Reveal {
                    route: Some(route_for_resume),
                },
                bind_as: bind_as_for_resume,
                inner_tail: Arc::clone(&tail_for_resume),
                outer_conts: Vec::new(),
                bindings: bindings_for_resume,
                runtime: runtime_for_resume,
                trigger_context: trigger_for_resume,
                decline: if optional {
                    crate::resume::ResumeDecline::RunTail {
                        tail: tail_for_resume,
                        aborts_clause: false,
                    }
                } else {
                    crate::resume::ResumeDecline::None
                },
            }],
        });
    }
    parked
}

/// Route a single chosen revealed card to its destination. Pure dispatch â€”
/// the engine helpers handle the actual zone movement and event emission.
fn route_chosen_reveal(
    ctx: &mut EffectContext<'_>,
    player: crate::enums::PlayerId,
    handle: crate::card_source::CardHandle,
    destination: &CompiledRevealDestination,
    target_permanent: Option<PermanentHandle>,
) {
    use crate::enums::StackPosition;
    use crate::CardSourceRef;
    match destination {
        CompiledRevealDestination::Hand => {
            ctx.add_to_hand_from_reveal(player, handle);
        }
        CompiledRevealDestination::DeckTop => {
            ctx.return_to_deck_from_reveal(player, handle, StackPosition::Top);
        }
        CompiledRevealDestination::DeckBottom => {
            ctx.return_to_deck_from_reveal(player, handle, StackPosition::Bottom);
        }
        CompiledRevealDestination::PlayFree => {
            ctx.play_from_reveal_free(player, handle);
        }
        CompiledRevealDestination::BottomSourceOf(_) => {
            if let Some(perm) = target_permanent {
                let _ = ctx.place_as_bottom_source(CardSourceRef::Reveal(handle), perm, false);
            }
        }
    }
}

/// Install `order_remainder` â€” drives placement of the entire reveal pool back
/// onto the controller's deck, surfacing an ordered-permutation selection for
/// the cards and (when multiple destinations are listed) a destination
/// effect-choice. Empty reveal pool â†’ silent no-op (no selection installed).
fn install_order_remainder(
    ctx: &mut EffectContext<'_>,
    of: CompiledPlayerRef,
    destinations: Vec<CompiledRemainderDestination>,
    prompt: Option<String>,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) -> InstallResult {
    let target_player = resolve_player(ctx, of);
    // Empty reveal pool â†’ silent no-op; tail proceeds inline.
    if ctx.game.revealed_cards.is_empty() {
        return InstallResult::Continue;
    }
    // Defensive: compile validated 1..=2 destinations, but treat empty as no-op.
    if destinations.is_empty() {
        return InstallResult::Continue;
    }

    // Single destination â†’ equivalent to `place_remainder_on_deck` (which
    // surfaces ordering directly via select_ordered_permutation).
    if destinations.len() == 1 {
        let position = remainder_destination_position(destinations[0]);
        // Snapshot remainder + install ordered permutation with the placement
        // closure AND tail-run. Cannot delegate to `place_remainder_on_deck`
        // because we need to chain the tail onto the same selection callback.
        return install_remainder_permutation_with_tail(
            ctx,
            target_player,
            position,
            tail,
            bindings,
            runtime,
        );
    }

    // Multi-destination â†’ prompt for top vs bottom, then install ordered
    // permutation with chosen position. Both selections are surfaced as
    // separate action-mask windows per Working Rule Â§17.
    let labels: Vec<String> = destinations
        .iter()
        .map(|d| remainder_destination_label(*d).to_string())
        .collect();
    let prompt =
        prompt.unwrap_or_else(|| "Place remaining cards on top or bottom of the deck?".to_string());
    let destinations_capture: Vec<CompiledRemainderDestination> = destinations;
    // Resumable-VM: map each destination to a deck position for the
    // EffectChoice{post: OrderRemainder} data frame (parked below). The index
    // chosen in the prompt selects into this list, exactly as the closure
    // indexes `destinations_capture`.
    let positions_for_resume: Vec<crate::enums::StackPosition> = destinations_capture
        .iter()
        .map(|d| remainder_destination_position(*d))
        .collect();
    let tail_arc = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    // Capture provenance + the carried tail/bindings/runtime for the data frame
    // BEFORE the closure moves them (coexistence: both paths install).
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let controller = ctx.player;
    let override_pin = ctx.override_selecting_player();
    let tail_for_resume = Arc::clone(&tail_arc);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    ctx.select_effect_choice(&prompt, labels, move |cb_ctx, idx| {
        let position = remainder_destination_position(destinations_capture[idx]);
        // The select_effect_choice callback runs in a fresh selection scope
        // (pending_selection is now None). Install the ordered permutation
        // with the tail, exactly as the single-destination path does.
        let previous = std::mem::replace(
            &mut cb_ctx.game.current_trigger_context,
            trigger_context.clone(),
        );
        let _ = install_remainder_permutation_with_tail(
            cb_ctx,
            target_player,
            position,
            (*tail_arc).clone(),
            bindings.clone(),
            runtime.clone(),
        );
        // The permutation owns its event context; do not leave it active.
        cb_ctx.game.current_trigger_context = previous;
    });
    if ctx.game.pending_selection.is_some() {
        // Park the data frame (coexistence): driven by run_resume's
        // EffectChoice{post: OrderRemainder} arm, which chains into
        // install_remainder_permutation_with_tail (frame-installs-frame). The
        // destination choice is not optional (a branch must be picked) â†’ decline
        // None. inner_tail becomes the permutation's tail, not run in the choice.
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::RunTail {
                prov: crate::resume::ResumeProvenance {
                    source_card,
                    source_permanent,
                    source_kind,
                    controller,
                    override_pin,
                },
                select_kind: crate::resume::ResumeSelectKind::EffectChoice {
                    post: Some(crate::resume::EffectChoicePostAction::OrderRemainder {
                        positions: positions_for_resume,
                        player: target_player,
                    }),
                },
                bind_as: None,
                inner_tail: tail_for_resume,
                outer_conts: Vec::new(),
                bindings: bindings_for_resume,
                runtime: runtime_for_resume,
                trigger_context: trigger_for_resume,
                decline: crate::resume::ResumeDecline::None,
            }],
        });
        InstallResult::Parked
    } else {
        InstallResult::Continue
    }
}

fn remainder_destination_position(d: CompiledRemainderDestination) -> crate::enums::StackPosition {
    match d {
        CompiledRemainderDestination::DeckTop => crate::enums::StackPosition::Top,
        CompiledRemainderDestination::DeckBottom => crate::enums::StackPosition::Bottom,
    }
}

fn remainder_destination_label(d: CompiledRemainderDestination) -> &'static str {
    match d {
        CompiledRemainderDestination::DeckTop => "Top of deck",
        CompiledRemainderDestination::DeckBottom => "Bottom of deck",
    }
}

/// Install an ordered-permutation selection over the current reveal pool that,
/// on resolution, places each card at `position` (top or bottom of `player`'s
/// deck) per the `place_remainder_on_deck` order rules, then runs `tail`.
fn install_remainder_permutation_with_tail(
    ctx: &mut EffectContext<'_>,
    player: crate::enums::PlayerId,
    position: crate::enums::StackPosition,
    tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
) -> InstallResult {
    use crate::card_source::CardHandle;
    let remainder: Vec<CardHandle> = ctx
        .game
        .revealed_cards
        .iter()
        .map(|cs| cs.handle())
        .collect();
    if remainder.is_empty() {
        return InstallResult::Continue;
    }
    debug_assert!(
        remainder.len() <= 10,
        "order_remainder: reveal pool has {} cards; select_ordered_permutation is capped at 10",
        remainder.len()
    );
    let tail = Arc::new(tail);
    let trigger_context = ctx.game.current_trigger_context.clone();
    // Resumable-VM: capture for the PermutationStep{placement:Some} data frame.
    // The terminal places the ordered list back on the deck (no bind).
    const PROMPT: &str = "Place remaining cards on deck in any order";
    let remainder_for_resume = remainder.clone();
    let tail_for_resume = Arc::clone(&tail);
    let bindings_for_resume = bindings.clone();
    let runtime_for_resume = runtime.clone();
    let trigger_for_resume = trigger_context.clone();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let controller = ctx.player;
    let override_pin = ctx.override_selecting_player();
    ctx.select_ordered_permutation(remainder, PROMPT, move |cb_ctx, ordered_vec| {
        place_remainder_in_order(cb_ctx, player, &ordered_vec, position);
        let mut b = bindings.clone();
        run_tail_preserving_trigger_context(cb_ctx, trigger_context, &tail, &mut b, &runtime);
    });
    if ctx.game.pending_selection.is_some() {
        // Park the data frame: placement-terminal (no bind), driven by
        // run_resume's PermutationStep arm. selecting_player/previous_phase read
        // back from the installed selection so the re-park matches exactly.
        let capped: Vec<_> = remainder_for_resume.into_iter().take(10).collect();
        if let Some(pending) = ctx.game.pending_selection.as_ref() {
            let selecting_player = pending.selecting_player;
            let previous_phase = pending.previous_phase;
            ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
                frames: vec![crate::resume::ResumeFrame::PermutationStep(
                    crate::resume::PermutationState {
                        prov: crate::resume::ResumeProvenance {
                            source_card,
                            source_permanent,
                            source_kind,
                            controller,
                            override_pin,
                        },
                        selecting_player,
                        previous_phase,
                        remaining: capped,
                        accum: Vec::new(),
                        prompt: PROMPT.to_string(),
                        bind_as: None,
                        inner_tail: tail_for_resume,
                        bindings: bindings_for_resume,
                        runtime: runtime_for_resume,
                        trigger_context: trigger_for_resume,
                        placement: Some(crate::resume::RemainderPlacement { player, position }),
                        outer_conts: Vec::new(),
                    },
                )],
            });
        }
        InstallResult::Parked
    } else {
        // Empty / capped â€” selection completed synchronously; tail already ran.
        InstallResult::TailAlreadyRan
    }
}

/// Replicate `EffectContext::place_remainder_on_deck`'s placement loop
/// directly (we control the surrounding selection install ourselves).
///
/// - `Top`: reverse-iterate so `ordered_vec[0]` lands at the highest deck
///   index (drawn first).
/// - `Bottom`: forward-iterate with bottom inserts so `ordered_vec[0]` ends up
///   at the highest index among the placed group (drawn first of the bottom
///   group).
/// - `Random`: forward-iterate placing each at a random position. The order
///   selection is still surfaced (Working Rule Â§17) even though placement is
///   non-deterministic.
fn place_remainder_in_order(
    ctx: &mut EffectContext<'_>,
    player: crate::enums::PlayerId,
    ordered: &[crate::card_source::CardHandle],
    position: crate::enums::StackPosition,
) {
    use crate::enums::StackPosition;
    match position {
        StackPosition::Top => {
            for handle in ordered.iter().rev() {
                let placed =
                    ctx.game
                        .return_to_deck_from_reveal(player, *handle, StackPosition::Top);
                debug_assert!(
                    placed,
                    "place_remainder_in_order: handle {:?} not found in revealed_cards",
                    handle
                );
            }
        }
        StackPosition::Bottom => {
            for handle in ordered.iter() {
                let placed =
                    ctx.game
                        .return_to_deck_from_reveal(player, *handle, StackPosition::Bottom);
                debug_assert!(
                    placed,
                    "place_remainder_in_order: handle {:?} not found in revealed_cards",
                    handle
                );
            }
        }
        StackPosition::Random => {
            for handle in ordered.iter() {
                let placed =
                    ctx.game
                        .return_to_deck_from_reveal(player, *handle, StackPosition::Random);
                debug_assert!(
                    placed,
                    "place_remainder_in_order: handle {:?} not found in revealed_cards",
                    handle
                );
            }
        }
    }
}

pub(crate) fn named_material_candidate_count(
    ctx: &EffectReadContext<'_>,
    perm: PermanentHandle,
    filter: &CompiledPredicate,
    bindings: &Bindings,
    names: &[String],
) -> usize {
    let candidates = count_capped_card_candidate_indices(
        ctx.game,
        perm.player,
        CountCappedZone::Material(perm),
        filter,
        bindings,
        ctx.source_card,
        ctx.source_permanent,
        ctx.source_kind,
        ctx.player,
        None,
        0,
    );
    let groups = named_materials::groups_for_candidates(ctx.game, perm, &candidates, names);
    named_materials::maximum_matching(&groups, &[]).unwrap_or(0)
}
