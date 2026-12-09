//! Process-step lowering dispatch. Phase 2a: memory + draw/trash helpers.
//! Phase 2b: continuation-passing dispatcher + selection handlers + zone-moves.
//! Phase 2c: permanent mutations + modifier steps (AddDpModifier, AddModifier, GrantKeyword)
//!           + control-flow steps (Optional, If).

pub mod as_selecting_player;
pub mod combat;
pub mod control_flow;
mod deletion_results;
pub(super) mod deletion_payment;
mod return_results;
pub mod digixros_transaction;
pub mod dna_digivolve;
pub mod draw;
pub mod effects;
mod field_source_results;
mod security_placement_results;
mod security_trash_results;
pub mod grant_triggered;
pub mod iteration;
pub mod link_cards;
pub mod memory;
pub mod modifiers;
pub mod permanent_mutations;
pub mod permanent_scan;
pub mod play_digivolve;
pub mod replacement_outcome;
pub mod schedule_delayed;
pub mod selections;
mod source_play_batch;
mod security_play_results;
pub(crate) mod simultaneous_play;
pub(crate) mod source_prefix_payment;
pub mod zone_cards;
pub mod zone_moves;

use digimon_dsl::compiled::{
    CompiledPlayerRef, CompiledStackPosition, CompiledStep, CompiledStepDiscriminant,
};
use std::sync::Arc;

use crate::dsl_cards::bindings::Bindings;
use crate::dsl_cards::predicate::{eval_predicate, PredicateSubject};
use crate::dsl_cards::raw_rust::EngineRawRustRegistry;
use crate::effect_context::EffectContext;
use crate::effect_context::EffectReadContext;
use crate::enums::PlayerId;
use crate::enums::StackPosition;
use crate::game::Game;
use crate::permanent::PermanentHandle;
use crate::selection::{OptionResolutionPhase, PendingOption};

/// Map a `CompiledStackPosition` to the engine's `StackPosition`.
/// Shared by `zone_moves` and `permanent_mutations` — lives here to avoid
/// duplicate private copies in each sub-module.
pub(super) fn map_stack_position(p: CompiledStackPosition) -> StackPosition {
    match p {
        CompiledStackPosition::Top => StackPosition::Top,
        CompiledStackPosition::Bottom => StackPosition::Bottom,
        CompiledStackPosition::Random => StackPosition::Random,
        // collapse §3.1 — `Choice` is a player-elected position that the
        // supporting step's executor must resolve to a concrete Top/Bottom via
        // a binary pick BEFORE any placement. Reaching here means a step that
        // doesn't support `position: choice` was given it — a card-authoring
        // error, surfaced loudly rather than silently approximated.
        CompiledStackPosition::Choice => {
            panic!("position: choice reached map_stack_position — only place_remainder_on_deck and the place-on-security verb support it; the step must intercept Choice before placing")
        }
    }
}

/// Resolve a `CompiledPlayerRef` to the concrete `PlayerId`. `Any` resolves
/// to `ctx.player` — callers that want to fan out to every player should
/// enumerate `ctx.game.players.len()` directly.
pub fn resolve_player(ctx: &EffectContext<'_>, r: CompiledPlayerRef) -> PlayerId {
    match r {
        CompiledPlayerRef::You => ctx.player,
        CompiledPlayerRef::Opponent => ctx.opponent_id(),
        CompiledPlayerRef::Active => ctx.game.turn_player(),
        CompiledPlayerRef::Any => ctx.player,
    }
}

/// Whether a step ran synchronously to completion or installed a parked
/// selection. Phase 2d Task 7 propagates this outward across nested
/// `run_steps` re-entries so a parked selection inside an `If` /
/// `ForEach` body suspends the outer slice instead of letting subsequent
/// outer steps race ahead of the resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    Synchronous,
    Parked,
}

#[derive(Clone, Debug)]
pub struct StepRuntime {
    raw: Arc<EngineRawRustRegistry>,
    dna_origin: Option<bool>,
    /// The clause's once-per-turn counter key (`Effect::shared_opt_group`),
    /// captured statically by the lowering so the `refund_opt` step can
    /// un-record the activation — DCGO `RemoveUse` (G-OPT-REFUND-ON-DECLINE).
    /// Cloned into parked tails, so it survives mid-process selections.
    opt_key: Option<u8>,
    /// The running clause is inherited/linked-scope: its OPT key is never
    /// moved onto a `<Succession>` adopted-copy counter.
    opt_key_inherited: bool,
    /// The effect category (§15-2-1) of the context this clause started
    /// under, captured by the lowering from the live `EffectContext` and
    /// cloned into parked tails: a tail rebuilt after a selection
    /// (`drain_or_rewrap_pending_tail`) resolves as the same category, even
    /// when its source card has left every zone (a deleted token, §4-21-5)
    /// and can no longer be looked up. `None` = infer from the zones.
    /// G-ENGINE-DEPARTED-TOKEN-CONTEXT-FALLS-BACK-TO-RULE.
    source_kind: Option<crate::enums::EffectSourceKind>,
    source_identity: Option<Option<(PlayerId, u64)>>,
    source_requires_membership: Option<bool>,
}

impl Default for StepRuntime {
    fn default() -> Self {
        Self::new(Arc::new(EngineRawRustRegistry::new()))
    }
}

impl StepRuntime {
    pub fn new(raw: Arc<EngineRawRustRegistry>) -> Self {
        Self {
            raw,
            dna_origin: None,
            opt_key: None,
            opt_key_inherited: false,
            source_kind: None,
            source_identity: None,
            source_requires_membership: None,
        }
    }

    /// Record the effect category the clause runs under (see the field).
    pub fn with_source_kind(mut self, source_kind: crate::enums::EffectSourceKind) -> Self {
        self.source_kind = Some(source_kind);
        self
    }

    /// Pin the carrier to a permanent's stable battle identity: every run
    /// rebinds `ctx.source_permanent` to wherever that permanent is now (or
    /// `None` once it has left). Engine-scheduled pending processing that
    /// targets a specific permanent (the [Burst Digivolve] turn-end trash,
    /// CR 8-3-2-1) uses this instead of a slot index.
    pub fn with_source_identity(mut self, identity: Option<(PlayerId, u64)>) -> Self {
        self.source_identity = Some(identity);
        self
    }

    /// Whether the rebound carrier must still physically hold the source
    /// card. `false` for processing aimed at the permanent itself rather
    /// than at its source card's effect (CR 8-3-2-1 trashes "the top card of
    /// the digivolved Digimon's stack", whatever that card now is).
    pub fn with_source_requires_membership(mut self, required: bool) -> Self {
        self.source_requires_membership = Some(required);
        self
    }

    /// The effect category the clause started under, if captured.
    pub fn source_identity(&self) -> Option<(PlayerId, u64)> {
        self.source_identity.flatten()
    }

    pub fn source_kind(&self) -> Option<crate::enums::EffectSourceKind> {
        self.source_kind
    }

    pub fn raw(&self) -> &EngineRawRustRegistry {
        &self.raw
    }

    pub fn with_dna_origin(mut self, dna_origin: Option<bool>) -> Self {
        self.dna_origin = dna_origin;
        self
    }

    pub fn with_opt_key(mut self, opt_key: Option<u8>) -> Self {
        self.opt_key = opt_key;
        self
    }

    pub fn opt_key(&self) -> Option<u8> {
        self.opt_key
    }

    pub fn with_opt_key_inherited(mut self, inherited: bool) -> Self {
        self.opt_key_inherited = inherited;
        self
    }
}

/// Park the outer-slice tail (steps that follow the just-parked control-
/// flow / iteration step) onto `Game::dsl_outer_tail` so the eventual
/// selection-callback can resume it via `drain_dsl_outer_tail`.
///
/// Empty tails are dropped — there's nothing to resume. The
/// `debug_assert!` enforces the single-outstanding invariant documented
/// on the slot.
fn park_outer_tail(
    ctx: &mut EffectContext<'_>,
    bindings: &Bindings,
    steps: &[CompiledStep],
    i: usize,
    runtime: &StepRuntime,
) {
    let outer_tail = steps[i + 1..].to_vec();
    if outer_tail.is_empty() {
        return;
    }
    // A typed selection already owns its inner continuation. Append the
    // enclosing control-flow tail after it rather than placing it in the
    // legacy ambient slot, which inner RunTail drains before outer_conts.
    // A plain RunTail with no already-composed outer tail can safely drain
    // the legacy slot after its own inner steps. Preserve that established
    // representation (including recorded pending-state digests). Frames with
    // existing composed work, and nested controls with an occupied legacy
    // slot, need the typed sequence to retain inner-before-outer ordering.
    // A simultaneous subject scope restores its enclosing group before this
    // tail is parked. The ambient slot has no context field, so draining it
    // inside the selected member's RunTail would use the wrong subject.
    // Keep that scope boundary explicit in a typed OuterContinuation.
    let plain_tail = !matches!(steps.get(i), Some(CompiledStep::WithSimultaneousPlaySubject { .. })) && matches!(
        ctx.game.pending_selection_resume.as_ref().and_then(|s| s.frames.last()),
        Some(crate::resume::ResumeFrame::RunTail { outer_conts, decline, .. })
            if outer_conts.is_empty()
                && !(ctx.game.pending_selection.as_ref().is_some_and(|p| p.is_optional)
                    && matches!(decline, crate::resume::ResumeDecline::None))
    ) && ctx.game.dsl_outer_tail.is_none();
    if ctx.game.pending_selection.is_some()
        && ctx.game.pending_selection_resume.is_some()
        && !plain_tail
    {
        let trigger_context = ctx.game.current_trigger_context.clone();
        wrap_pending_selection_with_tail(
            ctx.game, ctx.source_card, ctx.source_permanent, ctx.player,
            outer_tail, bindings.clone(), runtime.clone(), trigger_context,
        );
        return;
    }
    if ctx.game.dsl_outer_tail.is_some() {
        // Always-fire (not gated on debug_assertions): silently
        // overwriting a parked outer continuation corrupts game state
        // by dropping the original tail. Better to fail loudly so the
        // crash recorder captures the offending game; the wrapper
        // converts the panic to a terminal step so training continues.
        // Best-effort identity for the card whose effect is currently
        // resolving. Falls back to the raw handle if the lookup misses
        // (token rebases, mid-deletion handles, etc.).
        let source_card_id = ctx
            .game
            .card_data_for_handle(ctx.source_card)
            .map(|cd| cd.card_id.clone())
            .unwrap_or_else(|| format!("handle:{}", ctx.source_card.0));
        let parking_step = CompiledStepDiscriminant::from(&steps[i]);
        let (parked_first, parked_len) = ctx
            .game
            .dsl_outer_tail
            .as_ref()
            .map(|(t, _, _)| (t.first().map(CompiledStepDiscriminant::from), t.len()))
            .unwrap_or((None, 0));
        panic!(
            "dsl_outer_tail overwrite: card={} player={:?} parking_step={:?} \
             outer_tail_len={} previously_parked_first_step={:?} \
             previously_parked_len={} — likely a nested-park bug",
            source_card_id,
            ctx.player,
            parking_step,
            outer_tail.len(),
            parked_first,
            parked_len,
        );
    }
    ctx.game.dsl_outer_tail = Some((outer_tail, bindings.clone(), runtime.clone()));
}

pub(crate) fn drain_or_rewrap_pending_tail(
    game: &mut Game,
    source_card: crate::card_source::CardHandle,
    source_permanent: Option<PermanentHandle>,
    player: PlayerId,
    outer_tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
    tail_trigger_context: Option<crate::trigger_context::TriggerContext>,
) {
    let _ = drain_or_rewrap_pending_tail_with_bindings(
        game, source_card, source_permanent, player, outer_tail, bindings,
        runtime, tail_trigger_context,
    );
}

/// Resolve a lexical tail and return its current scope. This keeps synchronous
/// receipt clears local while allowing enclosing typed continuations to see them.
#[allow(clippy::too_many_arguments)]
pub(crate) fn drain_or_rewrap_pending_tail_with_bindings(
    game: &mut Game,
    source_card: crate::card_source::CardHandle,
    source_permanent: Option<PermanentHandle>,
    player: PlayerId,
    outer_tail: Vec<CompiledStep>,
    mut bindings: Bindings,
    runtime: StepRuntime,
    tail_trigger_context: Option<crate::trigger_context::TriggerContext>,
) -> Option<Bindings> {
    crate::determinize::context_guard::check_world_continuation(game, "drain_or_rewrap_pending_tail_with_bindings");
    crate::determinize::context_guard::check_continuation_context(game, tail_trigger_context.as_ref(), "drain_or_rewrap_pending_tail_with_bindings");
    if game.pending_selection.is_some() {
        wrap_pending_selection_with_tail(
            game,
            source_card,
            source_permanent,
            player,
            outer_tail,
            bindings,
            runtime,
            tail_trigger_context,
        );
        return None;
    }

    if outer_tail.is_empty() {
        return Some(bindings);
    }

    // Re-assert the trigger context the tail was AUTHORED under (captured at
    // wrap/park time). A synchronous mid-tail step can fire an interrupt that
    // replaces `current_trigger_context` before this deferred tail finally
    // runs — e.g. an [On Deletion] tail's free play raising a BeforePayCost
    // cost-reduction dialog (Yuu Amano BT10-093 over Damemon EX10-044's
    // "Then, <Save>") — and event bindings (`event_card`, the deleted-object
    // snapshot) would silently fail to resolve.
    // G-TRIGGER-CONTEXT-CLOBBERED-BY-COST-REDUCTION-INTERRUPT.
    let previous = game.current_trigger_context.clone();
    game.current_trigger_context = tail_trigger_context;
    // Deferred processing retains the original effect controller. Resolve
    // its physical carrier again so compaction cannot attribute a new slot.
    let previous_source = (game.effect_source_player, game.effect_source_card, game.effect_source_permanent);
    let link_key=crate::dsl_cards::binding_ref::link_source_carrier_pin_key(source_card);
    let carrier_key=if bindings.selected_identity_pin(&link_key).is_some() { link_key }
        else { crate::dsl_cards::binding_ref::source_carrier_pin_key(source_card) };
    let live_source = if bindings.selected_identity_pin(&carrier_key).is_some() {
        bindings.resolve_selected_identity(game, &carrier_key)
    } else { source_permanent.and_then(|_| match game.resolve_provenance_token(crate::trigger_context::ProvenanceToken::from(source_card)) {
        Some(crate::trigger_context::EventSubject::Permanent(handle)) => Some(handle),
        _ => None,
    }) };
    game.effect_source_player = Some(player);
    game.effect_source_card = Some(source_card);
    game.effect_source_permanent = live_source;
    // The rebuilt context keeps the category the clause started under
    // (§15-2-1-1): a zone lookup would miss a source that has left play (a
    // deleted token is removed from the game, §4-21-5) and fall back to a rule
    // effect. G-ENGINE-DEPARTED-TOKEN-CONTEXT-FALLS-BACK-TO-RULE.
    crate::replacement::with_effect_body(game, |game| {
        let mut ctx = match runtime.source_kind() {
            Some(kind) => EffectContext::new_with_source_kind(game, source_card, live_source, kind, player),
            None => EffectContext::new(game, source_card, live_source, player),
        };
        run_steps_with_runtime(&outer_tail, &mut ctx, &mut bindings, &runtime);
    });
    (game.effect_source_player, game.effect_source_card, game.effect_source_permanent) = previous_source;
    game.current_trigger_context = previous;
    Some(bindings)
}

#[allow(clippy::too_many_arguments)]
fn wrap_pending_selection_with_tail(
    game: &mut Game,
    source_card: crate::card_source::CardHandle,
    source_permanent: Option<PermanentHandle>,
    player: PlayerId,
    outer_tail: Vec<CompiledStep>,
    bindings: Bindings,
    runtime: StepRuntime,
    tail_trigger_context: Option<crate::trigger_context::TriggerContext>,
) {
    let Some(mut pending) = game.pending_selection.take() else {
        return;
    };

    // A native callback-only replacement body has no VM stack to wrap. Its
    // enclosing DSL continuation belongs to the event, not the body callback:
    // run it only after the body and all remaining immediate effects finish.
    if game.pending_selection_resume.is_none() {
        if let Some(parked) = game.parked_replacement.iter_mut().rev().find(|p| {
            p.window
                .as_ref()
                .is_some_and(|w| w.owns_outer_tail(source_card, player))
        }) {
            parked.outer_conts.push(crate::resume::OuterContinuation {
                tail: std::sync::Arc::new(outer_tail),
                bindings,
                runtime,
                trigger_context: tail_trigger_context,
                source_card,
                source_permanent,
                player,
            });
            game.pending_selection = Some(pending);
            return;
        }
    }

    // make-engine-cloneable coexistence (Batch 1). This helper composes an outer
    // tail onto the selection's CLOSURE callback/on_decline. A selection ported to
    // the resumable VM is driven by `run_resume` (the closure is bypassed), so
    // wrapping the closure would silently DROP the outer tail. Instead, compose
    // the tail as DATA onto the resume frame: `run_resume` runs it after the
    // inner/decline tail via the same `drain_or_rewrap_pending_tail` path, so a
    // further nested select re-composes here recursively (deep chains thread).
    if game.pending_selection_resume.is_some() {
        use crate::resume::ResumeFrame;
        let cont = crate::resume::OuterContinuation {
            tail: std::sync::Arc::new(outer_tail),
            bindings,
            runtime,
            trigger_context: tail_trigger_context,
            source_card,
            source_permanent,
            player,
        };
        // An effect evolution can be parked in the reducer chain, including
        // behind a field payment's own RunTail. Only its initiating clause's
        // continuation belongs to that chain; do not capture the payment tail.
        if let Some(effect) = game.effect_digivolve_declaration_for_clause_mut(source_card, player) {
            if effect.result_clause == Some((source_card, player)) {
                effect.outer_conts.push(cont);
                game.pending_selection = Some(pending);
                return;
            }
        }
        if let Some(dna) = game.effect_dna_declaration_for_clause_mut(source_card, player) {
            dna.outer_conts.push(cont);
            game.pending_selection = Some(pending);
            return;
        }
        // Compose onto whatever frame is active. RunTail runs its conts after the
        // inner/decline tail; multi-pick frames run theirs at the TERMINAL (after
        // the final pick), so a wrap mid-accumulation still fires exactly once
        // when the whole multi-pick completes.
        match game
            .pending_selection_resume
            .as_mut()
            .and_then(|s| s.frames.last_mut())
        {
            Some(ResumeFrame::RunTail { outer_conts, .. }) => outer_conts.push(cont),
            Some(ResumeFrame::MultiPickStep(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::PermutationStep(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::BudgetStep(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::SourceMultiStep(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::CountCappedPermanentsStep(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::NonDslCountCappedStep(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::RevealBucketStep(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::UseOptionFromHandStep(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::UseOptionFromTrashStep(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::LinkPickStep(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::ZoneCardPickStep(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::EffectDigivolveCostChoice(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::EffectDnaHandRoute(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::DigivolveReducerPrompt(s))
            | Some(ResumeFrame::DigivolveReducerSuspend(s)) => {
                if let Some(dna) = s.dna_effect.as_mut() { dna.outer_conts.push(cont); }
                else { s.effect.as_mut().expect("only effect declarations can carry DSL tails").outer_conts.push(cont); }
            }
            Some(ResumeFrame::DigivolveCostChoice(_))
            | Some(ResumeFrame::DnaDigivolveFirstMaterial(_))
            | Some(ResumeFrame::DnaDigivolveSecondMaterial(_)) => unreachable!(
                "digivolve prompts are a top-level player action, never nested in a DSL clause"
            ),
            Some(ResumeFrame::RefireEffectChoice(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::OptionModeSelect(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::DigiXrosMaterialSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::OuterOptionalTrigger(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::TriggerOrderSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::OptionalReplacement(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::ReplacementBody {outer_conts,..}) => outer_conts.push(cont),
            Some(ResumeFrame::FieldTopSourceBatch { outer_conts, .. }) => outer_conts.push(cont),
            Some(ResumeFrame::DelayCancelAfterSelection { outer_conts, .. }) => {
                outer_conts.push(cont)
            }
            Some(ResumeFrame::DelayHandDigivolveAfterSelection { outer_conts, .. }) => {
                outer_conts.push(cont)
            }
            Some(ResumeFrame::DelayDnaAfterSelection { outer_conts, .. }) => outer_conts.push(cont),
            Some(ResumeFrame::DelayHandDigivolveSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::DelayDnaCardSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::DelayFieldDnaAfterPayment { outer_conts, .. }) => outer_conts.push(cont),
            Some(ResumeFrame::DelayFieldDnaSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::DelayPlayFromHandAfterSelection { outer_conts, .. }) => {
                outer_conts.push(cont)
            }
            Some(ResumeFrame::DelayPlayFromHandSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::DelayPlayFromUnionAfterSelection { outer_conts, .. }) => {
                outer_conts.push(cont)
            }
            Some(ResumeFrame::DelayBodyAfterCost { outer_conts, .. }) => outer_conts.push(cont),
            Some(ResumeFrame::AppFuseHostSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::AppFuseResultSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::ArtsDigivolveSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::LinkOptionHostSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::LinkCardTrashChoice(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::DigimonLinkHostSelection(_))
            | Some(ResumeFrame::OptionHandLinkHostSelection(_)) => unreachable!(
                "Link declaration prompts are top-level player actions, never nested in a DSL clause"
            ),
            Some(ResumeFrame::PlayFromHandCostReductionPrompt(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::InteractiveDigivolveCostReductionPrompt(s)) => {
                s.outer_conts.push(cont)
            }
            Some(ResumeFrame::InteractiveOptionUseCostReductionPrompt(s)) => {
                s.outer_conts.push(cont)
            }
            Some(ResumeFrame::AllianceSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::BlockSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::RaidSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::AttackDeclarationDecision(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::CounterSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::CounterBlastDnaFieldMaterial(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::CounterBlastDnaHandMaterial(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::OverclockSelection(_)) => unreachable!(
                "Overclock prompts are top-level end-of-turn actions, never nested in a DSL clause"
            ),
            Some(ResumeFrame::PlayOrderSelection) => unreachable!(
                "play-order prompts are an engine lifecycle action, never nested in a DSL clause"
            ),
            Some(ResumeFrame::KeywordSaveSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::KeywordMaterialSaveTamerSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::KeywordScapegoatSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::KeywordMindLinkSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::KeywordAscensionChoice(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::FamiliarTokenOnDeletionSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::LinkCardLeaveSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::TrashLinkCardOfDigimonSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::TrashOptionFromStackSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::PlayOrUseDualChoice(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::MayDnaPartnerSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::MayDnaResultSelection(s)) => s.outer_conts.push(cont),
            Some(ResumeFrame::PerColorDeleteStep(s)) => s.outer_conts.push(cont),
            None => unreachable!("pending_selection_resume set but frame stack empty"),
        }
        game.pending_selection = Some(pending);
        return;
    }

    let original_callback = pending.callback;
    let accept_tail = outer_tail.clone();
    let accept_bindings = bindings.clone();
    let accept_runtime = runtime.clone();
    let accept_trigger_context = tail_trigger_context.clone();
    pending.callback = Box::new(move |game: &mut Game, action_id: u16| {
        // Binding-freshness channel: clear before, take after — whatever the
        // inner resolution published reflects picks made AFTER our wrap-time
        // snapshot, and must be visible to binding-gated outer-tail steps
        // (G-OPT-REFUND-ON-DECLINE).
        game.dsl_resolved_tail_bindings = None;
        original_callback(game, action_id);
        let mut merged = accept_bindings;
        if let Some(fresh) = game.dsl_resolved_tail_bindings.take() {
            merged.merge_slots_from(&fresh);
        }
        drain_or_rewrap_pending_tail(
            game,
            source_card,
            source_permanent,
            player,
            accept_tail,
            merged,
            accept_runtime,
            accept_trigger_context,
        );
    });

    if let Some(original_decline) = pending.on_decline.take() {
        let decline_tail = outer_tail;
        let decline_bindings = bindings;
        let decline_runtime = runtime;
        let decline_trigger_context = tail_trigger_context;
        pending.on_decline = Some(Box::new(move |game: &mut Game| {
            game.dsl_resolved_tail_bindings = None;
            original_decline(game);
            let mut merged = decline_bindings;
            if let Some(fresh) = game.dsl_resolved_tail_bindings.take() {
                merged.merge_slots_from(&fresh);
            }
            drain_or_rewrap_pending_tail(
                game,
                source_card,
                source_permanent,
                player,
                decline_tail,
                merged,
                decline_runtime,
                decline_trigger_context,
            );
        }));
    }

    game.pending_selection = Some(pending);
}

fn park_pending_selection_tail(
    ctx: &mut EffectContext<'_>,
    bindings: &Bindings,
    steps: &[CompiledStep],
    i: usize,
    runtime: &StepRuntime,
) {
    let outer_tail = steps[i + 1..].to_vec();
    // Capture the LIVE trigger context: the wrapped tail must run under the
    // context its clause was authored against, even if the interloping
    // selection's resolution replaces it (G-TRIGGER-CONTEXT-CLOBBERED-BY-
    // COST-REDUCTION-INTERRUPT).
    let tail_trigger_context = ctx.game.current_trigger_context.clone();
    wrap_pending_selection_with_tail(
        ctx.game,
        ctx.source_card,
        ctx.source_permanent,
        ctx.player,
        outer_tail,
        bindings.clone(),
        runtime.clone(),
        tail_trigger_context,
    );
}

/// Drain `Game::dsl_outer_tail` if a parked outer continuation is
/// pending. Selection-install callbacks call this after their own inner
/// tail completes so the steps that followed an outer control-flow /
/// iteration step (parked by `park_outer_tail`) actually run.
///
/// Public to the selections sub-module so new selection kinds added in
/// future phases (`SelectReveal`, `SelectMaterial`, …) pick this up by
/// calling one helper instead of duplicating the take + run_steps
/// boilerplate per callback.
///
/// Phase 2f3: `cb_ctx` arrives with `override_selecting_player` carrying
/// the override that was active at the parking select's install time.
/// Outer-tail steps live OUTSIDE the `AsSelectingPlayer` body whose select
/// parked, so they must not inherit the override. Clear it here before
/// running the outer tail; the inner body's chained selects already saw
/// the override via the parked-callback's reconstructed ctx (Task 1).
pub(crate) fn drain_dsl_outer_tail(cb_ctx: &mut EffectContext<'_>) {
    drain_dsl_outer_tail_with_bindings(cb_ctx, None)
}

/// Variant of [`drain_dsl_outer_tail`] that overlays the inner resolution's
/// bindings onto the park-time snapshot before the outer tail runs, so
/// binding-gated sibling steps (`binding_exists` / `binding_absent`) see the
/// picks a nested selection made after the park. G-OPT-REFUND-ON-DECLINE.
pub(crate) fn drain_dsl_outer_tail_with_bindings(
    cb_ctx: &mut EffectContext<'_>,
    inner_bindings: Option<&Bindings>,
) {
    crate::determinize::context_guard::check_world_continuation(cb_ctx.game, "drain_dsl_outer_tail_with_bindings");
    crate::determinize::context_guard::check_continuation_context(cb_ctx.game, None, "drain_dsl_outer_tail_with_bindings");
    if let Some((outer_tail, mut outer_b, runtime)) = cb_ctx.game.dsl_outer_tail.take() {
        if let Some(inner) = inner_bindings {
            outer_b.merge_slots_from(inner);
        }
        cb_ctx.set_override_selecting_player(None);
        if cb_ctx.game.pending_selection.is_some() {
            let tail_trigger_context = cb_ctx.game.current_trigger_context.clone();
            wrap_pending_selection_with_tail(
                cb_ctx.game,
                cb_ctx.source_card,
                cb_ctx.source_permanent,
                cb_ctx.player,
                outer_tail,
                outer_b,
                runtime,
                tail_trigger_context,
            );
        } else {
            // Wrap the outer-tail run in a deferred-drain scope so any
            // `fire_on_*` observer triggered by an outer-tail step routes
            // through `maybe_drain_effect_queue` and only enqueues — the
            // exit below flushes them at a safe checkpoint with
            // `dsl_outer_tail = None`. Without this, a step like
            // `trash_top_security` could fire `OnLoseSecurity` observers
            // whose inline drain would process a second triggered effect
            // and collide on the next park. Post-2026-05-23 G-DSL-OUTER-
            // TAIL-NESTED-PARK fix.
            cb_ctx.game.enter_deferred_drain();
            run_steps_with_runtime(&outer_tail, cb_ctx, &mut outer_b, &runtime);
            cb_ctx.game.exit_deferred_drain_and_flush();
        }
    }
}

/// Release only receipts already armed for abandoned continuation finalizers.
pub(crate) fn cleanup_aborted_steps(game: &mut crate::game::Game, steps: &[CompiledStep]) {
    crate::determinize::context_guard::check_world_continuation(game, "cleanup_aborted_steps");
    for step in steps {
        match step {
            CompiledStep::SecurityTrashFinalize { card, .. } => {
                if let Some(index) = game.security_trash_receipts.iter().rposition(|(id,_)| id == card) {
                    game.security_trash_receipts.remove(index);
                }
            }
            CompiledStep::ReturnReceiptFinalize { receipt } => game.return_receipts.retain(|(id, _)| id != receipt),
            CompiledStep::SecurityPermanentPlacementFinalize { receipt, .. } => {
                game.permanent_security_placement_receipts.retain(|(id,_)|id != receipt);
                game.pending_security_moves.retain(|s|s.result_receipt != Some(*receipt));
            }
            CompiledStep::SecurityPlacementCancelFinalize { card }
            | CompiledStep::SecurityPlacementSuccessFinalize { card, .. } => {
                if let Some(index) = game.security_placement_receipts.iter().rposition(|(id, _)| id == card) {
                    game.security_placement_receipts.remove(index);
                }
            }
            CompiledStep::FieldSourceFinalize { receipt, .. } => game.field_source_receipts.retain(|(id, _)| id != receipt),
            CompiledStep::DeleteReceiptFinalize { receipt, .. }
            | CompiledStep::PaidDeletionPreventionFinalize { receipt, .. }
            | CompiledStep::PaidDeletionBatchPreventionFinalize { receipt, .. } => game.deletion_receipts.retain(|(id, _)| id != receipt),
            CompiledStep::SecurityPlayFinalize { receipt, player, card, .. } => {
                game.security_play_receipts.retain(|r| !(r.id == *receipt && r.player == *player && r.card.0 == *card));
            }
            CompiledStep::SourcePlayFinalize { receipt, .. } => {
                game.cancel_prepared_source_play(*receipt);
                game.source_play_receipts.retain(|(id, _, _)| id != receipt);
            }
            _ => {},
        }
    }
}

/// Drive the full step slice to completion. When a selection step is
/// encountered, `selections::try_install` captures the tail as a
/// heap-allocated callback and returns `Parked`; the rest of the slice
/// will execute once the player resolves the selection.
///
/// Phase 2d: the dispatcher fans out to control-flow / iteration handlers
/// that may themselves park. A `Parked` from any of them propagates up.
/// Task 7 wires outer-tail capture so steps after a parked control-flow
/// step are deferred until the inner callback resolves.
pub fn run_steps(
    steps: &[CompiledStep],
    ctx: &mut EffectContext<'_>,
    bindings: &mut Bindings,
) -> RunOutcome {
    run_steps_with_runtime(steps, ctx, bindings, &StepRuntime::default())
}

pub fn run_steps_with_runtime(
    steps: &[CompiledStep],
    ctx: &mut EffectContext<'_>,
    bindings: &mut Bindings,
    runtime: &StepRuntime,
) -> RunOutcome {
    crate::determinize::context_guard::check_world_continuation(ctx.game, "run_steps_with_runtime");
    crate::determinize::context_guard::check_continuation_context(ctx.game, None, "run_steps_with_runtime");
    let mut captured_runtime = runtime.clone();
    if captured_runtime.source_identity.is_none() {
        captured_runtime.source_identity = Some(ctx.source_identity);
    }
    if captured_runtime.source_requires_membership.is_none() {
        captured_runtime.source_requires_membership = Some(
            ctx.source_permanent.is_some_and(|handle| carrier_contains_source(ctx, handle)),
        );
    }
    ctx.source_identity = captured_runtime.source_identity.flatten();
    let runtime = &captured_runtime;
    rebind_activation_carrier(ctx, bindings, runtime);
    if let Some(dna_origin) = runtime.dna_origin {
        let prev = ctx.game.current_dna_origin;
        ctx.game.current_dna_origin = Some(dna_origin);
        let outcome = run_steps_with_runtime_inner(steps, ctx, bindings, runtime);
        ctx.game.current_dna_origin = prev;
        return outcome;
    }
    run_steps_with_runtime_inner(steps, ctx, bindings, runtime)
}

fn rebind_activation_carrier(ctx: &mut EffectContext<'_>, bindings: &Bindings, runtime: &StepRuntime) {
    if let Some(identity) = runtime.source_identity {
        let link_key = crate::dsl_cards::binding_ref::link_source_carrier_pin_key(ctx.source_card);
        let key = if bindings.selected_identity_pin(&link_key).is_some() { link_key }
            else { crate::dsl_cards::binding_ref::source_carrier_pin_key(ctx.source_card) };
        ctx.source_permanent = if bindings.selected_identity_pin(&key).is_some() {
            bindings.resolve_selected_identity(ctx.game, &key)
        } else {
            identity.and_then(|identity|
                ctx.game.resolve_source_move_anchor(identity, false)
                    .or_else(|| ctx.game.resolve_source_move_anchor(identity, true)))
        }
            .filter(|handle| {
                // Attribution survives departure, but a live `source` binding
                // for an attached card still requires physical membership.
                // Granted bodies can originate from an external grantor.
                runtime.source_requires_membership != Some(true)
                    || carrier_contains_source(ctx, *handle)
            });
    }
}

pub(super) fn pin_evolved_source_carrier(
    game: &mut Game, source_card: crate::card_source::CardHandle,
    result: PermanentHandle, bindings: &mut Bindings,
) {
    let Some(permanent) = game.players[result.player as usize].battle_area.get(result.index as usize) else { return; };
    if permanent.card_sources.iter().any(|card| card.handle() == source_card) {
        if let Some(identity) = game.capture_source_play_host_identity(result) {
            let link_key = crate::dsl_cards::binding_ref::link_source_carrier_pin_key(source_card);
            if bindings.selected_identity_pin(&link_key).is_some() {
                bindings.pin_private_link_identity(&link_key, result.player, identity);
            }
            bindings.insert_selected_permanent_with_identity(
                &crate::dsl_cards::binding_ref::source_carrier_pin_key(source_card), result, identity,
            );
        }
    }
}

fn carrier_contains_source(ctx: &EffectContext<'_>, handle: PermanentHandle) -> bool {
    let player = &ctx.game.players[handle.player as usize];
    let carrier = if handle.index == crate::action::space::BREEDING_TARGET as u8 {
        player.breeding_area.as_ref()
    } else {
        player.battle_area.get(handle.index as usize)
    };
    carrier.is_some_and(|permanent| {
        permanent.card_sources.iter().any(|card| card.handle() == ctx.source_card)
            || permanent.linked_cards.iter().any(|card| card.handle() == ctx.source_card)
    })
}

fn run_steps_with_runtime_inner(
    steps: &[CompiledStep],
    ctx: &mut EffectContext<'_>,
    bindings: &mut Bindings,
    runtime: &StepRuntime,
) -> RunOutcome {
    // A selection is ALREADY pending before the first step runs: park the
    // whole slice behind it, exactly as the post-step check below does after
    // a synchronous step, so installing this slice's next selection cannot
    // overwrite (silently drop) it. Source-trash observers no longer drain
    // inline (§15-8-3-2), so they are not a cause any more
    // (G-DSL-TAIL-CLOBBERS-INLINE-OBSERVER-SELECTION's origin,
    // G-ENGINE-INLINE-DRAIN-SIBLING-TRIGGERS), but the park stays
    // load-bearing: `DeleteReceiptFinalize` re-enters this function with
    // `steps[i..]` after a deletion-batch member parks, and without the park
    // that re-entry recurses on the same slice forever (EX13-065
    // <Guard> + nested <Decode>).
    if !steps.is_empty() && ctx.game.pending_selection.is_some() {
        let tail_trigger_context = ctx.game.current_trigger_context.clone();
        wrap_pending_selection_with_tail(
            ctx.game,
            ctx.source_card,
            ctx.source_permanent,
            ctx.player,
            steps.to_vec(),
            bindings.clone(),
            runtime.clone(),
            tail_trigger_context,
        );
        return RunOutcome::Parked;
    }
    if let Some(expanded) = simultaneous_play::expand_body(steps, ctx, bindings) {
        return run_steps_with_runtime(&expanded, ctx, bindings, runtime);
    }
    let mut i = 0;
    while i < steps.len() {
        rebind_activation_carrier(ctx, bindings, runtime);
        // Cost-pay abort short-circuit (G-OPTIONAL-COST-DECLINE-ABORTS-CLAUSE).
        // When the player PASSes on an optional cost-pay prompt
        // (`select_hand`/`select_trash`/`select_union_zone` with
        // `optional: true`), the install's `on_decline` sets
        // `dsl_clause_aborted = true`. Every subsequent step in this clause
        // body — and any outer-tail draining that comes after — must skip,
        // so a "By trashing X, Y" cost does not run Y when X was declined.
        // The flag is scoped to the `on_decline` invocation by
        // `effect_queue::resolve_generic_selection` (save+restore).
        if ctx.cost_unpayable || ctx.game.dsl_clause_aborted {
            cleanup_aborted_steps(ctx.game, &steps[i..]);
            return RunOutcome::Synchronous;
        }
        let step = &steps[i];
        if let Some(mut expanded) = security_trash_results::expand(step, ctx, bindings) {
            expanded.extend_from_slice(&steps[i+1..]);
            return run_steps_with_runtime(&expanded, ctx, bindings, runtime);
        }
        if let CompiledStep::DeleteReceiptFinalize { receipt, .. } | CompiledStep::PaidDeletionPreventionFinalize { receipt, .. } | CompiledStep::PaidDeletionBatchPreventionFinalize { receipt, .. } = step {
            ctx.game
                .resume_deletion_batch_rest_for_receipt(Some(*receipt));
            if ctx.game.pending_selection.is_some() {
                // Keep THIS finalizer behind the newly parked member as well.
                // Resuming only steps[i+1..] would lose its actual deletion log.
                return run_steps_with_runtime(&steps[i..], ctx, bindings, runtime);
            }
        }
        // Expand in the current lexical slice, so results and named bindings
        // from each resumed play reach the original outer tail unchanged.
        if let Some(mut expanded) = security_placement_results::expand(step, ctx, bindings) {
            expanded.extend_from_slice(&steps[i + 1..]);
            return run_steps_with_runtime(&expanded, ctx, bindings, runtime);
        }
        if let Some(mut expanded) = field_source_results::expand(step, ctx, bindings) {
            expanded.extend_from_slice(&steps[i + 1..]);
            return run_steps_with_runtime(&expanded, ctx, bindings, runtime);
        }
        if let Some(mut expanded) = return_results::expand(step, ctx, bindings) {
            expanded.extend_from_slice(&steps[i + 1..]);
            return run_steps_with_runtime(&expanded, ctx, bindings, runtime);
        }
        if let Some(expanded) = deletion_payment::expand(&steps[i..], ctx, bindings) {
            return run_steps_with_runtime(&expanded, ctx, bindings, runtime);
        }
        if let Some(mut expanded) = deletion_results::expand(step, ctx, bindings) {
            expanded.extend_from_slice(&steps[i + 1..]);
            return run_steps_with_runtime(&expanded, ctx, bindings, runtime);
        }
        if let Some(mut expanded) = security_play_results::expand(step, ctx, bindings) {
            expanded.extend_from_slice(&steps[i + 1..]);
            return run_steps_with_runtime(&expanded, ctx, bindings, runtime);
        }
        if let Some(mut expanded) = source_play_batch::expand(step, ctx, bindings) {
            expanded.extend_from_slice(&steps[i + 1..]);
            return run_steps_with_runtime(&expanded, ctx, bindings, runtime);
        }
        // "<De-Digivolve 1> for each ..." -> that many separate instances
        // (§16-12-7 / §16-12-8). G-DEDIGIVOLVE-NO-DECLARATION.
        if let Some(mut expanded) =
            permanent_mutations::expand_de_digivolve_instances(step, ctx, bindings)
        {
            expanded.extend_from_slice(&steps[i + 1..]);
            return run_steps_with_runtime(&expanded, ctx, bindings, runtime);
        }

        if let Some(outcome) = simultaneous_play::try_run(step, ctx, bindings, runtime) {
            if matches!(outcome, RunOutcome::Parked) { park_outer_tail(ctx, bindings, steps, i, runtime); return outcome; }
            i += 1;
            continue;
        }
        if let Some(outcome) = control_flow::try_run(step, ctx, bindings, runtime) {
            if matches!(outcome, RunOutcome::Parked) {
                park_outer_tail(ctx, bindings, steps, i, runtime);
                return RunOutcome::Parked;
            }
            i += 1;
            continue;
        }

        if let Some(outcome) = as_selecting_player::try_run(step, ctx, bindings, runtime) {
            if matches!(outcome, RunOutcome::Parked) {
                park_outer_tail(ctx, bindings, steps, i, runtime);
                return RunOutcome::Parked;
            }
            i += 1;
            continue;
        }

        if let Some(outcome) = iteration::try_run(step, ctx, bindings, runtime) {
            if matches!(outcome, RunOutcome::Parked) {
                park_outer_tail(ctx, bindings, steps, i, runtime);
                return RunOutcome::Parked;
            }
            i += 1;
            continue;
        }

        // A leaf step (not a control-flow container): the first one an
        // optional effect's body reaches is its first decision, whose prompt
        // (if it parks one itself) is the folded "you may"
        // (`game::optional_activation`).
        let first_decision = ctx.game.claim_first_decision();
        let leaf = run_leaf_step(steps, i, ctx, bindings, runtime);
        if first_decision {
            ctx.game.settle_first_decision();
        }
        match leaf {
            Some(outcome) => return outcome,
            None => i += 1,
        }
    }
    RunOutcome::Synchronous
}

/// Run the leaf step `steps[i]`: `Some(outcome)` stops the slice (parked, or
/// its tail already ran), `None` advances to the next step.
fn run_leaf_step(
    steps: &[CompiledStep],
    i: usize,
    ctx: &mut EffectContext<'_>,
    bindings: &mut Bindings,
    runtime: &StepRuntime,
) -> Option<RunOutcome> {
    let step = &steps[i];
    // A pick whose filter reads play legality sees the continuous state of NOW, not of the last tick.
    selections::settle_continuous_state_for_play_pick(step, ctx);
    // `link_cards` (Gap 2) captures the remaining slice itself and drives a
    // pick loop of chained selections. It always either parks on a pending
    // selection or runs the captured tail synchronously — in both cases the
    // outer loop must stop (the tail was consumed inside the step).
    // `select_zone_cards` / `return_top_stacked_to_deck` capture the tail
    // like `link_cards` (parked selection or tail already run).
    if zone_cards::try_install(step, &steps[i + 1..], ctx, bindings.clone(), runtime) {
        return Some(if ctx.game.pending_selection.is_some() {
            RunOutcome::Parked
        } else {
            RunOutcome::Synchronous
        });
    }

    if link_cards::try_install(step, &steps[i + 1..], ctx, bindings.clone(), runtime) {
        return Some(if ctx.game.pending_selection.is_some() {
            RunOutcome::Parked
        } else {
            RunOutcome::Synchronous
        });
    }

    // Selection steps either install the remainder as their callback, no-op
    // and continue, or complete their captured tail synchronously.
    match selections::try_install(step, &steps[i + 1..], ctx, bindings.clone(), runtime) {
        selections::InstallResult::NotSelection => {}
        selections::InstallResult::Continue => return None,
        selections::InstallResult::TailAlreadyRan => return Some(RunOutcome::Synchronous),
        selections::InstallResult::Parked => {
            simultaneous_play::annotate_selection(step, ctx);
            return Some(RunOutcome::Parked);
        }
    }

    // Synchronous families — execute and advance.
    run_step_with_runtime(step, ctx, bindings, runtime);
    if ctx.cost_unpayable {
        return Some(RunOutcome::Synchronous);
    }
    if ctx.game.pending_selection.is_some() {
        park_pending_selection_tail(ctx, bindings, steps, i, runtime);
        return Some(RunOutcome::Parked);
    }
    None
}

/// Dispatch a compiled step to its family-specific handler. Unhandled
/// steps are silently skipped in Phase 2a; Phase 2b/c/d add more families.
pub fn run_step(step: &CompiledStep, ctx: &mut EffectContext<'_>, bindings: &mut Bindings) {
    run_step_with_runtime(step, ctx, bindings, &StepRuntime::default());
}

pub fn run_step_with_runtime(
    step: &CompiledStep,
    ctx: &mut EffectContext<'_>,
    bindings: &mut Bindings,
    runtime: &StepRuntime,
) {
    if let Some(expanded) = simultaneous_play::expand_body(std::slice::from_ref(step), ctx, bindings) {
        run_steps_with_runtime(&expanded, ctx, bindings, runtime);
        return;
    }
    if let CompiledStep::CompleteCostPayment { receipt } = step {
        if !ctx.cost_unpayable && !ctx.game.dsl_clause_aborted {
            if let Some(r) = ctx
                .game
                .cost_payment_receipts
                .iter_mut()
                .find(|r| r.id == *receipt)
            {
                r.completed = true;
            }
        }
        return;
    }
    if let Some(expanded) = security_trash_results::expand(step, ctx, bindings) {
        run_steps_with_runtime(&expanded, ctx, bindings, runtime);
        return;
    }
    if security_trash_results::try_run(step, ctx, bindings) { return; }
    if let Some(expanded) = security_placement_results::expand(step, ctx, bindings) {
        run_steps_with_runtime(&expanded, ctx, bindings, runtime);
        return;
    }
    if security_placement_results::try_run(step, ctx, bindings) { return; }
    if let Some(expanded) = field_source_results::expand(step, ctx, bindings) {
        run_steps_with_runtime(&expanded, ctx, bindings, runtime);
        return;
    }
    if field_source_results::try_run(step, ctx, bindings) {
        return;
    }
    if let Some(expanded) = return_results::expand(step, ctx, bindings) {
        run_steps_with_runtime(&expanded, ctx, bindings, runtime); return;
    }
    if return_results::try_run(step,ctx,bindings) { return; }
    if let Some(expanded) = deletion_results::expand(step, ctx, bindings) {
        run_steps_with_runtime(&expanded, ctx, bindings, runtime);
        return;
    }
    if deletion_results::try_run(step, ctx, bindings) {
        return;
    }
    if source_play_batch::try_run(step, ctx, bindings, runtime) {
        return;
    }
    if let Some(expanded) = permanent_mutations::expand_de_digivolve_instances(step, ctx, bindings) {
        run_steps_with_runtime(&expanded, ctx, bindings, runtime);
        return;
    }
    if let CompiledStep::RawRust { fn_name, .. } = step {
        if let Some(f) = runtime.raw().step_fn(fn_name) {
            f(ctx, bindings);
        }
        return;
    }
    if memory::try_run(step, ctx, bindings) {
        return;
    }
    if draw::try_run(step, ctx, bindings) {
        return;
    }
    match step {
        CompiledStep::PlayCardsFree { cards } => {
            if let Some(list) = resolve_card_list(cards, ctx, bindings) {
                zone_cards::play_cards_free(ctx, &list, bindings);
            }
            return;
        }
        CompiledStep::PlaceCardsAsTopSources {
            cards,
            target: target_ref,
        } => {
            let target =
                match crate::dsl_cards::binding_ref::resolve_binding_ref(target_ref, ctx, bindings)
                {
                    Some(crate::dsl_cards::binding_ref::ResolvedBinding::Permanent(h)) => Some(h),
                    _ => None,
                };
            if let (Some(list), Some(target_handle)) =
                (resolve_card_list(cards, ctx, bindings), target)
            {
                let name = match target_ref {
                    digimon_dsl::compiled::CompiledBindingRef::Named(name) => Some(name.clone()),
                    _ => None,
                };
                if let Some(host) =
                    zone_cards::place_cards_as_top_sources(ctx, &list, target_handle, name.clone())
                {
                    if let Some(name) = name {
                        bindings.insert_permanent(&name, host);
                    }
                }
            }
            return;
        }
        CompiledStep::PlaceCardsAsBottomSources {
            cards,
            target: target_ref,
        } => {
            let target =
                match crate::dsl_cards::binding_ref::resolve_binding_ref(target_ref, ctx, bindings)
                {
                    Some(crate::dsl_cards::binding_ref::ResolvedBinding::Permanent(h)) => Some(h),
                    _ => None,
                };
            if let (Some(list), Some(target_handle)) =
                (resolve_card_list(cards, ctx, bindings), target)
            {
                // Keep a named target binding pointing at the host after
                // indices shift (a moved battle-area Digimon leaves the field).
                if let Some(host) = zone_cards::place_cards_as_bottom_sources(
                    ctx,
                    &list,
                    target_handle,
                    match target_ref {
                        digimon_dsl::compiled::CompiledBindingRef::Named(name) => {
                            Some(name.clone())
                        }
                        _ => None,
                    },
                ) {
                    if let digimon_dsl::compiled::CompiledBindingRef::Named(name) = target_ref {
                        bindings.insert_permanent(name, host);
                    }
                }
            }
            return;
        }
        _ => {}
    }
    if zone_moves::try_run(step, ctx, bindings, runtime) {
        return;
    }
    if permanent_mutations::try_run(step, ctx, bindings) {
        return;
    }
    if modifiers::try_run(step, ctx, bindings, runtime) {
        return;
    }
    if digixros_transaction::try_run(step, ctx, bindings) {
        return;
    }
    if grant_triggered::try_run(step, ctx, bindings) {
        return;
    }
    if let Some(expanded) = security_play_results::expand(step, ctx, bindings) {
        run_steps_with_runtime(&expanded, ctx, bindings, runtime); return;
    }
    if security_play_results::try_run(step, ctx, bindings) { return; }
    if play_digivolve::try_run(step, ctx, bindings) {
        return;
    }
    if dna_digivolve::try_run(step, ctx, bindings) {
        return;
    }
    if schedule_delayed::try_run(step, ctx, bindings, runtime) {
        return;
    }
    if matches!(step, CompiledStep::PlaceSelfAsDelayOption) {
        ctx.place_self_as_delay_option_permanent();
        return;
    }
    // G-OPT-REFUND-ON-DECLINE — DCGO `ActivateClass.RemoveUse()`. Refund the
    // running clause's once-per-turn use; the key was captured statically by
    // the lowering into the StepRuntime (and survives parked tails).
    if matches!(step, CompiledStep::RefundOpt) {
        if let (Some(opt_key), Some(perm)) = (runtime.opt_key(), ctx.source_permanent) {
            let source_card = ctx.source_card;
            // A `<Succession>` copy refunds its OWN counter, not the source
            // card's (DCGO `PushUseTrackingRedirectTarget`).
            let opt_key = ctx.game.opt_key_for_source(
                perm,
                source_card,
                runtime.opt_key_inherited,
                false,
                opt_key,
            );
            ctx.game
                .unrecord_source_permanent_activation(perm, source_card, opt_key);
        } else if let (Some(opt_key), None) = (runtime.opt_key(), ctx.source_permanent) {
            // A {Security} effect counts its [X Per Turn] on its security card
            // (G-ENGINE-SECURITY-ZONE-OPT-UNTRACKED).
            let (player, card) = (ctx.player, ctx.source_card);
            ctx.game.unrecord_security_card_activation(player, card, opt_key);
        }
        return;
    }
    // Phase 2 Track B — `CompiledStep::ActivationCost` is normally lifted
    // out of the body by `lower_triggered::lower_with_raw...` and bound to
    // `Effect::activation_cost(...)`. The compile-side validator rejects
    // mid-body uses, so reaching this arm at runtime indicates a
    // lowering bug; no-op silently. This arm also satisfies the
    // dsl_eval_arm_coverage lint which scans for a textual reference to
    // every `CompiledStep` variant.
    if matches!(step, CompiledStep::ActivationCost { .. }) {
        return;
    }
    if try_run_link_step(step, ctx) {
        return;
    }
    if link_cards::try_run_relink(step, ctx, bindings) {
        return;
    }
    if combat::try_run(step, ctx, bindings) {
        return;
    }
    if effects::try_run(step, ctx, bindings) {
        return;
    }
    if replacement_outcome::try_run(step, ctx, bindings) {
        return;
    }
    // Phase 2d+: other families.
}

fn try_run_link_step(step: &CompiledStep, ctx: &mut EffectContext<'_>) -> bool {
    let CompiledStep::LinkToOwnDigimon {
        optional,
        free: _,
        filter,
    } = step
    else {
        return false;
    };

    let Some(pending_snapshot) = ctx.game.pending_option.as_ref().cloned() else {
        // No in-flight Option use. The one other place a Plug-In Option's
        // `[Main]` body runs is "[Security] Activate this card's [Main]
        // effects" — the card is then the one resolving from security
        // (`Game::pending_security`), not a `pending_option`. DCGO links it
        // straight out of the security stack (`Permanent.AddLinkCard` →
        // `RemoveFromAllArea`), and §13-1-8-4 trashes a checked security
        // card only "unless it belongs to an area", so the link is legal.
        // G-ENGINE-SECURITY-OPTION-LINK-TO-OWN-DIGIMON (BT25-100 / BT25-093).
        return try_run_link_step_from_security(ctx, *optional, filter);
    };
    let owner = pending_snapshot.owner;
    let source_card = pending_snapshot.card.handle();
    let read_ctx = EffectReadContext::new(ctx.game, source_card, None, owner);
    let candidates: Vec<PermanentHandle> = ctx
        .game
        .player(owner)
        .battle_area
        .iter()
        .enumerate()
        .filter_map(|(i, perm)| {
            if !perm.is_digimon(&ctx.game.card_data) {
                return None;
            }
            if !matches!(perm.option_state, crate::permanent::OptionState::Standard) {
                return None;
            }
            let handle = PermanentHandle {
                player: owner,
                index: i as u8,
            };
            // The card's own link requirement (Q4533; DCGO
            // `CanLinkToTargetPermanent`), as the rule check reads it.
            (eval_predicate(filter, &read_ctx, PredicateSubject::Permanent(handle))
                && ctx.game.link_card_qualifies_for(handle, source_card))
            .then_some(handle)
        })
        .collect();

    if candidates.is_empty() {
        return true;
    }

    ctx.game.pending_option = Some(PendingOption {
        owner,
        card: pending_snapshot.card,
        source_kind: pending_snapshot.source_kind,
        resolution_phase: OptionResolutionPhase::LinkSelectHost,
        subtype: pending_snapshot.subtype,
    });
    ctx.game
        .install_link_host_selection(owner, source_card, candidates, *optional);
    true
}

/// `link_to_own_digimon` reached from a security-flipped Option ("[Security]
/// Activate this card's [Main] effects"). The card lives in
/// `Game::pending_security`; a legal host pick lifts it out of the security
/// resolution (the `played` bit — the same "belongs to an area now" signal
/// `play_pending_security` raises, so `DisposeFinalize` does not trash it)
/// and hands it to the ordinary Link-Option attach path through a
/// `LinkSelectHost` `pending_option`. With no legal host the card stays in
/// the security resolution and is trashed at dispose, exactly as DCGO's
/// `HasMatchConditionPermanent` guard skips the prompt.
fn try_run_link_step_from_security(
    ctx: &mut EffectContext<'_>,
    optional: bool,
    filter: &digimon_dsl::compiled::CompiledPredicate,
) -> bool {
    use crate::selection::{OptionSubtype, OptionUseSource};

    let Some(pending_sec) = ctx.game.pending_security.as_ref() else {
        return true;
    };
    // Only the card resolving from security may plug itself in; a
    // `link_to_own_digimon` inside some OTHER security effect's body is not
    // this card's "link this card" clause.
    if pending_sec.played || pending_sec.card.handle() != ctx.source_card {
        return true;
    }
    let owner = pending_sec.card.owner;
    let card = pending_sec.card.clone();
    let source_card = card.handle();

    let read_ctx = EffectReadContext::new(ctx.game, source_card, None, owner);
    let candidates: Vec<PermanentHandle> = ctx
        .game
        .player(owner)
        .battle_area
        .iter()
        .enumerate()
        .filter_map(|(i, perm)| {
            if !perm.is_digimon(&ctx.game.card_data) {
                return None;
            }
            if !matches!(perm.option_state, crate::permanent::OptionState::Standard) {
                return None;
            }
            let handle = PermanentHandle {
                player: owner,
                index: i as u8,
            };
            // The card's own link requirement (Q4533; DCGO
            // `CanLinkToTargetPermanent`), as the rule check reads it.
            (eval_predicate(filter, &read_ctx, PredicateSubject::Permanent(handle))
                && ctx.game.link_card_qualifies_for(handle, source_card))
            .then_some(handle)
        })
        .collect();

    if candidates.is_empty() {
        return true;
    }

    // Claim the card: from here it belongs to the Option attach path
    // (attach on pick, trash on decline / vanished host), never to the
    // security dispose.
    if let Some(pending_sec) = ctx.game.pending_security.as_mut() {
        pending_sec.played = true;
    }
    ctx.game.pending_option = Some(PendingOption {
        owner,
        card,
        source_kind: OptionUseSource::Revealed,
        resolution_phase: OptionResolutionPhase::LinkSelectHost,
        subtype: OptionSubtype::Link,
    });
    ctx.game
        .install_link_host_selection(owner, source_card, candidates, optional);
    true
}

/// Resolve a binding to a list of card handles (a single card, or a card list).
fn resolve_card_list(
    r: &digimon_dsl::compiled::CompiledBindingRef,
    ctx: &EffectContext<'_>,
    bindings: &Bindings,
) -> Option<Vec<crate::card_source::CardHandle>> {
    use crate::dsl_cards::binding_ref::{resolve_binding_ref, ResolvedBinding};
    match resolve_binding_ref(r, ctx, bindings)? {
        ResolvedBinding::Card(h) => Some(vec![h]),
        ResolvedBinding::CardList(v) => Some(v),
        _ => None,
    }
}

#[cfg(test)]
mod typed_control_tail_orphan_tests {
 use super::*;
 use crate::debug_runner::{DebugRunner,make_test_card};
 #[test]
 fn resume_without_pending_selection_preserves_enclosing_tail() {
  let mut r=DebugRunner::builder().add_card(make_test_card("SRC","SRC")).add_card(make_test_card("TGT","TGT")).hand(0,&["SRC"]).start();r.place_on_field(1,"TGT",None);let c=r.game.players[0].hand[0].handle();
  let select=CompiledStep::SelectOpponentPermanent {then:vec![],filter:Default::default(),bind_as:Some("picked".into()),selector:None,prompt:"pick".into(),prompt_key:None,optional:false,continue_on_decline:false,offer_unpayable_deletion_payers:false};
  let mut ctx=EffectContext::new(&mut r.game,c,None,0);run_steps(&[select],&mut ctx,&mut Bindings::new());assert!(ctx.game.pending_selection_resume.is_some());ctx.game.pending_selection=None;
  park_outer_tail(&mut ctx,&Bindings::new(),&[CompiledStep::GainMemory(0),CompiledStep::GainMemory(2)],0,&StepRuntime::default());
  assert!(ctx.game.dsl_outer_tail.is_some(),"an orphan resume must not silently discard a continuation");
 }
}

#[cfg(test)]
mod review22_typed_binding_tests {
 use super::*;
 use crate::debug_runner::{DebugRunner,make_test_card};
 use crate::action::{build_action_mask,space::PASS};
 fn setup()->DebugRunner {DebugRunner::builder().add_card(make_test_card("SRC","SRC")).add_card(make_test_card("TGT","TGT")).hand(0,&["SRC"]).security(0,&["TGT"]).deck(0,&["SRC";20]).deck(1,&["SRC";10]).memory(5).start()}
 fn gated(n:u8)->CompiledStep {CompiledStep::If{condition:digimon_dsl::compiled::CompiledPredicate{binding_exists:Some("picked".into()),..Default::default()},then:vec![CompiledStep::Draw{of:digimon_dsl::compiled::CompiledPlayerRef::You,count:n}],else_branch:vec![]}}
 #[test]
 fn two_typed_outer_continuations_both_receive_inner_binding_and_clone() {
  let mut r=setup();r.place_on_field(1,"TGT",None);let c=r.game.players[0].hand[0].handle();let initial=r.game.players[0].hand.len();
  let pick=CompiledStep::SelectOpponentPermanent{then:vec![],filter:Default::default(),bind_as:Some("picked".into()),selector:None,prompt:"pick".into(),prompt_key:None,optional:false,continue_on_decline:false,offer_unpayable_deletion_payers:false};
  {let mut ctx=EffectContext::new(&mut r.game,c,None,0);run_steps(&[pick],&mut ctx,&mut Bindings::new());}
  for n in [1,2] {wrap_pending_selection_with_tail(&mut r.game,c,None,0,vec![gated(n)],Bindings::new(),StepRuntime::default(),None);}
  assert!(r.game.dsl_outer_tail.is_none());
  match r.game.pending_selection_resume.as_ref().unwrap().frames.last().unwrap(){crate::resume::ResumeFrame::RunTail{outer_conts,..}=>assert_eq!(outer_conts.len(),2),other=>panic!("unexpected frame {other:?}")}
  let parked=r.game.clone();for _ in 0..2 {r.game=parked.clone();let v=r.pending_selection_view().unwrap();let action=v.valid_action_ids.iter().copied().find(|a|*a!=PASS).unwrap();assert_eq!(build_action_mask(&r.game,v.selecting_player)[action as usize],1.0);r.execute_action(v.selecting_player,action).unwrap();assert_eq!(r.game.players[0].hand.len(),initial+3,"both enclosing typed tails must see the inner selected binding");assert!(r.game.pending_selection.is_none());}
 }
 #[test]
 fn optional_security_decline_does_not_leave_legacy_tail_for_unrelated_selection() {
  let mut r=setup();let c=r.game.players[0].hand[0].handle();let initial=r.game.players[0].hand.len();
  let pick=CompiledStep::SelectSecurity{of:digimon_dsl::compiled::CompiledPlayerRef::You,filter:Default::default(),bind_as:Some("picked".into()),prompt:"optional security".into(),prompt_key:None,optional:true,continue_on_decline:false,then:vec![]};
  let steps=vec![CompiledStep::If{condition:Default::default(),then:vec![pick],else_branch:vec![]},CompiledStep::Draw{of:digimon_dsl::compiled::CompiledPlayerRef::You,count:3}];
  {let mut ctx=EffectContext::new(&mut r.game,c,None,0);run_steps(&steps,&mut ctx,&mut Bindings::new());}
  let v=r.pending_selection_view().unwrap();assert_eq!(build_action_mask(&r.game,v.selecting_player)[PASS as usize],1.0);r.execute_action(v.selecting_player,PASS).unwrap();assert!(r.game.pending_selection.is_none());assert!(r.game.dsl_outer_tail.is_none(),"declined no-continuation selection must not leave a stale global tail");assert_eq!(r.game.players[0].hand.len(),initial);
 }
}

#[cfg(test)] mod review22_empty_chain_control {
 use super::*;
 #[test] fn empty_typed_continuation_chain_does_not_consume_published_bindings() {let mut r=crate::debug_runner::DebugRunner::builder().start();r.game.dsl_resolved_tail_bindings=Some(Bindings::new());selections::run_outer_conts(&mut r.game,Vec::new());assert!(r.game.dsl_resolved_tail_bindings.is_some());}
}

#[cfg(test)]
mod review26_typed_repark_tests {
 use super::*;
 use crate::debug_runner::{DebugRunner,make_test_card};
 use crate::action::{build_action_mask,space::PASS};
 fn setup()->DebugRunner {DebugRunner::builder().add_card(make_test_card("SRC","SRC")).add_card(make_test_card("TGT","TGT")).hand(0,&["SRC"]).security(0,&["TGT"]).deck(0,&["SRC";20]).deck(1,&["SRC";10]).memory(5).start()}
 fn gated(n:u8)->CompiledStep {CompiledStep::If{condition:digimon_dsl::compiled::CompiledPredicate{binding_exists:Some("picked".into()),..Default::default()},then:vec![CompiledStep::Draw{of:digimon_dsl::compiled::CompiledPlayerRef::You,count:n}],else_branch:vec![]}}

 fn pick(name:&str)->CompiledStep {CompiledStep::SelectOpponentPermanent{then:vec![],filter:Default::default(),bind_as:Some(name.into()),selector:None,prompt:format!("pick {name}"),prompt_key:None,optional:false,continue_on_decline:false,offer_unpayable_deletion_payers:false}}
 fn has(name:&str,then:Vec<CompiledStep>)->CompiledStep {CompiledStep::If{condition:digimon_dsl::compiled::CompiledPredicate{binding_exists:Some(name.into()),..Default::default()},then,else_branch:vec![]}}
 fn choose(r:&mut DebugRunner) {let v=r.pending_selection_view().expect("actual selection");let a=v.valid_action_ids.iter().copied().find(|a|*a!=PASS).unwrap();assert_eq!(build_action_mask(&r.game,v.selecting_player)[a as usize],1.0);r.execute_action(v.selecting_player,a).unwrap();}
 #[test]
 fn first_typed_tail_reparks_then_second_sees_both_bindings_in_clones() {
  let mut r=setup();r.place_on_field(1,"TGT",None);let c=r.game.players[0].hand[0].handle();let initial=r.game.players[0].hand.len();
  {let mut ctx=EffectContext::new(&mut r.game,c,None,0);run_steps(&[pick("picked")],&mut ctx,&mut Bindings::new());}
  wrap_pending_selection_with_tail(&mut r.game,c,None,0,vec![has("picked",vec![pick("second")])],Bindings::new(),StepRuntime::default(),None);
  wrap_pending_selection_with_tail(&mut r.game,c,None,0,vec![has("picked",vec![has("second",vec![CompiledStep::Draw{of:digimon_dsl::compiled::CompiledPlayerRef::You,count:3}])])],Bindings::new(),StepRuntime::default(),None);
  let original=r.game.clone();for _ in 0..2 {r.game=original.clone();choose(&mut r);assert!(r.game.pending_selection.is_some(),"first enclosing continuation must ask its own selection");assert_eq!(r.game.players[0].hand.len(),initial,"second continuation cannot resolve before new selection");let second=r.game.clone();for _ in 0..2 {r.game=second.clone();choose(&mut r);assert_eq!(r.game.players[0].hand.len(),initial+3,"second enclosing continuation needs both selected bindings after repark");assert!(r.game.pending_selection.is_none());}}
 }
 #[test]
 fn optional_security_accept_executes_bound_enclosing_tail_in_clones() {
  let mut r=setup();let c=r.game.players[0].hand[0].handle();let initial=r.game.players[0].hand.len();let pick=CompiledStep::SelectSecurity{of:digimon_dsl::compiled::CompiledPlayerRef::You,filter:Default::default(),bind_as:Some("picked".into()),prompt:"optional security".into(),prompt_key:None,optional:true,continue_on_decline:false,then:vec![]};let steps=vec![CompiledStep::If{condition:Default::default(),then:vec![pick],else_branch:vec![]},gated(3)];
  {let mut ctx=EffectContext::new(&mut r.game,c,None,0);run_steps(&steps,&mut ctx,&mut Bindings::new());}
  let original=r.game.clone();for _ in 0..2 {r.game=original.clone();choose(&mut r);assert!(r.game.pending_selection.is_none());assert_eq!(r.game.players[0].hand.len(),initial+3,"accepted security selection publishes binding to enclosing clause");}
 }
}
