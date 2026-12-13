//! Replacement-effect framework — "Would*" timings + dispatcher.
//!
//! See docs/superpowers/specs/2026-04-21-would-replacement-timings-design.md.
//!
//! Task 1 landed the data types. Task 2 (this module's body) adds the
//! `try_replace` dispatcher, candidate collection/layering, and the
//! `PendingSelection::Replacement` installer for optional replacements.

use std::sync::Arc;

#[cfg(test)]
mod modifier_context_dispatch_tests;

use crate::action::space::{BREEDING_TARGET, REPLACEMENT_ACCEPT};
use crate::card_source::CardHandle;
use crate::effect_context::{EffectContext, EffectReadContext};
use crate::enums::{EffectTiming, GamePhase, ModifierType, PlayerId, Zone};
use crate::permanent::PermanentHandle;
use crate::selection::{PendingSelection, SelectionKind};

/// Maximum nesting depth for `try_replace`. If recursion reaches this value,
/// further replacement attempts short-circuit to `ReplacementOutcome::None`
/// to prevent a pathological self-referential chain from hanging the engine.
pub const MAX_REPLACEMENT_DEPTH: u8 = 8;

/// Why a state change is happening — consumed by replacement effects that
/// filter on cause (e.g. "cannot be trashed by your opponent's effects").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReplacementCause {
    Battle,
    OwnEffect,
    OpponentEffect,
    SecurityCheck,
    Cost,
    Overclock,
    /// A battle-area Digimon is leaving because it is being consumed as a
    /// [DigiXros] material. Distinct from `Battle` so leave-the-battle-area
    /// observers gated on "outside of a battle" (e.g. BT17-095's `[All Turns]`,
    /// `none_of: [replacement_cause: battle]`) fire on a DigiXros departure.
    DigiXros,
    /// A state-based rule-processing removal (e.g. CR 4.3 §17-1-3-2-2 0-DP
    /// deletion). Distinct from `OwnEffect`/`OpponentEffect` so replacements
    /// gated on "other than by your effects" (e.g. BT18-063 Beetlemon) still
    /// fire while "by an opponent's effect" replacements do not.
    Rule,
}

/// What's about to happen — a permanent leaving the field, a card being
/// trashed from hand, a player about to draw, etc.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReplacementSubject {
    Permanent(PermanentHandle),
    Card(CardHandle, Zone),
    Player(PlayerId),
}

/// Identity of an immediate event's subject, independent of its current slot.
/// A permanent keeps its incarnation through evolution and compaction; leaving
/// and replaying even the same physical card creates a different incarnation.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReplacementSubjectIdentity {
    Permanent(PlayerId, u64),
    Card(CardHandle, Zone),
    Player(PlayerId),
}

fn subject_identity(
    game: &mut crate::game::Game,
    subject: ReplacementSubject,
) -> Option<ReplacementSubjectIdentity> {
    Some(match subject {
        ReplacementSubject::Permanent(_) => {
            let (player, _, identity) = capture_subject_card(game, subject)?;
            ReplacementSubjectIdentity::Permanent(player, identity)
        }
        ReplacementSubject::Card(card, zone) => ReplacementSubjectIdentity::Card(card, zone),
        ReplacementSubject::Player(player) => ReplacementSubjectIdentity::Player(player),
    })
}

/// A new deletion is a new interrupting cause, even when it occurs inside a
/// replacement body against a survivor of an earlier deletion. The enclosing
/// event keeps its own ledger; its owned window retains candidate consumption
/// if this call parks. A commit explicitly continuing the original event keeps
/// that event's guard instead.
pub(crate) fn with_deletion_event<T>(
    game: &mut crate::game::Game,
    body: impl FnOnce(&mut crate::game::Game) -> T,
) -> T {
    if game.in_replacement_commit {
        return body(game);
    }
    let previous = std::mem::take(&mut game.replacement_fired);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| body(game)));
    game.replacement_fired = previous;
    match result {
        Ok(value) => value,
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

/// Mutations performed by a resolving effect are fresh events, even if the
/// effect was triggered while an enclosing replacement commit was finishing.
pub(crate) fn with_effect_body<T>(
    game: &mut crate::game::Game,
    body: impl FnOnce(&mut crate::game::Game) -> T,
) -> T {
    let previous = (game.in_replacement_commit, game.replacement_commit_fired, game.replacement_commit_key);
    game.in_replacement_commit = false;
    game.replacement_commit_fired = false;
    game.replacement_commit_key = None;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| body(game)));
    (game.in_replacement_commit, game.replacement_commit_fired, game.replacement_commit_key) = previous;
    match result {
        Ok(value) => value,
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

impl ReplacementSubject {
    pub fn permanent(self) -> Option<PermanentHandle> {
        match self {
            ReplacementSubject::Permanent(handle) => Some(handle),
            _ => None,
        }
    }

    pub fn controller(self, game: &crate::game::Game) -> Option<PlayerId> {
        match self {
            ReplacementSubject::Permanent(handle) => Some(handle.player),
            ReplacementSubject::Card(handle, _zone) => game.owner_of_card(handle),
            ReplacementSubject::Player(player) => Some(player),
        }
    }
}

/// The outcome a replacement effect sets. Mutually exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplacementOutcome {
    None,
    Cancelled,
    Redirected(Zone),
    Substituted(ReplacementSubject),
    CustomHandled,
}

/// Closure type for passive modifier replacement conditions. Evaluated at
/// try_replace time to decide whether the modifier applies.
///
/// **`EffectReadContext` caveat:** passives have no installer `CardHandle`
/// (modifiers live in the registry, not on a specific effect), so the
/// context passed to this closure uses a sentinel `CardHandle(0)` for
/// `source_card`. **Do not read `ctx.source_card` from this closure** —
/// it aliases the first card allocated in the game, not the modifier's
/// installer. The meaningful inputs are the `&ReplacementSubject`
/// parameter (the event's target) and `ctx.source_permanent`, which for
/// permanent-scoped passives points at the *target* permanent, and for
/// player-scoped passives points at the installer permanent (if any).
pub type ReplacementConditionFn =
    Arc<dyn Fn(&EffectReadContext, &ReplacementSubject) -> bool + Send + Sync + 'static>;

/// Closure type for replacement effect processes. Receives a
/// ReplacementContext so the process can mutate state AND set the outcome.
pub type ReplacementProcessFn = Box<dyn Fn(&mut ReplacementContext<'_>) + Send + Sync + 'static>;

/// Passed to Would* effect processes. `effect` is the underlying effect ctx;
/// `cause`, `subject`, `original_destination` are snapshot event data; the
/// process sets `outcome` via helpers to tell the dispatcher what to do.
pub struct ReplacementContext<'g> {
    pub effect: &'g mut EffectContext<'g>,
    pub cause: ReplacementCause,
    pub subject: ReplacementSubject,
    pub original_destination: Option<Zone>,
    pub(crate) outcome: ReplacementOutcome,
    /// See [`Self::cancel_if_card_deleted`].
    pub(crate) cancel_if_deleted: Option<(PlayerId, CardHandle)>,
}

impl<'g> ReplacementContext<'g> {
    /// Defer a "by deleting X, it doesn't leave" cancel whose cost deletion
    /// could not complete synchronously because X's OWN replacement window
    /// parked a player selection (G-NESTED-PARKED-REPLACEMENT — e.g.
    /// `<Guard>` deleting a carrier that has `<Decode>` / `<Evade>`). The
    /// dispatcher parks this replacement with the condition; when it is
    /// drained (after the inner event commits, LIFO) the outcome becomes
    /// `Cancelled` iff `card` (owned by `owner`) ended in its owner's trash —
    /// i.e. the cost deletion actually happened (DCGO
    /// `DeletePeremanentAndProcessAccordingToResult` success branch). A
    /// prevented / redirected deletion leaves the outcome untouched.
    pub fn cancel_if_card_deleted(&mut self, owner: PlayerId, card: CardHandle) {
        self.cancel_if_deleted = Some((owner, card));
    }

    pub fn cancel(&mut self) {
        self.outcome = ReplacementOutcome::Cancelled;
    }
    pub fn redirect_to(&mut self, dest: Zone) {
        self.outcome = ReplacementOutcome::Redirected(dest);
    }
    pub fn substitute(&mut self, subject: ReplacementSubject) {
        self.outcome = ReplacementOutcome::Substituted(subject);
    }
    pub fn handled(&mut self) {
        self.outcome = ReplacementOutcome::CustomHandled;
    }
}

/// Captures the replacement-context state needed to resume a process closure
/// after a nested player selection. Set by the dispatcher's post-process hook
/// in `run_candidate_inner` when the process closure parks a `PendingSelection`;
/// drained by `try_drain_parked_replacement_with_guard` in
/// `effect_queue::resolve_generic_selection` after the user's callback runs.
///
/// **Stacked (G-NESTED-PARKED-REPLACEMENT, 2026-10-01):** a process whose own
/// event causes a nested replacement park (e.g. `<Guard>` deleting a carrier
/// with `<Decode>`) leaves the inner entry above the outer one; entries drain
/// LIFO in `try_drain_parked_replacement_with_guard`.
///
/// **Coexistence with `Game.dsl_outer_tail`** (Phase 2d): independent slots
/// for independent concerns. Both can be `Some(_)` simultaneously; cross-
/// references are at each field's doc comment.
///
/// Phase C §4.1.
/// Identity of an immediate-type (replacement) effect that has activated and
/// whose interrupted cause has not yet finished resolving (CR 4.3 §15-8-5-4).
/// Keyed by physical card, candidate kind/slot (plus granted keyword when
/// applicable), and the source permanent's battle-area incarnation so a card
/// that leaves and is replayed as a new Digimon (CR 4.3 §3-1-3-1-2) is not
/// conflated with its prior incarnation.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ActiveReplacementEffect {
    pub source_card: CardHandle,
    pub kind_tag: u8,
    pub effect_slot: u8,
    pub granted_keyword: Option<crate::enums::Keyword>,
    pub source_host: Option<(PlayerId, u64)>,
}

fn with_active_replacement_effect<T>(
    game: &mut crate::game::Game,
    active: ActiveReplacementEffect,
    body: impl FnOnce(&mut crate::game::Game) -> T,
) -> T {
    game.active_replacement_effects.push(active);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| body(game)));
    game.active_replacement_effects.pop();
    match result {
        Ok(value) => value,
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

fn active_effect_for_candidate(
    game: &crate::game::Game,
    cand: &Candidate,
) -> Option<ActiveReplacementEffect> {
    let (kind_tag, effect_slot, granted_keyword) = match &cand.kind {
        CandidateKind::EffectClosure { effect_slot, .. } => (0, *effect_slot, None),
        CandidateKind::GrantedKeywordEffect {
            keyword,
            effect_slot,
        } => (1, *effect_slot, Some(*keyword)),
        // Continuous prohibitions (CR 4.3 §15-1-3) are not activated
        // immediate-type effects and are never suppressed by §15-8-5-4.
        CandidateKind::PassiveCancel => return None,
    };
    let source_host = cand.source_permanent.and_then(|h| {
        replacement_carrier(game, h)
            .and_then(|p| p.battle_identity.map(|id| (h.player, id)))
    });
    Some(ActiveReplacementEffect {
        source_card: cand.source_card,
        kind_tag,
        effect_slot,
        granted_keyword,
        source_host,
    })
}

fn is_replacement_candidate_in_flight(game: &crate::game::Game, cand: &Candidate) -> bool {
    let Some(active) = active_effect_for_candidate(game, cand) else {
        return false;
    };
    game.active_replacement_effects.contains(&active)
        || game
            .parked_replacement
            .iter()
            .any(|p| p.active_effect == Some(active))
}

#[doc(hidden)]
#[derive(Debug, Clone)]
pub struct ParkedReplacement {
    pub window: Option<ReplacementWindow>,
    pub outer_conts: Vec<crate::resume::OuterContinuation>,
    pub deletion_receipt: Option<u64>,
    /// The window this event parked on, stamped by `try_replace_impl` on the
    /// way out (it has `timing` in scope; the park site, several frames
    /// deeper, does not). Replayed as `Game::replacement_commit_key`.
    pub timing: Option<EffectTiming>,
    pub subject: ReplacementSubject,
    pub stable_subject_card: Option<(PlayerId, CardHandle, u64)>,
    pub cause: ReplacementCause,
    /// Observer-facing deletion-cause override (e.g. `Overclock`) captured
    /// when the replacement was offered. Threaded so the deferred-decline
    /// commit can re-establish the same `current_deletion_event_cause_override`
    /// the synchronous fire-site would have — see `commit_deferred_outcome`.
    /// `None` for non-deletion or unrefined deletion events.
    pub event_cause_override: Option<crate::trigger_context::EventCause>,
    pub original_destination: Option<Zone>,
    pub source_card: CardHandle,
    pub source_permanent: Option<PermanentHandle>,
    pub controller: PlayerId,
    /// Outcome the in-flight callback writes via `EffectContext::cancel_leave()`
    /// etc. Read by the dispatcher post-callback hook after the user closure
    /// returns. Defaults to `ReplacementOutcome::None` — original event proceeds
    /// when no outcome-setter is called.
    pub outcome: ReplacementOutcome,
    /// Deferred cost check (see `ReplacementContext::cancel_if_card_deleted`):
    /// at drain time, if this card is in its owner's trash the outcome is
    /// forced to `Cancelled`. `None` for ordinary parks.
    pub cancel_if_deleted: Option<(PlayerId, CardHandle)>,
    /// The activated immediate-type effect owning this parked frame
    /// (CR 4.3 §15-8-5-4). Remains in-flight until this parked frame drains
    /// and its interrupted cause finishes resolving.
    pub active_effect: Option<ActiveReplacementEffect>,
}

impl crate::game::Game {
    /// The parked replacement the CURRENT scope may write its outcome into:
    /// the top of the stack, unless that entry belongs to an enclosing event
    /// (index below `parked_replacement_floor`, i.e. a process running
    /// synchronously while an outer replacement is parked).
    pub(crate) fn active_parked_replacement_mut(&mut self) -> Option<&mut ParkedReplacement> {
        if self.parked_replacement.len() > self.parked_replacement_floor {
            self.parked_replacement.last_mut()
        } else {
            None
        }
    }

    /// `true` when [`Self::active_parked_replacement_mut`] would return an entry.
    pub(crate) fn has_active_parked_replacement(&self) -> bool {
        self.parked_replacement.len() > self.parked_replacement_floor
    }
}

#[derive(Debug, Clone)]
pub struct OptionalReplacementState {
    pub(crate) window: Option<ReplacementWindow>,
    pub(crate) order: Option<ReplacementOrder>,
    pub(crate) source_identity: Option<(PlayerId, CardHandle, u64)>,
    pub(crate) deletion_receipt: Option<u64>,
    /// The window this optional replacement was offered for. Replayed as
    /// `Game::replacement_commit_key` when the accepted-but-non-replacing
    /// outcome is committed, so that commit cannot re-offer it.
    pub(crate) timing: EffectTiming,
    pub(crate) candidate_kind: CandidateKind,
    pub(crate) source_card: CardHandle,
    pub(crate) source_permanent: Option<PermanentHandle>,
    pub(crate) controller: PlayerId,
    pub(crate) subject: ReplacementSubject,
    pub(crate) stable_subject_card: Option<(PlayerId, CardHandle, u64)>,
    pub(crate) cause: ReplacementCause,
    pub(crate) event_cause_override: Option<crate::trigger_context::EventCause>,
    pub(crate) original_destination: Option<Zone>,
    pub(crate) outer_conts: Vec<crate::resume::OuterContinuation>,
}

impl OptionalReplacementState {
    pub(crate) fn belief_safe(
        &self,
        viewer: PlayerId,
        allowed: &std::collections::HashSet<CardHandle>,
    ) -> bool {
        let subject_safe = |s| match s {
            ReplacementSubject::Card(h, _) => allowed.contains(&h),
            _ => true,
        };
        allowed.contains(&self.source_card) && subject_safe(self.subject)
            && self.source_identity.is_none_or(|(_, h, _)| allowed.contains(&h))
            && self.stable_subject_card.is_none_or(|(_, h, _)| allowed.contains(&h))
            && self.order.as_ref().is_none_or(|o| o.choices.iter().all(|c|
                allowed.contains(&c.candidate.source_card)))
            && self.window.as_ref().is_none_or(|w|
                subject_safe(w.subject)
                && w.stable_subject.is_none_or(|(_, h, _)| allowed.contains(&h))
                && w.initiating_source_card.is_none_or(|h| allowed.contains(&h))
                && w.effect_digivolve_card.is_none_or(|h| allowed.contains(&h))
                && w.play_declaration.as_ref().is_none_or(|p| p.player == viewer ||
                    (allowed.contains(&p.card) && matches!(p.origin, crate::game::PendingWouldPlayOrigin::Hand)))
                && w.trigger_context.as_ref().is_none_or(|c| c.belief_safe(allowed))
                && w.remaining.iter().all(|c| allowed.contains(&c.candidate.source_card))
                // Departure bookkeeping is indices/flags only. Batch members
                // and paid replacement sources retain public physical handles.
                && w.deletion_batch.as_ref().is_none_or(|b|
                    b.members.iter().all(|m| allowed.contains(&m.identity.1))
                    && b.pending_subject.as_ref().is_none_or(|(c, _)| allowed.contains(&c.candidate.source_card))
                    && b.active_paid_all.as_ref().is_none_or(|(_, members, source, _, _)|
                        allowed.contains(source) && members.iter().all(|(_, h, _)| allowed.contains(&CardHandle(*h))))))
    }
}

// ─── Dispatcher ────────────────────────────────────────────────────

/// Controller of the subject for layering and optional-prompt ownership.
pub(crate) fn subject_controller_id(
    game: &crate::game::Game,
    subject: ReplacementSubject,
) -> Option<PlayerId> {
    subject.controller(game)
}

// Track the same permanent across compaction and ordinary stack edits. DNA
// and replay create a different Digimon, so the original departure expires
// without targeting the new permanent that happens to contain the same card.
fn capture_subject_card(
    game: &mut crate::game::Game,
    subject: ReplacementSubject,
) -> Option<(PlayerId, CardHandle, u64)> {
    let handle = subject.permanent()?;
    let permanent = replacement_carrier(game, handle)?;
    let card = permanent.top_card().handle();
    let identity = match permanent.battle_identity {
        Some(identity) => identity,
        None => {
            // The existing stack identity survives ordinary evolution and
            // compaction, but DNA/replay starts a new Digimon (8-2-2-1).
            let identity = game.next_battle_identity;
            game.next_battle_identity = identity.checked_add(1).expect("stack identity exhausted");
            let permanent = if handle.index == BREEDING_TARGET as u8 {
                game.player_mut(handle.player).breeding_area.as_mut().unwrap()
            } else if crate::digixros::is_limbo_index(handle.index) {
                &mut game.digixros_leaving_limbo
                    [(handle.index - crate::digixros::LIMBO_INDEX_BASE) as usize]
                    .2
            } else {
                &mut game.player_mut(handle.player).battle_area[handle.index as usize]
            };
            permanent.battle_identity = Some(identity);
            identity
        }
    };
    Some((handle.player, card, identity))
}

fn resolve_subject_card(
    game: &mut crate::game::Game,
    subject: ReplacementSubject,
    stable: Option<(PlayerId, CardHandle, u64)>,
) -> Option<ReplacementSubject> {
    let Some((player, _card, identity)) = stable else {
        return Some(subject);
    };
    let resolved = game
        .player(player)
        .battle_area
        .iter()
        .position(|p| p.battle_identity == Some(identity))
        .map(|index| PermanentHandle {
            player,
            index: index as u8,
        })
        .or_else(|| {
            game.digixros_leaving_limbo
                .iter()
                .enumerate()
                .find(|(_, (owner, _, permanent))| {
                    *owner == player && permanent.battle_identity == Some(identity)
                })
                .map(|(index, _)| PermanentHandle {
                    player,
                    index: crate::digixros::LIMBO_INDEX_BASE + index as u8,
                })
        })
        .or_else(|| {
            game.player(player)
                .breeding_area
                .as_ref()
                .filter(|p| p.battle_identity == Some(identity))
                .map(|_| PermanentHandle {
                    player,
                    index: BREEDING_TARGET as u8,
                })
        })
        .map(ReplacementSubject::Permanent);
    let Some(resolved) = resolved else {
        // A destroyed/recreated donor cannot finish its old source-placement intent.
        game.pending_field_top_source_moves
            .retain(|m| m.donor != (player, identity));
        game.pending_security_moves
            .retain(|m| m.donor != (player, identity));
        return None;
    };
    Some(resolved)
}

/// What kind of candidate this is, for dispatch at run time.
///
/// - `EffectClosure { card_id, effect_slot }` — a card effect with a
///   `replacement_process` closure. The dispatcher re-looks-up the effect
///   by `(card_id, effect_slot)` and runs its process closure.
/// - `GrantedKeywordEffect { keyword, effect_slot }` — a replacement
///   auto-effect synthesized from an active modifier/declarative keyword grant
///   on a permanent. Used for aura-granted replacement keywords like Guard.
/// - `PassiveCancel` — a passive restriction modifier (e.g.
///   `CannotBeReturnedToDeck`). Passives always cancel mandatorily; the
///   dispatcher synthesizes a `rctx.cancel()` directly.
#[derive(Debug, Clone)]
pub(crate) enum CandidateKind {
    EffectClosure {
        card_id: String,
        effect_slot: u8,
    },
    GrantedKeywordEffect {
        keyword: crate::enums::Keyword,
        effect_slot: u8,
    },
    PassiveCancel,
}

/// One replacement candidate — effect-face or passive-modifier. Stored as
/// `(card_id, effect_slot)` indices for the `EffectClosure` variant so we
/// can re-look-up the `Effect` in `run_candidate` without holding a borrow
/// across `&mut Game` calls.
///
/// Mirrors the `QueuedEffect` pattern in `selection.rs`.
#[derive(Debug, Clone)]
struct Candidate {
    source_card: CardHandle,
    source_permanent: Option<PermanentHandle>,
    source_controller: PlayerId,
    is_mandatory: bool,
    effect_name: String,
    kind: CandidateKind,
}

/// The `Game::try_replace` free-function body. Called via the thin wrapper
/// on `Game` so the `impl Game` block stays readable.
///
/// Implements spec §7.5 — two recursion guards:
///
/// 1. **Depth guard** — `replacement_depth < MAX_REPLACEMENT_DEPTH` or the
///    dispatcher short-circuits. Belt-and-suspenders against pathological
///    mutual-cancellation loops.
/// 2. **Once-per-event guard** (§7.5) — a `(timing, subject)` pair that has
///    already fired within this call chain is skipped. Prevents the
///    `WhenWouldLeaveBattleArea` super-timing from re-firing when its
///    redirect routes through another leave-the-field helper that would
///    dispatch the same timing again (e.g. `delete → Redirected(Deck) →
///    return_to_deck → would-re-fire-leave-battle-area`).
///
/// The fired-set is cleared at the outermost entry (`replacement_depth == 0`)
/// so back-to-back unrelated replacement events each start with a clean slate.
pub(crate) fn try_replace_impl(
    game: &mut crate::game::Game,
    timing: EffectTiming,
    subject: ReplacementSubject,
    cause: ReplacementCause,
    original_destination: Option<Zone>,
) -> ReplacementOutcome {
    // Depth guard.
    if game.replacement_depth >= MAX_REPLACEMENT_DEPTH {
        return ReplacementOutcome::None;
    }

    // Refresh declarative materialization before enumerating candidates.
    // `collect_candidates` reads `ModifierRegistry::granted_keywords`, whose
    // declarative entries (auras / conditional ESS `grant_keyword` clauses)
    // exist only after `tick_declarative_effects()` materializes them. Any
    // fire-site reached with a stale materialization (staged states,
    // `Game::attack_digimon` / `delete_permanent_with_effects` outside the
    // ticking `decode_action` wrapper) would otherwise see
    // `granted_keywords() == []` and silently skip the prevention prompt
    // (task_8f063aa6). Mirrors the existing staleness-guard ticks at the
    // combat gates (`fire_piercing_or_finish`, security-strike recompute).
    // Idempotent and cheap via the declarative fingerprint memo.
    game.tick_declarative_effects();

    // §7.5: at the outermost entry, clear the fired-set so a fresh call chain
    // starts clean. EXCEPT when `in_replacement_commit` is set — that marks a
    // callback-commit continuation (the original top-level fire-site unwound
    // when the optional selection installed; the callback is re-entering
    // `try_replace` via a zone-mover to finish committing the outcome) and
    // the fired-set must carry through so the super-timing + route-specific
    // timing already fired in the original chain stay blocked. Nested calls
    // (depth > 0) inherit the outer chain's set unconditionally.
    // ...and EXCEPT while a replacement is PARKED. `depth == 0` is a proxy for
    // "outermost entry, therefore a fresh unrelated event", and that proxy
    // breaks for OPTIONAL replacements: installing the selection unwinds the
    // original fire-site, so work done afterwards for the SAME event re-enters
    // here at depth 0 with `in_replacement_commit` still false. Clearing there
    // destroys the parked event's own `(timing, subject)` record, and the
    // commit continuation then re-offers the very window it is committing —
    // the player accepts, the callback runs again, and the event never
    // terminates. Pinned by `bt13_040_when_leaving_draws_and_may_play_veemon_
    // from_hand_or_source`, which livelocked on exactly that cycle.
    if game.replacement_depth == 0
        && !game.in_replacement_commit
        && game.parked_replacement.is_empty()
    {
        game.replacement_fired.clear();
    }

    // §7.5 once-per-event guard — if this (timing, subject) already fired in
    // the current call chain, skip re-dispatch. Critical for redirect routes
    // that funnel through the super-timing `WhenWouldLeaveBattleArea`.
    //
    // During a callback-commit continuation (`in_replacement_commit`) the
    // guard's strictness depends on WHAT is being committed
    // (`replacement_commit_fired`):
    //
    // - **FIRED commit** (a replacement was accepted and produced a
    //   non-`None` outcome — cancel / redirect / substitute / custom): ANY
    //   prior fire for this subject blocks new replacements, regardless of
    //   timing. Once a replacement has actually REPLACED the event, the
    //   redirect route must not re-prompt for a *different* Would* timing on
    //   the same subject (e.g. a deletion redirected deck-ward must not open
    //   the deck-timing windows for what is logically a single, already
    //   replaced event). This v1 broadening is pinned by
    //   `dispatcher_guard.rs::commit_continuation_broadening_blocks_different_timing_v1_known_limitation`.
    //
    // - **DECLINED / no-op commit** (outcome `None` — the event proceeds
    //   unchanged): block only the exact `(timing, subject)` pairs that were
    //   already offered. Rule 15-8-5-4: simultaneous immediate-type effects
    //   are "activated one at a time until the cause ... is resolved", and
    //   only "the already activated" effect is spent — an effect that was
    //   offered and DECLINED never activated, so the remaining Would*
    //   windows for the same event must still dispatch. Repro: declined
    //   `<Decode>` (WhenWouldLeaveBattleArea) must not eat `<Evade>`
    //   (WhenWouldBeDeleted) on an effect-deletion of EX12-036. DCGO agrees:
    //   `DestroyPermanentsClass.Destroy()` stacks both cut-in timings into
    //   one queue and `MultipleSkills` keeps offering the rest after a
    //   decline.
    // Ordinary removals need no incarnation when no immediate effect can
    // interrupt them. Preserve lazy identity allocation (and clone digests)
    // on that common path; an actual window pins the identity below. Existing
    // identities still participate in the guard even if eligibility changed.
    if subject.permanent().is_some_and(|handle| {
        replacement_carrier(game, handle).is_some_and(|p| p.battle_identity.is_none())
    }) && collect_candidates(game, timing, subject, cause).is_empty()
    {
        return ReplacementOutcome::None;
    }
    let Some(identity) = subject_identity(game, subject) else {
        return ReplacementOutcome::None;
    };
    let key = (timing, identity);
    let blocked = if game.in_replacement_commit && game.replacement_commit_fired {
        game.replacement_fired.iter().any(|(_t, s)| *s == identity)
    } else {
        // `replacement_fired` is the normal record, but the event's own later
        // work can re-enter at depth 0 and wipe it. The commit key does not
        // depend on that surviving: the window a commit is currently
        // committing is never re-offered.
        game.replacement_fired.contains(&key)
            || (game.in_replacement_commit && game.replacement_commit_key == Some(key))
    };
    if blocked {
        return ReplacementOutcome::None;
    }
    game.replacement_fired.insert(key);
    // One impending deletion exposes both immediate timing families together.
    // Mark its leave super-timing covered so a parked no-op commit cannot replay it.
    if timing == EffectTiming::WhenWouldBeDeleted {
        game.replacement_fired.insert((EffectTiming::WhenWouldLeaveBattleArea, identity));
    }

    game.replacement_depth = game.replacement_depth.saturating_add(1);

    let parked_len_at_entry = game.parked_replacement.len();
    let outcome = try_replace_inner(game, timing, subject, cause, original_destination);

    // If that call PARKED (an optional replacement installed its selection),
    // record which window it parked on: the park site is several frames deeper
    // and has no `timing`, this frame does. Only entries pushed DURING this
    // call — an enclosing parked replacement keeps its own window.
    for parked in game.parked_replacement.iter_mut().skip(parked_len_at_entry) {
        if parked.timing.is_none() {
            parked.timing = Some(timing);
        }
    }

    game.replacement_depth = game.replacement_depth.saturating_sub(1);
    outcome
}

fn try_replace_inner(
    game: &mut crate::game::Game,
    timing: EffectTiming,
    subject: ReplacementSubject,
    cause: ReplacementCause,
    original_destination: Option<Zone>,
) -> ReplacementOutcome {
    start_replacement_window(game, timing, subject, cause, original_destination)
}

/// Walk the sources of candidate replacement effects and emit one
/// `Candidate` per match. Order:
/// 1. Subject's own effects at `timing` (only relevant for `Permanent` subject).
/// 2. Other battle-area permanents' effects at `timing`.
/// 3. Passive modifier candidates via `passive_modifier_candidates` — scans
///    both permanent- and player-scoped `CannotBe*` / `CannotBeDestroyed*`
///    modifiers, honoring `cause_filter` and `replacement_condition`. Emits
///    `PassiveCancel` candidates that synthesize `ReplacementOutcome::Cancelled`
///    at dispatch. See §10 of the spec.
/// Stable identity of a replacement candidate: (source card, kind tag, slot).
/// Used by the batched-deletion park (G-ENGINE-BATCH-DELETION-PARK-DROPS-REST)
/// to tell whether ONE optional replacement activation also covers another
/// member of the same simultaneous batch ("… would leave …, they don't
/// leave" — EX13-051 Guardromon).
pub(crate) type CandidateIdentity = (CardHandle, u8, u8);

pub(crate) fn candidate_identity(
    source_card: CardHandle,
    kind: &CandidateKind,
) -> CandidateIdentity {
    match kind {
        CandidateKind::EffectClosure { effect_slot, .. } => (source_card, 0, *effect_slot),
        CandidateKind::GrantedKeywordEffect { effect_slot, .. } => (source_card, 1, *effect_slot),
        CandidateKind::PassiveCancel => (source_card, 2, 0),
    }
}

/// Identities of every replacement candidate currently active for `subject`
/// at `timing` (no side effects; same collection the dispatcher uses).
pub(crate) fn active_candidate_identities(
    game: &crate::game::Game,
    timing: EffectTiming,
    subject: ReplacementSubject,
    cause: ReplacementCause,
) -> Vec<CandidateIdentity> {
    collect_candidates(game, timing, subject, cause)
        .iter()
        .map(|c| candidate_identity(c.source_card, &c.kind))
        .collect()
}

/// Whether a passive "can't be deleted" restriction (`CannotBeDestroyed` /
/// `CannotBeDestroyedByEffect` / ..., a mandatory `PassiveCancel` candidate)
/// would stop `handle`'s deletion by `cause`: the deletion can't be executed
/// at all. Read-only (no side effects; the dispatcher's own collection).
///
/// Used for the payability of a "by deleting" optional processing condition
/// (§15-7-4, Ver. 4.3: "If executing an optional processing condition's
/// contents isn't possible, then the player can't choose to execute them"),
/// e.g. `<Overclock>`'s cost candidates. An optional or effect-based
/// prevention (`<Armor Purge>`, a "would be deleted, instead" effect) does
/// not make the deletion impossible: it is a replacement of an executable
/// deletion (§15-8-5-2), so it is not excluded here and the caller reads the
/// deletion's outcome instead.
pub(crate) fn deletion_passively_prevented(
    game: &crate::game::Game,
    handle: PermanentHandle,
    cause: ReplacementCause,
) -> bool {
    deletion_passively_prevented_by(game, handle, cause, game.effect_source_player)
}

/// Payment preflight has its own effect controller, which may differ from the
/// initiating effect still stored on the game while a replacement is parked.
pub(crate) fn deletion_passively_prevented_by(
    game: &crate::game::Game,
    handle: PermanentHandle,
    cause: ReplacementCause,
    source_controller: Option<PlayerId>,
) -> bool {
    // Do not evaluate effect replacement conditions here. Besides being
    // irrelevant to passive restrictions, their payment preflight can recurse.
    !passive_modifier_candidates(
        game,
        EffectTiming::WhenWouldBeDeleted,
        ReplacementSubject::Permanent(handle),
        cause,
        source_controller,
    )
    .is_empty()
}

fn collect_candidates(
    game: &crate::game::Game,
    timing: EffectTiming,
    subject: ReplacementSubject,
    cause: ReplacementCause,
) -> Vec<Candidate> {
    collect_event_candidates(game, timing, subject, cause, true)
}
/// Candidate effects keep their own effect slots/timings; this collection
/// groups only the two families triggered by the same impending deletion.
fn collect_event_candidates(
    game: &crate::game::Game,
    timing: EffectTiming,
    subject: ReplacementSubject,
    cause: ReplacementCause,
    check_conditions: bool,
) -> Vec<Candidate> {
    let mut candidates = collect_candidates_inner(game, timing, subject, cause, check_conditions);
    if timing == EffectTiming::WhenWouldBeDeleted {
        candidates.extend(collect_candidates_inner(game, EffectTiming::WhenWouldLeaveBattleArea, subject, cause, check_conditions));
    }
    candidates
}

/// Resolve a captured replacement carrier without turning limbo into a field zone.
/// Only the event subject is collected from limbo; general candidate scans stay on field.
pub(crate) fn replacement_carrier(
    game: &crate::game::Game,
    h: PermanentHandle,
) -> Option<&crate::permanent::Permanent> {
    if h.index == BREEDING_TARGET as u8 {
        return game.players.get(h.player as usize)?.breeding_area.as_ref();
    }
    if crate::digixros::is_limbo_index(h.index) {
        return game
            .digixros_leaving_limbo
            .get((h.index - crate::digixros::LIMBO_INDEX_BASE) as usize)
            .filter(|(owner, _, _)| *owner == h.player)
            .map(|(_, _, p)| p);
    }
    game.players
        .get(h.player as usize)?
        .battle_area
        .get(h.index as usize)
}

fn collect_candidates_inner(
    game: &crate::game::Game,
    timing: EffectTiming,
    subject: ReplacementSubject,
    cause: ReplacementCause,
    eligible_only: bool,
) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    let replacement_source_controller = game.effect_source_player;
    let replacement_subject_controller = subject.controller(game);

    // Snapshot subject's permanent (if any) so we can order subject-first.
    let subject_perm: Option<PermanentHandle> = match subject {
        ReplacementSubject::Permanent(h) => Some(h),
        _ => None,
    };

    // Collect from a permanent's effects, filtering by timing and
    // replacement_process presence.
    let push_from_perm = |out: &mut Vec<Candidate>, h: PermanentHandle| {
        let Some(perm) = replacement_carrier(game, h) else {
            return;
        };
        let stack_size = perm.card_sources.len();
        let is_digimon_carrier = game.permanent_is_digimon_for_rules(h);
        // `<Succession>`: an adopted source's top-scope replacements apply too.
        let adopted = game.succession_source_indices(h);
        for (source_index, source) in perm.card_sources.iter().enumerate() {
            // CR 4.3 §15-3-1: inherited effects are only active on Digimon
            // (cards placed under a Tamer or Option do not activate inherited
            // replacement effects).
            // CR 4.3 §4-7-9: a face-down card under another card has no
            // referencable card information, including replacement effects.
            // This scan also revalidates candidates after a parked decision.
            if source_index + 1 < stack_size && (source.face_down || !is_digimon_carrier) {
                continue;
            }
            let is_adopted = adopted.contains(&source_index);
            let card_id = source.card_id(&game.card_data).to_string();
            let source_card = source.handle();

            let Some(effects) = game.effects_for_card(&card_id, source_card) else {
                continue;
            };

            for (slot, effect) in effects.iter().enumerate() {
                if !crate::game::Game::source_effect_is_active(
                    source_index,
                    stack_size,
                    is_adopted,
                    effect,
                ) {
                    continue;
                }
                // A link effect (`.linked()`) applies to the Digimon this card
                // is linked to (general_rule.pdf 4-3-5) — `push_linked_from_perm`
                // offers it there — never to the card's own permanent. Mirrors
                // the top-card skip in `enqueue_from_permanent`.
                if effect.linked {
                    continue;
                }
                // CR 4.3 §3-4-7-4: a `[Breeding]` replacement only activates
                // from the breeding area, never while the card is in the
                // battle area (BT18-086 Lucemon: Larva).
                if effect.breeding_zone && h.index != BREEDING_TARGET as u8 {
                    continue;
                }
                if effect.timing != timing {
                    continue;
                }
                if effect.replacement_process.is_none() {
                    // Would-timed effect with no replacement_process is a
                    // structural gap; skip silently for now (card registry
                    // authors are expected to always attach one).
                    continue;
                }
                if effect.max_per_turn > 0 {
                    let opt_key = game.opt_key_for_source(
                        h,
                        source_card,
                        effect.inherited,
                        effect.linked,
                        slot as u8,
                    );
                    let Some(activation_count) =
                        source_permanent_activation_count(game, h, source_card, opt_key)
                    else {
                        continue;
                    };
                    if activation_count >= effect.max_per_turn {
                        continue;
                    }
                }
                if let Some(cond) = &effect.condition {
                    let ctx = EffectReadContext::new(game, source_card, Some(h), h.player)
                        .with_replacement_context(
                            cause,
                            replacement_source_controller,
                            replacement_subject_controller,
                        );
                    if eligible_only && !cond(&ctx) {
                        continue;
                    }
                }
                // Phase F Task 1: cause-aware candidate filter for WhenWouldBe*
                // timings. Runs AFTER `condition`. Used by `<Scapegoat>` to drop
                // the candidate before the outer accept dialog parks on
                // `ReplacementCause::OwnEffect` (RULES_CONTEXT 16-32) and on the
                // no-substitute case (DCGO `HasMatchConditionPermanent`).
                if let Some(rcond) = &effect.replacement_condition {
                    let ctx = EffectReadContext::new(game, source_card, Some(h), h.player)
                        .with_replacement_context(
                            cause,
                            replacement_source_controller,
                            replacement_subject_controller,
                        );
                    if eligible_only && !rcond(&ctx, &subject) {
                        continue;
                    }
                }
                out.push(Candidate {
                    source_card,
                    source_permanent: Some(h),
                    source_controller: h.player,
                    is_mandatory: !effect.optional,
                    effect_name: effect.name.clone(),
                    kind: CandidateKind::EffectClosure {
                        card_id: card_id.clone(),
                        effect_slot: slot as u8,
                    },
                });
            }
        }

        if let Some(top) = perm.card_sources.last() {
            let source_card = top.handle();
            for keyword in game.modifiers.granted_keywords(h) {
                // Printed, inherited, linked and self-grant origins already
                // synthesize this keyword's body in effects_for_card. Only a
                // genuinely external grant needs a recipient-side extra body.
                // Mirror the triggered-effect dispatch's origin de-duplication.
                if game.has_keyword_from_card_sources(h, keyword) {
                    continue;
                }
                let effects =
                    crate::cards::keyword_effects::keyword_to_auto_effect(keyword, source_card);
                for (slot, effect) in effects.iter().enumerate() {
                    if effect.timing != timing {
                        continue;
                    }
                    if effect.replacement_process.is_none() {
                        continue;
                    }
                    if let Some(cond) = &effect.condition {
                        let ctx = EffectReadContext::new(game, source_card, Some(h), h.player)
                            .with_replacement_context(
                                cause,
                                replacement_source_controller,
                                replacement_subject_controller,
                            );
                        if eligible_only && !cond(&ctx) {
                            continue;
                        }
                    }
                    if let Some(rcond) = &effect.replacement_condition {
                        let ctx = EffectReadContext::new(game, source_card, Some(h), h.player)
                            .with_replacement_context(
                                cause,
                                replacement_source_controller,
                                replacement_subject_controller,
                            );
                        if eligible_only && !rcond(&ctx, &subject) {
                            continue;
                        }
                    }
                    out.push(Candidate {
                        source_card,
                        source_permanent: Some(h),
                        source_controller: h.player,
                        is_mandatory: !effect.optional,
                        effect_name: effect.name.clone(),
                        kind: CandidateKind::GrantedKeywordEffect {
                            keyword,
                            effect_slot: slot as u8,
                        },
                    });
                }
            }
        }
    };

    // Collect from a permanent's LINK cards: a `.linked()` replacement effect
    // on a link card is a host-side Link-ESS — it fires for the host the card
    // is attached to (BT25-101 Divine Arms Version Ω: "[All Turns] when this
    // would leave, by trashing 1 of its link cards, it doesn't leave"; DCGO
    // `SetIsLinkedEffect(true)`). The host `h` is the subject/source-permanent;
    // the linked card is the effect source. Mirrors the `enqueue_from_permanent`
    // linked-card scan for triggered effects.
    let push_linked_from_perm = |out: &mut Vec<Candidate>, h: PermanentHandle| {
        let Some(player) = game.players.get(h.player as usize) else {
            return;
        };
        let Some(perm) = player.battle_area.get(h.index as usize) else {
            return;
        };
        for linked in perm.linked_cards.iter() {
            let card_id = linked.card_id(&game.card_data).to_string();
            let source_card = linked.handle();
            let Some(effects) = game.effects_for_card(&card_id, source_card) else {
                continue;
            };
            for (slot, effect) in effects.iter().enumerate() {
                if !effect.linked {
                    continue;
                }
                // Card-source keyword bodies, including linked grants, are
                // offered from their physical source. The recipient-side
                // granted-keyword scan already skips these origins; skipping
                // this linked body too would suppress the keyword entirely.
                if effect.timing != timing {
                    continue;
                }
                if effect.replacement_process.is_none() {
                    continue;
                }
                if effect.max_per_turn > 0 {
                    let Some(activation_count) =
                        source_permanent_activation_count(game, h, source_card, slot as u8)
                    else {
                        continue;
                    };
                    if activation_count >= effect.max_per_turn {
                        continue;
                    }
                }
                if let Some(cond) = &effect.condition {
                    let ctx = EffectReadContext::new(game, source_card, Some(h), h.player)
                        .with_replacement_context(
                            cause,
                            replacement_source_controller,
                            replacement_subject_controller,
                        );
                    if eligible_only && !cond(&ctx) {
                        continue;
                    }
                }
                if let Some(rcond) = &effect.replacement_condition {
                    let ctx = EffectReadContext::new(game, source_card, Some(h), h.player)
                        .with_replacement_context(
                            cause,
                            replacement_source_controller,
                            replacement_subject_controller,
                        );
                    if eligible_only && !rcond(&ctx, &subject) {
                        continue;
                    }
                }
                out.push(Candidate {
                    source_card,
                    source_permanent: Some(h),
                    source_controller: h.player,
                    is_mandatory: !effect.optional,
                    effect_name: effect.name.clone(),
                    kind: CandidateKind::EffectClosure {
                        card_id: card_id.clone(),
                        effect_slot: slot as u8,
                    },
                });
            }
        }
    };

    // (1) Subject's own effects first (for Permanent subjects).
    if let Some(h) = subject_perm {
        push_from_perm(&mut out, h);
        push_linked_from_perm(&mut out, h);
    }

    // (2) Other battle-area permanents' effects.
    for player_idx in 0..game.players.len() {
        let player = &game.players[player_idx];
        for idx in 0..player.battle_area.len() {
            let h = PermanentHandle {
                player: player_idx as PlayerId,
                index: idx as u8,
            };
            if Some(h) == subject_perm {
                continue;
            }
            push_from_perm(&mut out, h);
        }
    }

    // (2b) Breeding-area `[Breeding]` replacement effects (e.g. BT18-086
    // Ukkomon) and face-up `{Security}` replacement effects (e.g. ST22-10
    // Mega Digimon Assembly).
    for player_idx in 0..game.players.len() {
        let pid = player_idx as PlayerId;
        let player = &game.players[player_idx];
        let breeding_h = PermanentHandle {
            player: pid,
            index: BREEDING_TARGET as u8,
        };
        if Some(breeding_h) != subject_perm {
            if let Some(perm) = player.breeding_area.as_ref() {
                let stack_size = perm.card_sources.len();
                for (source_index, source) in perm.card_sources.iter().enumerate() {
                    let is_top = source_index + 1 == stack_size;
                    if !is_top && source.face_down {
                        continue;
                    }
                    let card_id = source.card_id(&game.card_data).to_string();
                    let source_card = source.handle();
                    let Some(effects) = game.effects_for_card(&card_id, source_card) else {
                        continue;
                    };
                    for (slot, effect) in effects.iter().enumerate() {
                        if !effect.breeding_zone
                            || effect.linked
                            || (is_top && effect.inherited)
                            || (!is_top && !effect.inherited)
                            || effect.timing != timing
                            || effect.replacement_process.is_none()
                        {
                            continue;
                        }
                        if effect.max_per_turn > 0 {
                            let opt_key = game.opt_key_for_source(
                                breeding_h,
                                source_card,
                                effect.inherited,
                                effect.linked,
                                slot as u8,
                            );
                            let Some(activation_count) = source_permanent_activation_count(
                                game,
                                breeding_h,
                                source_card,
                                opt_key,
                            ) else {
                                continue;
                            };
                            if activation_count >= effect.max_per_turn {
                                continue;
                            }
                        }
                        if let Some(cond) = &effect.condition {
                            let ctx = EffectReadContext::new(game, source_card, Some(breeding_h), pid)
                                .with_replacement_context(
                                    cause,
                                    replacement_source_controller,
                                    replacement_subject_controller,
                                );
                            if eligible_only && !cond(&ctx) {
                                continue;
                            }
                        }
                        if let Some(rcond) = &effect.replacement_condition {
                            let ctx = EffectReadContext::new(game, source_card, Some(breeding_h), pid)
                                .with_replacement_context(
                                    cause,
                                    replacement_source_controller,
                                    replacement_subject_controller,
                                );
                            if eligible_only && !rcond(&ctx, &subject) {
                                continue;
                            }
                        }
                        out.push(Candidate {
                            source_card,
                            source_permanent: Some(breeding_h),
                            source_controller: pid,
                            is_mandatory: !effect.optional,
                            effect_name: effect.name.clone(),
                            kind: CandidateKind::EffectClosure {
                                card_id: card_id.clone(),
                                effect_slot: slot as u8,
                            },
                        });
                    }
                }
            }
        }
        for source in player.security.iter() {
            if !player.face_up_security.contains(&source.card_index) {
                continue;
            }
            let card_id = source.card_id(&game.card_data).to_string();
            let source_card = source.handle();
            let Some(effects) = game.effects_for_card(&card_id, source_card) else {
                continue;
            };
            for (slot, effect) in effects.iter().enumerate() {
                if !effect.security
                    || effect.timing != timing
                    || effect.replacement_process.is_none()
                {
                    continue;
                }
                if let Some(cond) = &effect.condition {
                    let ctx = EffectReadContext::new(game, source_card, None, pid)
                        .with_replacement_context(
                            cause,
                            replacement_source_controller,
                            replacement_subject_controller,
                        );
                    if eligible_only && !cond(&ctx) {
                        continue;
                    }
                }
                if let Some(rcond) = &effect.replacement_condition {
                    let ctx = EffectReadContext::new(game, source_card, None, pid)
                        .with_replacement_context(
                            cause,
                            replacement_source_controller,
                            replacement_subject_controller,
                        );
                    if eligible_only && !rcond(&ctx, &subject) {
                        continue;
                    }
                }
                out.push(Candidate {
                    source_card,
                    source_permanent: None,
                    source_controller: pid,
                    is_mandatory: !effect.optional,
                    effect_name: effect.name.clone(),
                    kind: CandidateKind::EffectClosure {
                        card_id: card_id.clone(),
                        effect_slot: slot as u8,
                    },
                });
            }
        }
    }

    // CR 4.3 §15-8-5-4: an immediate-type effect that has already activated
    // cannot activate again until the cause that first interrupted it has
    // finished resolving. Continuous passive prohibitions (appended below) are
    // not activated immediate-type effects and always apply.
    out.retain(|cand| !is_replacement_candidate_in_flight(game, cand));

    // (3) Passive modifier candidates — scans the modifier registry for
    // permanent- and player-scoped `CannotBe*` entries that map to this
    // timing via `passive_modifier_to_would`. Each match emits a
    // `PassiveCancel` candidate that synthesizes `Cancelled` at dispatch.
    out.extend(passive_modifier_candidates(game, timing, subject, cause, game.effect_source_player));

    out
}

/// Map a passive restriction `ModifierType` to the `EffectTiming` at which
/// it should fire as a cancel-replacement. Returns `None` for modifier
/// variants that are not passive replacements (e.g. DP changes, granted
/// keywords, etc.).
///
/// This is the single source of truth for the Task 5 migration of Phase 6
/// (`CannotBeReturnedToDeck` / `…Hand` / `CannotBeTrashedByEffect` /
/// `CannotBeDeDigivolved`) + Phase 0 (`CannotBeDestroyed` /
/// `CannotBeDestroyedByBattle` / `CannotBeDestroyedByEffect`) modifiers
/// onto the would-replacement framework.
pub(crate) fn passive_modifier_to_would(
    modifier: crate::enums::ModifierType,
) -> Option<EffectTiming> {
    match modifier {
        ModifierType::CannotBeReturnedToDeck => Some(EffectTiming::WhenWouldBeReturnedToDeck),
        ModifierType::CannotBeReturnedToHand => Some(EffectTiming::WhenWouldBeReturnedToHand),
        ModifierType::CannotLeaveBattleAreaExceptDeletion => {
            Some(EffectTiming::WhenWouldLeaveBattleArea)
        }
        ModifierType::CannotBeTrashedByEffect => Some(EffectTiming::WhenWouldBeTrashed),
        ModifierType::CannotBeDeDigivolved => Some(EffectTiming::WhenWouldBeDeDigivolved),
        // Phase 0 destruction-protection: all fire at WhenWouldBeDeleted.
        // The cause_filter distinguishes them:
        //   - CannotBeDestroyed         → None (cause-agnostic)
        //   - CannotBeDestroyedByBattle → Some(Battle)
        //   - CannotBeDestroyedByEffect → None (both own + opp effects)
        ModifierType::CannotBeDestroyed => Some(EffectTiming::WhenWouldBeDeleted),
        ModifierType::CannotBeDestroyedByBattle => Some(EffectTiming::WhenWouldBeDeleted),
        ModifierType::CannotBeDestroyedByEffect => Some(EffectTiming::WhenWouldBeDeleted),
        ModifierType::CannotBeDestroyedOutsideBattle => Some(EffectTiming::WhenWouldBeDeleted),
        // Phase 9 combat restrictions — map Phase 6 attack-restriction
        // modifiers onto Phase 7/9 replacement timings so the attack
        // declaration fire site can dispatch them without a parallel scan.
        // `CannotAttack` on a permanent cancels when that permanent is the
        // ATTACKER subject of `WhenWouldAttack`; `CannotAttackTarget` cancels
        // when the permanent is the TARGET subject of `WhenWouldBeAttackTarget`.
        ModifierType::CannotAttack => Some(EffectTiming::WhenWouldAttack),
        ModifierType::CannotAttackTarget => Some(EffectTiming::WhenWouldBeAttackTarget),
        _ => None,
    }
}

/// Read-only probe: would a passive restriction modifier (e.g.
/// `CannotBeReturnedToHand`) cancel `subject`'s event at `timing` for
/// `cause`? Lets a legality check (the [Burst Digivolve] Tamer, CR 8-3-3-2)
/// agree with what the movement would actually do.
pub(crate) fn passive_cancel_applies(
    game: &crate::game::Game,
    timing: EffectTiming,
    subject: ReplacementSubject,
    cause: ReplacementCause,
    source_controller: Option<PlayerId>,
) -> bool {
    !passive_modifier_candidates(game, timing, subject, cause, source_controller).is_empty()
}

/// Passive-modifier replacement collector (Phase 7 Task 5).
///
/// Scans `ModifierRegistry` for entries whose `ModifierType` maps to the
/// current `timing` via `passive_modifier_to_would` and whose `cause_filter`
/// and `replacement_condition` pass. Each match emits a mandatory
/// `PassiveCancel` candidate.
fn passive_modifier_candidates(
    game: &crate::game::Game,
    timing: EffectTiming,
    subject: ReplacementSubject,
    cause: ReplacementCause,
    source_controller: Option<PlayerId>,
) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();

    // For `Card(_, Zone)` subjects the v1 model does not scope passive
    // modifiers (no per-card-in-hand modifier store). Skip.
    let target_player: PlayerId = match subject {
        ReplacementSubject::Permanent(h) => h.player,
        ReplacementSubject::Player(p) => p,
        ReplacementSubject::Card(_, _) => return out,
    };

    // (a) Permanent-scoped modifiers — only for Permanent subjects.
    if let ReplacementSubject::Permanent(handle) = subject {
        for entry in game.modifiers.permanent_modifiers_iter(handle) {
            let Some(entry_timing) = passive_modifier_to_would(entry.modifier) else {
                continue;
            };
            let timing_matches = entry_timing == timing
                || (entry.modifier == ModifierType::CannotLeaveBattleAreaExceptDeletion
                    && matches!(
                        timing,
                        EffectTiming::WhenWouldBeReturnedToHand
                            | EffectTiming::WhenWouldBeReturnedToDeck
                            | EffectTiming::WhenWouldLeaveBattleArea
                    ));
            if !timing_matches
                || (entry.modifier == ModifierType::CannotBeDestroyedOutsideBattle
                    && cause == ReplacementCause::Battle)
                || (entry.modifier == ModifierType::CannotLeaveBattleAreaExceptDeletion
                    && (cause == ReplacementCause::Battle
                        || cause == ReplacementCause::OwnEffect
                        || source_controller == Some(handle.player)
                        || game.current_deletion_cause.is_some()
                        || game.active_deletion_batch.is_some()))
            {
                continue;
            }
            if let Some(cf) = entry.cause_filter {
                if cf != cause {
                    continue;
                }
            }
            if let Some(cond) = &entry.replacement_condition {
                let read_ctx =
                    EffectReadContext::new(game, CardHandle(0), Some(handle), handle.player)
                        .with_replacement_context(
                            cause,
                            source_controller,
                            subject.controller(game),
                        );
                crate::determinize::context_guard::check(game, "passive_replacement_condition");
                if !cond(&read_ctx, &subject) {
                    continue;
                }
            }
            out.push(Candidate {
                source_card: CardHandle(0),
                source_permanent: Some(handle),
                source_controller: entry.source_player,
                is_mandatory: true,
                effect_name: format!("Passive {:?}", entry.modifier),
                kind: CandidateKind::PassiveCancel,
            });
        }
    }

    // (b) Player-scoped modifiers — applicable to all subject kinds where
    // `target_player` is resolved. A player-scoped "cannot be returned to
    // hand" modifier on P1 means P1's permanents cannot be returned.
    for entry in game.modifiers.player_modifiers_iter(target_player) {
        let Some(entry_timing) = passive_modifier_to_would(entry.modifier) else {
            continue;
        };
        if entry_timing != timing
            || (entry.modifier == ModifierType::CannotBeDestroyedOutsideBattle
                && cause == ReplacementCause::Battle)
        {
            continue;
        }
        if let Some(cf) = entry.cause_filter {
            if cf != cause {
                continue;
            }
        }
        if let Some(cond) = &entry.replacement_condition {
            // Use the subject's permanent as source_permanent when available.
            let source_perm = match subject {
                ReplacementSubject::Permanent(h) => Some(h),
                _ => entry.source_permanent,
            };
            let read_ctx = EffectReadContext::new(game, CardHandle(0), source_perm, target_player)
                .with_replacement_context(
                    cause,
                    source_controller,
                    subject.controller(game),
                );
            crate::determinize::context_guard::check(game, "passive_replacement_condition");
            if !cond(&read_ctx, &subject) {
                continue;
            }
        }
        out.push(Candidate {
            source_card: CardHandle(0),
            source_permanent: entry.source_permanent,
            source_controller: entry.source_player,
            is_mandatory: true,
            effect_name: format!("Passive {:?} (player-scoped)", entry.modifier),
            kind: CandidateKind::PassiveCancel,
        });
    }

    out
}

/// Run a mandatory candidate by dispatching on its kind.
///
/// - `EffectClosure` — re-looks-up the effect via `(card_id, effect_slot)`,
///   builds a `ReplacementContext`, and invokes the `replacement_process`
///   closure.
/// - `PassiveCancel` — synthesizes a `ctx.cancel()` directly (passive
///   restriction modifiers always cancel).
fn run_mandatory_candidate(
    game: &mut crate::game::Game,
    cand: &Candidate,
    subject: ReplacementSubject,
    cause: ReplacementCause,
    original_destination: Option<Zone>,
) -> ReplacementOutcome {
    match &cand.kind {
        CandidateKind::EffectClosure { .. } | CandidateKind::GrantedKeywordEffect { .. } => {
            run_candidate_kind_inner(
                game,
                &cand.kind,
                cand.source_card,
                cand.source_permanent,
                cand.source_controller,
                subject,
                cause,
                original_destination,
            )
        }
        CandidateKind::PassiveCancel => {
            // Passive restriction modifiers always cancel. No effect closure
            // to run; just return Cancelled.
            let _ = (game, subject, cause, original_destination);
            ReplacementOutcome::Cancelled
        }
    }
}

fn run_candidate_kind_inner(
    game: &mut crate::game::Game,
    candidate_kind: &CandidateKind,
    source_card: CardHandle,
    source_permanent: Option<PermanentHandle>,
    controller: PlayerId,
    subject: ReplacementSubject,
    cause: ReplacementCause,
    original_destination: Option<Zone>,
) -> ReplacementOutcome {
    match candidate_kind {
        CandidateKind::EffectClosure {
            card_id,
            effect_slot,
        } => run_candidate_inner(
            game,
            card_id,
            source_card,
            source_permanent,
            controller,
            *effect_slot,
            subject,
            cause,
            original_destination,
        ),
        CandidateKind::GrantedKeywordEffect {
            keyword,
            effect_slot,
        } => {
            let effects =
                crate::cards::keyword_effects::keyword_to_auto_effect(*keyword, source_card);
            let Some(effect) = effects.get(*effect_slot as usize) else {
                return ReplacementOutcome::None;
            };
            run_effect_inner(
                game,
                effect,
                source_card,
                source_permanent,
                controller,
                1,
                *effect_slot,
                Some(*keyword),
                subject,
                cause,
                original_destination,
            )
        }
        CandidateKind::PassiveCancel => ReplacementOutcome::Cancelled,
    }
}

/// Shared run-a-replacement-process body. Used by `run_mandatory_candidate`
/// and by the optional-accept callback.
///
/// If the process closure installed a `pending_selection` (via
/// `ctx.select_*`), we snapshot a `ParkedReplacement` and return
/// `ReplacementOutcome::None` so the caller can yield without committing —
/// the parked outcome is later drained by the post-callback hook. Both the
/// mandatory candidate-walk in `try_replace_inner` and the optional-accept
/// callback in `make_accept_callback` rely on this: the candidate-walk
/// breaks out of its loop on `pending_selection.is_some()`, and the accept
/// callback skips its eager-commit branch on `parked_replacement.is_some()`.
fn run_candidate_inner(
    game: &mut crate::game::Game,
    card_id: &str,
    source_card: CardHandle,
    source_permanent: Option<PermanentHandle>,
    controller: PlayerId,
    effect_slot: u8,
    subject: ReplacementSubject,
    cause: ReplacementCause,
    original_destination: Option<Zone>,
) -> ReplacementOutcome {
    let Some(effects) = game.effects_for_card(card_id, source_card) else {
        return ReplacementOutcome::None;
    };
    let Some(effect) = effects.get(effect_slot as usize) else {
        return ReplacementOutcome::None;
    };
    run_effect_inner(
        game,
        effect,
        source_card,
        source_permanent,
        controller,
        0,
        effect_slot,
        None,
        subject,
        cause,
        original_destination,
    )
}

fn run_effect_inner(
    game: &mut crate::game::Game,
    effect: &crate::effect::Effect,
    source_card: CardHandle,
    source_permanent: Option<PermanentHandle>,
    controller: PlayerId,
    kind_tag: u8,
    effect_slot: u8,
    granted_keyword: Option<crate::enums::Keyword>,
    subject: ReplacementSubject,
    cause: ReplacementCause,
    original_destination: Option<Zone>,
) -> ReplacementOutcome {
    let Some(process) = effect.replacement_process.as_ref() else {
        return ReplacementOutcome::None;
    };

    // If the subject was a permanent that has since moved to the DigiXros
    // leaving/limbo slot, its index-only handle is now stale (it aliases a
    // shifted-down permanent). Re-point it to the limbo-encoded handle so the
    // parked process reads the right card (G-DIGIXROS-REDIRECT-EXTRACTION).
    let subject = game.remap_digixros_limbo_subject(subject);
    let stable_subject_card = capture_subject_card(game, subject);

    // The source permanent's `battle_area` index may have shifted between when
    // this optional replacement's accept gate was installed and when the player
    // resolves it (the stale index is captured by value in the accept callback).
    // One way this happens: a DigiXros material is moved to the leaving/limbo
    // slot (G-DIGIXROS-REDIRECT-EXTRACTION), shifting every later permanent down
    // by one — so the source (e.g. BT17-095's Delay-Option carrier) ends up at a
    // different index. Re-resolve by the identity-stable `source_card`, but ONLY
    // when the stored index no longer points at the source card, so the common
    // (unshifted) path is unchanged.
    let source_permanent = source_permanent.map(|h| {
        let still_points_at_source = game
            .players
            .get(h.player as usize)
            .and_then(|p| p.battle_area.get(h.index as usize))
            .is_some_and(|perm| {
                perm.card_sources
                    .iter()
                    .chain(perm.linked_cards.iter())
                    .any(|s| s.handle() == source_card)
            });
        if still_points_at_source {
            return h;
        }
        game.players
            .get(h.player as usize)
            .and_then(|p| {
                p.battle_area
                    .iter()
                    .position(|perm| {
                        perm.card_sources
                            .iter()
                            .chain(perm.linked_cards.iter())
                            .any(|s| s.handle() == source_card)
                    })
                    .map(|idx| PermanentHandle {
                        player: h.player,
                        index: idx as u8,
                    })
            })
            .unwrap_or(h)
    });

    if effect.max_per_turn > 0 {
        let Some(source_permanent) = source_permanent else {
            return ReplacementOutcome::None;
        };
        let opt_key = game.opt_key_for_source(
            source_permanent,
            source_card,
            effect.inherited,
            effect.linked,
            effect_slot,
        );
        let Some(activation_count) =
            source_permanent_activation_count(game, source_permanent, source_card, opt_key)
        else {
            return ReplacementOutcome::None;
        };
        if activation_count >= effect.max_per_turn {
            return ReplacementOutcome::None;
        }
        record_source_permanent_activation(game, source_permanent, source_card, opt_key);
    }

    // Emit an observational `EffectActivated` event so the UI surfaces
    // replacement activations (e.g. `<Barrier>`, `<Evade>`, `<Armor Purge>`)
    // before any cost/trash events produced inside the process body. If the
    // candidate turns out to be a no-op (whiffed without parking a selection),
    // strip the speculative event so non-firing candidates never spam the UI.
    let (ev_card_id, ev_card_name) = game
        .card_data_for_handle(source_card)
        .or_else(|| {
            source_permanent.and_then(|h| {
                replacement_carrier(game, h)
                    .and_then(|perm| game.card_data.get(perm.top_card().data_index))
            })
        })
        .map(|cd| (cd.card_id.clone(), cd.card_name.clone()))
        .unwrap_or_else(|| (String::new(), String::new()));
    let ev_summary = if !effect.name.is_empty() {
        Some(effect.name.clone())
    } else {
        Some("Replacement".to_string())
    };
    let activated_idx = game.events.len();
    let seq = game.next_event_seq();
    game.events.push(crate::events::GameEvent::EffectActivated {
        seq,
        player: controller,
        source_card_id: ev_card_id,
        source_card_name: ev_card_name,
        source_slot: source_permanent.map(|p| p.index),
        timing: "Replacement".to_string(),
        summary: ev_summary,
    });

    // Build the EffectContext then the ReplacementContext in an inner scope
    // so their borrows on `game` end before the post-process hook reads
    // `game.pending_selection` and writes `game.parked_replacement`.
    // ReplacementContext holds `&mut EffectContext` which holds `&mut Game`,
    // so both must drop before we can re-borrow `game` mutably below.
    // Scope floor: while this process runs, entries already on the parked
    // stack belong to ENCLOSING events — outcome writers must not touch them.
    let source_host = source_permanent
        .and_then(|h| capture_subject_card(game, ReplacementSubject::Permanent(h)))
        .map(|(p, _, id)| (p, id));
    let active_effect = ActiveReplacementEffect {
        source_card,
        kind_tag,
        effect_slot,
        granted_keyword,
        source_host,
    };
    let prior_floor = game.parked_replacement_floor;
    let stack_base = game.parked_replacement.len();
    game.parked_replacement_floor = stack_base;
    let (outcome, cancel_if_deleted) = with_active_replacement_effect(game, active_effect, |game| {
        with_effect_body(game, |game| {
            let mut ctx = EffectContext::new(game, source_card, source_permanent, controller);
            let mut rep_ctx = ReplacementContext {
                effect: &mut ctx,
                cause,
                subject,
                original_destination,
                outcome: ReplacementOutcome::None,
                cancel_if_deleted: None,
            };
            process(&mut rep_ctx);
            (rep_ctx.outcome, rep_ctx.cancel_if_deleted)
        })
    });
    game.parked_replacement_floor = prior_floor;

    if outcome == ReplacementOutcome::None && game.pending_selection.is_none() {
        if activated_idx < game.events.len() {
            game.events.remove(activated_idx);
        }
    }

    // Phase C §4.3 — POST-PROCESS HOOK: detect nested-select park.
    // If the process closure installed a PendingSelection (via ctx.select_*),
    // snapshot the replacement context state into Game.parked_replacement
    // so the user's callback can later set the outcome via
    // EffectContext::cancel_leave / etc., and the post-callback hook in
    // resolve_generic_selection can drain the slot via commit_deferred_outcome.
    //
    // Nested parks (G-NESTED-PARKED-REPLACEMENT): the process's own event may
    // have parked an INNER replacement (pushed during the process) or merely
    // installed an inner optional prompt. Either way this entry is inserted at
    // `stack_base` — beneath anything the process pushed — so the inner event
    // drains (commits) first and this outcome is committed last (LIFO).
    //
    // Both mandatory and optional dispatch arm this hook. Mandatory parking
    // (post-Phase-C-substrate-mandatory) lets keywords like `Fragment(N)`
    // install a nested source-pick selection directly without an outer
    // accept dialog, faithfully matching DCGO's `canNoSelect: () => false`.
    // The candidate-walk in `try_replace_inner` breaks on `pending_selection
    // .is_some()` after a mandatory candidate to mirror the optional yield.
    if game.pending_selection.is_some() {
        // Capture the active deletion-cause override while we are still
        // inside the synchronous fire-site scope (delete_permanent_with_cause
        // restores it to `None` on early-return). The deferred commit replays
        // it so OnDeletion observers see the same refined cause.
        let event_cause_override = game.current_deletion_event_cause_override;
        let entry = ParkedReplacement {
            window: None,
            outer_conts: Vec::new(),
            deletion_receipt: game.current_deletion_receipt,
            timing: None,
            subject,
            stable_subject_card,
            cause,
            event_cause_override,
            original_destination,
            source_card,
            source_permanent,
            controller,
            // Preserve any synchronous outcome the process set before parking
            // (e.g. `rctx.cancel()` followed by `rctx.effect.select_*`). The
            // user's nested callback can override via `ctx.*_replacement` (last
            // write wins on parked.outcome); if it doesn't, the synchronous
            // outcome takes effect on commit.
            outcome,
            cancel_if_deleted,
            active_effect: Some(active_effect),
        };
        let at = stack_base.min(game.parked_replacement.len());
        game.parked_replacement.insert(at, entry);
        // Caller (e.g. make_accept_callback) checks pending_selection.is_some()
        // and yields without committing — the parked outcome will be drained
        // after the user's select_* callback fires.
        return ReplacementOutcome::None;
    }

    outcome
}

fn source_permanent_activation_count(
    game: &crate::game::Game,
    handle: PermanentHandle,
    source_card: CardHandle,
    effect_slot: u8,
) -> Option<u8> {
    replacement_carrier(game, handle).map(|perm| perm.activation_count(source_card, effect_slot))
}

fn record_source_permanent_activation(
    game: &mut crate::game::Game,
    handle: PermanentHandle,
    source_card: CardHandle,
    effect_slot: u8,
) {
    if handle.index == BREEDING_TARGET as u8 {
        if let Some(perm) = game
            .players
            .get_mut(handle.player as usize)
            .and_then(|p| p.breeding_area.as_mut())
        {
            perm.record_activation(source_card, effect_slot);
        }
        return;
    }
    if crate::digixros::is_limbo_index(handle.index) {
        if let Some((_, _, perm)) = game
            .digixros_leaving_limbo
            .get_mut((handle.index - crate::digixros::LIMBO_INDEX_BASE) as usize)
            .filter(|(owner, _, _)| *owner == handle.player)
        {
            perm.record_activation(source_card, effect_slot);
        }
        return;
    }
    if let Some(perm) = game
        .players
        .get_mut(handle.player as usize)
        .and_then(|p| p.battle_area.get_mut(handle.index as usize))
    {
        perm.record_activation(source_card, effect_slot);
    }
}

/// Install a `PendingSelection::Replacement` prompt for an optional
/// candidate. The callback captures the re-lookup indices + the subject
/// metadata and writes the resulting outcome into
/// `game.replacement_pending_outcome`.
fn install_optional_selection(
    game: &mut crate::game::Game,
    timing: EffectTiming,
    cand: &Candidate,
    subject_controller: PlayerId,
    subject: ReplacementSubject,
    cause: ReplacementCause,
    original_destination: Option<Zone>,
) {
    debug_assert!(
        game.pending_selection.is_none(),
        "install_optional_selection must not overwrite a live pending selection; \
         Task 3+ fire-sites should only call try_replace at decision points \
         where no selection is already in flight"
    );
    let previous_phase = game.current_phase;
    game.current_phase = GamePhase::EffectChoice;
    game.replacement_pending_outcome = None;

    // Passive modifiers are always mandatory — install_optional_selection
    // should never be reached for a PassiveCancel candidate.
    let candidate_kind = match &cand.kind {
        CandidateKind::EffectClosure { .. } | CandidateKind::GrantedKeywordEffect { .. } => {
            cand.kind.clone()
        }
        CandidateKind::PassiveCancel => {
            debug_assert!(
                false,
                "install_optional_selection called with PassiveCancel candidate — \
                 passive modifiers must always be mandatory"
            );
            return;
        }
    };
    let source_card = cand.source_card;
    let source_permanent = cand.source_permanent;
    let controller = cand.source_controller;

    // Capture the active deletion-cause override now — the synchronous
    // fire-site (delete_permanent_with_cause) clears it on early-return, so
    // the accept/decline callbacks (which fire later) must carry it forward
    // to re-establish it around the deferred OnDeletion enqueue.
    let event_cause_override = game.current_deletion_event_cause_override;

    let stable_subject_card = capture_subject_card(game, subject);
    let callback = make_accept_callback(
        game.current_deletion_receipt,
        candidate_kind.clone(),
        source_card,
        source_permanent,
        controller,
        subject,
        stable_subject_card,
        cause,
        event_cause_override,
        original_destination,
    );
    let on_decline = make_decline_callback(
        game.current_deletion_receipt,
        subject,
        stable_subject_card,
        cause,
        event_cause_override,
        original_destination,
    );

    game.pending_selection = Some(PendingSelection {
        card_choice: None,
        zone_owner: None,
        kind: SelectionKind::Replacement,
        selecting_player: subject_controller,
        previous_phase,
        valid_action_ids: vec![REPLACEMENT_ACCEPT],
        is_optional: true,
        prompt: format!("May accept replacement: {}", cand.effect_name),
        effect_choices: None,
        source_card: cand.source_card,
        source_permanent: cand.source_permanent,
        source_kind: crate::enums::EffectSourceKind::Rule,
        callback,
        on_decline: Some(on_decline),
    });
    game.pending_selection_resume = Some(crate::resume::ResumeStack {
        frames: vec![crate::resume::ResumeFrame::OptionalReplacement(
            OptionalReplacementState {
                window: None,
                order: None,
                source_identity: None,
                deletion_receipt: game.current_deletion_receipt,
                timing,
                candidate_kind,
                source_card,
                source_permanent,
                controller,
                subject,
                stable_subject_card,
                cause,
                event_cause_override,
                original_destination,
                outer_conts: Vec::new(),
            },
        )],
    });
}

/// Whether two guard identities name the same physical battle-area subject: the
/// same identity, or a Digimon incarnation and its current top card on the field.
fn same_field_subject(
    game: &crate::game::Game,
    a: ReplacementSubjectIdentity,
    b: ReplacementSubjectIdentity,
) -> bool {
    use ReplacementSubjectIdentity::{Card, Permanent};
    let top = |player: PlayerId, id: u64| {
        game.resolve_digivolve_host_identity(player, id)
            .and_then(|h| game.player(h.player).battle_area.get(h.index as usize))
            .map(|p| p.top_card().handle())
    };
    match (a, b) {
        _ if a == b => true,
        (Permanent(player, id), Card(card, Zone::BattleArea))
        | (Card(card, Zone::BattleArea), Permanent(player, id)) => top(player, id) == Some(card),
        _ => false,
    }
}

/// Panic-safe helper for the `in_replacement_commit` /
/// `replacement_commit_fired` flags around `commit_deferred_outcome`. Sets
/// both flags, invokes `body`, and restores the prior values — even if
/// `body` panics. Without this, a panic inside a replacement commit would
/// leak `in_replacement_commit = true` and every subsequent top-level
/// `try_replace` would spuriously treat itself as a callback-commit
/// continuation (failing to clear `replacement_fired`, blocking legitimate
/// replacement dispatch).
///
/// `fired` is `outcome != ReplacementOutcome::None` at every call site: it
/// selects the §7.5 guard strictness in `try_replace_impl` (see the guard
/// comment there — FIRED commits keep the broadened subject-wide block;
/// DECLINED / no-op commits block exact `(timing, subject)` only so the
/// remaining Would* windows of the same event still dispatch).
fn run_commit_with_flag<F>(
    game: &mut crate::game::Game,
    fired: bool,
    key: Option<(EffectTiming, ReplacementSubject)>,
    body: F,
) where
    F: FnOnce(&mut crate::game::Game),
{
    use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};

    let prior = game.in_replacement_commit;
    let prior_fired = game.replacement_commit_fired;
    let prior_key = game.replacement_commit_key;
    let key = key.and_then(|(timing, subject)| {
        subject_identity(game, subject).map(|identity| (timing, identity))
    });
    // An owned window is sufficient to reconstruct its already-offered stage
    // after parking. Do not borrow another event's ledger merely because it
    // happens to be the last one that ran before this callback.
    let prior_ledger = key.map(|(timing, identity)| {
        let prior = std::mem::take(&mut game.replacement_fired);
        // ...but the windows already spent on THIS subject while its event was
        // resolving stay spent (rule 15-8-5-4: an activated immediate effect
        // can't activate again until the cause that first interrupted it is
        // resolved). A Digimon placed in security from inside its own leave
        // window is the same event's subject; its resumed placement must not
        // re-offer the placement window that nested move already consumed.
        let same_subject = prior
            .iter()
            .copied()
            .filter(|(_, recorded)| same_field_subject(game, *recorded, identity))
            .collect::<Vec<_>>();
        game.replacement_fired.extend(same_subject);
        game.replacement_fired.insert((timing, identity));
        if timing == EffectTiming::WhenWouldBeDeleted {
            game.replacement_fired.insert((EffectTiming::WhenWouldLeaveBattleArea, identity));
        }
        prior
    });
    game.in_replacement_commit = true;
    game.replacement_commit_fired = fired;
    game.replacement_commit_key = key;

    // `Game` isn't `UnwindSafe` in general (it holds mutable state, interior
    // mutability via closures, etc.), but for the purposes of restoring these
    // two booleans on panic, `AssertUnwindSafe` is the documented pattern.
    // Any further observation of `Game` after a caught panic would be unsound;
    // we do not observe it — we restore the flags and resume the unwind.
    let result = catch_unwind(AssertUnwindSafe(|| body(game)));

    game.in_replacement_commit = prior;
    game.replacement_commit_fired = prior_fired;
    game.replacement_commit_key = prior_key;
    if let Some(prior) = prior_ledger {
        game.replacement_fired = prior;
    }

    if let Err(payload) = result {
        resume_unwind(payload);
    }
}

/// Phase C §4.4 — POST-CALLBACK DRAIN: take `Game.parked_replacement` (if any)
/// and route its outcome through `commit_deferred_outcome`. Called from
/// `effect_queue::resolve_generic_selection` after the user's selection
/// callback returns. Reuses `run_commit_with_flag` for panic-safe
/// `in_replacement_commit` flag management.
///
/// No-op when `parked_replacement.is_none()` — the vast majority of
/// selection resolutions don't involve a parked replacement.
///
/// Phase C §4.3 (I-2 follow-up): `replacement_pending_outcome` is expected
/// to be `None` here — Task 6's accept-callback skip-when-parked path
/// intentionally avoids writing it. The `debug_assert!` catches future
/// regressions that would leak a stale outcome.
pub(crate) fn try_drain_parked_replacement_with_guard(game: &mut crate::game::Game) {
    drain_parked_replacement_for_receipt(game, None);
}

/// Finish only the nested deletion whose receipt a continuation consumes.
/// Different receipts belong to enclosing events and remain parked.
pub(crate) fn drain_parked_replacement_for_receipt(
    game: &mut crate::game::Game,
    receipt: Option<u64>,
) {
    if game.parked_replacement.is_empty() || game.pending_selection.is_some() {
        return;
    }
    // Hold triggered effects (e.g. [On Play] from <Decode> or [On Deletion] of
    // a <Guard> payer) until the parked replacement chain and its receipt
    // finalizers settle (CR §15-4-3). Otherwise an inner deletion's trigger
    // flush installs a TriggerOrder prompt before the outer `PaidDeletion*`
    // continuation can cancel the enclosing replacement.
    game.enter_deferred_drain();
    // LIFO: commit the innermost parked event first. A commit may open a new
    // selection (e.g. a further Would* window of the same inner event); stop
    // there — the next resolution re-enters this drain for the rest.
    while game.pending_selection.is_none() {
        if let Some(receipt) = receipt {
            if !game.parked_replacement.last().is_some_and(|p| p.deletion_receipt == Some(receipt)) {
                break;
            }
        }
        let Some(parked) = game.parked_replacement.pop() else {
            break;
        };
        drain_one_parked_replacement(game, parked);
    }
    if game.parked_replacement.is_empty() && game.pending_selection.is_none() {
        game.exit_deferred_drain_and_flush();
    } else {
        game.draining_deferred = game.draining_deferred.saturating_sub(1);
    }
}

fn drain_one_parked_replacement(game: &mut crate::game::Game, parked: ParkedReplacement) {
    let active = parked.active_effect;
    game.with_deletion_receipt(parked.deletion_receipt, |game| {
        if let Some(active) = active {
            with_active_replacement_effect(game, active, |game| {
                drain_one_parked_replacement_scoped(game, parked)
            });
        } else {
            drain_one_parked_replacement_scoped(game, parked);
        }
    });
}
fn drain_one_parked_replacement_scoped(
    game: &mut crate::game::Game,
    mut parked: ParkedReplacement,
) {
    let Some(subject) = resolve_subject_card(game, parked.subject, parked.stable_subject_card)
    else {
        return;
    };
    parked.subject = subject;
    if let Some((owner, card)) = parked.cancel_if_deleted {
        let deleted = game
            .players
            .get(owner as usize)
            .is_some_and(|p| p.trash.iter().any(|c| c.handle() == card));
        if deleted {
            parked.outcome = ReplacementOutcome::Cancelled;
        }
    }

    debug_assert!(
        game.replacement_pending_outcome.is_none(),
        "parked-replacement drain expects replacement_pending_outcome unset; \
         a writer (likely make_accept_callback or a fire-site that pre-populates \
         the slot) leaked a value between accept-callback and drain. Check \
         callers of `game.replacement_pending_outcome = Some(_)`."
    );

    if let Some(window) = parked.window.take() {
        finish_window_result(game, window, parked.outcome);
        crate::dsl_cards::step::selections::run_outer_conts(game, parked.outer_conts);
        return;
    }
    let fired = parked.outcome != ReplacementOutcome::None;
    let commit_key = parked.timing.map(|tm| (tm, parked.subject));
    run_commit_with_flag(game, fired, commit_key, move |game| {
        commit_deferred_outcome(
            game,
            parked.subject,
            parked.cause,
            parked.event_cause_override,
            parked.original_destination,
            parked.outcome,
        );
    });
    // DCGO ICardEffect.cs:1371-1373: a non-Option effect (including an immediate
    // replacement like EX13-032 exposing a 0-DP Digimon) performs rule processing
    // when it finishes resolving, even if triggered inside an Option's [Main]
    // before <Arts Digivolve>.
    if fired && game.pending_selection.is_none() && game.parked_replacement.is_empty() {
        game.run_state_based_rules_check();
    }
}

/// Build the accept-side callback for an optional replacement. When fired
/// via `resolve_selection(player, REPLACEMENT_ACCEPT)`, re-looks-up the
/// effect and runs its `replacement_process`, then commits the resulting
/// outcome at the appropriate fire-site (since the original fire-site
/// call has already unwound by the time the selection resolves).
///
/// Phase 7 Task 6: previously this only wrote to
/// `replacement_pending_outcome`; now it also commits the outcome so that
/// printed optional keywords (Barrier/Evade/Fragment/Decode) behave
/// end-to-end without additional fire-site plumbing.
fn make_accept_callback(
    deletion_receipt: Option<u64>,
    candidate_kind: CandidateKind,
    source_card: CardHandle,
    source_permanent: Option<PermanentHandle>,
    controller: PlayerId,
    subject: ReplacementSubject,
    stable_subject_card: Option<(PlayerId, CardHandle, u64)>,
    cause: ReplacementCause,
    event_cause_override: Option<crate::trigger_context::EventCause>,
    original_destination: Option<Zone>,
) -> crate::selection::SelectionCallback {
    Box::new(move |game: &mut crate::game::Game, _action_id: u16| {
        game.with_deletion_receipt(deletion_receipt, |game| {
            let Some(subject) = resolve_subject_card(game, subject, stable_subject_card) else {
                return;
            };
            let stack_before = game.parked_replacement.len();
            let outcome = run_candidate_kind_inner(
                game,
                &candidate_kind,
                source_card,
                source_permanent,
                controller,
                subject,
                cause,
                original_destination,
            );

            // Phase C §4.3: if the process parked a selection, leave
            // `replacement_pending_outcome` UNSET — the post-callback drain hook
            // (Task 7) reads `parked_replacement.outcome` instead. Writing
            // `Some(outcome)` here (where `outcome == ReplacementOutcome::None`
            // because the post-process hook returned `None`) would leak a stale
            // value that other consumers (e.g. `OptionResolutionPhase::Disposing`
            // in `effect_queue.rs`, which `take()`s the slot and treats `None`
            // as "decline → original event proceeds") misinterpret.
            // Order matters: parked-check BEFORE the slot write.
            // This accept's own park (if any) sits at `stack_before`; entries a
            // nested event pushed during the process may sit above it.
            let current_accept_parked =
                game.parked_replacement
                    .get(stack_before)
                    .is_some_and(|parked| {
                        parked.subject == subject
                            && parked.cause == cause
                            && parked.original_destination == original_destination
                            && parked.source_card == source_card
                            && parked.source_permanent == source_permanent
                            && parked.controller == controller
                    });
            if current_accept_parked {
                return;
            }
            let has_unrelated_parked_replacement = !game.parked_replacement.is_empty();

            let Some(subject) = resolve_subject_card(game, subject, stable_subject_card) else {
                return;
            };
            game.replacement_pending_outcome = Some(outcome);

            // §7.5: mark this as a callback-commit continuation so the fired-set
            // from the original call chain survives the zone-mover re-entry.
            // `run_commit_with_flag` is panic-safe — if anything in the commit
            // body panics, the flag is restored before the unwind propagates.
            // An accepted candidate whose process left the outcome at `None`
            // (a non-replacing rider like <Decode>, or a whiffed process) commits
            // in DECLINED mode — the event proceeds unchanged, so the remaining
            // Would* windows must still dispatch.
            run_commit_with_flag(game, outcome != ReplacementOutcome::None, None, |game| {
                commit_deferred_outcome(
                    game,
                    subject,
                    cause,
                    event_cause_override,
                    original_destination,
                    outcome,
                );
            });
            if has_unrelated_parked_replacement {
                game.replacement_pending_outcome = None;
            }
            if outcome != ReplacementOutcome::None
                && game.pending_selection.is_none()
                && game.parked_replacement.is_empty()
            {
                game.run_state_based_rules_check();
            }
        });
    })
}

/// Build the decline-side callback for an optional replacement. The caller's
/// fire-site already early-returned when the selection installed, so we must
/// now commit the ORIGINAL event (what was about to happen before the
/// replacement was offered) using `original_destination` as a routing hint.
/// Leaves `replacement_pending_outcome` at `None` per prior behavior.
fn make_decline_callback(
    deletion_receipt: Option<u64>,
    subject: ReplacementSubject,
    stable_subject_card: Option<(PlayerId, CardHandle, u64)>,
    cause: ReplacementCause,
    event_cause_override: Option<crate::trigger_context::EventCause>,
    original_destination: Option<Zone>,
) -> crate::selection::DeclineCallback {
    Box::new(move |game: &mut crate::game::Game| {
        game.with_deletion_receipt(deletion_receipt, |game| {
            let Some(subject) = resolve_subject_card(game, subject, stable_subject_card) else {
                return;
            };
            // Decline → outcome stays None → commit the original event.
            // §7.5: mark this as a callback-commit continuation so the fired-set
            // from the original call chain survives the zone-mover re-entry.
            // DECLINED mode (`fired = false`): the not-yet-offered Would* windows
            // of the same event must still dispatch during the commit.
            // `run_commit_with_flag` is panic-safe — if anything in the commit
            // body panics, the flag is restored before the unwind propagates.
            run_commit_with_flag(game, false, None, |game| {
                commit_deferred_outcome(
                    game,
                    subject,
                    cause,
                    event_cause_override,
                    original_destination,
                    ReplacementOutcome::None,
                );
            });
        });
    })
}

pub(crate) fn run_optional_replacement_step(
    game: &mut crate::game::Game,
    state: OptionalReplacementState,
    action: u16,
    is_pass: bool,
) {
    if state.window.is_some() {
        run_window_step(game, state, action, is_pass);
        return;
    }
    game.with_deletion_receipt(state.deletion_receipt, |game| {
        run_optional_replacement_step_scoped(game, state, is_pass)
    });
}
fn run_optional_replacement_step_scoped(
    game: &mut crate::game::Game,
    mut state: OptionalReplacementState,
    is_pass: bool,
) {
    let Some(subject) = resolve_subject_card(game, state.subject, state.stable_subject_card) else {
        return;
    };
    state.subject = subject;
    if is_pass {
        // DECLINED mode — see `make_decline_callback`.
        run_commit_with_flag(game, false, None, |game| {
            commit_deferred_outcome(
                game,
                state.subject,
                state.cause,
                state.event_cause_override,
                state.original_destination,
                ReplacementOutcome::None,
            );
        });
        return;
    }

    let stack_before = game.parked_replacement.len();
    let outcome = run_candidate_kind_inner(
        game,
        &state.candidate_kind,
        state.source_card,
        state.source_permanent,
        state.controller,
        state.subject,
        state.cause,
        state.original_destination,
    );

    let current_accept_parked = game
        .parked_replacement
        .get(stack_before)
        .is_some_and(|parked| {
            parked.subject == state.subject
                && parked.cause == state.cause
                && parked.original_destination == state.original_destination
                && parked.source_card == state.source_card
                && parked.source_permanent == state.source_permanent
                && parked.controller == state.controller
        });
    if current_accept_parked {
        // The accepted window's park was created here, after the original
        // `try_replace_impl` frame unwound, so nothing stamped its window.
        // Stamp it: the drain commits with it as the commit key, so an
        // accepted replacement whose outcome ends up `None` (e.g. <Guard>
        // whose cost deletion was prevented) is not re-offered for the same
        // event (rule 15-8-5-4 — an activated effect is spent).
        if let Some(parked) = game.parked_replacement.get_mut(stack_before) {
            if parked.timing.is_none() {
                parked.timing = Some(state.timing);
            }
        }
        return;
    }
    let has_unrelated_parked_replacement = !game.parked_replacement.is_empty();

    let Some(subject) = resolve_subject_card(game, state.subject, state.stable_subject_card) else {
        return;
    };
    state.subject = subject;
    game.replacement_pending_outcome = Some(outcome);
    // Accepted-but-non-replacing (outcome `None`) commits in DECLINED mode —
    // see `make_accept_callback`.
    run_commit_with_flag(
        game,
        outcome != ReplacementOutcome::None,
        // Accepted but non-replacing: this commit must not re-offer its own window.
        Some((state.timing, state.subject)),
        |game| {
            commit_deferred_outcome(
                game,
                state.subject,
                state.cause,
                state.event_cause_override,
                state.original_destination,
                outcome,
            );
        },
    );
    if has_unrelated_parked_replacement {
        game.replacement_pending_outcome = None;
    }
    if outcome != ReplacementOutcome::None
        && game.pending_selection.is_none()
        && game.parked_replacement.is_empty()
    {
        game.run_state_based_rules_check();
    }
}

/// Commit a `ReplacementOutcome` at the appropriate fire-site now that the
/// optional-selection has resolved and the original fire-site call has
/// unwound. Dispatches on (`subject`, `original_destination`) to pick the
/// right commit path; a no-op outcome for the None case routes through the
/// original event (e.g. actual deletion) so the decline path behaves as if
/// no replacement was in scope at all.
///
/// This bridges the "optional replacement vs synchronous fire-site" gap
/// introduced in Task 3/4 without modifying those fire-sites directly.
fn commit_deferred_outcome(
    game: &mut crate::game::Game,
    subject: ReplacementSubject,
    cause: ReplacementCause,
    event_cause_override: Option<crate::trigger_context::EventCause>,
    original_destination: Option<Zone>,
    outcome: ReplacementOutcome,
) {
    if original_destination == Some(Zone::Trash) && game.resume_security_trash(subject, outcome) {
        game.replacement_pending_outcome = None;
        return;
    }
    if original_destination == Some(Zone::Security)
        && game.resume_security_move(subject, cause, outcome)
    {
        game.replacement_pending_outcome = None;
        return;
    }
    if original_destination.is_none() && game.resume_field_top_source_move(subject, cause, outcome)
    {
        game.replacement_pending_outcome = None;
        return;
    }
    // TODO(phase-7-followup): parallel commit logic. The outcome-commit arms
    // here MUST stay in sync with the synchronous commit arms in each fire-site
    // (combat.rs::delete_permanent_with_cause,
    // game_actions.rs::{return_to_hand, return_to_deck, place_on_security},
    // effect_context::{draw, de_digivolve, trash_*}). If a fire-site adds a
    // new outcome variant or new destination Zone, update here too.
    // Only Permanent subjects with a known original_destination have a
    // known fire-site to re-enter. Other subject kinds (Card-in-zone,
    // Player) currently cover trash-by-effect / draw — those fire-sites
    // apply the outcome synchronously and don't use optional replacements
    // in v1.
    if original_destination.is_none()
        && cause == ReplacementCause::Battle
        && game.pending_attack.is_some()
    {
        match outcome {
            ReplacementOutcome::None | ReplacementOutcome::CustomHandled => {}
            ReplacementOutcome::Cancelled => {
                if let Some(pa) = game.pending_attack.as_mut() {
                    pa.cancelled = true;
                }
            }
            ReplacementOutcome::Substituted(new_subject) => {
                let is_attacker_subject = game
                    .pending_attack
                    .as_ref()
                    .map(|pa| subject == ReplacementSubject::Permanent(pa.attacker))
                    .unwrap_or(false);
                if is_attacker_subject {
                    debug_assert!(
                        false,
                        "WhenWouldAttack Substituted outcome not supported in v1; \
                         use WhenWouldBeAttackTarget for attack redirects"
                    );
                } else {
                    let new_target = match new_subject {
                        ReplacementSubject::Permanent(h) => crate::AttackTarget::Digimon(h),
                        ReplacementSubject::Player(pid) => crate::AttackTarget::Player(pid),
                        ReplacementSubject::Card(_, _) => {
                            debug_assert!(
                                false,
                                "Attack target substitution does not accept Card subjects"
                            );
                            game.replacement_pending_outcome = None;
                            return;
                        }
                    };
                    game.apply_attack_target_substitution(new_target);
                }
            }
            ReplacementOutcome::Redirected(_) => {
                debug_assert!(
                    false,
                    "Battle replacement Redirected outcome is not meaningful for attack shape"
                );
            }
        }
        game.replacement_pending_outcome = None;
        return;
    }

    if original_destination == Some(Zone::BattleArea) {
        match subject {
            ReplacementSubject::Card(card, Zone::Hand)
                if game
                    .pending_would_play_resume
                    .as_ref()
                    .is_some_and(|resume| resume.card == card) =>
            {
                game.commit_pending_would_play(outcome);
                game.replacement_pending_outcome = None;
                return;
            }
            ReplacementSubject::Card(card, Zone::Reveal)
                if game
                    .pending_would_link_resume
                    .as_ref()
                    .is_some_and(|resume| resume.card == card) =>
            {
                game.commit_pending_would_link(outcome);
                game.replacement_pending_outcome = None;
                return;
            }
            // A player-declared Digimon-link's `WhenWouldLink` window: the
            // subject zone is the linking card's ORIGIN (battle area for a
            // standing Digimon, hand for a from-hand link), so both arms park
            // on the same continuation. The `pending_digimon_link` guard is what
            // keeps the hand arm from shadowing the would-play resume above.
            ReplacementSubject::Card(card, Zone::BattleArea)
            | ReplacementSubject::Card(card, Zone::Hand)
                if game
                    .pending_digimon_link
                    .as_ref()
                    .is_some_and(|resume| resume.card == card) =>
            {
                game.commit_digimon_link(outcome);
                game.replacement_pending_outcome = None;
                return;
            }
            ReplacementSubject::Card(card, _)
                if game
                    .pending_effect_link_would
                    .as_ref()
                    .is_some_and(|resume| resume.resume.card == card) =>
            {
                crate::dsl_cards::step::link_cards::commit_effect_link_would(game, outcome);
                game.replacement_pending_outcome = None;
                return;
            }
            ReplacementSubject::Permanent(perm)
                if game
                    .pending_would_digivolve_resume
                    .as_ref()
                    .is_some_and(|resume| {
                        resume.window_started
                            && game.replacement_commit_key.is_some_and(|(timing, _)| {
                                timing == EffectTiming::WhenPermanentWouldDigivolve
                            })
                            && game.resolve_digivolve_host_identity(
                                resume.player,
                                resume.host_identity,
                            ) == Some(perm)
                    }) =>
            {
                game.commit_pending_would_digivolve(outcome);
                game.replacement_pending_outcome = None;
                return;
            }
            _ => {}
        }
    }

    if original_destination == Some(Zone::Trash) {
        if let ReplacementSubject::Card(card, Zone::Security) = subject {
            if game.security_resolution.as_ref().is_some_and(|state| {
                state.revealed_card == card
                    && game
                        .pending_security
                        .as_ref()
                        .is_some_and(|pending| pending.card.handle() == card)
            }) {
                game.commit_pending_security_loss_replacement(outcome);
                game.replacement_pending_outcome = None;
                return;
            }
        }
    }

    let perm = match subject {
        ReplacementSubject::Permanent(h) => h,
        other => {
            // v1 commit_deferred_outcome only handles Permanent subjects.
            // Card/Player optional replacements either (a) have a fire-site
            // that re-enters via a parked state machine (Phase 8 Task 6's
            // Option-dispose flow parks `pending_option` in `Disposing`
            // and re-dispatches from `advance_pending_option`), or (b)
            // have no optional-replacement pathway in v1 (draw, trash-by-
            // effect are mandatory-only today). If neither applies, the
            // outcome is silently dropped — that would be a correctness
            // bug. The debug_assert catches unexpected callers in dev.
            debug_assert!(
                game.pending_option.is_some(),
                "commit_deferred_outcome called with non-Permanent subject ({other:?}); \
                 fire-site must implement its own deferred commit path (or \
                 park a pending_* slot that re-dispatches)"
            );
            let _ = other;
            return;
        }
    };
    let Some(dest) = original_destination else {
        return;
    };

    match (dest, outcome) {
        // Deletion path — original_destination == Trash.
        (Zone::Trash, ReplacementOutcome::None) => {
            // Decline / no-op path for a deletion: the offered window was
            // declined (or its process left the event unchanged — a
            // non-replacing rider like <Decode>), which does NOT consume the
            // deletion (rule 15-8-5-4: only the already ACTIVATED immediate
            // effect is spent). When a deletion-window stage was never
            // offered for this subject in the current chain (e.g.
            // `WhenWouldBeDeleted` after a declined stage-1
            // `WhenWouldLeaveBattleArea`), re-enter the windowed deletion
            // flow so the remaining stage still dispatches — declined
            // <Decode> must not eat <Evade>. The fired-set preserved by
            // `in_replacement_commit` (DECLINED mode: exact
            // `(timing, subject)` keys) blocks the already-offered timings,
            // so the declined prompt cannot re-offer and the recursion is
            // bounded by the number of deletion stages.
            //
            // When every stage has already been offered, take the terminal
            // no-replace commit exactly as before. Stage list must stay in
            // sync with `Game::run_deletion_batch_stages`.
            //
            // Either way the original deletion cause is re-established
            // around the commit so OnDeletion `event_cause` predicates
            // still see it — the synchronous fire-site already restored
            // `current_deletion_cause` to `None` when it early-returned on
            // selection install.
            let deletion_stages = [
                EffectTiming::WhenWouldLeaveBattleArea,
                EffectTiming::WhenWouldBeDeleted,
            ];
            let all_stages_offered = subject_identity(game, subject).is_some_and(|identity| {
                deletion_stages.iter().all(|t| game.replacement_fired.contains(&(*t, identity)))
            });
            if all_stages_offered {
                commit_permanent_deletion_no_replace(game, perm, cause, event_cause_override);
            } else {
                let prior_override = game.current_deletion_event_cause_override;
                game.current_deletion_event_cause_override = event_cause_override;
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    game.delete_permanents_batch_with_receipt(
                        vec![perm],
                        cause,
                        game.current_deletion_receipt,
                    );
                }));
                game.current_deletion_event_cause_override = prior_override;
                if let Err(payload) = result {
                    std::panic::resume_unwind(payload);
                }
            }
        }
        (Zone::Trash, ReplacementOutcome::Cancelled | ReplacementOutcome::CustomHandled) => {
            // Already handled by process — nothing to do.
        }
        (Zone::Trash, ReplacementOutcome::Redirected(Zone::Deck)) => {
            game.return_to_deck(perm, crate::enums::StackPosition::Bottom);
        }
        (Zone::Trash, ReplacementOutcome::Redirected(Zone::Hand)) => {
            let _ = game.return_to_hand(perm);
        }
        (Zone::Trash, ReplacementOutcome::Redirected(_)) => {}
        (Zone::Trash, ReplacementOutcome::Substituted(ReplacementSubject::Permanent(other))) => {
            game.delete_permanents_batch_with_receipt(
                vec![other],
                cause,
                game.current_deletion_receipt,
            );
        }
        (Zone::Trash, ReplacementOutcome::Substituted(_)) => {}

        // Return-to-hand path.
        (Zone::Hand, ReplacementOutcome::None) => {
            let _ = game.return_to_hand(perm);
        }
        (Zone::Hand, ReplacementOutcome::Cancelled | ReplacementOutcome::CustomHandled) => {}
        (Zone::Hand, ReplacementOutcome::Redirected(Zone::Deck)) => {
            game.return_to_deck(perm, crate::enums::StackPosition::Bottom);
        }
        (Zone::Hand, ReplacementOutcome::Redirected(Zone::Trash)) => {
            game.delete_permanent_with_cause(perm, cause);
        }
        (Zone::Hand, ReplacementOutcome::Redirected(Zone::Hand)) => {
            // Redirect-to-Hand when already going to Hand: redundant in terms
            // of final destination but we still must commit the move, since
            // the original fire-site unwound on selection-install.
            //
            // Post-§7.5 guard: safe to call `return_to_hand` directly — the
            // once-per-event guard prevents `WhenWouldBeReturnedToHand` from
            // re-firing for the same subject within this call chain.
            let _ = game.return_to_hand(perm);
        }
        (Zone::Hand, ReplacementOutcome::Redirected(_)) => {}
        (Zone::Hand, ReplacementOutcome::Substituted(ReplacementSubject::Permanent(other))) => {
            let _ = game.return_to_hand(other);
        }
        (Zone::Hand, ReplacementOutcome::Substituted(_)) => {}

        // Return-to-deck path.
        (Zone::Deck, ReplacementOutcome::None) => {
            game.return_to_deck(perm, crate::enums::StackPosition::Bottom);
        }
        (Zone::Deck, ReplacementOutcome::Cancelled | ReplacementOutcome::CustomHandled) => {}
        (Zone::Deck, ReplacementOutcome::Redirected(Zone::Hand)) => {
            let _ = game.return_to_hand(perm);
        }
        (Zone::Deck, ReplacementOutcome::Redirected(Zone::Trash)) => {
            game.delete_permanent_with_cause(perm, cause);
        }
        (Zone::Deck, ReplacementOutcome::Redirected(_)) => {}
        (Zone::Deck, ReplacementOutcome::Substituted(ReplacementSubject::Permanent(other))) => {
            game.return_to_deck(other, crate::enums::StackPosition::Bottom);
        }
        (Zone::Deck, ReplacementOutcome::Substituted(_)) => {}

        // Other destinations (BattleArea, Security, …) — not produced by
        // any current fire-site for Permanent subjects.
        _ => {}
    }
}

/// Commit a permanent's deletion without re-running the replacement window.
/// Mirrors the post-replacement arm of `Game::delete_permanent_with_cause`
/// (OnDeletion → finalize: linked-card cascade, `delete_permanent`, modifier
/// cleanup, post-deletion replays drain, OnAnyDeletion) but bypasses
/// `try_replace` because the replacement window has already been offered
/// and declined.
///
/// `cause` / `event_cause_override` are the original deletion cause carried
/// from the synchronous fire-site. The fire-site
/// (`delete_permanent_with_cause`) only set `current_deletion_cause` around
/// its *own* synchronous `commit_permanent_deletion`; when an optional
/// `WhenWouldBeDeleted` replacement parks a selection it early-returns and
/// restores the slot to `None`, so this deferred-decline path must
/// re-establish it (mirroring `combat.rs::delete_permanent_with_cause`'s
/// save/restore) for `event_cause` predicates / `OnAnyDeletion` snapshots.
fn commit_permanent_deletion_no_replace(
    game: &mut crate::game::Game,
    handle: PermanentHandle,
    cause: ReplacementCause,
    event_cause_override: Option<crate::trigger_context::EventCause>,
) {
    // Re-establish the event cause override so OnDeletion handlers see the
    // original deletion cause. The deletion-cause save/restore is handled
    // inside `Game::commit_post_replacement_single`.
    let prior_override = game.current_deletion_event_cause_override;
    game.current_deletion_event_cause_override = event_cause_override;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // Route the deferred-decline path through the batched flow's
        // post-replacement helper so trash-before-OnDeletion semantics
        // hold uniformly. The replacement window was already offered (and
        // declined) at this point; the helper skips stages 1+2 and runs
        // snapshot → trash → OnDeletion → OnAnyDeletion.
        game.commit_post_replacement_single(handle, cause);
    }));
    game.current_deletion_event_cause_override = prior_override;
    if let Err(payload) = result {
        std::panic::resume_unwind(payload);
    }
}

include!("replacement_window.rs");
include!("replacement_deletion_batch.rs");

include!("replacement_departure_batch.rs");
