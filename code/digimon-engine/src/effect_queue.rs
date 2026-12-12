//! Triggered-effect queue + drainer.
//!
//! When one or more effects fire at the same timing window (OnPlay, OnAttack,
//! OnDeletion, EndOfYourTurn, ...), `enqueue_triggered` collects them into
//! `Game.effect_queue`, then `drain_effect_queue` resolves them one at a
//! time.
//!
//! Ordering rules (per Digimon TCG, confirmed against DCGO):
//! - The **turn player** resolves all of their queued triggers before the
//!   non-turn-player resolves any of theirs.
//! - Within a single controller's bundle, **the controller picks the
//!   order**. If only one effect is queued for them, it auto-fires; if
//!   multiple are queued, a `TriggerOrder` selection prompts for order.
//! - Optional triggers may be declined individually. When the remaining
//!   triggers for the current chooser are all optional, the prompt carries
//!   a PASS bit that declines **all of them at once**.
//!
//! §18-3 infinite loops: before each resolution step the drainer records a
//! loop signature (`Game::watch_for_infinite_loop`, `game::infinite_loop`);
//! the same state recurring `LOOP_SIGNATURE_REPEATS` times with no
//! declinable decision in between (a forced pick does not count) ends the
//! game in the §18-3-2 draw. A loop with an
//! optional decision in it repeats for as long as its owner keeps accepting
//! (§18-3-3-3, ruling W10). `MAX_CHAIN_DEPTH` is a far backstop behind the
//! signature watch that ends in the same draw; nothing is ever silently
//! cleared.

use crate::action::space::{
    BREEDING_TARGET, HAND_EFFECT_END, HAND_EFFECT_START, HAND_MAIN_LIMIT, PASS, REPLACEMENT_ACCEPT,
};
use crate::card_source::CardHandle;
#[cfg(test)]
#[path = "effect_queue/selection_result_guard_tests.rs"]
mod selection_result_guard_tests;
#[cfg(test)]
#[path = "effect_queue/granted_dispatch_guard_tests.rs"]
mod granted_dispatch_guard_tests;
#[cfg(test)]
#[path = "effect_queue/simultaneous_guard_tests.rs"]
mod simultaneous_guard_tests;
use crate::effect::ReFireableEffect;
use crate::effect_context::{EffectContext, EffectReadContext};
use crate::enums::{
    CardKind, DelayTrigger, EffectSourceKind, EffectTiming, GamePhase, ModifierType, PlayerId,
};
use crate::game::{DelayedOptionLifecycleResume, DelayedOptionLifecycleResumeKind, Game};
use crate::permanent::{OptionState, PermanentHandle};
use crate::replacement::ReplacementCause;
use crate::selection::{
    DeclineCallback, EffectChoiceEntry, PendingEffectSecurityRemoval, PendingPayCostEffect,
    PendingSecurity, PendingSelection, QueuedEffect, SecurityRemovalDestination, SelectionKind,
    TriggerSource,
};
use crate::trigger_context::TriggerContext;

/// Far backstop behind the §18-3 loop-signature watch: a chain that resolves
/// this many entries with no player decision in between, without ever
/// repeating a state, is treated as an infinite loop nobody can stop and ends
/// in the §18-3-2 draw (`GameEvent::InfiniteLoop`, `GameOver { winner: None }`).
/// It is never a silent clear. Long but finite chains (a deck's worth of
/// chained triggers) stay far below it.
pub const MAX_CHAIN_DEPTH: u16 = 10_000;

/// Outcome of [`Game::install_single_trigger_optional_gate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OptionalGate {
    /// No decision to park: the caller runs the effect now.
    NotNeeded,
    /// An accept / decline prompt is parked for the effect's controller.
    Parked,
}

/// The "you may" prompt shape a lone optional effect parks before its body
/// (see [`Game::single_trigger_optional_prompt`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SingleTriggerOptionalPrompt {
    /// Decline the activation cost before it is paid (§15-7-2).
    PreCost,
    /// Accept / decline before a body whose first step is mandatory.
    Outer,
}

/// Which clause-level gate of a queued entry to evaluate.
#[derive(Clone, Copy, PartialEq, Eq)]
enum QueuedGate {
    /// `Effect::condition`: read when the effect activates (processing
    /// conditions, plus the folded-in trigger qualifier, §15-4-4-5).
    Condition,
    /// `Effect::trigger_qualifier`: decided when the event triggers the
    /// effect (§15-8-3-1 / §15-8-3-4).
    TriggerQualifier,
}

/// RAII guard that installs a `TriggerContext` onto `Game.current_trigger_context`
/// for the lifetime of the guard and restores the previous value on drop —
/// including on panic. Used to evaluate a triggered effect's condition with the
/// queued effect's trigger context outside the normal `run_queued_effect`
/// drain path (e.g. the pre-cost-prompt decision in `drain_effect_queue`).
///
/// The guard borrows `&mut Game` for its whole lifetime, so callers reach the
/// game through `guard.game` while the trigger context is installed. The
/// previous value is restored on `Drop`, so an early return or panic during
/// condition evaluation cannot leak the temporary context.
struct TriggerContextGuard<'g> {
    game: &'g mut Game,
    previous: Option<TriggerContext>,
}

impl<'g> TriggerContextGuard<'g> {
    /// Install `trigger_context`, saving whatever was there before.
    fn install(game: &'g mut Game, trigger_context: Option<TriggerContext>) -> Self {
        let previous = game.current_trigger_context.take();
        game.current_trigger_context = trigger_context;
        Self { game, previous }
    }
}

impl Drop for TriggerContextGuard<'_> {
    fn drop(&mut self) {
        self.game.current_trigger_context = self.previous.take();
    }
}

fn source_kind_for_card_kind(kind: CardKind) -> EffectSourceKind {
    EffectSourceKind::for_card_kind(kind)
}

fn security_activation_blocked_for_timing(
    game: &Game,
    player: PlayerId,
    timing: EffectTiming,
) -> bool {
    matches!(timing, EffectTiming::SecuritySkill)
        && game
            .modifiers
            .player_has(player, ModifierType::CannotActivateSecurityEffects)
}

/// BT20-015's inherited restriction follows the actual checking Digimon;
/// it is not a defender-wide prohibition. Consult at collection and again
/// before activation, since an earlier Security clause may change a live aura.
/// Never consult while resuming an already activated body's process tail.
fn checked_option_security_activation_blocked(
    game: &mut Game,
    player: PlayerId,
    timing: EffectTiming,
    card: CardHandle,
) -> bool {
    if timing != EffectTiming::SecuritySkill {
        return false;
    }
    let Some((attacker, card_kind)) = game.security_resolution.as_ref().and_then(|state| {
        (state.phase == crate::selection::SecurityPhase::SecuritySkillDrain
            && state.defender == player
            && state.revealed_card == card)
            .then_some(state.attacker.map(|a| (a, state.card_kind)))
            .flatten()
    }) else {
        return false;
    };
    // An earlier clause may move the checked card out of pending_security.
    // The active resolution above still identifies its queued Security clauses.
    if game.player(attacker.player).battle_area.get(attacker.index as usize).is_none() {
        return false;
    }
    game.tick_declarative_effects();
    game.modifiers.has(attacker, ModifierType::DoesNotActivateSecurityEffects)
        || (card_kind == CardKind::Option
            && game.modifiers.has(attacker, ModifierType::DoesNotActivateOptionSecurityEffects))
}

fn permanent_activation_blocked_for_timing(
    game: &Game,
    handle: PermanentHandle,
    timing: EffectTiming,
) -> bool {
    // ── Per-timing player-scoped/permanent-scoped category gates ──
    let category_block = match timing {
        EffectTiming::OnPlay => game
            .modifiers
            .has(handle, ModifierType::CannotActivateOnPlayEffects),
        EffectTiming::WhenDigivolving => game
            .modifiers
            .has(handle, ModifierType::CannotActivateWhenDigivolvingEffects),
        EffectTiming::WhenAttacking => game
            .modifiers
            .has(handle, ModifierType::CannotActivateWhenAttackingEffects),
        _ => false,
    };
    if category_block {
        return true;
    }

    // ── DisableEffect timing-suppression ──
    // Track C taxonomy (2026-05-06): a permanent-scoped
    // `ModifierType::DisableEffect` entry whose `disable_effect_timing`
    // matches the firing timing suppresses that timing only on this
    // permanent. Other timings on the same permanent fire normally.
    // Mirrors DCGO `DisableEffectClass.cs`. Used by the TS Olympos
    // timing-suppression slice (see RUST_ENGINE_API.md "Modifier
    // consult-site checklist").
    if game.modifiers.is_timing_disabled(handle, timing) {
        return true;
    }

    false
}

impl Game {
    /// Stamp before entering Security: otherwise its derived events would be
    /// incorrectly merged with the older reveal/removal occurrence.
    pub(crate) fn stamp_unstamped_trigger_batch(&mut self) {
        if self.effect_queue.iter().any(|qe| qe.trigger_batch == 0) {
            self.trigger_batch_seq = self.trigger_batch_seq.wrapping_add(1).max(1);
            let batch = self.trigger_batch_seq;
            for qe in &mut self.effect_queue {
                if qe.trigger_batch == 0 {
                    qe.trigger_batch = batch;
                }
            }
        }
    }

    /// Mark the entries one security check just collected (`start..`) as
    /// captured at the check (§13-1-8-2, Q6813), without evaluating their
    /// processing condition. Their trigger qualifiers -- for the check
    /// timings this includes the lowered turn / "this Digimon checks" gates
    /// (`lower_triggered`) -- were already decided by `enqueue_triggered`
    /// (`discard_entries_not_triggered`, §15-8-3-1 / §15-8-3-4). A captured
    /// entry is cancelled for good when its source leaves its area
    /// (`security_check_source_invalidated`) or, for a face (non-inherited)
    /// effect, when the face it was captured on is replaced
    /// (`security_check_face_generation`). The capture is stamped as one
    /// trigger batch, so it pools as one simultaneous set (§15-4-3-2).
    pub(crate) fn freeze_security_check_entries(&mut self, start: usize) {
        for qe in self.effect_queue.iter_mut().skip(start) {
            let ctx = qe.trigger_context.get_or_insert_with(Default::default);
            ctx.captured_security_check = true;
            // Inherited entries remain live through ordinary digivolution;
            // face entries cannot regain a lost incarnation.
            if !qe.allow_below_top_liveness && qe.granted_effect_id.is_none() {
                ctx.security_check_face_generation = qe.source_permanent.and_then(|h| {
                    self.players[h.player as usize]
                        .battle_area
                        .get(h.index as usize)
                        .filter(|perm| perm.top_card().handle() == qe.source_card)
                        .map(|perm| perm.face_generation)
                });
            }
        }
        self.stamp_unstamped_trigger_batch();
    }

    /// Merge snapshot grants with source-independent duration grants. The latter
    /// are evaluated in the original grantor's context, against the current board.
    fn granted_entries_for_carrier(
        &self,
        handle: PermanentHandle,
        timing: EffectTiming,
    ) -> Vec<(u64, CardHandle, PlayerId, crate::enums::EffectSourceKind, Option<(PlayerId,u64)>)> {
        let mut entries: Vec<_> = self.modifiers
            .granted_triggered_entries_for_timing(handle,timing).into_iter()
            .map(|entry|(entry.body_id,entry.source_card,entry.source_player,entry.source_kind,entry.source_identity))
            .collect();
        for entry in &self.modifiers.dynamic_triggered {
            let grant = &entry.grant;
            if grant.timing != timing {
                continue;
            }
            // Resolve the original card by identity, never retain a mutable
            // battle-area index which could later refer to another permanent.
            let source_permanent = grant.source_identity.and_then(|identity|
                self.resolve_source_move_anchor(identity, false)
                    .or_else(|| self.resolve_source_move_anchor(identity, true)));
            let rctx = crate::effect_context::EffectReadContext::new_with_source_kind(
                self,
                grant.source_card,
                source_permanent,
                entry.source_kind,
                grant.source_player,
            );
            crate::determinize::context_guard::check(self, "dynamic_grant_predicate");
            if (entry.predicate)(&rctx, handle) {
                entries.push((
                    grant.body_id,
                    grant.source_card,
                    grant.source_player,
                    entry.source_kind,
                    grant.source_identity,
                ));
            }
        }
        entries
    }

    // ─── Public API ─────────────────────────────────────────────────

    /// Resolve the effect list a `QueuedEffect` indexes with its
    /// `effect_slot`. Ordinary entries read the card's registry + synthesized
    /// effects; `G-ENGINE-AURA-GRANT-NO-TRIGGER` entries
    /// (`keyword_effect.is_some()`) re-synthesize the keyword's auto-effects
    /// instead, because an aura-granted keyword lives on the RECIPIENT's
    /// modifier registry and appears in no card's effect list.
    fn effects_for_queued(
        &self,
        qe: &QueuedEffect,
    ) -> Option<std::sync::Arc<Vec<crate::effect::Effect>>> {
        // Pending processing (§18-1-2) carries its own body and has no
        // `Effect` in any card's list; slot 0 of the source card is NOT it.
        if qe.pending_processing.is_some() {
            return None;
        }
        match qe.keyword_effect {
            Some(keyword) => Some(std::sync::Arc::new(
                crate::cards::keyword_effects::keyword_to_auto_effect(keyword, qe.source_card),
            )),
            None => self.effects_for_card(&qe.card_id, qe.source_card),
        }
    }

    fn queued_refired_effect(&mut self, effect: ReFireableEffect) -> QueuedEffect {
        let is_turn_player = effect.controller == self.turn_player();
        // §15-15-7-4 (Ver. 4.3): the refired effect keeps its own optional
        // processing condition even when the effect activating it is
        // mandatory, so the queued entry carries the borrowed effect's
        // optionality (its decision gate, and the §15-7-4 drop of an
        // unpayable condition in `run_queued_effect_inner`, key on it).
        let is_optional = self
            .effects_for_card(&effect.card_id, effect.source_card)
            .and_then(|effects| {
                effects
                    .get(effect.effect_id as usize)
                    .map(|effect| effect.optional)
            })
            .unwrap_or(false);
        // The refired effect is run directly (not through
        // `push_effect_with_identity`), so capture the borrowed-from
        // permanent's identity here: "this Digimon" in the refired body
        // (`is_source`, source-carrier rebinding) must still resolve to the
        // Digimon the effect was borrowed from, not to nothing.
        let source_identity = Some(self.source_move_anchor(effect.source));
        let allow_below_top_liveness = self.top_card_handle(effect.source)
            != Some(effect.source_card)
            && (effect.timing == EffectTiming::OnDeletion
                || self.is_adopted_source_card(effect.source, effect.source_card));
        QueuedEffect {
            source_identity,
            source_card: effect.source_card,
            source_permanent: Some(effect.source),
            source_kind: effect.source_kind,
            attribution_source_card: effect.attribution_source_card,
            attribution_source_kind: effect.attribution_source_kind,
            bypass_once_per_turn: effect.bypass_once_per_turn,
            controller: effect.controller,
            timing: effect.timing,
            trigger_context: None,
            effect_slot: effect.effect_id,
            is_optional,
            is_turn_player,
            card_id: effect.card_id,
            allow_below_top_liveness,
            dna_origin_context: None,
            granted_effect_id: None,
            keyword_effect: None,
            trigger_batch: 0,
            pending_processing: None,
            trash_zone_generation: None,
        }
    }

    /// Run a refired effect ("activate … as an effect of this Digimon").
    ///
    /// §15-15-7-4 (Ver. 4.3) "Even if the effect activating another effect is
    /// mandatory, the player can still choose whether or not to processes
    /// that other effect's optional processing conditions." The refired
    /// effect passes through the same optional-decision gate as a lone
    /// queued trigger ([`Self::install_single_trigger_optional_gate`]): when
    /// it parks, the decision belongs to the refired effect's controller (the
    /// refiring effect's controller), ACCEPT runs it through
    /// `run_queued_effect` with its `bypass_once_per_turn` and attribution
    /// stamping intact (the parked `QueuedEffect` carries both), and a decline
    /// drops it alone -- the invoking effect's remaining steps compose onto
    /// the parked frame and run either way. An unpayable condition (§15-7-4)
    /// is not offered and the effect is dropped as if declined.
    /// G-ENGINE-REFIRED-EFFECT-SKIPS-OPTIONAL-DECISION.
    pub(crate) fn run_refired_effect(&mut self, effect: ReFireableEffect) {
        let qe = self.queued_refired_effect(effect);
        if self.install_single_trigger_optional_gate(&qe) == OptionalGate::Parked {
            // Not a triggered effect: word the prompt for the activated one.
            if let Some(sel) = self.pending_selection.as_mut() {
                sel.prompt = format!(
                    "You may process {}'s effect activated as an effect of this Digimon",
                    qe.card_id
                );
            }
            return;
        }
        self.run_queued_effect(qe);
    }

    pub(crate) fn install_refire_effect_selection(
        &mut self,
        chooser: PlayerId,
        effects: Vec<ReFireableEffect>,
        optional: bool,
    ) {
        if effects.is_empty() {
            return;
        }

        let capped = effects.len().min(HAND_MAIN_LIMIT);
        let mut valid_action_ids: Vec<u16> = Vec::with_capacity(capped);
        let mut choices: Vec<EffectChoiceEntry> = Vec::with_capacity(capped);
        for (pos, effect) in effects.iter().take(capped).enumerate() {
            let action_id = HAND_EFFECT_START + pos as u16;
            let observation_metadata = self
                .effects_for_card(&effect.card_id, effect.source_card)
                .and_then(|effects| {
                    effects
                        .get(effect.effect_id as usize)
                        .map(|effect| effect.observation_metadata)
                })
                .unwrap_or_default();
            valid_action_ids.push(action_id);
            choices.push(EffectChoiceEntry {
                count_choice: None,
                label: format!("{} {}", effect.card_id, effect.timing_key),
                action_id,
                source_card: Some(effect.source_card),
                source_kind: Some(effect.source_kind),
                timing: Some(effect.timing),
                is_optional: optional,
                keyword: None,
                observation_metadata,
            });
        }

        let head = effects[0].clone();
        // make-engine-cloneable: capture the candidates for the data frame before
        // the closure moves them.
        let effects_for_resume = effects.clone();
        let previous_phase = self.current_phase;
        self.current_phase = GamePhase::EffectChoice;
        self.pending_selection = Some(PendingSelection {
            card_choice: None,
            zone_owner: None,
            kind: SelectionKind::EffectChoice,
            selecting_player: chooser,
            previous_phase,
            valid_action_ids,
            is_optional: optional,
            prompt: "Choose an effect to activate".to_string(),
            effect_choices: Some(choices),
            source_card: head.source_card,
            source_permanent: Some(head.source),
            source_kind: head.source_kind,
            callback: Box::new(move |game: &mut Game, action_id: u16| {
                let pos = action_id.saturating_sub(HAND_EFFECT_START) as usize;
                if let Some(effect) = effects.get(pos).cloned() {
                    game.run_refired_effect(effect);
                }
            }),
            on_decline: optional.then(|| Box::new(|_game: &mut Game| {}) as DeclineCallback),
        });
        // Park the data frame: resolves via `run_refire_effect_choice_step`.
        self.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::RefireEffectChoice(
                crate::resume::RefireEffectChoiceState {
                    effects: effects_for_resume,
                    outer_conts: Vec::new(),
                },
            )],
        });
    }

    /// Resolve a parked refire-effect choice (resumable VM). Mirrors
    /// `install_refire_effect_selection`'s callback/on_decline: accept → decode
    /// the picked effect index and run it; PASS (optional decline) → no-op. Then
    /// run any composed outer-clause tails.
    pub(crate) fn run_refire_effect_choice_step(
        &mut self,
        state: crate::resume::RefireEffectChoiceState,
        action_id: u16,
        is_pass: bool,
    ) {
        if !is_pass {
            let pos = action_id.saturating_sub(HAND_EFFECT_START) as usize;
            if let Some(effect) = state.effects.get(pos).cloned() {
                self.run_refired_effect(effect);
            }
        }
        crate::dsl_cards::step::selections::run_outer_conts(self, state.outer_conts);
    }

    /// Collect every effect on `source` whose timing matches `timing` and
    /// whose `is_*` flag matches the timing, append them to `effect_queue`.
    ///
    /// **Does not drive execution.** Call `drain_effect_queue()` afterward
    /// to resolve the collected effects, or call `enqueue_triggered` for
    /// multiple sources first and drain once at the end.
    /// Enqueue the `OnAddToHand` observer for an EFFECT-driven hand gain by
    /// `player`. Call this from every effect-initiated "add to hand" sink
    /// (return-to-hand, security/trash/deck/reveal-to-hand, effect-draw, …) — NOT
    /// from the normal turn/mulligan draw. The observer is enqueued (drained by
    /// the surrounding effect-resolution loop, like `OnPlay`/`OnEnterField`); the
    /// gaining player is carried in `affected_player` so a controller's observer
    /// can gate on "the opponent's hand gained cards." See G-ON-ADD-TO-HAND-OBSERVER.
    pub(crate) fn fire_on_add_to_hand_by_effect(&mut self, player: PlayerId) {
        let cause_is_digimon = self
            .current_effect_source_kind
            .or_else(|| {
                self.effect_source_card
                    .map(|c| self.effect_source_kind_for_handle(c))
            })
            == Some(crate::enums::EffectSourceKind::Digimon);
        let cause_effect = self.effect_source_player.and_then(|controller| {
            self.effect_source_card
                .map(|source_card| crate::trigger_context::EffectAttribution {
                    controller,
                    source_card: Some(source_card).into(),
                    source_permanent: self.effect_source_permanent,
                })
        });
        self.enqueue_triggered(
            EffectTiming::OnAddToHand,
            TriggerSource::HandGained {
                player,
                effect_initiated: true,
                cause_is_digimon,
                cause_effect,
            },
        );
    }

    /// Fire breeding-area-only `[When Digivolving]` triggers (cards carrying
    /// explicit `[Breeding] [When Digivolving]` clauses such as EX10-013
    /// DemiDevimon). Ordinary battle-area `[When Digivolving]` clauses do NOT
    /// have `breeding_zone == true` and stay suppressed (Q4300/Q4389/Q4429).
    pub(crate) fn fire_breeding_when_digivolving(&mut self, player: PlayerId) {
        let handle = PermanentHandle {
            player,
            index: BREEDING_TARGET as u8,
        };
        let Some(top_card) = self
            .player(player)
            .breeding_area
            .as_ref()
            .map(|p| p.top_card().handle())
        else {
            return;
        };
        let trigger_context = TriggerContext {
            target_permanent: Some(handle),
            target_card: Some(top_card).into(),
            event_permanent: Some(handle),
            event_card: Some(top_card).into(),
            source_player: Some(player),
            ..TriggerContext::default()
        };
        self.enqueue_from_breeding_permanent(
            EffectTiming::WhenDigivolving,
            handle,
            Some(trigger_context),
        );
        self.maybe_drain_effect_queue();
    }

    pub fn enqueue_triggered(&mut self, timing: EffectTiming, source: TriggerSource) {
        self.enqueue_triggered_with_context(timing, source, |_| {});
    }

    /// [`Self::enqueue_triggered`] for an event whose trigger context is
    /// completed by its caller: `patch` runs on the trigger context of every
    /// just-queued `timing` entry (a deletion's last-known snapshot and cause,
    /// for example) BEFORE the trigger qualifiers are decided, so the
    /// qualifier reads the same trigger context the entry carries to
    /// activation (§15-8-3-1 / §15-8-3-4 / §15-8-3-8).
    pub(crate) fn enqueue_triggered_with_context(
        &mut self,
        timing: EffectTiming,
        source: TriggerSource,
        mut patch: impl FnMut(&mut TriggerContext),
    ) {
        self.event_snapshot_cache = None;
        let first = self.effect_queue.len();
        self.enqueue_triggered_scan(timing, source);
        for queued in self.effect_queue.iter_mut().skip(first) {
            if queued.timing != timing {
                continue;
            }
            if let Some(trigger) = queued.trigger_context.as_mut() {
                patch(trigger);
            }
        }
        // The scan's event-gated `<Delay>` fan-out is part of the same event:
        // complete its context with the same patch, then gate it.
        self.gate_event_gated_delay_entries(first, timing, &mut patch);
        // §15-8-3-1 / §15-8-3-4: only the effects whose trigger qualifier
        // this event met trigger.
        self.discard_entries_not_triggered(first);
        self.event_snapshot_cache = None;
    }

    /// The trigger context a CLAUSE-LEVEL gate (an effect's `condition`,
    /// which carries a DSL clause's `active_when` and `condition`) reads, or
    /// `None` to read `context` as is.
    ///
    /// While the event Digimon is still on the field the gate reads it live:
    /// a pending effect whose trigger conditions are no longer met can't
    /// activate (§15-4-4-5). Once it has LEFT the field, the gate reads its
    /// last-known information captured when the effect triggered
    /// (`TriggerContext::event_snapshot`, exposed as `deleted_object`): the
    /// event happened and does not un-happen, so the trigger's references
    /// keep their triggered-state values (§15-8-3-1; the §15-8-3-9-4 model of
    /// last-known information). Effect bodies always read live
    /// (§15-8-3-9-3).
    pub(crate) fn gate_trigger_context(&self, context: &TriggerContext) -> Option<TriggerContext> {
        if context.deleted_object.is_some() || context.event_permanent_identity.is_none() {
            return None;
        }
        // An attack-target change names the attacker as `event_permanent`,
        // but its `event_target_*` reads are about the NEW target
        // (`attack_target_change.new_target`, e.g. ST5-14 "when you use
        // <Blocker>"): a departed attacker's snapshot must not stand in for it.
        if context.attack_target_change.is_some() {
            return None;
        }
        let snapshot = context.event_snapshot.as_ref()?;
        if context.resolve_event_permanent(self).is_some() {
            return None;
        }
        let mut gate = context.clone();
        gate.deleted_object = Some((**snapshot).clone());
        Some(gate)
    }

    fn enqueue_triggered_scan(&mut self, timing: EffectTiming, source: TriggerSource) {
        match source {
            TriggerSource::Permanent(handle) => {
                let trigger_context =
                    self.trigger_context_for_source(&source, Some(handle), timing);
                self.enqueue_from_permanent(timing, handle, Some(trigger_context));
            }
            TriggerSource::PlayerBattleArea(player) => {
                // Snapshot indices up-front. Firing an effect via the drainer
                // can mutate the battle_area, but enqueueing itself is pure.
                let count = self.player(player).battle_area.len();
                for i in 0..count {
                    let handle = PermanentHandle {
                        player,
                        index: i as u8,
                    };
                    let trigger_context =
                        self.trigger_context_for_source(&source, Some(handle), timing);
                    self.enqueue_from_permanent(timing, handle, Some(trigger_context));
                }
            }
            TriggerSource::Linked { player, .. } => {
                // Same battle-area scan as `PlayerBattleArea`, but the trigger
                // context carries the just-linked card so a `WhenLinked`
                // self-filter (`event_card == source_card`) is possible. The
                // `.linked()` OnLink effect on the just-linked card is reached
                // through `enqueue_from_permanent`'s linked-card scan.
                let count = self.player(player).battle_area.len();
                for i in 0..count {
                    let handle = PermanentHandle {
                        player,
                        index: i as u8,
                    };
                    let trigger_context =
                        self.trigger_context_for_source(&source, Some(handle), timing);
                    self.enqueue_from_permanent(timing, handle, Some(trigger_context));
                }
            }
            TriggerSource::PlayerBreedingArea(player) => {
                let handle = PermanentHandle {
                    player,
                    index: BREEDING_TARGET as u8,
                };
                let trigger_context =
                    self.trigger_context_for_source(&source, Some(handle), timing);
                self.enqueue_from_breeding_permanent(timing, handle, Some(trigger_context));
            }
            TriggerSource::SecurityRevealed { defender, card } => {
                let trigger_context = self.trigger_context_for_source(&source, None, timing);
                self.enqueue_from_security_card(
                    timing,
                    defender,
                    card,
                    Some(trigger_context.clone()),
                );
                if timing == EffectTiming::OnLoseSecurity {
                    let count = self.player(defender).battle_area.len();
                    for i in 0..count {
                        let handle = PermanentHandle {
                            player: defender,
                            index: i as u8,
                        };
                        self.enqueue_from_permanent(timing, handle, Some(trigger_context.clone()));
                    }
                }
            }
            TriggerSource::SecurityStackCard { player, card } => {
                let trigger_context = self.trigger_context_for_source(&source, None, timing);
                self.enqueue_from_security_stack_card(timing, player, card, Some(trigger_context));
            }
            TriggerSource::OnSecurityCheck { .. } => {
                // Observer timing (§13-1-8-2): scan every permanent in BOTH
                // players' battle areas for `OnSecurityCheck`-timed effects,
                // turn player first — DCGO `AutoProcessing.GetSkillInfos`
                // walks `Players_ForTurnPlayer`, and attacker-side observers
                // exist (BT20-005 "gain <Jamming> for the turn", BT12-088
                // "Memory +2" ESS). Attacker + revealed card metadata are
                // carried through `game.security_resolution` for the drained
                // effects to read via `EffectContext::attacker` /
                // `security_digimon` / the defender's `last_security_reveal`
                // snapshot.
                let turn_player = self.turn_player();
                let mut scan_order: Vec<PlayerId> = vec![turn_player];
                for p in 0..self.players.len() as PlayerId {
                    if p != turn_player {
                        scan_order.push(p);
                    }
                }
                for player in scan_order {
                    let count = self.player(player).battle_area.len();
                    for i in 0..count {
                        let handle = PermanentHandle {
                            player,
                            index: i as u8,
                        };
                        let trigger_context =
                            self.trigger_context_for_source(&source, Some(handle), timing);
                        self.enqueue_from_permanent(timing, handle, Some(trigger_context));
                    }
                }
            }
            TriggerSource::OnCheckFaceUpSecurity { attacker, .. } => {
                let count = self.player(attacker.player).battle_area.len();
                for i in 0..count {
                    let handle = PermanentHandle {
                        player: attacker.player,
                        index: i as u8,
                    };
                    let trigger_context =
                        self.trigger_context_for_source(&source, Some(handle), timing);
                    self.enqueue_from_permanent(timing, handle, Some(trigger_context));
                }
            }
            TriggerSource::MovedFromBreeding { .. } => {
                for player in 0..self.players.len() {
                    let player = player as PlayerId;
                    let count = self.player(player).battle_area.len();
                    for i in 0..count {
                        let handle = PermanentHandle {
                            player,
                            index: i as u8,
                        };
                        let trigger_context =
                            self.trigger_context_for_source(&source, Some(handle), timing);
                        self.enqueue_from_permanent(timing, handle, Some(trigger_context));
                    }
                }
            }
            TriggerSource::Digivolved { .. } => {
                for player in 0..self.players.len() {
                    let player = player as PlayerId;
                    let count = self.player(player).battle_area.len();
                    for i in 0..count {
                        let handle = PermanentHandle {
                            player,
                            index: i as u8,
                        };
                        let trigger_context =
                            self.trigger_context_for_source(&source, Some(handle), timing);
                        self.enqueue_from_permanent(timing, handle, Some(trigger_context));
                    }
                    let trash_ctx = self.trigger_context_for_source(&source, None, timing);
                    self.enqueue_from_player_trash(timing, player, Some(trash_ctx));
                }
            }
            TriggerSource::HandGained { .. } => {
                // Fan out to EVERY player's battle area so a controller's
                // observer (e.g. BT11-033 watching the opponent's hand) sees a
                // hand-gain on any player. The gaining player is carried in
                // `affected_player` (set in `trigger_context_for_source`).
                for player in 0..self.players.len() {
                    let player = player as PlayerId;
                    let count = self.player(player).battle_area.len();
                    for i in 0..count {
                        let handle = PermanentHandle {
                            player,
                            index: i as u8,
                        };
                        let trigger_context =
                            self.trigger_context_for_source(&source, Some(handle), timing);
                        self.enqueue_from_permanent(timing, handle, Some(trigger_context));
                    }
                }
            }
            TriggerSource::EnteredField { player, .. } => {
                let scan_all_players = timing != EffectTiming::OnAllyPlayed;
                let start = if scan_all_players { 0 } else { player as usize };
                let end = if scan_all_players {
                    self.players.len()
                } else {
                    (player as usize).saturating_add(1).min(self.players.len())
                };
                for scan_player in start..end {
                    let player = scan_player as PlayerId;
                    let count = self.player(player).battle_area.len();
                    for i in 0..count {
                        let handle = PermanentHandle {
                            player,
                            index: i as u8,
                        };
                        let trigger_context =
                            self.trigger_context_for_source(&source, Some(handle), timing);
                        self.enqueue_from_permanent(timing, handle, Some(trigger_context));
                    }
                }
                if timing == EffectTiming::OnAllyPlayed {
                    let trigger_context = self.trigger_context_for_source(&source, None, timing);
                    self.enqueue_from_player_trash(timing, player, Some(trigger_context));
                } else if timing == EffectTiming::OnEnterFieldAnyone {
                    for p in 0..self.players.len() {
                        let p = p as PlayerId;
                        let trigger_context =
                            self.trigger_context_for_source(&source, None, timing);
                        self.enqueue_from_player_trash(timing, p, Some(trigger_context));
                    }
                }
            }
            TriggerSource::OptionPlaced { .. } => {
                for player in 0..self.players.len() {
                    let player = player as PlayerId;
                    let count = self.player(player).battle_area.len();
                    for i in 0..count {
                        let handle = PermanentHandle {
                            player,
                            index: i as u8,
                        };
                        let trigger_context =
                            self.trigger_context_for_source(&source, Some(handle), timing);
                        self.enqueue_from_permanent(timing, handle, Some(trigger_context));
                    }
                    let breeding_handle = PermanentHandle {
                        player,
                        index: BREEDING_TARGET as u8,
                    };
                    let trigger_context =
                        self.trigger_context_for_source(&source, Some(breeding_handle), timing);
                    self.enqueue_from_breeding_permanent(
                        timing,
                        breeding_handle,
                        Some(trigger_context),
                    );
                }
            }
            TriggerSource::OptionUsed { .. } => {
                for player in 0..self.players.len() {
                    let player = player as PlayerId;
                    let count = self.player(player).battle_area.len();
                    for i in 0..count {
                        let handle = PermanentHandle {
                            player,
                            index: i as u8,
                        };
                        let trigger_context =
                            self.trigger_context_for_source(&source, Some(handle), timing);
                        self.enqueue_from_permanent(timing, handle, Some(trigger_context));
                    }
                }
            }
            TriggerSource::OptionTrashed { .. } => {
                for player in 0..self.players.len() {
                    let player = player as PlayerId;
                    let count = self.player(player).battle_area.len();
                    for i in 0..count {
                        let handle = PermanentHandle {
                            player,
                            index: i as u8,
                        };
                        let trigger_context =
                            self.trigger_context_for_source(&source, Some(handle), timing);
                        self.enqueue_from_permanent(timing, handle, Some(trigger_context));
                    }
                    let breeding_handle = PermanentHandle {
                        player,
                        index: BREEDING_TARGET as u8,
                    };
                    let trigger_context =
                        self.trigger_context_for_source(&source, Some(breeding_handle), timing);
                    self.enqueue_from_breeding_permanent(
                        timing,
                        breeding_handle,
                        Some(trigger_context),
                    );
                }
            }
            TriggerSource::PlayerBattleAreaAttack { player, .. } => {
                let count = self.player(player).battle_area.len();
                for i in 0..count {
                    let handle = PermanentHandle {
                        player,
                        index: i as u8,
                    };
                    let trigger_context =
                        self.trigger_context_for_source(&source, Some(handle), timing);
                    self.enqueue_from_permanent(timing, handle, Some(trigger_context));
                }
                if timing == EffectTiming::OnAllyAttack {
                    // `[Trash]`-scoped "when one of your Digimon attacks" clauses
                    // (LM-068 Black Sabbath) operate from the attacker's trash.
                    let trash_context = self.trigger_context_for_source(&source, None, timing);
                    self.enqueue_from_player_trash(timing, player, Some(trash_context));
                    let security_cards: Vec<_> = self
                        .player(player)
                        .security
                        .iter()
                        .map(|card| card.handle())
                        .collect();
                    for card in security_cards {
                        let trigger_context =
                            self.trigger_context_for_source(&source, None, timing);
                        self.enqueue_from_security_stack_card(
                            timing,
                            player,
                            card,
                            Some(trigger_context),
                        );
                    }
                }
            }
            TriggerSource::EventObserved { .. }
            | TriggerSource::AttackTargetChanged { .. }
            | TriggerSource::BlockDeclared { .. } => {
                for player in 0..self.players.len() {
                    let player = player as PlayerId;
                    let count = self.player(player).battle_area.len();
                    for i in 0..count {
                        let handle = PermanentHandle {
                            player,
                            index: i as u8,
                        };
                        let trigger_context =
                            self.trigger_context_for_source(&source, Some(handle), timing);
                        self.enqueue_from_permanent(timing, handle, Some(trigger_context));
                    }
                }
            }
            TriggerSource::SourceTrashedFromStack { player, card, .. } => {
                let trigger_context = self.trigger_context_for_source(&source, None, timing);
                self.enqueue_from_trashed_source(timing, player, card, Some(trigger_context));
                for player in 0..self.players.len() {
                    let player = player as PlayerId;
                    let count = self.player(player).battle_area.len();
                    for i in 0..count {
                        let handle = PermanentHandle {
                            player,
                            index: i as u8,
                        };
                        let trigger_context =
                            self.trigger_context_for_source(&source, Some(handle), timing);
                        self.enqueue_from_permanent(timing, handle, Some(trigger_context));
                    }
                }
            }
            TriggerSource::TopCardsTrashed { .. } => {
                // Board-wide observer scan with the host / trashed-cards
                // context attached. The trashed top cards are in the trash and
                // are not observers of their own trashing (they are not
                // digivolution cards, §4-8-1). Event-gated Delays (BT21-094)
                // are fanned out below. G-DSL-TOP-CARD-TRASHED-TIMING.
                for player in 0..self.players.len() {
                    let player = player as PlayerId;
                    let count = self.player(player).battle_area.len();
                    for i in 0..count {
                        let handle = PermanentHandle {
                            player,
                            index: i as u8,
                        };
                        let trigger_context =
                            self.trigger_context_for_source(&source, Some(handle), timing);
                        self.enqueue_from_permanent(timing, handle, Some(trigger_context));
                    }
                }
            }
            TriggerSource::LinkCardTrashed { .. } => {
                // Board-wide observer scan (same shape as the PlayerBattleArea
                // fan-out this dispatch replaced) with the host / trashed-card
                // context attached. The trashed link card itself is in the
                // trash; event-gated Delays are fanned out below.
                for player in 0..self.players.len() {
                    let player = player as PlayerId;
                    let count = self.player(player).battle_area.len();
                    for i in 0..count {
                        let handle = PermanentHandle {
                            player,
                            index: i as u8,
                        };
                        let trigger_context =
                            self.trigger_context_for_source(&source, Some(handle), timing);
                        self.enqueue_from_permanent(timing, handle, Some(trigger_context));
                    }
                }
            }
            TriggerSource::SourceReturnedToDeckBottom { .. } => {
                // Sibling of SourceTrashedFromStack, but the card moved to the
                // DECK (not trash), so there is no trashed-source zone to scan —
                // only battle-area permanents observe it. The host-scoped
                // observer (BT21-058 / BT18-065 inherited "from THIS Digimon's
                // digivolution cards") lives on the permanent whose stack lost
                // the source; its `event_host_permanent_is_source` predicate is
                // satisfied by the carried `host` in the trigger context.
                for player in 0..self.players.len() {
                    let player = player as PlayerId;
                    let count = self.player(player).battle_area.len();
                    for i in 0..count {
                        let handle = PermanentHandle {
                            player,
                            index: i as u8,
                        };
                        let trigger_context =
                            self.trigger_context_for_source(&source, Some(handle), timing);
                        self.enqueue_from_permanent(timing, handle, Some(trigger_context));
                    }
                }
            }
            TriggerSource::SecurityRemoved {
                observer_player, ..
            } => {
                let count = self.player(observer_player).battle_area.len();
                for i in 0..count {
                    let handle = PermanentHandle {
                        player: observer_player,
                        index: i as u8,
                    };
                    let trigger_context =
                        self.trigger_context_for_source(&source, Some(handle), timing);
                    self.enqueue_from_permanent(timing, handle, Some(trigger_context));
                }
                let breeding_handle = PermanentHandle {
                    player: observer_player,
                    index: BREEDING_TARGET as u8,
                };
                let trigger_context =
                    self.trigger_context_for_source(&source, Some(breeding_handle), timing);
                self.enqueue_from_breeding_permanent(
                    timing,
                    breeding_handle,
                    Some(trigger_context),
                );
            }
            TriggerSource::SecurityPlaced {
                affected_player, ..
            } => {
                let players: Vec<PlayerId> = if timing == EffectTiming::OnFaceUpSecurityIncreased {
                    (0..self.players.len() as PlayerId).collect()
                } else {
                    vec![affected_player]
                };
                for p in players {
                    let count = self.player(p).battle_area.len();
                    for i in 0..count {
                        let handle = PermanentHandle {
                            player: p,
                            index: i as u8,
                        };
                        let trigger_context =
                            self.trigger_context_for_source(&source, Some(handle), timing);
                        self.enqueue_from_permanent(timing, handle, Some(trigger_context));
                    }
                    if p == affected_player {
                        let breeding_handle = PermanentHandle {
                            player: p,
                            index: BREEDING_TARGET as u8,
                        };
                        let trigger_context = self.trigger_context_for_source(
                            &source,
                            Some(breeding_handle),
                            timing,
                        );
                        self.enqueue_from_breeding_permanent(
                            timing,
                            breeding_handle,
                            Some(trigger_context),
                        );
                    }
                }
            }
            TriggerSource::SecurityDiscarded {
                affected_player,
                card,
                ..
            } => {
                let trigger_context = self.trigger_context_for_source(&source, None, timing);
                self.enqueue_from_security_card(
                    timing,
                    affected_player,
                    card,
                    Some(trigger_context),
                );
            }
            TriggerSource::BattleResolved { .. }
            | TriggerSource::HandDiscarded { .. }
            | TriggerSource::DeckGained { .. } => {
                // Board-wide observer fan-out: scan EVERY player's battle area
                // so both own-side and opponent-reactive observers see the
                // event. The winner/owner/trait (BattleResolved) or trashing
                // player / causing-effect controller (HandDiscarded) is carried
                // in the per-handle `TriggerContext` (see
                // `trigger_context_for_source`); the scope gate lives in each
                // observer's `active_when:` predicate. Mirrors `HandGained`.
                for player in 0..self.players.len() {
                    let player = player as PlayerId;
                    let count = self.player(player).battle_area.len();
                    for i in 0..count {
                        let handle = PermanentHandle {
                            player,
                            index: i as u8,
                        };
                        let trigger_context =
                            self.trigger_context_for_source(&source, Some(handle), timing);
                        self.enqueue_from_permanent(timing, handle, Some(trigger_context));
                    }
                }
            }
            TriggerSource::SourcesAddedToStack { .. } => {
                // Board-wide fan-out over every battle-area AND breeding
                // permanent of both players (an effect can place sources under
                // a breeding-area Digimon — `place_as_source_observed` has a
                // breeding branch — and the host's own stack now holds the
                // added cards, so their inherited observers are scanned here
                // per rule 15-5-3). The host / added batch / placing effect
                // ride in the per-handle `TriggerContext`; scope gates live in
                // each observer's `active_when:`. Mirrors `OptionPlaced`.
                // G-ENGINE-ON-ADD-DIGIVOLUTION-CARDS.
                for player in 0..self.players.len() {
                    let player = player as PlayerId;
                    let count = self.player(player).battle_area.len();
                    for i in 0..count {
                        let handle = PermanentHandle {
                            player,
                            index: i as u8,
                        };
                        let trigger_context =
                            self.trigger_context_for_source(&source, Some(handle), timing);
                        self.enqueue_from_permanent(timing, handle, Some(trigger_context));
                    }
                    let breeding_handle = PermanentHandle {
                        player,
                        index: BREEDING_TARGET as u8,
                    };
                    let trigger_context =
                        self.trigger_context_for_source(&source, Some(breeding_handle), timing);
                    self.enqueue_from_breeding_permanent(
                        timing,
                        breeding_handle,
                        Some(trigger_context),
                    );
                }
            }
        }
        // Fan event dispatches out to placed event-gated Delay Options.
        // `EnteredField` covers `OnEnterFieldAnyone` / `OnAllyPlayed` plays:
        // P-229's `<Delay>` is keyed to `OnEvent(OnAllyPlayed)` and must fire
        // when a [Mirai Kinosaki] is played (PUPPETS-G004). The candidate scan
        // in `enqueue_event_gated_delayed_options` only matches Options whose
        // `OnEvent(event_timing)` equals `timing`, so dispatching for both the
        // `OnEnterFieldAnyone` and `OnAllyPlayed` broadcasts is harmless.
        if matches!(
            source,
            TriggerSource::EventObserved { .. }
                | TriggerSource::PlayerBattleAreaAttack { .. }
                | TriggerSource::AttackTargetChanged { .. }
                | TriggerSource::BlockDeclared { .. }
                | TriggerSource::EnteredField { .. }
                // P-244's `<Delay>` is keyed to
                // `OnEvent(OnAddDigivolutionCards)` ("When effects place
                // [Vemmon] as any of your Digimon's digivolution cards").
                // G-ENGINE-EVENT-DELAY-ON-ADD-DIGIVOLUTION-CARDS.
                | TriggerSource::SourcesAddedToStack { .. }
                // EX10-070's `<Delay>` is keyed to `OnEvent(OnLinkedCardTrashed)`
                // ("When effects trash any of your Digimon's link cards").
                // G-DSL-ON-LINK-CARD-TRASHED-DELAY.
                | TriggerSource::LinkCardTrashed { .. }
                // BT21-094's `<Delay>` observes "When the top stacked card of
                // any of your [Armor Form] trait Digimon is trashed".
                // G-DSL-TOP-CARD-TRASHED-TIMING.
                | TriggerSource::TopCardsTrashed { .. }
                // BT24-093's `<Delay>` is keyed to
                // `OnEvent(OnOwnSecurityRemoved)` ("[All Turns] When your
                // security stack is removed from, <Delay>"), BT21-093's to
                // `OnEvent(OnOpponentSecurityRemoved)`. The removal is observed
                // by ONE player (`observer_player`), so only that player's
                // Options may answer it (`only_player` below).
                // G-ENGINE-EVENT-DELAY-ON-SECURITY-REMOVED.
                | TriggerSource::SecurityRemoved { .. }
                // BT23-099's `<Delay>` is keyed to `OnEvent(OnDigivolve)`
                // ("When any of your Digimon digivolve into a Digimon with
                // [Huckmon] or [Jesmon] in its name"). DCGO observes it on
                // `OnEnterFieldAnyone` + `CanTriggerWhenPermanentDigivolving`.
                // The just-digivolved permanent/card ride on the context as
                // `event_permanent` / `event_card`, which the Delay's
                // `active_when` (`event_target_*`, `event_card_name_*`) reads.
                // G-ENGINE-EVENT-DELAY-ON-DIGIVOLVE.
                | TriggerSource::Digivolved { .. }
        ) {
            let only_player = match source {
                TriggerSource::SecurityRemoved { observer_player, .. } => Some(observer_player),
                _ => None,
            };
            let trigger_context = self.trigger_context_for_source(&source, None, timing);
            self.enqueue_event_gated_delayed_options(timing, trigger_context, only_player);
        }
    }

    /// Collect inherited effects from the exact source card that was just
    /// trashed out of a digivolution stack. The card is no longer live under
    /// its host by this point, so the queued effect intentionally carries no
    /// source permanent and reads host/trashed-source details from trigger
    /// context predicates such as `host_permanent_trait_has`.
    fn enqueue_from_trashed_source(
        &mut self,
        timing: EffectTiming,
        controller: PlayerId,
        source_card: CardHandle,
        trigger_context: Option<TriggerContext>,
    ) {
        let Some(card_data) = self.card_data_for_handle(source_card) else {
            return;
        };
        let card_id = card_data.card_id.clone();
        let source_kind = source_kind_for_card_kind(card_data.card_kind);
        let Some(effects) = self.effects_for_card(&card_id, source_card) else {
            return;
        };
        let is_turn_player = controller == self.turn_player();
        for (slot, effect) in effects.iter().enumerate() {
            if !effect.inherited {
                continue;
            }
            if !timing_flag_matches(effect, timing) {
                continue;
            }
            self.push_effect_with_identity(QueuedEffect {
                source_identity: None,
                source_card,
                source_permanent: None,
                source_kind,
                attribution_source_card: None,
                attribution_source_kind: None,
                bypass_once_per_turn: false,
                controller,
                timing,
                trigger_context: trigger_context.clone(),
                effect_slot: slot as u8,
                is_optional: effect.optional,
                is_turn_player,
                card_id: card_id.clone(),
                allow_below_top_liveness: false,
                dna_origin_context: self.current_dna_origin,
                granted_effect_id: None,
                keyword_effect: None,
                trigger_batch: 0,
                pending_processing: None,
                trash_zone_generation: None,
            });
        }
    }

    /// Collect top-level observer effects from a player's trash. These
    /// sources are not attached to a live permanent; the trigger payload
    /// carries the played/deleted/moved subject instead.
    pub(crate) fn enqueue_from_player_trash(
        &mut self,
        timing: EffectTiming,
        controller: PlayerId,
        trigger_context: Option<TriggerContext>,
    ) {
        let trash_sources: Vec<(String, CardHandle, EffectSourceKind)> = self
            .players
            .get(controller as usize)
            .map(|player| {
                player
                    .trash
                    .iter()
                    .map(|card| {
                        (
                            card.card_id(&self.card_data).to_string(),
                            card.handle(),
                            source_kind_for_card_kind(card.card_kind(&self.card_data)),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();

        let is_turn_player = controller == self.turn_player();
        for (card_id, source_card, source_kind) in trash_sources {
            let Some(effects) = self.effects_for_card(&card_id, source_card) else {
                continue;
            };
            for (slot, effect) in effects.iter().enumerate() {
                if effect.inherited || effect.linked {
                    continue;
                }
                // Only clauses PRINTED with a `[Trash]` zone scope operate
                // from the trash (BT20-084's "[Trash] When any of your
                // Digimon are played, ..."). An ordinary field observer on a
                // dead card must stay dormant — DCGO never fires dead cards'
                // observers, and the phantom trigger inflated TriggerOrder
                // bundles (EX12-063 exam: dead EX12-036's [All Turns]
                // on-ally-played observer enqueued from trash).
                if !effect.trash_zone {
                    continue;
                }
                if !timing_flag_matches(effect, timing) {
                    continue;
                }
                // CR 4.3 15-4-4-3: pin the trigger to THIS stay in the trash.
                let trash_generation = self.players[controller as usize]
                    .trash_entry_generations
                    .get(&source_card)
                    .copied();
                self.push_effect_with_identity(QueuedEffect {
                source_identity: None,
                    source_card,
                    source_permanent: None,
                    source_kind,
                    attribution_source_card: None,
                    attribution_source_kind: None,
                    bypass_once_per_turn: false,
                    controller,
                    timing,
                    trigger_context: trigger_context.clone(),
                    effect_slot: slot as u8,
                    is_optional: effect.optional,
                    is_turn_player,
                    card_id: card_id.clone(),
                    allow_below_top_liveness: false,
                    dna_origin_context: self.current_dna_origin,
                    granted_effect_id: None,
                    keyword_effect: None,
                    trigger_batch: 0,
                    pending_processing: None,
                    trash_zone_generation: Some(trash_generation),
                });
            }
        }
    }

    /// Enqueue the `scope: trash` `OnDiscardHand` clauses of ONE card that an
    /// effect just moved from `owner`'s hand to the trash — the self-scoped
    /// "When this card is trashed from the hand, …" trigger (BT26-069
    /// Dobermon; DCGO `CanTriggerOnTrashSelfHand`). Called once per trashed
    /// card from `flush_pending_hand_discard`; a card that already left the
    /// trash is skipped. A `scope: trash` + `when: on_discard_hand` clause is
    /// therefore reached ONLY on the discarded card itself (a card already
    /// lying in the trash never sees it). G-ENGINE-SELF-TRASHED-FROM-HAND.
    pub(crate) fn enqueue_self_trashed_from_hand(
        &mut self,
        owner: PlayerId,
        card: CardHandle,
        cause_controller: PlayerId,
    ) {
        let timing = EffectTiming::OnDiscardHand;
        let Some((card_id, source_kind)) = self
            .players
            .get(owner as usize)
            .and_then(|p| p.trash.iter().find(|c| c.handle() == card))
            .map(|c| {
                (
                    c.card_id(&self.card_data).to_string(),
                    source_kind_for_card_kind(c.card_kind(&self.card_data)),
                )
            })
        else {
            return;
        };
        let Some(effects) = self.effects_for_card(&card_id, card) else {
            return;
        };
        let trigger_context = TriggerContext {
            event_card: (Some(card)).into(),
            discard_hand_player: Some(owner),
            discard_cause_controller: Some(cause_controller),
            affected_player: Some(owner),
            source_player: Some(cause_controller),
            effect_initiated: true,
            ..TriggerContext::default()
        };
        let is_turn_player = owner == self.turn_player();
        for (slot, effect) in effects.iter().enumerate() {
            if effect.inherited || effect.linked || !effect.trash_zone {
                continue;
            }
            if !timing_flag_matches(effect, timing) {
                continue;
            }
            // CR 4.3 15-4-4-3: pin the trigger to THIS stay in the trash.
            let trash_generation = self.players[owner as usize]
                .trash_entry_generations
                .get(&card)
                .copied();
            self.push_effect_with_identity(QueuedEffect {
                source_identity: None,
                source_card: card,
                source_permanent: None,
                source_kind,
                attribution_source_card: None,
                attribution_source_kind: None,
                bypass_once_per_turn: false,
                controller: owner,
                timing,
                trigger_context: Some(trigger_context.clone()),
                effect_slot: slot as u8,
                is_optional: effect.optional,
                is_turn_player,
                card_id: card_id.clone(),
                allow_below_top_liveness: false,
                dna_origin_context: self.current_dna_origin,
                granted_effect_id: None,
                keyword_effect: None,
                trigger_batch: 0,
                pending_processing: None,
                trash_zone_generation: Some(trash_generation),
            });
        }
    }

    pub(crate) fn record_effect_deck_trash(
        &mut self, owner: PlayerId, card: CardHandle,
        cause: crate::trigger_context::EffectAttribution,
    ) {
        let Some(card_id) = self.players[owner as usize].trash.iter()
            .find(|c| c.handle() == card).map(|c| c.card_id(&self.card_data).to_owned()) else { return; };
        // Record when either the trashed card itself has a trash-zone OnDiscardDeck
        // trigger OR any battle-area permanent of `owner` has a field OnDiscardDeck
        // observer (e.g. ST14-02 Yaamon, ST14-09 Ai & Mako).
        let self_triggers = self.effects_for_card(&card_id, card).is_some_and(|effects| {
            effects.iter().any(|effect| {
                effect.trash_zone
                    && !effect.inherited
                    && !effect.linked
                    && timing_flag_matches(effect, EffectTiming::OnDiscardDeck)
            })
        });
        let field_observer = !self_triggers && {
            let count = self.players[owner as usize].battle_area.len();
            let mut found = false;
            for i in 0..count {
                let handle = PermanentHandle {
                    player: owner,
                    index: i as u8,
                };
                let adopted = self.succession_source_indices(handle);
                let stack = self.players[owner as usize].battle_area[i].card_sources.clone();
                let stack_size = stack.len();
                for (source_index, src) in stack.iter().enumerate() {
                    if source_index + 1 < stack_size && src.face_down {
                        continue;
                    }
                    let cid = src.card_id(&self.card_data).to_owned();
                    let is_adopted = adopted.contains(&source_index);
                    if let Some(effs) = self.effects_for_card(&cid, src.handle()) {
                        if effs.iter().any(|e| {
                            !e.trash_zone
                                && crate::game::Game::source_effect_is_active(
                                    source_index,
                                    stack_size,
                                    is_adopted,
                                    e,
                                )
                                && timing_flag_matches(e, EffectTiming::OnDiscardDeck)
                        }) {
                            found = true;
                            break;
                        }
                    }
                }
                if found {
                    break;
                }
            }
            found
        };
        if !self_triggers && !field_observer {
            return;
        }
        let generation = self.players[owner as usize].trash_entry_generations[&card];
        self.pending_deck_discards.push((owner, card, generation, cause));
    }

    pub(crate) fn flush_pending_deck_discards(&mut self) {
        use crate::trigger_context::{EventSubject, MovedCardSet};
        for (owner, card, generation, cause) in std::mem::take(&mut self.pending_deck_discards) {
            if self.players[owner as usize].trash_entry_generations.get(&card).copied() != Some(generation) { continue; }
            let Some((card_id, source_kind)) = self.players[owner as usize].trash.iter()
                .find(|c| c.handle() == card)
                .map(|c| (c.card_id(&self.card_data).to_owned(), source_kind_for_card_kind(c.card_kind(&self.card_data)))) else { continue; };
            let context = TriggerContext {
                subject: Some(EventSubject::Card { card, zone: crate::enums::Zone::Trash }).into(),
                event_card: Some(card).into(), target_card: Some(card).into(), deck_trash_generation: Some(generation),
                affected_player: Some(owner), source_player: Some(cause.controller),
                source_effect: Some(cause), event_cause_effect: Some(cause),
                cause: Some(if owner == cause.controller { crate::trigger_context::EventCause::OwnEffect }
                    else { crate::trigger_context::EventCause::OpponentEffect }),
                moved_card_sets: vec![MovedCardSet { cards: vec![card], from: Some(crate::enums::Zone::Deck), to: Some(crate::enums::Zone::Trash) }].into(),
                effect_initiated: true, ..Default::default()
            };
            if let Some(effects) = self.effects_for_card(&card_id, card) {
                for (slot, effect) in effects.iter().enumerate() {
                    if effect.inherited || effect.linked || !effect.trash_zone
                        || !timing_flag_matches(effect, EffectTiming::OnDiscardDeck) { continue; }
                    self.push_effect_with_identity(QueuedEffect {
                    source_identity: None,
                    source_card: card, source_permanent: None, source_kind,
                        attribution_source_card: None, attribution_source_kind: None,
                        bypass_once_per_turn: false, controller: owner,
                        timing: EffectTiming::OnDiscardDeck, trigger_context: Some(context.clone()),
                        effect_slot: slot as u8, is_optional: effect.optional,
                        is_turn_player: owner == self.turn_player(), card_id: card_id.clone(),
                        allow_below_top_liveness: false, dna_origin_context: self.current_dna_origin,
                        granted_effect_id: None, keyword_effect: None, trigger_batch: 0, pending_processing: None, trash_zone_generation: None,
                    });
                }
            }
            let count = self.players[owner as usize].battle_area.len();
            for i in 0..count {
                let handle = PermanentHandle {
                    player: owner,
                    index: i as u8,
                };
                self.enqueue_from_permanent(
                    EffectTiming::OnDiscardDeck,
                    handle,
                    Some(context.clone()),
                );
            }
        }
    }

    /// Open a deferred-drain scope. While `draining_deferred > 0`, every
    /// `fire_on_*` observer helper that previously inline-drained should
    /// route through `maybe_drain_effect_queue()` instead — enqueue but
    /// don't drain, leaving the flush to whichever outer scope exits last.
    ///
    /// Always pair with `exit_deferred_drain_and_flush()`. The post-fix
    /// flush happens only on the final exit (counter going 1 → 0).
    ///
    /// Used to prevent the nested-park collision documented at
    /// `qa/archetype-qa/engine-gaps.md` `G-DSL-OUTER-TAIL-NESTED-PARK`:
    /// previously, an inline drain inside a select-resolution callback
    /// could fire a second copy of the calling triggered effect while
    /// the first's `dsl_outer_tail` was still parked.
    pub(crate) fn enter_deferred_drain(&mut self) {
        self.draining_deferred = self.draining_deferred.saturating_add(1);
    }

    /// Close a deferred-drain scope opened by `enter_deferred_drain()`.
    /// On the final exit (counter going 1 → 0), drain anything that
    /// accumulated in the queue during the scope.
    pub(crate) fn exit_deferred_drain_and_flush(&mut self) {
        self.draining_deferred = self.draining_deferred.saturating_sub(1);
        if self.draining_deferred == 0 {
            self.drain_effect_queue();
        }
    }

    /// Drain the effect queue unless we're inside a deferred-drain scope.
    /// `fire_on_*` observer helpers should call this instead of
    /// `drain_effect_queue()` directly, so a select-resolution callback
    /// or outer-tail run can hold the queue back until it exits.
    pub(crate) fn maybe_drain_effect_queue(&mut self) {
        if self.draining_deferred == 0 {
            self.drain_effect_queue();
        }
    }

    /// Play the SECOND extracted `<Partition>` source once the CURRENT
    /// pending-selection chain fully drains (judge-quiz Q30: the second
    /// partition source must be played only after the FIRST play's would-play
    /// interrupt chain — e.g. MedievalGallantmon's "suspend 2 Digimon" cost
    /// reduction — completes, so the second card is not yet in the battle
    /// area while the first's interrupts resolve, "played out
    /// simultaneously").
    ///
    /// If no selection is pending, the play happens immediately. Otherwise a
    /// data [`AfterSelectionHook::PartitionSecondPlay`] is armed; the drain
    /// in `resolve_generic_selection` re-enters here after each resolution,
    /// so the hook RE-ARMS until the last selection in the chain resolves —
    /// it fires exactly once. Being plain data, an armed hook survives
    /// `Game::clone` faithfully.
    pub(crate) fn queue_partition_second_play(
        &mut self,
        controller: PlayerId,
        source_card: crate::card_source::CardHandle,
        card: crate::card_source::CardHandle,
    ) {
        if self.pending_selection.is_none() {
            let mut ctx =
                crate::effect_context::EffectContext::new(self, source_card, None, controller);
            let _ = ctx.play_partition_card_free_unsuspended(card);
            return;
        }
        self.after_selection_resume_hooks.0.push(
            crate::resume::AfterSelectionHook::PartitionSecondPlay {
                controller,
                source_card,
                card,
            },
        );
    }

    /// Dispatch one drained [`AfterSelectionHook`] to its owning module's
    /// resume method. Called by `resolve_generic_selection` right after a
    /// resume-driven resolution (the data analog of the retired
    /// closure-composition wrappers).
    pub(crate) fn run_after_selection_hook(&mut self, hook: crate::resume::AfterSelectionHook) {
        crate::determinize::context_guard::check_world_continuation(self, "after_selection_hook");
        use crate::resume::AfterSelectionHook as Hook;
        match hook {
            Hook::DeletionWindowContinue { window } => {
                crate::replacement::resume_deletion_window(self, *window)
            }
            Hook::DigivolveReducerChain {
                state,
                amount,
                paid,
            } => self.resume_digivolve_reducer_chain_after_payment(state, amount, paid),
            Hook::InteractiveDigivolveReducer {
                amount,
                acting_player,
                hand_index,
                field_index,
                source,
            } => self.resume_interactive_digivolve_reducer_after_pending(
                amount,
                acting_player,
                hand_index,
                field_index,
                source,
            ),
            Hook::DigiXrosLeaveContinuation { cont } => {
                self.continue_digixros_after_parked_leave(cont)
            }
            Hook::PlayCostContinuation {
                effect_controller,
                player_id,
                hand_index,
                target,
                cost_delta,
                source,
                origin,
                suppress_on_play,
                accumulated_reduction,
                processed,
            } => self.resume_play_cost_continuation_after_pending(
                effect_controller,
                player_id,
                hand_index,
                target,
                cost_delta,
                source,
                origin,
                suppress_on_play,
                accumulated_reduction,
                processed,
            ),
            Hook::InteractiveOptionUseReducer {
                amount,
                player_id,
                source,
                mode,
                cost_policy,
            } => self.resume_interactive_option_use_reducer_after_pending(
                amount,
                player_id,
                source,
                mode,
                cost_policy,
            ),
            // Re-arms itself while a selection is still pending; plays once
            // the chain has drained.
            Hook::PartitionSecondPlay {
                controller,
                source_card,
                card,
            } => self.queue_partition_second_play(controller, source_card, card),
        }
    }

    /// Drain the effect queue. Fires each queued effect in order, pausing
    /// when an effect installs a `pending_selection` or when the queue
    /// contains multiple triggers for a single chooser (installs a
    /// `TriggerOrder` selection and returns).
    ///
    /// Idempotent — safe to call when the queue is already empty. Callers
    /// should invoke this after every `enqueue_triggered` call, and again
    /// after `resolve_selection` unless that call installed a new selection.
    /// Public drain entrypoint. Wraps the inner queue loop with the general
    /// state-based ≤0-DP rules-check (Gap 1 / `G-NO-GENERAL-ZERO-DP-RULES-CHECK`).
    ///
    /// The rules-check runs only at the OUTERMOST drain (`effect_drain_depth == 1`)
    /// — re-entrant drains (an effect body draining via `EffectContext`, or the
    /// batched-deletion deferred-drain flush) observe depth > 1 and skip it, so it
    /// never fires between the sub-steps of one resolving effect (the judge rule:
    /// "rule checks don't happen until an ongoing effect or rule action finishes" —
    /// Q6/Q13/Q14). The primary site is BETWEEN top-level queued effects
    /// (`rules_check_between_queued_effects`, after each `run_queued_effect`), so a
    /// Digimon driven to ≤0 DP by one effect is deleted before the next queued
    /// trigger resolves (Q24). The wrapper adds a final fixpoint sweep for any
    /// ≤0-DP Digimon left when the queue emptied. A parked selection means
    /// resolution is NOT finished; the check defers to the drain that resumes when
    /// the selection resolves.
    pub(crate) fn push_effect_with_identity(&mut self, mut effect: QueuedEffect) {
        if effect.source_identity.is_none() {
            effect.source_identity = Some(effect.source_permanent.and_then(|h| self.source_move_anchor(h)));
        }
        self.effect_queue.push_back(effect);
    }

    fn capture_queued_effect_identities(&mut self) {
        if !self.effect_queue.iter().any(|q| q.source_identity.is_none()) {
            return;
        }
        let pending: Vec<_> = self
            .effect_queue
            .iter()
            .map(|q| (q.source_identity.is_none(), q.source_permanent))
            .collect();
        let captured: Vec<_> = pending
            .iter()
            .map(|(needed, source)| {
                if *needed {
                    Some(source.and_then(|h| self.source_move_anchor(h)))
                } else {
                    None
                }
            })
            .collect();
        for (q, identity) in self.effect_queue.iter_mut().zip(captured) {
            if let Some(identity) = identity {
                q.source_identity = Some(identity);
            }
        }
    }

    pub fn drain_effect_queue(&mut self) {
        self.capture_queued_effect_identities();

        self.effect_drain_depth = self.effect_drain_depth.saturating_add(1);
        // §9-1-5: a used Option whose `[Main]` body has just finished (its
        // last selection resolved, and the resolving callback's deferred-drain
        // scope has closed) is trashed before anything else happens -- "Other
        // effects and rule checks don't interrupt the period between [Main]
        // effect activation and trashing" -- so before the rules check below.
        if self.option_body_pending
            && self.draining_deferred <= self.option_body_outer_deferred
            && self.pending_selection.is_none()
        {
            self.complete_option_body_if_done();
        }
        // Official timing: complete rule processing BEFORE activating queued
        // triggered effects (judge-quiz Q24 — a Digimon driven to ≤0 DP
        // while its trigger was parked is deleted by the rules check first,
        // so the trigger's source is gone when activation is attempted).
        // Outermost entries only; nested drains are mid-effect (Q6/Q13/Q14).
        let mut pre_rules_check_clean = false;
        if self.effect_drain_depth == 1
            && self.draining_deferred == 0
            && !self.option_body_pending
            && self.pending_selection.is_none()
            && !self.game_over
        {
            // §15-4-3-3: the finished effect's window triggers are released
            // first, so the rule check's own triggers pend with them.
            self.release_event_window_triggers();
            pre_rules_check_clean = !self.run_state_based_rules_check();
        } else if self.effect_drain_depth == 1
            && self.option_body_pending
            && self.pending_selection.is_none()
            && !self.game_over
        {
            // Continuous (declarative) effects apply continuously (CR 4.3 §15-1-3)
            // even while rule processing is deferred for the in-flight Option
            // body (e.g. continuous effect immunity or memory-gated auras after
            // paying the Option's use cost).
            self.tick_declarative_effects();
        }
        let fast_empty_queue = pre_rules_check_clean
            && self.effect_queue.is_empty()
            && !self.option_body_pending
            && !self.until_condition_dirty
            && self.security_resolution.as_ref().is_none_or(|state| {
                state.phase != crate::selection::SecurityPhase::SecuritySkillDrain
            })
            && self.pending_hand_discard.is_none()
            && self.pending_deck_discards.is_empty()
            && self.pending_deck_add.is_none()
            && self.pending_added_sources.is_empty();
        if fast_empty_queue {
            self.effect_chain_depth = 0;
        } else {
            self.drain_effect_queue_inner();
        }
        // §1-2-2: the game ends when a player wins or loses -- a §18-3-2
        // infinite-loop draw, a §1-2-6 win/lose effect, a deck-out -- and no
        // flush or rules processing runs after it.
        if self.effect_drain_depth == 1 && !self.game_over && !fast_empty_queue {
            // Fallback flushes. The windows are normally released at the top
            // of the drain loop as soon as the effect that opened them has
            // finished (`release_event_window_triggers`, §15-4-3-2); these
            // catch a window still open when the queue empties. Never inside
            // a deferred-drain scope (`draining_deferred == 0`): an effect is
            // still resolving there, and its windows wait for it (§15-8-3-2).
            // Flush the OnDiscardHand batch window (G-ENGINE-ON-DISCARD-HAND):
            // the causing effect body has finished, so the whole discard batch
            // is known. Fire the trigger ONCE per affected owner (DCGO
            // `DiscardHands()`), then drain the newly-enqueued observers.
            // Deferred to the outermost drain only, and only when not parked on
            // a selection (a park means the effect body is not finished — the
            // resuming drain flushes it). Loop-guarded because an OnDiscardHand
            // observer can itself trash a hand (a nested batch).
            if self.pending_selection.is_none() && !self.game_over && self.draining_deferred == 0 {
                let mut discard_guard: u16 = 0;
                while (self.pending_hand_discard.is_some() || !self.pending_deck_discards.is_empty())
                    && self.pending_selection.is_none()
                    && !self.game_over
                {
                    self.flush_pending_hand_discard();
                    self.flush_pending_deck_discards();
                    if !self.effect_queue.is_empty() {
                        self.drain_effect_queue_inner();
                    }
                    discard_guard += 1;
                    if self.loop_step_ends_game(
                        crate::game::infinite_loop::LoopSite::DiscardFlush,
                        discard_guard,
                    ) {
                        break;
                    }
                }
            }
            // Flush the OnAddToDeck batch window the same way
            // (G-ENGINE-ON-ADD-TO-DECK): the effect body that added cards to a
            // deck has finished, so fire the observer ONCE (DCGO
            // `FireOnAddLibraryAnyone` once per added list), then drain.
            // Every later block re-checks for the §18-3-2 draw: a pass above
            // may have ended the game in it, and nothing runs after that.
            if self.pending_selection.is_none() && !self.game_over && self.draining_deferred == 0 {
                let mut deck_guard: u16 = 0;
                while self.pending_deck_add.is_some()
                    && self.pending_selection.is_none()
                    && !self.game_over
                {
                    self.flush_pending_deck_add();
                    if !self.effect_queue.is_empty() {
                        self.drain_effect_queue_inner();
                    }
                    deck_guard += 1;
                    if self.loop_step_ends_game(
                        crate::game::infinite_loop::LoopSite::DeckAddFlush,
                        deck_guard,
                    ) {
                        break;
                    }
                }
            }
            // Flush the OnAddDigivolutionCards batch windows the same way
            // (G-ENGINE-ON-ADD-DIGIVOLUTION-CARDS): the placing effect body
            // has finished, so each host's added-card batch is complete. Fire
            // ONCE per host (DCGO `AddDigivolutionCards*` once per list;
            // rule 15-5-2), then drain the observers. Loop-guarded because an
            // observer can itself place sources (a nested batch).
            if self.pending_selection.is_none() && !self.game_over && self.draining_deferred == 0 {
                let mut added_guard: u16 = 0;
                while !self.pending_added_sources.is_empty()
                    && self.pending_selection.is_none()
                    && !self.game_over
                {
                    self.flush_pending_added_sources();
                    if !self.effect_queue.is_empty() {
                        self.drain_effect_queue_inner();
                    }
                    added_guard += 1;
                    if self.loop_step_ends_game(
                        crate::game::infinite_loop::LoopSite::AddedSourcesFlush,
                        added_guard,
                    ) {
                        break;
                    }
                }
            }
            let mut guard: u16 = 0;
            loop {
                self.capture_queued_effect_identities();
                if self.draining_deferred > 0 || self.pending_selection.is_some() || self.game_over
                {
                    break;
                }
                // Explicit termination: a pass that acted but changed nothing
                // observable (a 0 DP Digimon that can't be deleted, a trash
                // every protection refuses) has reached the rule check's
                // fixpoint. §17-1-1 defines a rule check as the processing
                // for "certain circumstances"; §17-1-2-1's example ("a rule
                // check will only be performed after the previous rule check
                // is resolved") is what makes the next pass; a pass that
                // changed nothing leaves no new circumstance, so there is no
                // next pass. Without this, such a stable state would spin
                // until the §18-3 loop watch declared a draw that no loop
                // exists for.
                let Some(before) = self.run_state_based_rules_check_with_before_sig() else {
                    break;
                };
                guard += 1;
                if self.loop_step_ends_game(crate::game::infinite_loop::LoopSite::RulesCheck, guard)
                {
                    break;
                }
                // The batched deletion drains its own OnDeletion handlers, but
                // those (or auras expiring with the deleted carrier) may have
                // enqueued further triggers — flush them before the next pass.
                if self.pending_selection.is_none() && !self.effect_queue.is_empty() {
                    self.drain_effect_queue_inner();
                }
                if self.pending_selection.is_none()
                    && self.loop_signature(crate::game::infinite_loop::LoopSite::RulesCheck)
                        == before
                {
                    break;
                }
            }
        }
        self.effect_drain_depth = self.effect_drain_depth.saturating_sub(1);
        // §18-3: the loop watch is NOT reset when the outermost drain settles.
        // A loop can span several outermost drains with no decision between
        // them (an effect that starts a new attack, a turn-structure step that
        // re-fires the same triggers); only a player's decision -- a
        // declinable prompt (`resolve_generic_selection`) or a turn action
        // (`decode_action`, `end_turn`, a declared attack or play) -- starts a
        // new watch. Nothing that happens between two player decisions can
        // legitimately return the whole game to the same state three times.
        // G-ENGINE-TURN-END-MID-EFFECT: a turn end that `check_turn_end` held
        // back while an effect was resolving runs now that the outermost
        // drain has settled with nothing parked (6-1-4-1).
        if self.turn_end_check_deferred
            && self.effect_drain_depth == 0
            && self.draining_deferred == 0
            && self.selection_resolution_depth == 0
            && self.pending_selection.is_none()
        {
            self.check_turn_end();
        }
    }

    /// Release point of one resolution's triggers (§15-4-3-2 "If multiple
    /// effects are triggered before a single rule or effect is resolved, they
    /// all trigger simultaneously"; §15-4-3-5-1 the turn player orders them).
    ///
    /// Called at the top of each `drain_effect_queue_inner` iteration, i.e.
    /// when the drain is about to choose the next pending effect because the
    /// effect, action or rule process before it has FINISHED. Most events
    /// enqueue their observers directly while that processing runs (a source
    /// trash, a deletion, a play, ...) and the deferred-drain scope holds them
    /// (§15-8-3-2). The batch-window events -- an effect trashing from a hand
    /// (`OnDiscardHand`), adding to a deck (`OnAddToDeck`), placing
    /// digivolution cards (`OnAddDigivolutionCards`) -- only record a window
    /// and enqueue on flush. Flushing them HERE, before the batch stamp below,
    /// puts every trigger the one resolution raised into ONE batch, so they
    /// are offered as one pool. They used to flush only once the whole queue
    /// had emptied, so e.g. Crowmon (BT26-076)'s [When Digivolving] offered
    /// its Tamer-trash observers and its hand-trash observers as two
    /// successive pools. A trigger activated from the pool is a resolution of
    /// its own: its windows flush when IT finishes, into a newer (derived,
    /// §15-4-5-2) batch, never into the outer pool.
    ///
    /// Also called right before each rule check of the outermost drain
    /// (`rules_check_between_queued_effects` and the wrapper's pre-inner
    /// check): the rule check runs its own nested drain, and its triggers
    /// trigger simultaneously with the finished effect's (§15-4-3-3).
    ///
    /// Only at the outermost drain (`effect_drain_depth == 1`), with no
    /// deferred-drain scope open (`draining_deferred == 0`) and nothing
    /// parked. A drain entered while an effect is still resolving (a direct
    /// `drain_effect_queue()` from a step of a resumed body, with the
    /// selection-resolution scope open) leaves the windows open; so does the
    /// post-queue fallback flush in `drain_effect_queue`, which has the same
    /// `draining_deferred == 0` guard. The windows are released by the drain
    /// that runs when that scope closes, i.e. when the effect has finished.
    /// Enqueue-only; trigger qualifiers are decided at the flush, as before.
    /// G-ENGINE-MULTI-EVENT-TRIGGERS-SPLIT-INTO-SUCCESSIVE-POOLS.
    fn release_event_window_triggers(&mut self) {
        if self.effect_drain_depth != 1
            || self.draining_deferred != 0
            || self.pending_selection.is_some()
            || self.game_over
        {
            return;
        }
        self.flush_pending_hand_discard();
        self.flush_pending_deck_discards();
        self.flush_pending_deck_add();
        self.flush_pending_added_sources();
    }

    /// State-based ≤0-DP rules-check run BETWEEN top-level queued effects (after
    /// each `run_queued_effect`). Q24: a Digimon driven to ≤0 DP by one effect is
    /// deleted by the rules-check before the next queued trigger resolves. Runs
    /// only at the outermost drain (`effect_drain_depth == 1`) and only when
    /// resolution isn't parked on a selection — so it never fires between the
    /// sub-steps of one resolving effect (Q6/Q13/Q14).
    fn rules_check_between_queued_effects(&mut self) {
        if self.effect_drain_depth == 1
            && self.draining_deferred == 0
            && self.pending_selection.is_none()
        {
            // §15-4-3-3: a rule check's triggers trigger simultaneously with
            // the others at that timing -- release the finished effect's
            // window triggers BEFORE the rule check's nested drain stamps its
            // batch, so they share one pool.
            self.release_event_window_triggers();
            self.run_state_based_rules_check();
        }
    }

    /// One step of drain processing at `site`, the `steps`-th since the
    /// count last restarted. Returns `true` when processing must stop because
    /// the game has ended in the §18-3-2 infinite-loop draw: the step
    /// completed a repeating state (`watch_for_infinite_loop`), or the count
    /// passed the far `MAX_CHAIN_DEPTH` backstop.
    fn loop_step_ends_game(
        &mut self,
        site: crate::game::infinite_loop::LoopSite,
        steps: u16,
    ) -> bool {
        if self.watch_for_infinite_loop(site) {
            return true;
        }
        if steps > MAX_CHAIN_DEPTH {
            self.declare_infinite_loop_draw(steps, true);
            return true;
        }
        false
    }

    /// Inner queue-drain loop (the historical `drain_effect_queue` body).
    /// Resolves triggered effects until the queue empties or a selection parks.
    /// Runs the state-based rules-check between top-level queued effects via
    /// `rules_check_between_queued_effects`; the final fixpoint sweep is the
    /// wrapper's job.
    fn drain_effect_queue_inner(&mut self) {
        loop {
            if self.pending_selection.is_some() {
                return;
            }
            // §1-2-2: the game ended (an infinite-loop draw, a win/lose effect,
            // possibly in a nested drain an effect body performed); nothing
            // more resolves.
            if self.game_over {
                self.effect_queue.clear();
                return;
            }
            // §15-16-10-2 / Q6813: a [Security] effect activates immediately,
            // without pending activation. The check / removal observers
            // captured at the reveal (and anything the [Security] bodies
            // derive) wait until every body on the current revealed card has
            // completed, including parked choices; they resolve in
            // `SecurityPhase::OnSecurityCheckDrain`. Run one body per
            // iteration; never continue a multi-Security fast path past a
            // pending prompt. Inside a deferred-drain scope a body is still
            // resolving (§15-8-3-2): the scope's own drain re-enters here.
            if let Some(state) = self
                .security_resolution
                .as_ref()
                .filter(|state| state.phase == crate::selection::SecurityPhase::SecuritySkillDrain)
            {
                if self.draining_deferred > 0 {
                    return;
                }
                let card = state.revealed_card;
                if let Some(index) = self.effect_queue.iter().position(|qe| {
                    qe.timing == EffectTiming::SecuritySkill && qe.source_card == card
                }) {
                    // Immediate Security bodies still obey activation gates.
                    // This path bypasses the ordinary trigger-bundle filter;
                    // apply its eligibility checks before offering or running
                    // the body, including mandatory clauses with a cost gate.
                    if self.queued_effect_opt_exhausted(index)
                        || !self.queued_effect_condition_passes(index)
                        || !self.queued_effect_index_is_live(index)
                    {
                        self.effect_queue.remove(index);
                        continue;
                    }
                    // The same "you may" classifier as a lone queued trigger
                    // (`single_trigger_optional_prompt`, §15-7 / §15-7-4).
                    let prompt = if self.effect_queue[index].is_optional {
                        let candidate = self.effect_queue[index].clone();
                        self.single_trigger_optional_prompt(&candidate)
                    } else {
                        None
                    };
                    if prompt == Some(SingleTriggerOptionalPrompt::PreCost) {
                        let controller = self.effect_queue[index].controller;
                        self.install_trigger_order_selection(controller, &[index], true);
                        return;
                    }
                    let qe = self
                        .effect_queue
                        .remove(index)
                        .expect("index from position() is in-bounds");
                    if prompt == Some(SingleTriggerOptionalPrompt::Outer) {
                        self.install_outer_optional_trigger_selection(qe);
                        return;
                    }
                    self.enter_deferred_drain();
                    self.run_queued_effect(qe);
                    self.draining_deferred = self.draining_deferred.saturating_sub(1);
                    self.rules_check_between_queued_effects();
                    continue;
                }
                return;
            }
            // §9-1-5: a used Option whose `[Main]` body has just finished is
            // disposed before any trigger that body caused resolves. Skipped
            // inside a deferred-drain scope (the body is still running there);
            // the flush at scope exit re-enters here.
            if self.option_body_pending
                && self.draining_deferred <= self.option_body_outer_deferred
            {
                self.complete_option_body_if_done();
                if self.pending_selection.is_some() {
                    return;
                }
            }
            // §15-4-3-2: the effect (or action / rule process) that ran
            // before this iteration has finished; release the observers its
            // batch-window events left pending, so they are stamped into the
            // SAME trigger batch as its directly-enqueued ones below.
            self.release_event_window_triggers();
            if self.effect_queue.is_empty() {
                // Track H §3 Phase 4i superseded the prior inline-fire
                // flush: granted-triggered-effect entries now ride the
                // standard `QueuedEffect` queue via `granted_effect_id`
                // so they compose with selections, max-per-turn, etc.
                // The `pending_granted_fires` Vec is no longer driven
                // by enqueue_from_permanent; left in place as a no-op
                // (and remains usable by raw_rust callers of
                // `Game::fire_granted_triggered_effects`).
                self.effect_chain_depth = 0;
                self.reevaluate_until_condition_modifiers_if_dirty();
                return;
            }

            self.effect_chain_depth = self.effect_chain_depth.saturating_add(1);
            // §18-3-1 / §18-3-2: the same pending entries over the same board
            // again, with no declinable decision since, is an infinite loop
            // neither player can stop (a declinable decision resets the
            // watch, so a loop with an optional "you may" in it keeps
            // repeating while its owner accepts, §18-3-3-3; a forced pick
            // does not). The game ends in a draw; the queue is never
            // dropped with the game going on.
            if self.loop_step_ends_game(
                crate::game::infinite_loop::LoopSite::Queue,
                self.effect_chain_depth,
            ) {
                return;
            }

            // 9-1-4 / 15-8-3-2: the `[Main]` body of an Option that an effect
            // USED is part of the RESOLUTION of the effect that used it. It is
            // not itself an effect "pending activation", so it may neither be
            // deferred behind a sibling trigger that was already queued nor be
            // offered as one of that player's simultaneous items in a
            // `TriggerOrder` bundle: "trigger-type effects can't activate
            // during the processing for a rule or effect" (15-8-3-2), "effects
            // that are pending activation must be activated 1 at a time"
            // (15-4-4-2), and "the activation order is determined ... by
            // choosing the next pending activation effect AFTER each effect
            // has been resolved" (15-4-3-4). While that body is still queued it
            // is therefore the ONLY entry this drain may run — every other
            // queued trigger stays put until the using effect has finished.
            //
            // DCGO agrees structurally: `CardController.cs`
            // `UseOptionClass.UseOption` runs the `OptionSkill` INLINE inside
            // the using coroutine, so the stacked triggers only resolve once
            // that coroutine returns.
            //
            // G-ENGINE-USED-OPTION-BODY-VS-PENDING-SIBLING-TRIGGER
            // (reproducer: BeelStarmon (X Antibody) (EX7-073) Clause 1 uses
            // Bind Red Trigger (P-180), whose `[Main]` tucks itself under the
            // Digimon as the second `[Three Musketeers]`-trait digivolution
            // card that the still-pending Clause 2 needs to pay its cost).
            if self.option_body_pending {
                if let Some(idx) = self.queued_option_main_index() {
                    let qe = self
                        .effect_queue
                        .remove(idx)
                        .expect("index from queued_option_main_index is in-bounds");
                    // The paid Option body remains first, but optional processing
                    // conditions inside it must retain their legal decline gate.
                    // Outer-only on purpose, not `install_single_trigger_optional_gate`:
                    // the shared gate would also add its pre-cost decline shape to
                    // a used Option's body -- a behaviour change outside
                    // §15-15-7-4's scope (G-ENGINE-REFIRED-EFFECT-SKIPS-OPTIONAL-DECISION).
                    if qe.is_optional && self.queued_effect_wants_outer_optional_prompt(&qe) {
                        self.install_outer_optional_trigger_selection(qe);
                        return;
                    }
                    // Same deferred-drain scope the ordinary single-entry path
                    // uses, so triggers the body causes stay queued until it
                    // has resolved.
                    self.enter_deferred_drain();
                    self.run_queued_effect(qe);
                    self.draining_deferred = self.draining_deferred.saturating_sub(1);
                    // §9-1-5: the used Option is trashed in the step that
                    // finishes its `[Main]` body, uninterrupted -- before the
                    // rules check below and before any trigger the body
                    // caused is offered -- also when the use is an effect's,
                    // from inside that effect's selection callback (the
                    // baseline depth is then > 0). (A body that parked a
                    // selection is disposed once that selection's resolution
                    // has finished the body: see the top of
                    // `drain_effect_queue`.)
                    if self.draining_deferred <= self.option_body_outer_deferred {
                        self.complete_option_body_if_done();
                    }
                    if self.draining_deferred > 0 && !self.option_body_pending {
                        // An Option used by an effect that is still resolving
                        // (an effect-driven use; the baseline depth is > 0):
                        // its `[Main]` body is part of that effect's
                        // resolution and has finished, but the effect has
                        // not. Nothing pending activates and no rule check
                        // runs until it has (§15-8-3-2, §17-1-2-2); the
                        // scope's own drain then offers the Option's triggers
                        // with the rest of that effect's (§15-4-3-2).
                        return;
                    }
                    self.rules_check_between_queued_effects();
                    continue;
                }
                if self.draining_deferred > self.option_body_outer_deferred {
                    // The body has been popped but `complete_option_body_if_done`
                    // has not released it yet: we are INSIDE the `[Main]`'s
                    // resolution, reached through a nested `drain_effect_queue`
                    // that one of its steps performed (the security-removal
                    // observer dispatch in `fire_effect_security_removal` is the
                    // driver). 15-8-3-2 again: nothing pending may activate here.
                    // Hold the queue for the outer drain, which re-enters once
                    // the body has finished and the Option has been disposed.
                    return;
                }
            }

            // §15-4-5-2/3 (digest.md): an effect that triggers while a
            // pending effect is being resolved ("derived triggering") is
            // activated BEFORE the effects that were already pending. Stamp
            // every not-yet-stamped entry -- everything enqueued since the
            // previous iteration, i.e. by the effect that just resolved (or by
            // the action / rule processing that started this drain) -- with a
            // fresh batch id, then stage ONLY the newest batch. Batches nest
            // naturally: a derived batch's own derived triggers get a still
            // higher id, and an older batch resumes once every newer one has
            // emptied. DCGO: `MultipleSkills.cs` resolves newly triggered
            // effects in a nested `TriggeredSkillProcess` before returning to
            // the still-pending list. G-ENGINE-TRIGGER-ORDER-DERIVED-FIRST.
            self.stamp_unstamped_trigger_batch();
            let top_batch = self
                .effect_queue
                .iter()
                .map(|qe| qe.trigger_batch)
                .max()
                .unwrap_or(0);

            let Some(chooser) = self.next_chooser_in_batch(top_batch) else {
                self.effect_chain_depth = 0;
                return;
            };

            // Filter queued triggers whose clause-level condition would
            // currently fail. They would resolve as no-ops if fired
            // (condition check in `run_queued_effect_inner` skips the
            // body), so they shouldn't inflate `bundle.len()` and force a
            // spurious `TriggerOrder` prompt over a single fireable
            // trigger. Mirrors DCGO's "collect ICardEffects with
            // CanUseCondition passing" semantic — the trigger queue
            // should only surface user-visible choices for triggers
            // that have at least one viable effect path.
            //
            // **Non-destructive filter (2026-05-24, may-dna-digivolve-now
            // follow-up).** The exclusion is transient to this iteration:
            // entries stay in `effect_queue` so a later iteration can
            // re-evaluate their condition after a sibling trigger's body
            // has mutated state. Canonical case: BT22-008's `[EoT]`
            // inherited DNA digivolve creates an Omnimon-named Digimon
            // mid-drain → BT17-081's slot 2 `[EoT]` clause (gated on
            // `any_permanent: { name_contains: Omnimon }`) now passes its
            // condition and fires the "1 of your Omnimon may attack a
            // player" prompt in the SAME EoT batch, matching DCGO.
            //
            // Source-liveness is NOT checked here: it can become false
            // mid-drain due to a sibling trigger's body trashing the source,
            // and the run-time check handles that case. An EXHAUSTED
            // once-per-turn count IS excluded (it only rises within a turn):
            // an OPT-spent entry left in the bundle forced a dead
            // `TriggerOrder` decision whose pick resolved as a no-op
            // (G-ENGINE-OPT-SPENT-TRIGGER-IN-TRIGGER-ORDER /
            // G-ENGINE-OPT-NOOP-REQUEUE).
            let non_firing: Vec<usize> =
                self.non_firing_queued_effect_indices_for(chooser, top_batch);

            let bundle: Vec<usize> = self
                .effect_queue
                .iter()
                .enumerate()
                .filter_map(|(i, qe)| {
                    (qe.controller == chooser
                        && qe.trigger_batch == top_batch
                        && !non_firing.contains(&i))
                    .then_some(i)
                })
                .collect();

            if bundle.is_empty() {
                // Every queued effect for this chooser is currently
                // non-firing. They can't fire on their own — and no
                // OTHER chooser's body can mutate state to satisfy them
                // (the queue is per-chooser-batched). Drop them and
                // continue with the next chooser.
                //
                // Reverse-order removal so earlier indices stay valid.
                for idx in non_firing.into_iter().rev() {
                    self.effect_queue.remove(idx);
                }
                continue;
            }

            // G-ENGINE-ON-SUSPEND-BATCH: one suspend action that suspends
            // several permanents is ONE `OnSuspend` event (rule 15-5-2: a
            // condition met several times at once triggers once; DCGO fires a
            // single `OnTappedAnyone` carrying the whole `Permanents` list).
            // The engine enqueues one entry per suspended permanent, so the
            // same observer can sit in this bundle several times. Keep the
            // FIRST FIRING entry per observer and drop the rest — the
            // non-firing ones were already excluded above, so "any of the
            // batched permanents satisfies the condition" is preserved.
            {
                let mut seen = std::collections::HashSet::new();
                let dup: Vec<usize> = bundle
                    .iter()
                    .copied()
                    .filter(|&i| {
                        let qe = &self.effect_queue[i];
                        qe.timing == EffectTiming::OnSuspend
                            && !seen.insert(format!(
                                "{:?}|{:?}|{}|{:?}|{:?}",
                                qe.source_card,
                                qe.source_permanent,
                                qe.effect_slot,
                                qe.granted_effect_id,
                                qe.keyword_effect
                            ))
                    })
                    .collect();
                if !dup.is_empty() {
                    for idx in dup.into_iter().rev() {
                        self.effect_queue.remove(idx);
                    }
                    continue;
                }
            }

            if bundle.len() == 1 {
                let idx = bundle[0];
                // A lone OPTIONAL effect parks its "you may" decision before
                // its body; `single_trigger_optional_prompt` (evaluated ONCE,
                // here) picks the shape, and documents both:
                // - `PreCost`: the one-entry `TriggerOrder` (with PASS) over the
                //   still-queued entry, so the player can decline an activation
                //   cost before it is paid; its callback runs the effect via
                //   `run_queued_effect`, so it gets no second (outer) prompt.
                // - `Outer` (G-OUTER-OPTIONAL-NOT-INSTALLED): an explicit
                //   accept / decline, parked after the entry leaves the queue.
                // §15-7-4 (Ver. 4.3): an unpayable condition yields neither;
                // `run_queued_effect_inner` then drops the effect as if
                // declined. Refired effects and `TriggerOrder` picks share the
                // classifier through `install_single_trigger_optional_gate`.
                let prompt = if self.effect_queue[idx].is_optional {
                    let qe = self.effect_queue[idx].clone();
                    self.single_trigger_optional_prompt(&qe)
                } else {
                    None
                };
                if prompt == Some(SingleTriggerOptionalPrompt::PreCost) {
                    self.install_trigger_order_selection(chooser, &bundle, true);
                    return;
                }
                let qe = self
                    .effect_queue
                    .remove(idx)
                    .expect("bundle index in-bounds by construction");
                if prompt == Some(SingleTriggerOptionalPrompt::Outer) {
                    self.install_outer_optional_trigger_selection(qe);
                    return;
                }
                // Every queued effect's body runs as ONE effect: triggers it
                // causes (e.g. `[On Deletion]` of a Digimon the body deletes)
                // stay queued until it has resolved — "trigger-type effects
                // can't activate during the processing for a rule or effect"
                // (general_rule.pdf 15-8-3-2). For an Option's `[Main]` the
                // Option is also disposed first (9-1-5 — see
                // `complete_option_body_if_done`). Originally scoped to
                // OptionMain (P-170); generalized for EX4-074's [End of
                // Attack], whose self-deletion [On Deletion] resolved before
                // the body's own target pick (DCGO stacks it and drains after
                // the body returns). Manual decrement (no flush): this loop
                // continues the drain itself. A body that parks leaves the
                // scope here; its resume runs in `resolve_generic_selection`'s
                // own deferred scope, so no counter leaks across the park.
                self.enter_deferred_drain();
                self.run_queued_effect(qe);
                self.draining_deferred = self.draining_deferred.saturating_sub(1);
                self.rules_check_between_queued_effects();
                continue;
            }

            // §2.5i: a security-reveal bundle coming from a single
            // revealed card must auto-fire in collection order with no
            // prompt. Python's `_execute_security_checks` iterates the
            // effect list in order and fires each; Rust previously
            // installed a `TriggerOrder` selection for `≥2` effects.
            let is_single_source_security = bundle.iter().all(|&i| {
                let qe = &self.effect_queue[i];
                qe.timing == EffectTiming::SecuritySkill
            }) && bundle
                .iter()
                .map(|&i| self.effect_queue[i].source_card)
                .all(|sc| sc == self.effect_queue[bundle[0]].source_card);

            if is_single_source_security {
                // Drain in the same order the queue holds them.
                let indices = bundle.clone();
                for (k, &i) in indices.iter().enumerate() {
                    // Each remove shifts later indices down by one
                    // relative to `i`. Subtract `k` to compensate.
                    let qe = self
                        .effect_queue
                        .remove(i - k)
                        .expect("bundle index in-bounds by construction");
                    self.run_queued_effect(qe);
                }
                self.rules_check_between_queued_effects();
                continue;
            }

            // Multi-trigger bundle — install a TriggerOrder selection.
            // Cap at HAND_MAIN_LIMIT (30) to fit the reused 30-59 action
            // range. Overflow auto-fires in collection order after the prompt
            // completes (rare; see the cap handling inside install_*).
            //
            // The pick only decides the ORDER: an optional pick keeps its own
            // decline (outer-optional prompt, or the pre-cost decline for an
            // activation-cost effect) via `run_picked_trigger`. The
            // TriggerOrder PASS bit (all-optional bundles only) declines the
            // whole bundle.
            let any_mandatory = bundle.iter().any(|&i| !self.effect_queue[i].is_optional);
            self.install_trigger_order_selection(chooser, &bundle, !any_mandatory);
            return;
        }
    }

    /// Collect every trigger from one completed evolution before resolving any
    /// of them (§15-4-3-2). The controller chooses among self timings and global
    /// observers together; derived events still receive their own queue batch.
    /// `card` is captured at commit time so an earlier trigger removing the
    /// evolved permanent cannot change the global observer's event identity.
    pub(crate) fn fire_digivolve_event_triggers(
        &mut self,
        permanent: PermanentHandle,
        card: CardHandle,
        effect_initiated: bool,
        dna_origin: bool,
    ) {
        if let Some(count) = self.digivolutions_this_turn.get_mut(permanent.player as usize) {
            *count = count.saturating_add(1);
        }
        let previous_dna_origin = self.current_dna_origin;
        // A non-DNA evolution caused by a DNA effect still has non-DNA
        // self triggers; do not inherit its caller's origin while collecting.
        self.current_dna_origin = Some(dna_origin);
        // The self [When Digivolving] context records whether an effect did
        // the digivolving (DCGO `IsByEffect` on the WhenDigivolving
        // hashtable), as the OnPlay context does for an effect play.
        let previous_wd_effect = self.pending_digivolve_effect_initiated;
        self.pending_digivolve_effect_initiated = effect_initiated;
        self.enqueue_triggered(
            EffectTiming::WhenDigivolving,
            TriggerSource::Permanent(permanent),
        );
        self.pending_digivolve_effect_initiated = previous_wd_effect;
        if dna_origin {
            self.enqueue_triggered(
                EffectTiming::OnDnaDigivolve,
                TriggerSource::Permanent(permanent),
            );
        }
        self.enqueue_triggered(
            EffectTiming::OnDigivolve,
            TriggerSource::Digivolved {
                player: permanent.player,
                permanent,
                card,
                effect_initiated,
                dna_origin,
            },
        );
        // Every queued effect captured its origin. Restore the caller before
        // draining so nested events do not inherit a temporary DNA scope.
        self.current_dna_origin = previous_dna_origin;
        // A digivolution an effect performs (DemiMeramon EX13-004's "may
        // digivolve into ... If this effect digivolved, trash your top
        // security card") is part of that effect's processing: its triggers
        // wait for the effect to finish (§15-8-3-2) and pend with the rest of
        // what it triggered (§15-4-3-2). DCGO's `DigivolveIntoHandOrTrashCard`
        // only stacks them (`StackSkillInfos`) and runs the effect's tail
        // first. A player's digivolve action has no effect around it, so it
        // drains here as before. G-ENGINE-EFFECT-DIGIVOLVE-WD-DRAINS-MID-BODY.
        self.maybe_drain_effect_queue();
    }

    // ─── Internal helpers ───────────────────────────────────────────

    fn trigger_context_for_source(
        &mut self,
        source: &TriggerSource,
        source_permanent: Option<PermanentHandle>,
        timing: EffectTiming,
    ) -> TriggerContext {
        let mut context = match *source {
            TriggerSource::Permanent(handle) => TriggerContext {
                target_permanent: Some(handle),
                target_card: (self.top_card_handle(handle)).into(),
                source_player: Some(handle.player),
                // `cause` is only meaningful for the OnDeletion timing: it
                // forwards the active deletion cause (set by
                // delete_permanent_with_cause before enqueueing OnDeletion,
                // override-first via observed_deletion_event_cause) so
                // event_cause predicates in on_deletion YAML clauses can
                // inspect it (e.g. "not battle"). `TriggerSource::Permanent`
                // is shared by non-deletion timings (OnPlay, OnDigivolve,
                // CounterEffect, …) — leave `cause` at `None` for those.
                cause: (timing == EffectTiming::OnDeletion)
                    .then(|| self.observed_deletion_event_cause())
                    .flatten(),
                // For the OnPlay firing, forward whether the play was
                // effect-driven so `played_by_effect` can read it (BT25-080
                // "if played by an effect"). `pending_play_effect_initiated`
                // is set by `fire_play_event_triggers` only around the OnPlay
                // enqueue; it is `false` for every other timing/source.
                effect_initiated: timing == EffectTiming::OnPlay
                    && self.pending_play_effect_initiated,
                // The [When Digivolving] firing of a digivolution an effect
                // performed. Kept apart from `effect_initiated` so the On
                // Play-only `played_by_effect` (BT24-023 "IsByEffect &&
                // CanTriggerOnPlay") is unchanged; `event_is_effect_initiated`
                // reads both.
                self_digivolve_effect_initiated: timing == EffectTiming::WhenDigivolving
                    && self.pending_digivolve_effect_initiated,
                digivolved_from_trash: timing == EffectTiming::WhenDigivolving
                    && self.pending_digivolve_from_trash,
                played_by_decode: timing == EffectTiming::OnPlay && self.pending_play_by_decode,
                digixros_count: (timing == EffectTiming::OnPlay)
                    .then(|| {
                        self.pending_digixros_transaction
                            .as_ref()
                            .filter(|tx| {
                                tx.is_digixros && Some(tx.played_card) == self.top_card_handle(handle)
                            })
                            .map(|tx| tx.digixros_count)
                    })
                    .flatten(),
                ..TriggerContext::default()
            },
            TriggerSource::PlayerBattleArea(player) => TriggerContext {
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                source_player: Some(player),
                ..TriggerContext::default()
            },
            TriggerSource::PlayerBattleAreaAttack {
                player,
                attacker,
                card,
            } => TriggerContext {
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                event_permanent: Some(attacker),
                event_card: (Some(card)).into(),
                source_player: Some(player),
                ..TriggerContext::default()
            },
            TriggerSource::PlayerBreedingArea(player) => TriggerContext {
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                source_player: Some(player),
                ..TriggerContext::default()
            },
            TriggerSource::SecurityRevealed { defender, card } => TriggerContext {
                target_card: (Some(card)).into(),
                event_card: (Some(card)).into(),
                source_player: Some(defender),
                was_security_skill: true,
                // "if removed from by effects" (BT26-089) — see
                // `pending_security_loss_effect_initiated`.
                effect_initiated: timing == EffectTiming::OnLoseSecurity
                    && self.pending_security_loss_effect_initiated,
                ..TriggerContext::default()
            },
            TriggerSource::SecurityStackCard { player, card } => TriggerContext {
                target_card: (Some(card)).into(),
                event_card: (Some(card)).into(),
                source_player: Some(player),
                was_security_skill: false,
                ..TriggerContext::default()
            },
            TriggerSource::OnSecurityCheck {
                attacker,
                defender,
                revealed_card,
                ..
            } => TriggerContext {
                target_permanent: Some(attacker),
                target_card: (Some(revealed_card)).into(),
                event_card: (Some(revealed_card)).into(),
                event_host_permanent: Some(attacker),
                event_host_card: self.top_card_handle(attacker),
                source_player: Some(defender),
                was_security_skill: false,
                ..TriggerContext::default()
            },
            TriggerSource::OnCheckFaceUpSecurity {
                attacker,
                defender,
                revealed_card,
            } => TriggerContext {
                target_permanent: Some(attacker),
                target_card: (Some(revealed_card)).into(),
                event_card: (Some(revealed_card)).into(),
                event_host_permanent: Some(attacker),
                event_host_card: self.top_card_handle(attacker),
                source_player: Some(defender),
                was_security_skill: false,
                ..TriggerContext::default()
            },
            TriggerSource::MovedFromBreeding {
                player,
                permanent,
                card,
            } => TriggerContext {
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                event_permanent: Some(permanent),
                event_card: (Some(card)).into(),
                source_player: Some(player),
                ..TriggerContext::default()
            },
            TriggerSource::Digivolved {
                player,
                permanent,
                card,
                effect_initiated,
                dna_origin,
            } => TriggerContext {
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                event_permanent: Some(permanent),
                event_card: (Some(card)).into(),
                source_player: Some(player),
                effect_initiated,
                dna_origin,
                digivolved_from_trash: self.pending_digivolve_from_trash,
                ..TriggerContext::default()
            },
            TriggerSource::HandGained {
                player,
                effect_initiated,
                cause_is_digimon,
                cause_effect,
            } => TriggerContext {
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                // The player whose hand gained cards. `event_add_to_hand_player`
                // predicates compare this against the observer's controller.
                affected_player: Some(player),
                source_player: cause_effect.map(|c| c.controller).or(Some(player)),
                source_effect: cause_effect,
                event_cause_effect: cause_effect,
                effect_initiated,
                event_cause_is_digimon: cause_is_digimon,
                ..TriggerContext::default()
            },
            TriggerSource::EnteredField {
                player,
                permanent,
                card,
                effect_initiated,
            } => TriggerContext {
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                event_permanent: Some(permanent),
                event_card: (Some(card)).into(),
                source_player: Some(player),
                effect_initiated,
                played_from_trash: self.pending_play_from_trash,
                played_by_decode: self.pending_play_by_decode,
                ..TriggerContext::default()
            },
            TriggerSource::Linked { player, host, card } => TriggerContext {
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                event_permanent: Some(host),
                event_card: (Some(card)).into(),
                event_source_card: Some(card),
                event_host_card: self.top_card_handle(host),
                event_host_permanent: Some(host),
                source_player: Some(player),
                ..TriggerContext::default()
            },
            TriggerSource::OptionPlaced {
                player,
                permanent,
                linked_host,
                card,
            } => TriggerContext {
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                event_permanent: permanent,
                event_card: (Some(card)).into(),
                event_source_card: Some(card),
                event_host_card: linked_host.and_then(|h| self.top_card_handle(h)),
                event_host_permanent: linked_host,
                source_player: Some(player),
                ..TriggerContext::default()
            },
            // NO `target_permanent` / `target_card`: every `event_*`
            // predicate falls back to those when `event_permanent` is absent,
            // and an Option use has no event permanent — seeding them with
            // the OBSERVER would make `event_target_owner: you` read the
            // observer's own controller (vacuously "you"). With them unset
            // the owner resolves from `event_card` (the used Option), which
            // is DCGO's `cardSource.Owner == card.Owner`
            // (WhenUseOption.cs:13).
            TriggerSource::OptionUsed { player, card } => TriggerContext {
                event_card: (Some(card)).into(),
                event_source_card: Some(card),
                source_player: Some(player),
                ..TriggerContext::default()
            },
            TriggerSource::OptionTrashed {
                player,
                card,
                cause,
                last_state,
            } => TriggerContext {
                subject: (Some(crate::trigger_context::EventSubject::Card {
                    card,
                    zone: crate::enums::Zone::BattleArea,
                })).into(),
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                event_card: (Some(card)).into(),
                affected_player: Some(player),
                source_player: Some(player),
                cause: Some(crate::trigger_context::EventCause::from(cause)),
                option_last_field_state: Some(last_state),
                moved_card_sets: (vec![crate::trigger_context::MovedCardSet {
                    cards: vec![card],
                    from: Some(crate::enums::Zone::BattleArea),
                    to: Some(crate::enums::Zone::Trash),
                }]).into(),
                ..TriggerContext::default()
            },
            TriggerSource::EventObserved {
                player,
                permanent,
                card,
                effect_initiated,
            } => TriggerContext {
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                event_permanent: Some(permanent),
                event_card: (Some(card)).into(),
                source_player: Some(player),
                effect_initiated,
                ..TriggerContext::default()
            },
            TriggerSource::AttackTargetChanged {
                player,
                attacker,
                card,
                old_target,
                new_target,
                reason,
            } => TriggerContext {
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                event_permanent: Some(attacker),
                event_card: (Some(card)).into(),
                attack_target_change: Some(crate::trigger_context::AttackTargetChange {
                    attacker,
                    old_target,
                    new_target,
                    reason,
                    controller: player,
                }),
                source_player: Some(player),
                ..TriggerContext::default()
            },
            TriggerSource::BlockDeclared {
                attacker,
                blocker,
                card,
            } => TriggerContext {
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                event_permanent: Some(attacker),
                event_card: (Some(card)).into(),
                event_host_permanent: Some(blocker),
                event_host_card: self.top_card_handle(blocker),
                source_player: Some(attacker.player),
                ..TriggerContext::default()
            },
            TriggerSource::SourceTrashedFromStack {
                player,
                host,
                host_card,
                card,
                cause,
            } => TriggerContext {
                subject: (Some(crate::trigger_context::EventSubject::Card {
                    card,
                    zone: crate::enums::Zone::BattleArea,
                })).into(),
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                event_card: (Some(card)).into(),
                event_source_card: Some(card),
                event_host_card: Some(host_card),
                // Rule-trashed sources (from return_to_hand / return_to_deck /
                // grouped_return / place_in_security) are emitted AFTER
                // `battle_area.remove(handle.index)` compacts the Vec, so
                // `host` would alias the shifted neighbor permanent.
                event_host_permanent: if matches!(cause, crate::trigger_context::EventCause::Rule) {
                    None
                } else {
                    Some(host)
                },
                affected_player: Some(player),
                source_player: Some(player),
                cause: Some(cause),
                effect_initiated: !matches!(
                    cause,
                    crate::trigger_context::EventCause::Rule
                        | crate::trigger_context::EventCause::BattleDeletion
                ),
                moved_card_sets: (vec![crate::trigger_context::MovedCardSet {
                    cards: vec![card],
                    from: Some(crate::enums::Zone::BattleArea),
                    to: Some(crate::enums::Zone::Trash),
                }]).into(),
                ..TriggerContext::default()
            },
            TriggerSource::TopCardsTrashed {
                player,
                host,
                host_card,
                ref cards,
                cause,
            } => TriggerContext {
                subject: (Some(crate::trigger_context::EventSubject::Permanent(host))).into(),
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                // The host whose top card(s) were trashed (`event_host_*`
                // leaves). The trashed batch rides in `moved_card_sets`; the
                // single-card `event_card` is set only for a one-card batch
                // (<Armor Purge>, <De-Digivolve> trashing 1) so a multi-card
                // instance is never mis-gated by a one-card alias.
                event_card: (if cards.len() == 1 { Some(cards[0]) } else { None }).into(),
                event_host_card: Some(host_card),
                event_host_permanent: Some(host),
                event_permanent: Some(host),
                affected_player: Some(player),
                source_player: Some(player),
                cause: Some(cause),
                effect_initiated: !matches!(
                    cause,
                    crate::trigger_context::EventCause::Rule
                        | crate::trigger_context::EventCause::BattleDeletion
                ),
                moved_card_sets: (vec![crate::trigger_context::MovedCardSet {
                    cards: cards.clone(),
                    from: Some(crate::enums::Zone::BattleArea),
                    to: Some(crate::enums::Zone::Trash),
                }]).into(),
                ..TriggerContext::default()
            },
            TriggerSource::LinkCardTrashed {
                player,
                host,
                host_card,
                card,
                cause,
            } => TriggerContext {
                subject: (Some(crate::trigger_context::EventSubject::Card {
                    card,
                    zone: crate::enums::Zone::BattleArea,
                })).into(),
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                event_card: (Some(card)).into(),
                event_host_card: Some(host_card),
                event_host_permanent: Some(host),
                affected_player: Some(player),
                source_player: Some(player),
                cause: Some(cause),
                effect_initiated: !matches!(
                    cause,
                    crate::trigger_context::EventCause::Rule
                        | crate::trigger_context::EventCause::BattleDeletion
                ),
                moved_card_sets: (vec![crate::trigger_context::MovedCardSet {
                    cards: vec![card],
                    from: Some(crate::enums::Zone::BattleArea),
                    to: Some(crate::enums::Zone::Trash),
                }]).into(),
                ..TriggerContext::default()
            },
            // Sibling of SourceTrashedFromStack; the returned card moved to the
            // DECK, so the `moved_card_sets` destination is `Deck` (bottom).
            // Same host / event-card context so the host-scoped
            // (`event_host_permanent_is_source`) and event-card-name
            // (`event_card_name_contains`) observer gates resolve identically.
            TriggerSource::SourceReturnedToDeckBottom {
                player,
                host,
                host_card,
                card,
                cause,
            } => TriggerContext {
                subject: (Some(crate::trigger_context::EventSubject::Card {
                    card,
                    zone: crate::enums::Zone::Deck,
                })).into(),
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                event_card: (Some(card)).into(),
                event_source_card: Some(card),
                event_host_card: Some(host_card),
                event_host_permanent: Some(host),
                affected_player: Some(player),
                source_player: Some(player),
                cause: Some(cause),
                moved_card_sets: (vec![crate::trigger_context::MovedCardSet {
                    cards: vec![card],
                    from: Some(crate::enums::Zone::BattleArea),
                    to: Some(crate::enums::Zone::Deck),
                }]).into(),
                ..TriggerContext::default()
            },
            TriggerSource::SecurityRemoved {
                affected_player,
                source_player,
                card,
                cause,
                ..
            } => TriggerContext {
                subject: (Some(crate::trigger_context::EventSubject::Card {
                    card,
                    zone: crate::enums::Zone::Security,
                })).into(),
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                event_card: (Some(card)).into(),
                affected_player: Some(affected_player),
                source_player: Some(source_player),
                cause: Some(cause),
                // Combat security checks pass `EventCause::SecurityRemoval` (not
                // effect-initiated); effect-driven removals (`OwnEffect`,
                // `OpponentEffect`, `Cost`, etc.) set `effect_initiated = true`
                // so clauses like BT15-084 ("When an effect removes a card from
                // your security stack") match DCGO's `cardEffect != null`.
                effect_initiated: !matches!(
                    cause,
                    crate::trigger_context::EventCause::SecurityRemoval
                        | crate::trigger_context::EventCause::BattleDeletion
                        | crate::trigger_context::EventCause::Rule
                ),
                moved_card_sets: (vec![crate::trigger_context::MovedCardSet {
                    cards: vec![card],
                    from: Some(crate::enums::Zone::Security),
                    to: None,
                }]).into(),
                ..TriggerContext::default()
            },
            TriggerSource::SecurityPlaced {
                affected_player,
                source_player,
                card,
                cause,
            } => TriggerContext {
                subject: (Some(crate::trigger_context::EventSubject::Card {
                    card,
                    zone: crate::enums::Zone::Security,
                })).into(),
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                event_card: (Some(card)).into(),
                affected_player: Some(affected_player),
                source_player: Some(source_player),
                cause: Some(cause),
                moved_card_sets: (vec![crate::trigger_context::MovedCardSet {
                    cards: vec![card],
                    from: None,
                    to: Some(crate::enums::Zone::Security),
                }]).into(),
                ..TriggerContext::default()
            },
            TriggerSource::SecurityDiscarded {
                affected_player,
                source_player,
                card,
                cause,
            } => TriggerContext {
                subject: (Some(crate::trigger_context::EventSubject::Card {
                    card,
                    zone: crate::enums::Zone::Security,
                })).into(),
                event_card: (Some(card)).into(),
                affected_player: Some(affected_player),
                source_player: Some(source_player),
                cause: Some(cause),
                // Combat security checks pass `EventCause::SecurityRemoval` (not
                // effect-initiated); effect-driven removals (`OwnEffect`,
                // `OpponentEffect`, `Cost`, etc.) set `effect_initiated = true`
                // so clauses like BT15-084 ("When an effect removes a card from
                // your security stack") match DCGO's `cardEffect != null`.
                effect_initiated: !matches!(
                    cause,
                    crate::trigger_context::EventCause::SecurityRemoval
                        | crate::trigger_context::EventCause::BattleDeletion
                        | crate::trigger_context::EventCause::Rule
                ),
                moved_card_sets: (vec![crate::trigger_context::MovedCardSet {
                    cards: vec![card],
                    from: Some(crate::enums::Zone::Security),
                    to: Some(crate::enums::Zone::Trash),
                }]).into(),
                ..TriggerContext::default()
            },
            TriggerSource::BattleResolved {
                winner,
                ref deleters,
                winner_identity,
                ref winner_snapshot,
            } => TriggerContext {
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                // The battle winner (owner + trait read by the observer's
                // `event_winner_*` predicates). `None` on a tie — no winner —
                // and when the winner left the field before this event.
                battle_winner: winner,
                // The winner's identity and last-known information from the
                // battle: the `event_winner_*` reads resolve it by identity,
                // and `Game::gate_trigger_context` exposes the snapshot as
                // `deleted_object` once it has left (§15-8-3-8; the Task 1
                // event-referent model). Pre-set here, so the generic
                // capture below does not retake them from the later board.
                // G-ENGINE-BATTLE-WINNER-QUALIFIER-STALE-INDEX.
                battle_winner_identity: winner_identity,
                event_permanent_identity: winner_identity,
                event_snapshot: winner_snapshot.clone(),
                // G-DSL-BATTLE-DELETER — read by `event_battle_deleter`.
                battle_deleters: deleters.clone(),
                event_permanent: winner,
                cause: Some(crate::trigger_context::EventCause::BattleDeletion),
                ..TriggerContext::default()
            },
            TriggerSource::HandDiscarded {
                player,
                cause_controller,
                ref cards,
            } => TriggerContext {
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                // The player whose hand lost cards ("your hand is trashed
                // from") and the controller of the causing effect ("one of YOUR
                // effects"). `source_player` mirrors the trashing player for
                // callers that read the generic source-player field.
                discard_hand_player: Some(player),
                discard_cause_controller: Some(cause_controller),
                affected_player: Some(player),
                source_player: Some(cause_controller),
                effect_initiated: true,
                // The trashed batch itself — "you may play 1 of them"
                // (BT24-007). G-ENGINE-DISCARDED-HAND-CARDS.
                moved_card_sets: (vec![crate::trigger_context::MovedCardSet {
                    cards: cards.clone(),
                    from: Some(crate::enums::Zone::Hand),
                    to: Some(crate::enums::Zone::Trash),
                }]).into(),
                ..TriggerContext::default()
            },
            TriggerSource::DeckGained { cause_controller } => TriggerContext {
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                // The causing effect's controller ("when YOUR effects add to
                // decks" -> `event_caused_by_own_effect`). G-ENGINE-ON-ADD-TO-DECK.
                source_player: Some(cause_controller),
                event_cause_effect: Some(crate::trigger_context::EffectAttribution {
                    controller: cause_controller,
                    source_card: None.into(),
                    source_permanent: None,
                }),
                effect_initiated: true,
                ..TriggerContext::default()
            },
            TriggerSource::SourcesAddedToStack {
                host,
                host_card,
                ref cards,
                cause,
            } => TriggerContext {
                subject: (Some(crate::trigger_context::EventSubject::Permanent(host))).into(),
                target_permanent: source_permanent,
                target_card: (source_permanent.and_then(|h| self.top_card_handle(h))).into(),
                // The host whose digivolution cards grew ("under THIS
                // Digimon" -> `event_host_permanent_is_source`) and the placing
                // effect ("one of YOUR effects" -> `event_caused_by_own_effect`).
                // The added batch rides in `moved_card_sets` (read back via
                // `TriggerContext::added_source_cards`); the single-card
                // `event_card` is deliberately left unset — the event is a
                // batch, and a one-card alias would silently mis-gate the
                // multi-card case (`event_added_card_any` is the gate).
                event_host_permanent: Some(host),
                event_host_card: Some(host_card),
                event_permanent: Some(host),
                affected_player: Some(host.player),
                source_player: Some(cause.controller),
                cause: Some(if cause.controller == host.player {
                    crate::trigger_context::EventCause::OwnEffect
                } else {
                    crate::trigger_context::EventCause::OpponentEffect
                }),
                source_effect: Some(cause),
                event_cause_effect: Some(cause),
                effect_initiated: true,
                moved_card_sets: (vec![crate::trigger_context::MovedCardSet {
                    cards: cards.clone(),
                    from: None,
                    to: Some(crate::enums::Zone::BattleArea),
                }]).into(),
                ..TriggerContext::default()
            },
        };
        if context.source_effect.is_none() {
            context.source_effect = self.current_effect_attribution();
        }
        // CR 4.3 15-16-15-1: printed [End of Attack] belongs to the
        // Digimon which performed the attack, not every carrier scanned by
        // the broad timing broadcast. Capture its stable event referent here
        // so DSL trigger qualifiers can distinguish the attacker while native
        // "at the end of an attack" observers and scheduled processing still
        // receive the timing. The identity/snapshot capture below keeps this
        // referent correct through cloning and field compaction.
        if timing == EffectTiming::EndOfAttack {
            let attacker = if self.pending_attack.is_some() {
                self.pending_attack
                    .as_ref()
                    .filter(|attack| attack.declaration_committed)
                    .and_then(|_| self.live_attack_attacker())
            } else if let TriggerSource::Permanent(handle) = *source {
                // Explicit single-carrier timing injection (DebugRunner and
                // rule fixtures) names the card whose attack ended. A broad
                // field scan without an attack does not invent an attacker.
                Some(handle)
            } else {
                None
            };
            context.event_permanent = attacker;
            context.event_card = (attacker.and_then(|handle| self.top_card_handle(handle))).into();
        }
        // Capture before any observer resolves. The existing stack identity is
        // shared with battle/replacement tracking: it survives ordinary stack
        // edits, is invalidated by every DNA path, and is absent on a new play.
        if context.deleted_object.is_none() && context.event_permanent_identity.is_none() {
            if let Some(handle) = context.event_permanent {
                if let Some(permanent) = self
                    .player(handle.player)
                    .battle_area
                    .get(handle.index as usize)
                {
                    let identity = match permanent.battle_identity {
                        Some(identity) => identity,
                        None => {
                            let identity = self.next_battle_identity;
                            self.next_battle_identity =
                                identity.checked_add(1).expect("stack identity exhausted");
                            self.player_mut(handle.player).battle_area[handle.index as usize]
                                .battle_identity = Some(identity);
                            identity
                        }
                    };
                    context.event_permanent_identity = Some((handle.player, identity));
                    let key = (handle.player, identity);
                    let cached = self
                        .event_snapshot_cache
                        .as_ref()
                        .filter(|(cached_key, _)| *cached_key == key)
                        .map(|(_, snapshot)| snapshot.clone());
                    context.event_snapshot = match cached {
                        Some(snapshot) => Some(snapshot),
                        None => self.build_snapshot_for_handle(handle).map(|snapshot| {
                            let snapshot = std::sync::Arc::new(snapshot);
                            self.event_snapshot_cache = Some((key, snapshot.clone()));
                            snapshot
                        }),
                    };
                }
            }
        }
        context
    }

    fn current_effect_attribution(&self) -> Option<crate::trigger_context::EffectAttribution> {
        Some(crate::trigger_context::EffectAttribution {
            controller: self.effect_source_player?,
            source_card: self.effect_source_card.into(),
            source_permanent: self.effect_source_permanent,
        })
    }

    /// Resolve a `PermanentHandle` to its top card. Returns `None` when:
    /// - the slot doesn't exist (out-of-range index, missing breeding perm), OR
    /// - the slot exists but its `card_sources` is empty (a "zombie" permanent
    ///   left over from a body-moving operation that hasn't finished cleanup).
    ///
    /// All callers wrap this in `Option::and_then`, treating None as "no card
    /// for trigger context purposes" — which is the right semantics for both
    /// missing-slot and zombie cases. Defending here (rather than at every
    /// iteration site that uses this for observer fan-out) means future
    /// zombie-producing code paths cannot trip the `permanent.rs:134` assert
    /// via this code path. See `G-PERMANENT-EMPTY-DURING-BATCH-DELETION` in
    /// `qa/archetype-qa/engine-gaps.md` for the original surfacing.
    ///
    /// Note: this is intentionally `.and_then(card_sources.last())` rather
    /// than `.map(top_card())` — `Permanent::top_card()` asserts non-empty,
    /// which is correct for direct accesses but wrong for handle-resolution
    /// scans across all battle-area slots.
    pub(crate) fn top_card_handle(&self, handle: PermanentHandle) -> Option<CardHandle> {
        if handle.index == BREEDING_TARGET as u8 {
            return self
                .players
                .get(handle.player as usize)
                .and_then(|p| p.breeding_area.as_ref())
                .and_then(|perm| perm.card_sources.last().map(|c| c.handle()));
        }
        self.players
            .get(handle.player as usize)
            .and_then(|p| p.battle_area.get(handle.index as usize))
            .and_then(|perm| perm.card_sources.last().map(|c| c.handle()))
    }

    fn enqueue_event_gated_delayed_options(
        &mut self,
        timing: EffectTiming,
        trigger_context: TriggerContext,
        only_player: Option<PlayerId>,
    ) {
        let mut candidates = Vec::new();
        for player in 0..self.players.len() {
            let player = player as PlayerId;
            if only_player.is_some_and(|only| only != player) {
                continue;
            }
            for (index, perm) in self.player(player).battle_area.iter().enumerate() {
                let OptionState::Delayed {
                    trigger: DelayTrigger::OnEvent(event_timing),
                    placed_on_turn,
                    ..
                } = perm.option_state
                else {
                    continue;
                };
                if event_timing != timing || placed_on_turn >= self.turn_count {
                    continue;
                }
                candidates.push(PermanentHandle {
                    player,
                    index: index as u8,
                });
            }
        }

        for handle in candidates {
            self.enqueue_delayed_option_for_event(handle, timing, trigger_context.clone());
        }
    }

    fn enqueue_delayed_option_for_event(
        &mut self,
        handle: PermanentHandle,
        timing: EffectTiming,
        trigger_context: TriggerContext,
    ) {
        let Some(perm) = self
            .players
            .get(handle.player as usize)
            .and_then(|p| p.battle_area.get(handle.index as usize))
        else {
            return;
        };
        let OptionState::Delayed {
            trigger: DelayTrigger::OnEvent(event_timing),
            placed_on_turn,
            ..
        } = perm.option_state
        else {
            return;
        };
        if event_timing != timing || placed_on_turn >= self.turn_count {
            return;
        }

        let top = perm.top_card();
        let source_card = top.handle();
        let card_id = top.card_id(&self.card_data).to_string();
        let source_kind = source_kind_for_card_kind(top.card_kind(&self.card_data));
        let Some(effects) = self.effects_for_card(&card_id, source_card) else {
            return;
        };
        let tp = self.turn_player();
        let is_turn_player = handle.player == tp;
        for (slot, effect) in effects.iter().enumerate() {
            if effect.timing != EffectTiming::DelayEffect
                || effect.delay_trigger != Some(DelayTrigger::OnEvent(timing))
            {
                continue;
            }
            // The Delay's `active_when` gate is NOT decided here: this runs
            // inside `enqueue_triggered_scan`, before the event's caller has
            // completed the trigger context (`enqueue_triggered_with_context`'s
            // `patch`, e.g. a deletion's last-known snapshot). It is decided
            // there, after the patch, on the context the entry carries
            // (`gate_event_gated_delay_entries`). Deciding it here read a
            // deleted Digimon's `event_target_*` from the live slot at its
            // stale index -- whatever permanent had shifted into it -- so
            // BT20-095's Delay missed a [Chronicle] deletion whenever the
            // deleted Digimon sat left of the Option (DCGO PvP replay
            // 2026-11-13 g6). G-ENGINE-EVENT-DELAY-GATE-READS-UNPATCHED-CONTEXT.
            self.push_effect_with_identity(QueuedEffect {
                source_identity: None,
                source_card,
                source_permanent: Some(handle),
                source_kind,
                attribution_source_card: None,
                attribution_source_kind: None,
                bypass_once_per_turn: false,
                controller: handle.player,
                timing: EffectTiming::DelayEffect,
                trigger_context: Some(trigger_context.clone()),
                effect_slot: slot as u8,
                is_optional: effect.optional,
                is_turn_player,
                card_id: card_id.clone(),
                allow_below_top_liveness: false,
                dna_origin_context: self.current_dna_origin,
                granted_effect_id: None,
                keyword_effect: None,
                trigger_batch: 0,
                pending_processing: None,
                trash_zone_generation: None,
            });
        }
    }

    /// Complete and gate the event-gated `<Delay>` entries one event scan
    /// queued (from `first`): each carries the event's trigger context, so
    /// it gets the caller's `patch` exactly like the event's observer
    /// entries (§15-8-3-1: the trigger is decided on the event as it
    /// happened, a deleted Digimon's last-known information included), and
    /// only then is its `active_when` evaluated; an entry whose gate fails
    /// was not triggered and is removed (§15-8-3-4).
    fn gate_event_gated_delay_entries(
        &mut self,
        first: usize,
        timing: EffectTiming,
        patch: &mut impl FnMut(&mut TriggerContext),
    ) {
        let mut i = first;
        while i < self.effect_queue.len() {
            let qe = &self.effect_queue[i];
            if qe.timing != EffectTiming::DelayEffect
                || qe.granted_effect_id.is_some()
                || qe.keyword_effect.is_some()
                || qe.pending_processing.is_some()
            {
                i += 1;
                continue;
            }
            let Some(effects) = self.effects_for_card(&qe.card_id, qe.source_card) else {
                i += 1;
                continue;
            };
            let Some(effect) = effects.get(qe.effect_slot as usize) else {
                i += 1;
                continue;
            };
            if effect.delay_trigger != Some(DelayTrigger::OnEvent(timing)) {
                i += 1;
                continue;
            }
            let qe = &mut self.effect_queue[i];
            let Some(trigger) = qe.trigger_context.as_mut() else {
                i += 1;
                continue;
            };
            patch(trigger);
            let trigger = trigger.clone();
            let (source_card, source_permanent, source_kind, controller) =
                (qe.source_card, qe.source_permanent, qe.source_kind, qe.controller);
            if self.event_gated_delay_condition_matches(
                effect,
                source_card,
                source_permanent,
                source_kind,
                controller,
                trigger,
            ) {
                i += 1;
            } else {
                self.effect_queue.remove(i);
            }
        }
    }

    fn event_gated_delay_condition_matches(
        &mut self,
        effect: &crate::effect::Effect,
        source_card: CardHandle,
        source_permanent: Option<PermanentHandle>,
        source_kind: EffectSourceKind,
        controller: PlayerId,
        trigger_context: TriggerContext,
    ) -> bool {
        let Some(cond) = &effect.condition else {
            return true;
        };

        let prev_trigger_context = self.current_trigger_context.clone();
        let gate = self.gate_trigger_context(&trigger_context);
        self.current_trigger_context = Some(gate.unwrap_or(trigger_context));
        let ctx = EffectReadContext::new_with_source_kind(
            self,
            source_card,
            source_permanent,
            source_kind,
            controller,
        );
        let passes = cond(&ctx);
        self.current_trigger_context = prev_trigger_context;
        passes
    }

    /// Collect `SecuritySkill` effects off a revealed security card. The
    /// card is expected to be parked in `Game.pending_security` (popped off
    /// the defender's security stack but not yet disposed). Only effects
    /// whose `security` flag is set are enqueued — matches Python's
    /// `is_security_effect` filter.
    fn enqueue_from_security_card(
        &mut self,
        timing: EffectTiming,
        defender: PlayerId,
        card: CardHandle,
        trigger_context: Option<TriggerContext>,
    ) {
        if checked_option_security_activation_blocked(self, defender, timing, card) {
            return;
        }
        let Some(pending) = self.pending_security.as_ref() else {
            return;
        };
        if pending.card.handle() != card {
            return;
        }
        let card_id = pending.card.card_id(&self.card_data).to_string();
        let source_card = card;
        let source_kind = source_kind_for_card_kind(pending.card.card_kind(&self.card_data));

        let Some(effects) = self.effects_for_card(&card_id, source_card) else {
            return;
        };

        let tp = self.turn_player();
        let is_turn_player = defender == tp;

        for (slot, effect) in effects.iter().enumerate() {
            if security_activation_blocked_for_timing(self, defender, timing) {
                continue;
            }
            if !timing_flag_matches(effect, timing) {
                continue;
            }
            // `SecuritySkill` / `OnLoseSecurity`: only `[Security]`-scoped
            // effects are live on a card that is leaving / has left the
            // security stack — it is not a battle-area permanent (§13-1-6 "in
            // no area"; §15-14-5). In particular a removed card's own
            // `[All Turns]` "when your security stack is removed from"
            // observer (BT24-101, BT25-044) must not fire for its own
            // removal; the battle-area observer scan in `enqueue_triggered`
            // is where such observers are collected.
            // G-ENGINE-ALL-TURNS-TRIGGER-FROM-TRASH. (For `SecuritySkill` this
            // is the long-standing Python `is_security_effect` filter.)
            // Other timings (e.g. `OnDiscardSecurity`, BT13-106's "when this
            // card is trashed from security") are the card's own self-
            // referential clauses and keep firing here.
            if matches!(
                timing,
                EffectTiming::SecuritySkill | EffectTiming::OnLoseSecurity
            ) && !effect.security
            {
                continue;
            }
            self.push_effect_with_identity(QueuedEffect {
                source_identity: None,
                source_card,
                source_permanent: None,
                source_kind,
                attribution_source_card: None,
                attribution_source_kind: None,
                bypass_once_per_turn: false,
                controller: defender,
                timing,
                trigger_context: trigger_context.clone(),
                effect_slot: slot as u8,
                is_optional: effect.optional,
                is_turn_player,
                card_id: card_id.clone(),
                allow_below_top_liveness: false,
                dna_origin_context: self.current_dna_origin,
                granted_effect_id: None,
                keyword_effect: None,
                trigger_batch: 0,
                pending_processing: None,
                trash_zone_generation: None,
            });
        }
    }

    /// Collect turn-boundary `[Security]` effects from a card that still
    /// lives in the persistent security stack. This is distinct from
    /// `SecuritySkill`, where combat has already popped the card into
    /// `pending_security`.
    fn enqueue_from_security_stack_card(
        &mut self,
        timing: EffectTiming,
        player: PlayerId,
        card: CardHandle,
        trigger_context: Option<TriggerContext>,
    ) {
        let Some(card_source) = self
            .player(player)
            .security
            .iter()
            .find(|source| source.handle() == card)
        else {
            return;
        };
        // Rule 15-14-5: a `{Security}` effect is active only while its card is
        // FACE UP in the security stack (BT26-082's official Q&A: "It can't be
        // triggered or activated in areas other than the face-up security
        // cards"). A face-down security card has no active effects.
        // G-ENGINE-SECURITY-ICON-REQUIRES-FACE-UP.
        if !self
            .player(player)
            .face_up_security
            .contains(&card_source.card_index)
        {
            return;
        }
        let card_id = card_source.card_id(&self.card_data).to_string();
        let source_kind = source_kind_for_card_kind(card_source.card_kind(&self.card_data));

        let Some(effects) = self.effects_for_card(&card_id, card) else {
            return;
        };

        let is_turn_player = player == self.turn_player();
        for (slot, effect) in effects.iter().enumerate() {
            if security_activation_blocked_for_timing(self, player, timing) {
                continue;
            }
            if !timing_flag_matches(effect, timing) {
                continue;
            }
            if !effect.security {
                continue;
            }
            self.push_effect_with_identity(QueuedEffect {
                source_identity: None,
                source_card: card,
                source_permanent: None,
                source_kind,
                attribution_source_card: None,
                attribution_source_kind: None,
                bypass_once_per_turn: false,
                controller: player,
                timing,
                trigger_context: trigger_context.clone(),
                effect_slot: slot as u8,
                is_optional: effect.optional,
                is_turn_player,
                card_id: card_id.clone(),
                allow_below_top_liveness: false,
                dna_origin_context: self.current_dna_origin,
                granted_effect_id: None,
                keyword_effect: None,
                trigger_batch: 0,
                pending_processing: None,
                trash_zone_generation: None,
            });
        }
    }

    /// Collect effects for a single permanent. Applies the same timing +
    /// flag filter as the legacy `fire_*` loops so enqueue is a drop-in
    /// replacement.
    ///
    /// Phase 8 Task 4: after the top card's own effects are collected, the
    /// host's `linked_cards` are scanned for `.linked()` effects at the same
    /// timing. A sideways-inherited effect fires attributed to the host's
    /// controller and source-permanent, but with `source_card` pointing at
    /// the linked card so the re-lookup in `run_queued_effect_inner` finds
    /// the right script.
    fn enqueue_from_permanent(
        &mut self,
        timing: EffectTiming,
        handle: PermanentHandle,
        trigger_context: Option<TriggerContext>,
    ) {
        let Some(perm) = self
            .players
            .get(handle.player as usize)
            .and_then(|p| p.battle_area.get(handle.index as usize))
        else {
            return;
        };
        // Layer-2 defensive guard: a "zombie" permanent (slot exists in
        // battle_area but `card_sources` is empty, left over from some
        // body-moving operation that hasn't finished cleanup) has no
        // effects to enqueue. Skip immediately rather than tripping
        // `Permanent::top_card()`'s assertion inside `source_kind_for_card_kind`
        // or `effect_list`. Matches DCGO's `if (TopCard == null) skip`
        // pattern (e.g. Permanent.cs:2093 `CanAttack` guard). See
        // `G-PERMANENT-EMPTY-DURING-BATCH-DELETION` in
        // `qa/archetype-qa/engine-gaps.md`.
        if perm.card_sources.is_empty() {
            return;
        }
        let top = perm.top_card();
        let top_data_index = top.data_index;
        let source_card = top.handle();
        let top_source_kind = {
            let id = perm.synth_identity(&self.card_data, &self.modifiers, handle);
            if (id.kind == CardKind::Digimon && id.retained_kind == Some(CardKind::Tamer))
                || (id.kind == CardKind::Tamer && id.retained_kind == Some(CardKind::Digimon))
            {
                EffectSourceKind::DigimonAndTamer
            } else {
                source_kind_for_card_kind(self.card_data[top_data_index].card_kind)
            }
        };
        let has_linked_cards = !perm.linked_cards.is_empty();
        let self_is_training = matches!(
            perm.option_state,
            crate::permanent::OptionState::Training { .. }
        );
        let stack_len = perm.card_sources.len();

        let tp = self.turn_player();
        let is_turn_player = handle.player == tp;
        if permanent_activation_blocked_for_timing(self, handle, timing) {
            return;
        }

        // Track H §3 Phase 4i — push granted-triggered-effect entries
        // as QueuedEffect with `granted_effect_id` set. The drainer
        // recognizes these and fetches the body from
        // `Game::granted_effect_bodies` at fire time. Selection-driving
        // bodies park on `pending_selection` like printed effects;
        // inline-fire (Phase 4b) is now redundant for queue-routed
        // entries but kept as a fallback via `pending_granted_fires`.
        let granted_entries = self.granted_entries_for_carrier(handle, timing);
        let tp_for_granted = self.turn_player();
        for (body_id, source_card, source_player, grantor_kind, grantor_identity) in granted_entries {
            // Cause attribution: a granted triggered effect is the GRANTOR's
            // effect from the carrier's perspective. If the carrier is
            // unaffected by that player's effects, the granted clause does NOT
            // fire. Two flavors:
            //   • `<Progress>` / `ImmunityToOpponentEffects` while the carrier
            //     is the current attacker (judge-quiz Q2) — gated at enqueue
            //     time while `pending_attack` is still set.
            //   • A general `CannotBeAffected` opponent-effect immunity (e.g.
            //     Magnamon (X Antibody)'s "isn't affected by your opponent's
            //     effects") removes the opponent-granted clause — judge-quiz
            //     Q17. The granted effect is the grantor's, so we test
            //     immunity against `source_player`, keyed to the grantor's
            //     effect-source kind.
            // No-op for same-controller grants.
            if self.progress_excludes(handle, Some(source_player))
                || self.modifiers.is_unaffected_by_from(handle, source_player, grantor_kind, grantor_identity)
            {
                continue;
            }
            // D4 / DCGO: a granted effect is the GRANTEE's own effect once
            // installed (DCGO sources the granted ActivateClass from the
            // carrier's top card). Run the body with controller = carrier's
            // controller so a deletion it causes is the carrier's OwnEffect
            // (e.g. AD1-… <Partition> does NOT fire on a granted self-delete —
            // judge-quiz Q16). The grantor (`source_player`) is used only for
            // the immunity gate above, never for body attribution.
            let carrier_controller = handle.player;
            self.push_effect_with_identity(QueuedEffect {
                source_identity: None,
                source_card,
                source_permanent: Some(handle),
                source_kind: top_source_kind,
                controller: carrier_controller,
                timing,
                trigger_context: trigger_context.clone(),
                effect_slot: 0,
                is_optional: false,
                is_turn_player: carrier_controller == tp_for_granted,
                card_id: String::new(),
                allow_below_top_liveness: false,
                dna_origin_context: self.current_dna_origin,
                attribution_source_card: None,
                attribution_source_kind: None,
                bypass_once_per_turn: false,
                granted_effect_id: Some(body_id),
                keyword_effect: None,
                trigger_batch: 0,
                pending_processing: None,
                trash_zone_generation: None,
            });
        }

        if let Some(effects) = self.effects_for_card_by_index(top_data_index, source_card) {
            for (slot, effect) in effects.iter().enumerate() {
                if !timing_flag_matches(effect, timing) {
                    continue;
                }
                if effect.linked {
                    continue;
                }
                // A `[Trash]`-scoped clause (BT20-084) is active only while
                // the card sits in its owner's trash — never from the
                // battle area. Mirror of the `trash_zone` gate in
                // `enqueue_from_player_trash`.
                if effect.trash_zone {
                    continue;
                }
                // A `[Security]`-scoped clause (BT25-039, BT26-082) is active
                // only while the card sits in the security stack — never from
                // the battle area.
                if effect.security {
                    continue;
                }
                // An inherited effect (the lower portion of a digi card) is
                // active ONLY while that card is a digivolution source beneath
                // another card — the top Digimon activates it (RULES 15-3-1).
                // The card scanned here is the carrier's *top* card, never a
                // source, so its own inherited clauses stay dormant. Below-top
                // sources dispatch their inherited effects through the dedicated
                // `inherited_sources` scan further down. Mirrors
                // `enqueue_from_breeding_permanent`, which likewise skips
                // inherited effects unconditionally on its top-card scan.
                if effect.inherited {
                    continue;
                }
                let card_id = self.card_data[top_data_index].card_id.clone();
                self.push_effect_with_identity(QueuedEffect {
                    source_identity: None,
                    source_card,
                    source_permanent: Some(handle),
                    // An Option-side effect activated from a Digimon face is an
                    // Option effect, not a Digimon effect (Q6496/Q6498).
                    source_kind: if effect.acts_as_option {
                        EffectSourceKind::Option
                    } else {
                        top_source_kind
                    },
                    attribution_source_card: None,
                    attribution_source_kind: None,
                    bypass_once_per_turn: false,
                    controller: handle.player,
                    timing,
                    trigger_context: trigger_context.clone(),
                    effect_slot: slot as u8,
                    is_optional: effect.optional,
                    is_turn_player,
                    card_id,
                    allow_below_top_liveness: false,
                    dna_origin_context: self.current_dna_origin,
                    granted_effect_id: None,
                    keyword_effect: None,
                    trigger_batch: 0,
                    pending_processing: None,
                    trash_zone_generation: None,
                });
            }
        }

        // `G-ENGINE-AURA-GRANT-NO-TRIGGER` — keywords handed to this permanent
        // by a FILTERED-TARGET aura ("[All Turns] all of your [Puppet] or [TB]
        // trait Digimon gain <Blocker> and <Retaliation>" — EX12-065
        // Kaguyamon).
        //
        // Such a grant lands on the RECIPIENT's modifier registry via
        // `grant_declarative_keyword`, and `lower_aura` deliberately does NOT
        // set the grantor effect's `Effect::granted_keyword` marker (that
        // marker keys the synthesized auto-effect to the GRANTOR, which is the
        // wrong carrier for a grant landing on someone else). The consequence
        // was that PERSISTENT granted keywords worked — the mask reads them
        // through `Game::has_keyword` — while TRIGGER keywords were inert: the
        // engine knew the recipient had `<Retaliation>` and had no `Effect` to
        // fire. §16-13 makes `<Retaliation>` mandatory, and the DCGO oracle
        // deletes the battle winner, so silence was a faithfulness bug.
        //
        // Fixing it at trigger DISPATCH (rather than in
        // `Game::build_effects_for_card`) is deliberate: that builder is keyed
        // on `card_id` and memoized, and is ~94% of per-step time — making it
        // depend on per-permanent modifier state would destroy the memo.
        //
        // De-dup, so a keyword is never fired twice:
        //   * `ModifierRegistry::aura_granted_keywords` returns only
        //     MATERIALIZED-declarative entries with no non-materialized twin —
        //     a runtime `EffectContext::grant_keyword` already installed a
        //     granted-triggered body through
        //     `grant_keyword_triggered_auto_effects` (drained above).
        //   * `Game::has_keyword_from_card_sources` excludes every origin whose
        //     auto-effects `build_effects_for_card` already synthesizes into a
        //     scanned effect list — printed face keywords, a below-top source's
        //     inherited keywords or a link card's link keywords, and SELF-aura /
        //     `scope: inherited` grants that DO carry the `granted_keyword`
        //     marker.
        //
        // The aura's `active_when` still gates the grant: a conditional aura
        // simply stops re-installing its materialized entry on the next
        // declarative tick, so the keyword is absent from the registry here.
        // Per-keyword gates (e.g. `<Retaliation>`'s Battle-only deletion-cause
        // filter) live inside the auto-effect body and are unchanged.
        let mut aura_keywords = self.modifiers.aura_granted_keywords(handle);
        // `<Alliance>` / `<Raid>`: EVERY registry grant (runtime
        // `grant_keyword` included, which installs no body for them) is
        // dispatched here — see `keyword_trigger_dispatched_from_registry`.
        //
        // CR 4.3 §16-22: multiple instances of `<Alliance>` stack and each
        // triggers independently on attack (whether granted multiple times by
        // runtime effects or combined with a printed / aura `<Alliance>`).
        // Handle `Keyword::Alliance` without deduplicating runtime grants.
        aura_keywords.retain(|k| *k != crate::enums::Keyword::Alliance);
        for keyword in self.modifiers.granted_keywords(handle) {
            if keyword != crate::enums::Keyword::Alliance
                && crate::cards::keyword_effects::keyword_trigger_dispatched_from_registry(keyword)
                && !aura_keywords.contains(&keyword)
            {
                aura_keywords.push(keyword);
            }
        }
        let mut registry_keywords: Vec<crate::enums::Keyword> = aura_keywords
            .into_iter()
            .filter(|&keyword| !self.has_keyword_from_card_sources(handle, keyword))
            .collect();
        let has_source_alliance =
            self.has_keyword_from_card_sources(handle, crate::enums::Keyword::Alliance);
        let declarative_alliance_count = self.modifiers.materialized_declarative_keyword_count(
            handle,
            crate::enums::Keyword::Alliance,
            has_source_alliance,
        );
        for _ in 0..declarative_alliance_count {
            registry_keywords.push(crate::enums::Keyword::Alliance);
        }
        let runtime_alliance_count = self
            .modifiers
            .runtime_granted_keyword_count(handle, crate::enums::Keyword::Alliance);
        for _ in 0..runtime_alliance_count {
            registry_keywords.push(crate::enums::Keyword::Alliance);
        }
        for keyword in registry_keywords {
            let effects =
                crate::cards::keyword_effects::keyword_to_auto_effect(keyword, source_card);
            for (slot, effect) in effects.iter().enumerate() {
                // Declarative keyword entries (Training / MindLink /
                // BlastDigivolve) materialize through the declarative tick, and
                // pure-replacement entries (Barrier / Evade / Fragment / ...)
                // are collected by `replacement::collect_candidates`, which
                // already scans `ModifierRegistry::granted_keywords`. Neither
                // belongs on the trigger queue.
                if effect.declarative || effect.process.is_none() {
                    continue;
                }
                if !timing_flag_matches(effect, timing) {
                    continue;
                }
                let card_id = self.card_data[top_data_index].card_id.clone();
                self.push_effect_with_identity(QueuedEffect {
                    source_identity: None,
                    source_card,
                    source_permanent: Some(handle),
                    source_kind: top_source_kind,
                    attribution_source_card: None,
                    attribution_source_kind: None,
                    bypass_once_per_turn: false,
                    // The granted clause is the CARRIER's own effect once
                    // installed (D4 / DCGO sources the granted ActivateClass
                    // from the carrier's top card), matching the
                    // granted-triggered branch above.
                    controller: handle.player,
                    timing,
                    trigger_context: trigger_context.clone(),
                    effect_slot: slot as u8,
                    is_optional: effect.optional,
                    is_turn_player,
                    card_id,
                    allow_below_top_liveness: false,
                    dna_origin_context: self.current_dna_origin,
                    granted_effect_id: None,
                    keyword_effect: Some(keyword),
                    trigger_batch: 0,
                    pending_processing: None,
                    trash_zone_generation: None,
                });
            }
        }

        // Phase 8 Task 4: sideways inheritance from linked cards. Snapshot
        // linked-card identity first to drop the `perm` borrow before
        // iterating (effects_for_card borrows &self).
        if has_linked_cards {
            let linked_sources: Vec<(usize, crate::card_source::CardHandle, EffectSourceKind)> = {
                let perm = self
                    .players
                    .get(handle.player as usize)
                    .and_then(|p| p.battle_area.get(handle.index as usize));
                match perm {
                    Some(p) => p
                        .linked_cards
                        .iter()
                        .map(|c| (c.data_index, c.handle(), EffectSourceKind::Digimon))
                        .collect(),
                    None => Vec::new(),
                }
            };
            for (linked_data_index, linked_source, linked_source_kind) in linked_sources {
                let Some(effects) =
                    self.effects_for_card_by_index(linked_data_index, linked_source)
                else {
                    continue;
                };
                for (slot, effect) in effects.iter().enumerate() {
                    // DigiLink Shape-B (G-LINK-INHERITED-ESS): a link card's ESS
                    // triggered clause fires from its HOST. Accept BOTH the
                    // `.linked()` convention (BT25-101) AND the `.inherited()`
                    // convention (BT25-093's `scope: inherited` [When Attacking]
                    // delete): a link card behaves as an inherited-style source. A
                    // clause is `.linked()` XOR `.inherited()`, so this never
                    // double-enqueues. (The top-card scan above and the below-top
                    // `card_sources` scan never touch `linked_cards`, so there is
                    // no cross-pass overlap either.)
                    if !(effect.linked || effect.inherited) {
                        continue;
                    }
                    if !timing_flag_matches(effect, timing) {
                        continue;
                    }
                    let linked_card_id = self.card_data[linked_data_index].card_id.clone();
                    self.push_effect_with_identity(QueuedEffect {
                        source_identity: None,
                        source_card: linked_source,
                        source_permanent: Some(handle),
                        source_kind: linked_source_kind,
                        attribution_source_card: None,
                        attribution_source_kind: None,
                        bypass_once_per_turn: false,
                        controller: handle.player,
                        timing,
                        trigger_context: trigger_context.clone(),
                        effect_slot: slot as u8,
                        is_optional: effect.optional,
                        is_turn_player,
                        card_id: linked_card_id,
                        allow_below_top_liveness: false,
                        dna_origin_context: self.current_dna_origin,
                        granted_effect_id: None,
                        keyword_effect: None,
                        trigger_batch: 0,
                        pending_processing: None,
                        trash_zone_generation: None,
                    });
                }
            }
        }

        // Phase 8 Task 5/6 — Training sideways inheritance.
        //
        // When any permanent the owner controls fires a timing, also scan
        // the owner's battle_area for `OptionState::Training` permanents
        // and include their `inherited` effects at the same timing if the
        // Training is unbound or bound to this source permanent. The
        // training-card's permanent is never the source_permanent here —
        // source_permanent stays as the scanning perm (e.g. the hatched
        // digimon) so effect scripts can read the target via the normal
        // `ctx.source_permanent` path. Skip when the scanning perm is
        // itself a Training permanent to avoid self-attribution loops.
        //
        // Skipping the scan when `self_is_training` keeps Training's own
        // OnTrainingTrash firing single-shot from `move_from_breeding`'s
        // direct `TriggerSource::Permanent(training_handle)` dispatch.
        if !self_is_training {
            let has_training = self
                .players
                .get(handle.player as usize)
                .is_some_and(|p| {
                    p.battle_area.iter().any(|perm| {
                        matches!(
                            perm.option_state,
                            crate::permanent::OptionState::Training { .. }
                        )
                    })
                });
            if has_training {
                let training_sources: Vec<(usize, crate::card_source::CardHandle, EffectSourceKind)> =
                    {
                        let p = match self.players.get(handle.player as usize) {
                            Some(p) => p,
                            None => return,
                        };
                        let source_top_card = p
                            .battle_area
                            .get(handle.index as usize)
                            .map(|perm| perm.top_card().handle());
                        p.battle_area
                            .iter()
                            .filter_map(|perm| {
                                if let crate::permanent::OptionState::Training { trained, .. } =
                                    perm.option_state
                                {
                                    let training_applies = trained.map_or(true, |binding| {
                                        source_top_card == Some(binding.top_card)
                                    });
                                    if training_applies {
                                        let top = perm.top_card();
                                        return Some((
                                            top.data_index,
                                            top.handle(),
                                            source_kind_for_card_kind(
                                                top.card_kind(&self.card_data),
                                            ),
                                        ));
                                    }
                                }
                                None
                            })
                            .collect()
                    };
                for (training_data_index, training_source, training_source_kind) in training_sources
                {
                    let Some(effects) =
                        self.effects_for_card_by_index(training_data_index, training_source)
                    else {
                        continue;
                    };
                    for (slot, effect) in effects.iter().enumerate() {
                        if !effect.inherited {
                            continue;
                        }
                        if !timing_flag_matches(effect, timing) {
                            continue;
                        }
                        let training_card_id = self.card_data[training_data_index].card_id.clone();
                        self.push_effect_with_identity(QueuedEffect {
                            source_identity: None,
                            source_card: training_source,
                            source_permanent: Some(handle),
                            source_kind: training_source_kind,
                            attribution_source_card: None,
                            attribution_source_kind: None,
                            bypass_once_per_turn: false,
                            controller: handle.player,
                            timing,
                            trigger_context: trigger_context.clone(),
                            effect_slot: slot as u8,
                            is_optional: effect.optional,
                            is_turn_player,
                            card_id: training_card_id,
                            allow_below_top_liveness: false,
                            dna_origin_context: self.current_dna_origin,
                            granted_effect_id: None,
                            keyword_effect: None,
                            trigger_batch: 0,
                            pending_processing: None,
                            trash_zone_generation: None,
                        });
                    }
                }
            }
        }

        // Phase 2 Track D: walk every below-top digivolution source on the
        // carrier. `card_sources` is `[base, evo1, evo2, ..., top]`; the
        // top-card slot was already scanned above. Each below-top source
        // dispatches its INHERITED effects through this carrier permanent,
        // with `source_card` set to the stacked card's handle so OPT-slot
        // keying (Track C) and predicates that read source identity remain
        // per-source-slot stable. `allow_below_top_liveness: true` lets the
        // liveness gate accept the stacked source as a valid origin.
        //
        // `<Succession>` (G-ENGINE-SUCCESSION-KEYWORD): an ADOPTED source also
        // dispatches its top-scope effects through the carrier. Same entry
        // shape; `run_queued_effect_inner`'s liveness gate re-checks the card
        // is still the adopted one at activation time.
        // CR 4.3 §15-3-1: inherited effects are only active on Digimon, never
        // on cards placed under a Tamer or Option.
        if stack_len <= 1 || !self.permanent_is_digimon_for_rules(handle) {
            return;
        }
        let adopted = self.succession_source_indices(handle);
        let inherited_sources: Vec<(usize, CardHandle, EffectSourceKind, bool)> = {
            let Some(perm) = self
                .players
                .get(handle.player as usize)
                .and_then(|p| p.battle_area.get(handle.index as usize))
            else {
                return;
            };
            let cur_stack_len = perm.card_sources.len();
            perm.card_sources
                .iter()
                .enumerate()
                .take(cur_stack_len.saturating_sub(1))
                // CR 4.3 4-7-9: face-down sources have no card information.
                // Filter after enumerate so Succession keeps physical indices.
                .filter(|(_, c)| !c.face_down)
                .map(|(i, c)| {
                    (
                        c.data_index,
                        c.handle(),
                        EffectSourceKind::Digimon,
                        adopted.contains(&i),
                    )
                })
                .collect()
        };
        for (source_data_index, inherited_source, inherited_source_kind, is_adopted) in
            inherited_sources
        {
            let Some(effects) = self.effects_for_card_by_index(source_data_index, inherited_source)
            else {
                continue;
            };
            for (slot, effect) in effects.iter().enumerate() {
                if !(effect.inherited || (is_adopted && Game::is_adoptable_effect(effect))) {
                    continue;
                }
                if !timing_flag_matches(effect, timing) {
                    continue;
                }
                let source_card_id = self.card_data[source_data_index].card_id.clone();
                self.push_effect_with_identity(QueuedEffect {
                    source_identity: None,
                    source_card: inherited_source,
                    source_permanent: Some(handle),
                    source_kind: inherited_source_kind,
                    attribution_source_card: None,
                    attribution_source_kind: None,
                    bypass_once_per_turn: false,
                    controller: handle.player,
                    timing,
                    trigger_context: trigger_context.clone(),
                    effect_slot: slot as u8,
                    is_optional: effect.optional,
                    is_turn_player,
                    card_id: source_card_id,
                    allow_below_top_liveness: true,
                    dna_origin_context: self.current_dna_origin,
                    granted_effect_id: None,
                    keyword_effect: None,
                    trigger_batch: 0,
                    pending_processing: None,
                    trash_zone_generation: None,
                });
            }
        }
    }

    fn enqueue_from_breeding_permanent(
        &mut self,
        timing: EffectTiming,
        handle: PermanentHandle,
        trigger_context: Option<TriggerContext>,
    ) {
        let Some(perm) = self
            .players
            .get(handle.player as usize)
            .and_then(|p| p.breeding_area.as_ref()).cloned()
        else {
            return;
        };
        let top = perm.top_card();
        let card_id = top.card_id(&self.card_data).to_string();
        let source_card = top.handle();
        let source_kind = source_kind_for_card_kind(top.card_kind(&self.card_data));
        let is_turn_player = handle.player == self.turn_player();

        if permanent_activation_blocked_for_timing(self, handle, timing) {
            return;
        }

        // Track H §3 Phase 4i — same queue-based granted dispatch as
        // `enqueue_from_permanent`; breeding-area carriers are valid
        // grant targets via the breeding permanent's handle.
        let granted_entries = self.granted_entries_for_carrier(handle, timing);
        let tp_for_granted = self.turn_player();
        for (body_id, source_card, source_player, grantor_kind, grantor_identity) in granted_entries {
            // D4 / DCGO: granted body runs as the carrier's own effect (see the
            // battle-area dispatch above). `source_player` (grantor) gates only
            // the opponent-effect immunity check (Q17) — a breeding carrier
            // can't be the current attacker, so the Progress branch is moot.
            if self.modifiers.is_unaffected_by_from(handle, source_player, grantor_kind, grantor_identity) {
                continue;
            }
            let carrier_controller = handle.player;
            let source_kind = self
                .player(handle.player)
                .breeding_area
                .as_ref()
                .map(|p| source_kind_for_card_kind(p.top_card().card_kind(&self.card_data)))
                .unwrap_or(crate::enums::EffectSourceKind::Digimon);
            self.push_effect_with_identity(QueuedEffect {
                source_identity: None,
                source_card,
                source_permanent: Some(handle),
                source_kind,
                controller: carrier_controller,
                timing,
                trigger_context: trigger_context.clone(),
                effect_slot: 0,
                is_optional: false,
                is_turn_player: carrier_controller == tp_for_granted,
                card_id: String::new(),
                allow_below_top_liveness: false,
                dna_origin_context: self.current_dna_origin,
                attribution_source_card: None,
                attribution_source_kind: None,
                bypass_once_per_turn: false,
                granted_effect_id: Some(body_id),
                keyword_effect: None,
                trigger_batch: 0,
                pending_processing: None,
                trash_zone_generation: None,
            });
        }

        // CR 4.3 §3-4-7-4: effects on cards in the breeding area can't
        // trigger or activate unless they explicitly specify or reference the
        // breeding area (`Effect::breeding_zone`, set at lowering from the
        // clause's `in_breeding` gate). Both scans below (the top card's own
        // effects and the inherited effects of the cards under it) enqueue
        // only those. DCGO gates the ordinary ones on
        // `IsExistOnBattleAreaDigimon` (e.g. `BT21_001.cs`).
        // G-ENGINE-BREEDING-AREA-INHERITED-TRIGGERS-ACTIVE.
        if let Some(effects) = self.effects_for_card(&card_id, source_card) {
            for (slot, effect) in effects.iter().enumerate() {
                if !timing_flag_matches(effect, timing) {
                    continue;
                }
                if effect.inherited || !effect.breeding_zone {
                    continue;
                }
                self.push_effect_with_identity(QueuedEffect {
                source_identity: None,
                    source_card,
                    source_permanent: Some(handle),
                    source_kind,
                    attribution_source_card: None,
                    attribution_source_kind: None,
                    bypass_once_per_turn: false,
                    controller: handle.player,
                    timing,
                    trigger_context: trigger_context.clone(),
                    effect_slot: slot as u8,
                    is_optional: effect.optional,
                    is_turn_player,
                    card_id: card_id.clone(),
                    allow_below_top_liveness: false,
                    dna_origin_context: self.current_dna_origin,
                    granted_effect_id: None,
                    keyword_effect: None,
                    trigger_batch: 0,
                    pending_processing: None,
                    trash_zone_generation: None,
                });
            }
        }

        let inherited_sources: Vec<(String, CardHandle, EffectSourceKind)> = {
            let stack_len = perm.card_sources.len();
            perm.card_sources
                .iter()
                .take(stack_len.saturating_sub(1))
                // Explicit breeding permission does not reveal hidden text.
                .filter(|c| !c.face_down)
                .map(|c| {
                    (
                        c.card_id(&self.card_data).to_string(),
                        c.handle(),
                        EffectSourceKind::Digimon,
                    )
                })
                .collect()
        };
        for (source_card_id, inherited_source, inherited_source_kind) in inherited_sources {
            let Some(effects) = self.effects_for_card(&source_card_id, inherited_source) else {
                continue;
            };
            for (slot, effect) in effects.iter().enumerate() {
                if !effect.inherited || !effect.breeding_zone {
                    continue;
                }
                if !timing_flag_matches(effect, timing) {
                    continue;
                }
                self.push_effect_with_identity(QueuedEffect {
                source_identity: None,
                source_card: inherited_source,
                    source_permanent: Some(handle),
                    source_kind: inherited_source_kind,
                    attribution_source_card: None,
                    attribution_source_kind: None,
                    bypass_once_per_turn: false,
                    controller: handle.player,
                    timing,
                    trigger_context: trigger_context.clone(),
                    effect_slot: slot as u8,
                    is_optional: effect.optional,
                    is_turn_player,
                    card_id: source_card_id.clone(),
                    allow_below_top_liveness: true,
                    dna_origin_context: self.current_dna_origin,
                    granted_effect_id: None,
                    keyword_effect: None,
                    trigger_batch: 0,
                    pending_processing: None,
                    trash_zone_generation: None,
                });
            }
        }
    }

    /// Who gets to choose the next effect to resolve. Turn player first,
    /// then clockwise through the remaining players.
    /// Within §15-4-5 trigger batch `batch` (see `QueuedEffect::trigger_batch`)
    /// — the turn player's entries are staged first (15-4-3-5).
    fn next_chooser_in_batch(&self, batch: u32) -> Option<PlayerId> {
        let in_batch = |pid: Option<PlayerId>, turn_player: bool| {
            self.effect_queue.iter().find(|qe| {
                qe.trigger_batch == batch
                    && pid.map_or(true, |p| qe.controller == p)
                    && (!turn_player || qe.is_turn_player)
            })
        };
        let first = in_batch(None, false)?;
        if let Some(qe) = in_batch(None, true) {
            return Some(qe.controller);
        }
        let n = self.turn_order.len();
        for offset in 0..n {
            let idx = (self.turn_player_idx + offset) % n;
            let pid = self.turn_order[idx];
            if in_batch(Some(pid), false).is_some() {
                return Some(pid);
            }
        }
        // Defensive fallback — if somehow no turn-order player owns any
        // queued effect (e.g. eliminated controller), use the first entry.
        Some(first.controller)
    }

    /// Return the indices of queued effects owned by `chooser` whose
    /// clause-level `condition` would currently fail — i.e. those that
    /// should be EXCLUDED from this drain iteration's bundle.
    ///
    /// **Non-destructive (2026-05-24, may-dna-digivolve-now follow-up).**
    /// Earlier versions removed these entries from `effect_queue`
    /// outright. That broke the canonical "BT22-008 EoT DNA digivolve
    /// creates Omnimon → BT17-081 [EoT] `name_contains: Omnimon` clause
    /// now fires" chain: BT17-081's slot 2 condition currently fails
    /// (no Omnimon on field), so it was pruned at queue time — even
    /// though BT22-008's body, scheduled to run earlier in the same
    /// drain, would create the Omnimon that makes BT17-081's condition
    /// pass. The DNA-digivolved Omnimon never got attacked because
    /// BT17-081 slot 2 was already gone from the queue.
    ///
    /// The fix: filter the bundle each iteration (read-only) so a
    /// trigger whose condition currently fails gets a fresh re-check
    /// after its sibling triggers' bodies mutate state. Entries whose
    /// condition will never pass cleanly drain at the bottom of the
    /// loop (`drain_effect_queue` advances past them via the next
    /// chooser).
    ///
    /// Does NOT filter on source-liveness (can change mid-drain due to
    /// sibling-trigger trashing) or on once-per-turn caps (accounting
    /// only, doesn't change visible choice). Those keep their existing
    /// run-time checks inside `run_queued_effect_inner`.
    ///
    /// Conditions are evaluated with each queued effect's own
    /// `trigger_context` installed via `TriggerContextGuard`, mirroring
    /// the pre-cost-prompt branch's evaluation in `drain_effect_queue`.
    ///
    /// Granted-triggered-effect entries (`granted_effect_id.is_some()`)
    /// are NEVER excluded — their bodies have no `Effect` metadata and
    /// no clause-level condition, so the "would no-op" predicate is
    /// undefined for them. They keep their existing run-time path.
    fn non_firing_queued_effect_indices_for(
        &mut self,
        chooser: PlayerId,
        batch: u32,
    ) -> Vec<usize> {
        let mut to_skip: Vec<usize> = Vec::new();
        for i in 0..self.effect_queue.len() {
            if self.effect_queue[i].controller != chooser
                || self.effect_queue[i].trigger_batch != batch
            {
                continue;
            }
            if self.queued_effect_opt_exhausted(i)
                || !self.queued_effect_condition_passes(i)
                || !self.queued_effect_index_is_live(i)
                || self.queued_optional_condition_unpayable(i)
                || self.queued_effect_activation_guard_fails(i)
            {
                to_skip.push(i);
            }
        }
        to_skip
    }

    /// The queued effects of the parked `TriggerOrder`'s chooser and batch that
    /// the prompt does NOT offer because the engine filters them as non-firing
    /// right now, and that DCGO's `MultipleSkills` may nevertheless have listed:
    /// `(source card id, why)` for each.
    ///
    /// Only two filters qualify, the ones where DCGO's own `CanActivate`
    /// (MultipleSkills.cs:217-221) can hold while ours does not: the clause
    /// `condition` fails (a cost preflight - EX9-032 Karakurumon's "By deleting
    /// 1 of your Tokens or other [Puppet] Digimon", CR 4.3 15-7-4, whose DCGO
    /// `CanActivateCondition` checks only that the card is on the field,
    /// EX9_032.cs) and an optional processing condition that cannot be paid
    /// (`queued_optional_condition_unpayable`). An exhausted once-per-turn count
    /// and a left source are filtered by DCGO's `CanActivate` as well, so they
    /// are not "extra" entries and are not counted. Empty unless a
    /// `TriggerOrder` is parked. The condition check installs its trigger
    /// context temporarily, so replay adapters call this on a clone.
    pub(crate) fn parked_trigger_order_filtered_siblings(&mut self) -> Vec<(String, &'static str)> {
        let Some(state) = self.pending_selection_resume.as_ref().and_then(|r| match r.frames.first() {
            Some(crate::resume::ResumeFrame::TriggerOrderSelection(s)) => Some(s.clone()),
            _ => None,
        }) else {
            return Vec::new();
        };
        let Some(batch) = state.bundle.first().and_then(|&i| self.effect_queue.get(i)).map(|qe| qe.trigger_batch)
        else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for i in 0..self.effect_queue.len() {
            let Some(qe) = self.effect_queue.get(i) else { break };
            if state.bundle.contains(&i) || qe.controller != state.chooser || qe.trigger_batch != batch {
                continue;
            }
            let card_id = qe.card_id.clone();
            if self.queued_effect_opt_exhausted(i) || !self.queued_effect_index_is_live(i) {
                continue;
            }
            if !self.queued_effect_condition_passes(i) {
                found.push((card_id, "its clause condition fails"));
            } else if self.queued_optional_condition_unpayable(i) {
                found.push((card_id, "its optional processing condition cannot be paid"));
            }
        }
        found
    }

    /// True when `effect_queue[i]` is a mandatory single-pick effect
    /// (`Effect::activation_guard`) whose pick has no candidate right now:
    /// DCGO gates such an effect's `CanActivateCondition` on
    /// `HasMatchConditionPermanent`, so it is never an entry of the
    /// `MultipleSkills` order list. Transient like the other `non_firing`
    /// exclusions -- the entry stays queued and is re-evaluated after a
    /// sibling resolves (which may create a target).
    /// G-ENGINE-TRIGGER-ORDER-NO-TARGET-ENTRY.
    fn queued_effect_activation_guard_fails(&mut self, i: usize) -> bool {
        let Some(qe) = self.effect_queue.get(i).cloned() else {
            return false;
        };
        if qe.granted_effect_id.is_some()
            || qe.keyword_effect.is_some()
            || qe.pending_processing.is_some()
            || qe
                .trigger_context
                .as_ref()
                .is_some_and(|c| !c.simultaneous_play_members.is_empty())
        {
            return false;
        }
        let Some(effects) = self.effects_for_queued(&qe) else {
            return false;
        };
        let Some(effect) = effects.get(qe.effect_slot as usize) else {
            return false;
        };
        let Some(guard) = effect.activation_guard.clone() else {
            return false;
        };
        let source_kind = self.queued_effect_activation_kind(&qe);
        let prev_dna_origin = self.current_dna_origin;
        if qe.dna_origin_context.is_some() {
            self.current_dna_origin = qe.dna_origin_context;
        }
        let gate = qe
            .trigger_context
            .as_ref()
            .and_then(|context| self.gate_trigger_context(context));
        let trigger_guard =
            TriggerContextGuard::install(self, gate.or_else(|| qe.trigger_context.clone()));
        let rctx = EffectReadContext::new_with_source_kind(
            &*trigger_guard.game,
            qe.source_card,
            qe.source_permanent,
            source_kind,
            qe.controller,
        );
        let holds = guard(&rctx);
        drop(trigger_guard);
        self.current_dna_origin = prev_dna_origin;
        !holds
    }

    /// True when `effect_queue[i]` is an OPTIONAL effect whose optional
    /// processing condition can't be executed right now (§15-7-4, Ver. 4.3:
    /// it can't be chosen; owner ruling 2026-10-10 #6: not offered). Like the
    /// other `non_firing` exclusions this is transient: the entry stays queued
    /// and is re-evaluated after a sibling resolves (which may make it
    /// payable), matching DCGO's per-pick `CanActivate` re-filter.
    /// G-ENGINE-UNPAYABLE-OPTIONAL-CONDITION-OFFERED.
    fn queued_optional_condition_unpayable(&self, i: usize) -> bool {
        let Some(qe) = self.effect_queue.get(i) else {
            return false;
        };
        if !qe.is_optional || qe.granted_effect_id.is_some() {
            return false;
        }
        let Some(effects) = self.effects_for_queued(qe) else {
            return false;
        };
        let Some(effect) = effects.get(qe.effect_slot as usize) else {
            return false;
        };
        !self.queued_optional_condition_payable(qe, effect)
    }

    /// True when `effect_queue[i]` is a `[X Per Turn]` effect whose per-turn
    /// count is already used up (and the entry does not bypass OPT). Such an
    /// entry "does not activate again" (§15-14-1: `[X Per Turn]` counts each
    /// activation), so the run-time path would skip it; it must not be an
    /// orderable `TriggerOrder` entry either. Activation counts only rise
    /// within a turn, so excluding it is never premature.
    /// G-ENGINE-OPT-NOOP-REQUEUE / G-ENGINE-OPT-SPENT-TRIGGER-IN-TRIGGER-ORDER.
    fn queued_effect_opt_exhausted(&self, i: usize) -> bool {
        let Some(qe) = self.effect_queue.get(i) else {
            return false;
        };
        if qe.bypass_once_per_turn || qe.granted_effect_id.is_some() {
            return false;
        }
        let Some(effects) = self.effects_for_queued(qe) else {
            return false;
        };
        let Some(effect) = effects.get(qe.effect_slot as usize) else {
            return false;
        };
        if effect.max_per_turn == 0 {
            return false;
        }
        let opt_key = self.queued_opt_key(effect, qe);
        if let Some(owner) = self.security_opt_owner(qe, effect) {
            return self.player(owner).security_activation_count(qe.source_card, opt_key)
                >= effect.max_per_turn;
        }
        let Some(perm_handle) = qe.source_permanent else {
            return false;
        };
        matches!(
            self.source_permanent_activation_count(perm_handle, qe.source_card, opt_key),
            Some(count) if count >= effect.max_per_turn
        )
    }

    /// Staging-time liveness (G-PERMANENT-HANDLE-POSITIONAL-STALENESS part 3,
    /// DCGO's `CanActivate` re-filter in MultipleSkills): an entry whose source
    /// has left (15-4-4-3 — it became a new card) can never resolve, so it must
    /// not be offered as a `TriggerOrder` branch. Live once a parked
    /// replacement's leave commits before its triggers are staged
    /// (G-ENGINE-DECODE-ON-PLAY-BEFORE-CARRIER-LEAVES). Granted bodies and
    /// entries whose effect can't be looked up stay (the run-time path decides).
    fn queued_effect_index_is_live(&self, i: usize) -> bool {
        let Some(qe) = self.effect_queue.get(i) else {
            return false;
        };
        if qe
            .trigger_context
            .as_ref()
            .is_some_and(|ctx| ctx.security_check_source_invalidated)
        {
            return false;
        }
        if qe.granted_effect_id.is_some() {
            return true;
        }
        let Some(effects) = self.effects_for_queued(qe) else {
            return true;
        };
        let Some(effect) = effects.get(qe.effect_slot as usize) else {
            return true;
        };
        self.queued_effect_source_is_live(qe, effect)
    }

    /// Evaluate the clause-level condition of `effect_queue[i]` against the
    /// current board (with the entry's trigger context + DNA-origin context
    /// installed). Granted bodies and entries whose effect can no longer be
    /// looked up report `true` (the run-time path decides those).
    pub(crate) fn queued_effect_condition_passes(&mut self, i: usize) -> bool {
        let Some(qe) = self.effect_queue.get(i).cloned() else { return false; };
        self.queued_entry_condition_passes(&qe)
    }

    /// [`Self::queued_effect_condition_passes`] for an entry already taken
    /// out of the queue: a simultaneous-play group passes when any member's
    /// context does.
    fn queued_entry_condition_passes(&mut self, qe: &QueuedEffect) -> bool {
        self.queued_entry_gate_passes(qe, QueuedGate::Condition)
    }

    /// Evaluate one clause-level gate of an entry (see [`QueuedGate`]) with
    /// the entry's trigger context: a simultaneous-play group passes when any
    /// member's context does.
    fn queued_entry_gate_passes(&mut self, qe: &QueuedEffect, gate: QueuedGate) -> bool {
        if let Some(group) = qe
            .trigger_context
            .as_ref()
            .filter(|c| !c.simultaneous_play_members.is_empty())
        {
            if gate == QueuedGate::Condition {
                return !self.matching_simultaneous_play_contexts(qe).is_empty();
            }
            // Defensive: simultaneous-play groups are formed after the
            // enqueue-time qualifier check (`collapse_event_batch`), so this
            // arm is not reached by `discard_entries_not_triggered` today.
            let members: Vec<_> = group.simultaneous_play_members.iter()
                .map(|member| crate::determinize::context_guard::inherited_member_context(group, member))
                .collect();
            return members.into_iter().any(|member| {
                let mut probe = qe.clone();
                probe.trigger_context = Some(member);
                self.queued_single_effect_gate_passes(&probe, gate)
            });
        }
        self.queued_single_effect_gate_passes(qe, gate)
    }

    fn matching_simultaneous_play_contexts(&mut self, qe: &QueuedEffect) -> Vec<TriggerContext> {
        let Some(group) = qe.trigger_context.as_ref() else { return Vec::new(); };
        group.simultaneous_play_members.iter()
            .map(|member| crate::determinize::context_guard::inherited_member_context(group, member))
            .filter(|member| {
            let mut probe = qe.clone();
            probe.trigger_context = Some(member.clone());
            self.queued_single_effect_condition_passes(&probe)
        }).collect()
    }

    fn queued_single_effect_condition_passes(&mut self, qe: &QueuedEffect) -> bool {
        self.queued_single_effect_gate_passes(qe, QueuedGate::Condition)
    }

    fn queued_single_effect_gate_passes(&mut self, qe: &QueuedEffect, gate: QueuedGate) -> bool {
        if gate == QueuedGate::Condition
            && checked_option_security_activation_blocked(self, qe.controller, qe.timing, qe.source_card)
        {
            return false;
        }
        // A provenance deletion whose played Digimon already left the battle
        // area has nothing to delete: DCGO attaches it to that permanent
        // (`EX11_022.cs`), so it vanishes with it. Not an orderable branch.
        if let Some(crate::scheduled_effects::PendingProcessing::ProvenanceDeletion(entry)) =
            &qe.pending_processing
        {
            return matches!(
                self.resolve_provenance_token(entry.token),
                Some(crate::trigger_context::EventSubject::Permanent(_))
            );
        }
        if let (Some(id), QueuedGate::TriggerQualifier, None) =
            (qe.granted_effect_id, gate, qe.pending_processing.as_ref())
        {
            // G-DSL-GRANTED-TRIGGER-QUALIFIER: a granted body's trigger
            // qualifier, read with the carrier as the effect's source and the
            // event's trigger context installed.
            let Some(qualifier) = self.granted_effect_bodies.qualifier(id).cloned() else {
                return true;
            };
            let source_kind = self.queued_effect_activation_kind(qe);
            let trigger_context = qe.trigger_context.clone();
            let gate_context = trigger_context
                .as_ref()
                .and_then(|context| self.gate_trigger_context(context));
            let trigger_guard =
                TriggerContextGuard::install(self, gate_context.or(trigger_context));
            let ctx = EffectContext::new_with_source_kind(
                &mut *trigger_guard.game,
                qe.source_card,
                qe.source_permanent,
                source_kind,
                qe.controller,
            );
            crate::determinize::context_guard::check(ctx.game, "granted_trigger_qualifier");
            return qualifier(&ctx.as_read());
        }
        if qe.granted_effect_id.is_some() || qe.pending_processing.is_some() {
            // Granted effects and scheduled bodies have no clause condition —
            // keep them.
            return true;
        }
        // Snapshot the fields we need; release the borrow before
        // entering the trigger-context guard (which needs &mut self).
        let card_id = qe.card_id.clone();
        let keyword_effect = qe.keyword_effect;
        let source_card = qe.source_card;
        let source_permanent = qe.source_permanent;
        let source_kind = self.queued_effect_activation_kind(qe);
        let controller = qe.controller;
        let effect_slot = qe.effect_slot as usize;
        let trigger_context = qe.trigger_context.clone();
        let dna_origin_context = qe.dna_origin_context;

        // Look up the effect's condition closure. If the effect
        // doesn't exist anymore (carrier removed, registry mutated),
        // the run-time path returns silently — treat the same here:
        // keep the queued entry, let run-time handle it.
        //
        // `effects_for_card` returns an OWNED `Vec<Effect>` so the
        // condition closure can be evaluated against `&mut self`
        // without lifetime conflict — same idiom as the pre-cost
        // prompt branch's evaluation in `drain_effect_queue`.
        //
        // Also temporarily install the queued effect's
        // `dna_origin_context` onto `Game::current_dna_origin` so
        // conditions that branch on DNA-origin (e.g. shared
        // `[When Digivolving]` clauses with DNA-only rider arms)
        // see the same value the run-time path would. Mirrors the
        // `prev_dna_origin` save/restore in `run_queued_effect`.
        let prev_dna_origin = self.current_dna_origin;
        if dna_origin_context.is_some() {
            self.current_dna_origin = dna_origin_context;
        }
        // `G-ENGINE-AURA-GRANT-NO-TRIGGER`: an aura-granted keyword entry
        // indexes the keyword's synthesized auto-effects, not the card's.
        let looked_up = match keyword_effect {
            Some(keyword) => Some(std::sync::Arc::new(
                crate::cards::keyword_effects::keyword_to_auto_effect(keyword, source_card),
            )),
            None => self.effects_for_card(&card_id, source_card),
        };
        let condition_passes = if let Some(effects) = looked_up {
            if let Some(eff) = effects.get(effect_slot) {
                let gate_fn = match gate {
                    QueuedGate::Condition => eff.condition.as_ref(),
                    QueuedGate::TriggerQualifier => eff.trigger_qualifier.as_ref(),
                };
                if let Some(cond) = gate_fn {
                    let gate = trigger_context
                        .as_ref()
                        .and_then(|context| self.gate_trigger_context(context));
                    let trigger_guard =
                        TriggerContextGuard::install(self, gate.or(trigger_context));
                    let ctx = EffectContext::new_with_source_kind(
                        &mut *trigger_guard.game,
                        source_card,
                        source_permanent,
                        source_kind,
                        controller,
                    );
                    cond(&ctx.as_read())
                } else {
                    true // no condition → keep
                }
            } else {
                true // slot missing → keep, let run-time handle it
            }
        } else {
            true // effects missing → keep
        };
        self.current_dna_origin = prev_dna_origin;
        condition_passes
    }

    /// Collapse a just-enqueued SIMULTANEOUS event batch so each effect
    /// triggers at most once for the whole batch
    /// (G-ENGINE-PHASE-UNSUSPEND-NO-ONUNSUSPEND).
    ///
    /// A batch event ("your Digimon unsuspend" in the unsuspend phase) is
    /// enqueued as one `EventObserved` scan per affected permanent, so an
    /// observer like "When any of your Digimon unsuspend" collects one entry
    /// per permanent. DCGO evaluates `CanUseCondition` ONCE against the whole
    /// batch (`AutoProcessing.GetSkillInfos(hashtable{Permanents: list})`),
    /// so such an effect triggers once. Here: among the entries at
    /// `first_index..` that share an effect identity (source card + slot +
    /// granted body / keyword synthesis + timing), keep the FIRST whose
    /// condition passes now (all entries see the same post-batch board) and
    /// drop the rest (a group where none passes keeps only its first entry,
    /// which the drainer then discards as non-firing). Self-scoped observers
    /// ("When THIS Digimon unsuspends") are unaffected: only the entry whose
    /// event permanent is the source passes.
    pub(crate) fn collapse_simultaneous_event_batch(&mut self, first_index: usize) {
        self.collapse_event_batch(first_index, false, false);
    }

    pub(crate) fn collapse_simultaneous_play_event_batch(&mut self, first_index: usize) {
        self.collapse_event_batch(first_index, true, false);
    }

    /// Collapse the `OnAnyDeletion` / `OnLeaveField` observer entries one
    /// deletion batch enqueued (from `first_index`) to one per observer and
    /// timing, keeping every deleted Digimon as a member (§15-5-2; see
    /// `Game::enqueue_batch_on_any_deletion`).
    pub(crate) fn collapse_simultaneous_deletion_event_batch(&mut self, first_index: usize) {
        self.collapse_event_batch(first_index, true, false);
    }

    /// Coalesce one source-move event (`Game::begin_source_move_event`):
    /// the `OnDigivolutionCardTrashed` entries the event stamped
    /// (`TriggerContext::in_source_move_event`, selected wherever they sit,
    /// so a queue `retain_mut` or swap mid-event cannot misattribute them)
    /// were enqueued once per trashed card, but cards trashed at the same
    /// time are ONE event, so each observer triggers once for it (§15-5-2,
    /// owner ruling 2026-10-10 #4; DCGO stacks one
    /// `OnDigivolutionCardDiscarded` carrying the whole trashed list). Every
    /// trashed card stays a member of the kept entry, exactly as for a
    /// simultaneous play: the condition holds when any member meets it, and a
    /// singular "that card" reference becomes a choice among the matching
    /// members. Each member's `moved_card_sets` names the whole event's cards.
    /// A trashed card's own inherited "when this card is trashed" effect is a
    /// different effect per card, so each still triggers. Other timings
    /// enqueued meanwhile are left alone. G-ENGINE-INLINE-DRAIN-SIBLING-TRIGGERS.
    pub(crate) fn coalesce_source_move_event(&mut self) {
        let stamped = |qe: &QueuedEffect| {
            qe.trigger_context
                .as_ref()
                .is_some_and(|c| c.in_source_move_event)
        };
        // The same scope also coalesces digivolution cards returned to the
        // bottom of a deck by one step (`fire_digivolution_card_returned_to_deck_bottom`,
        // §15-5-2). Each timing is its own event: its members are the cards
        // of that timing only.
        let mut any_collapse = false;
        for timing in [
            EffectTiming::OnDigivolutionCardTrashed,
            EffectTiming::OnDigivolutionCardReturnedToDeckBottom,
        ] {
            let mut cards: Vec<CardHandle> = Vec::new();
            for qe in self
                .effect_queue
                .iter()
                .filter(|qe| stamped(qe) && qe.timing == timing)
            {
                if let Some(card) = qe.trigger_context.as_ref().and_then(|c| c.event_source_card) {
                    if !cards.contains(&card) {
                        cards.push(card);
                    }
                }
            }
            if cards.len() >= 2 {
                any_collapse = true;
                for qe in self
                    .effect_queue
                    .iter_mut()
                    .filter(|qe| stamped(qe) && qe.timing == timing)
                {
                    if let Some(context) = qe.trigger_context.as_mut() {
                        for set in context.moved_card_sets.iter_mut() {
                            set.cards = cards.clone();
                        }
                    }
                }
            }
        }
        if any_collapse {
            // Grouping keys on the timing too, so the two events never merge.
            self.collapse_event_batch(0, true, true);
        }
        // The stamp only scopes this event: clear it (members included) so a
        // later event, and the §18-3 loop signature, never see it.
        for qe in self.effect_queue.iter_mut() {
            if let Some(context) = qe.trigger_context.as_mut() {
                context.in_source_move_event = false;
                for member in context.simultaneous_play_members.iter_mut() {
                    member.in_source_move_event = false;
                }
            }
        }
    }

    fn collapse_event_batch(
        &mut self,
        first_index: usize,
        retain_play_subjects: bool,
        source_move_event: bool,
    ) {
        type Key = (
            CardHandle,
            u8,
            Option<u64>,
            Option<PermanentHandle>,
            Option<crate::enums::Keyword>,
            EffectTiming,
        );
        let len = self.effect_queue.len();
        // A source-move event (trash or deck-bottom return) also separates entries by WHERE they are
        // pending: a digivolution card's inherited effect enqueued from its
        // host's scan (pending on the host, `source_permanent: Some`) and the
        // same card's own "when this card is trashed" entry once it is in the
        // trash (`source_permanent: None`) are different pending effects.
        let by_location = source_move_event;
        let key_of = |qe: &QueuedEffect| -> Key {
            (
                qe.source_card,
                qe.effect_slot,
                qe.granted_effect_id,
                // A dynamic grant shares its body across carriers, but each
                // carrier owns a distinct effect. Collapse repeated observer
                // scans for that carrier only, never another recipient's copy.
                if by_location {
                    qe.source_permanent
                } else {
                    qe.granted_effect_id.and(qe.source_permanent)
                },
                qe.keyword_effect,
                qe.timing,
            )
        };
        // Group batch entries by identity, preserving queue order.
        let mut groups: Vec<(Key, Vec<usize>)> = Vec::new();
        for i in first_index..len {
            // A source-move event collapses only the entries it stamped,
            // wherever they sit in the queue.
            if source_move_event
                && !self.effect_queue[i]
                    .trigger_context
                    .as_ref()
                    .is_some_and(|c| c.in_source_move_event)
            {
                continue;
            }
            let key = key_of(&self.effect_queue[i]);
            match groups.iter_mut().find(|(k, _)| *k == key) {
                Some((_, members)) => members.push(i),
                None => groups.push((key, vec![i])),
            }
        }
        let mut drop: Vec<usize> = Vec::new();
        for (_, members) in groups {
            if members.len() < 2 {
                continue;
            }
            // Keep the first member whose condition passes against the
            // post-batch board; when none passes keep the first (the drainer
            // discards it as non-firing, exactly as for a single entry).
            let keep = members
                .iter()
                .copied()
                .find(|&i| self.queued_effect_condition_passes(i))
                .unwrap_or(members[0]);
            if retain_play_subjects {
                let contexts: Vec<_> = members.iter().filter_map(|&i| self.effect_queue[i].trigger_context.clone()).collect();
                if let Some(context) = self.effect_queue[keep].trigger_context.as_mut() {
                    context.simultaneous_play_members = contexts;
                }
            }
            drop.extend(members.into_iter().filter(|&i| i != keep));
        }
        drop.sort_unstable();
        for idx in drop.into_iter().rev() {
            self.effect_queue.remove(idx);
        }
    }

    /// Keep ONE queued `keyword` auto-effect per source permanent among the
    /// entries at `first_index..` (a just-enqueued trigger scan), dropping the
    /// other instances. For a keyword whose activations are interchangeable
    /// -- `<Piercing>`: §16-7-5 performs one check per attack however many
    /// instances activate, and DCGO stacks exactly one (`CardController.cs`
    /// `PutStackedSkill(skillInfos_Pierce[0])`) -- so identical instances are
    /// never offered as distinct `TriggerOrder` branches. Keeps the first
    /// member whose condition passes now (else the first), as
    /// `collapse_event_batch` does.
    pub(crate) fn collapse_duplicate_keyword_triggers(
        &mut self,
        first_index: usize,
        keyword: crate::enums::Keyword,
    ) {
        let mut groups: Vec<(Option<PermanentHandle>, Vec<usize>)> = Vec::new();
        for i in first_index..self.effect_queue.len() {
            let qe = &self.effect_queue[i];
            let is_keyword = qe.keyword_effect == Some(keyword)
                || (qe.granted_effect_id.is_none()
                    && self.effects_for_queued(qe).is_some_and(|effects| {
                        effects
                            .get(qe.effect_slot as usize)
                            .is_some_and(|effect| effect.keyword_source == Some(keyword))
                    }));
            if !is_keyword {
                continue;
            }
            let carrier = qe.source_permanent;
            match groups.iter_mut().find(|(h, _)| *h == carrier) {
                Some((_, members)) => members.push(i),
                None => groups.push((carrier, vec![i])),
            }
        }
        let mut drop: Vec<usize> = Vec::new();
        for (_, members) in groups {
            if members.len() < 2 {
                continue;
            }
            let keep = members
                .iter()
                .copied()
                .find(|&i| self.queued_effect_condition_passes(i))
                .unwrap_or(members[0]);
            drop.extend(members.into_iter().filter(|&i| i != keep));
        }
        drop.sort_unstable();
        for idx in drop.into_iter().rev() {
            self.effect_queue.remove(idx);
        }
    }

    /// Drop the entries at `first_index..` whose trigger qualifier is not met
    /// when the event triggers them. A trigger-type effect triggers as soon as
    /// its trigger conditions are met and won't trigger when they aren't
    /// (§15-8-3-1, §15-8-3-4), and what its trigger condition names is read in
    /// the state where the event triggered it (§15-8-3-8). The drainer's
    /// per-iteration non-firing filter (`non_firing_queued_effect_indices_for`)
    /// only HIDES an entry whose gate fails now, so without this an entry
    /// whose qualifier was false at the event activates once a sibling effect
    /// in the same pool makes it true. DCGO evaluates `CanUseCondition` (the
    /// trigger qualifier) when the event stacks the effect
    /// (`AutoProcessing.StackSkillInfos`; `CanTriggerWhenWinBattle`).
    ///
    /// Called by [`Self::enqueue_triggered`] on the entries every observer
    /// scan just queued. Evaluates `Effect::trigger_qualifier` (DSL
    /// `trigger_if:`) with the trigger context attached to the entry: live
    /// while the event referent is on the field, its last-known snapshot once
    /// it has left (`Game::gate_trigger_context`). An effect's `condition`
    /// is NOT read here: it holds processing conditions, read at activation
    /// (§15-8-3-9-1 / §15-8-3-9-3), and the qualifier is folded into it for
    /// the activation-time re-check (§15-4-4-5; `EffectBuilder::build`).
    /// Kept as is: keyword bodies (`<Piercing>`'s gate mixes its trigger
    /// condition with activation conditions -- DCGO `CanActivatePierce`),
    /// granted bodies and pending processing (none carries a qualifier).
    /// That includes a granted body captured by a security check (main's
    /// former `trigger_eligibility` was read on every captured entry that
    /// carried one): no granted DSL body with an `on_security_check` gate
    /// exists today -- route granted bodies through here before adding one.
    /// Entries pushed directly onto `effect_queue` (not through
    /// `enqueue_triggered*`: `enqueue_self_trashed_from_hand`, the arts-card
    /// [When Digivolving] and Option [Main] paths, pending processing, the
    /// delayed Option) bypass this check; no clause on those paths carries a
    /// qualifier today -- route the helper through here before adding one.
    /// G-ENGINE-OBSERVER-TRIGGER-QUALIFIER-NOT-CHECKED-AT-TRIGGER.
    pub(crate) fn discard_entries_not_triggered(&mut self, first_index: usize) {
        let mut i = first_index;
        while i < self.effect_queue.len() {
            if self.queued_entry_has_trigger_qualifier(i)
                && !self.queued_effect_trigger_qualifier_passes(i)
            {
                self.effect_queue.remove(i);
            } else {
                i += 1;
            }
        }
    }

    /// True when `effect_queue[i]` is a card's own clause (not a keyword
    /// body, granted body or pending processing) with a trigger qualifier.
    /// See [`Self::discard_entries_not_triggered`].
    fn queued_entry_has_trigger_qualifier(&self, i: usize) -> bool {
        let Some(qe) = self.effect_queue.get(i) else {
            return false;
        };
        // A granted body is gated by its own qualifier, when it has one
        // (G-DSL-GRANTED-TRIGGER-QUALIFIER).
        if let Some(id) = qe.granted_effect_id {
            return qe.pending_processing.is_none()
                && self.granted_effect_bodies.qualifier(id).is_some();
        }
        if qe.keyword_effect.is_some() || qe.pending_processing.is_some() {
            return false;
        }
        self.effects_for_queued(qe).is_some_and(|effects| {
            effects.get(qe.effect_slot as usize).is_some_and(|effect| {
                effect.keyword_source.is_none() && effect.trigger_qualifier.is_some()
            })
        })
    }

    /// Evaluate `effect_queue[i]`'s trigger qualifier with its trigger
    /// context. See [`Self::discard_entries_not_triggered`].
    fn queued_effect_trigger_qualifier_passes(&mut self, i: usize) -> bool {
        let Some(qe) = self.effect_queue.get(i).cloned() else {
            return false;
        };
        self.queued_entry_gate_passes(&qe, QueuedGate::TriggerQualifier)
    }

    fn queued_effect_activation_kind(&self, qe: &QueuedEffect) -> EffectSourceKind {
        // Q2229 classifies native field effects on activation, after earlier
        // simultaneous effects. Cost/body continuations retain this capture.
        // Inherited effects use 15-3-2; link effects are gained by the Digimon
        // (4-3-5), whose activation is a Digimon effect (15-2-1-1). Explicit
        // Option or cross-card refire attribution is not promoted.
        // A granted body belongs to its carrier. The queued source_card is
        // retained as grant provenance and can be a different physical card.
        if qe.granted_effect_id.is_some() && qe.source_kind != EffectSourceKind::Option
            && qe.attribution_source_card.is_none() {
            if let Some(card) = qe.source_permanent
                .and_then(|h| self.player(h.player).battle_area.get(h.index as usize))
                .and_then(|p| p.card_sources.last()).map(|c| c.handle()) {
                return self.effect_source_kind_for_handle(card);
            }
        }
        let native = self.effects_for_queued(&qe).is_some_and(|effects| {
            effects
                .get(qe.effect_slot as usize)
                .is_some_and(|effect| !effect.inherited && !effect.linked)
        });
        let current_top = qe
            .source_permanent
            .and_then(|h| self.player(h.player).battle_area.get(h.index as usize))
            .and_then(|p| p.card_sources.last())
            .is_some_and(|c| c.handle() == qe.source_card);
        if native && current_top && qe.source_kind != EffectSourceKind::Option
            && qe.attribution_source_card.is_none() {
            return self.effect_source_kind_for_handle(qe.source_card);
        }
        qe.source_kind
    }

    /// Execute a single queued effect: re-look-up, condition check,
    /// process. Exits silently on any validity gap (permanent deleted,
    /// effect removed from the registry, etc.) — same tolerance the legacy
    /// `fire_*` loops had.
    fn run_queued_effect(&mut self, mut qe: QueuedEffect) {
        if checked_option_security_activation_blocked(self, qe.controller, qe.timing, qe.source_card) {
            return;
        }
        if let Some(handle) = qe.source_permanent {
            if permanent_activation_blocked_for_timing(self, handle, qe.timing) {
                return;
            }
        }
        qe.source_kind = self.queued_effect_activation_kind(&qe);
        if qe.trigger_context.as_ref().is_some_and(|c| !c.simultaneous_play_members.is_empty()) {
            let members = self.matching_simultaneous_play_contexts(&qe);
            let Some(mut selected) = members.first().cloned() else { return; };
            if members.len() > 1 { selected.simultaneous_play_members = members; }
            qe.trigger_context = Some(selected);
        }
        // Set the effect-source attribution for replacement-cause inference.
        // Saved on entry, restored on exit — supports nested drains (an
        // effect queues another effect that recursively drains before this
        // one returns).
        let prev_effect_source = self.effect_source_player;
        let prev_effect_source_card = self.effect_source_card;
        let prev_effect_source_permanent = self.effect_source_permanent;
        let prev_effect_source_kind = self.current_effect_source_kind;
        let prev_trigger_context = self.current_trigger_context.clone();
        let prev_dna_origin = self.current_dna_origin;
        // §9-1-5 "as soon as the timing when its 1st [Main] effect has been
        // resolved": this is the in-flight Option's `[Main]` body (whichever
        // path runs it -- the drain's OptionMain arm or the outer-optional
        // ACCEPT callback), so once it has run the first [Main] is resolved
        // and `complete_option_body_if_done` may dispose the card.
        let is_pending_option_main = qe.timing == EffectTiming::OptionMain
            && self
                .pending_option
                .as_ref()
                .is_some_and(|p| p.card.handle() == qe.source_card);
        let attribution_source_card = qe.attribution_source_card.unwrap_or(qe.source_card);
        self.effect_source_player = Some(qe.controller);
        self.effect_source_card = Some(attribution_source_card);
        self.effect_source_permanent = qe.source_permanent;
        self.current_effect_source_kind = Some(qe.attribution_source_kind.unwrap_or(qe.source_kind));
        self.current_trigger_context = qe.trigger_context.clone();
        if qe.dna_origin_context.is_some() {
            self.current_dna_origin = qe.dna_origin_context;
        }
        // The "you may" of an optional effect with no outer accept/decline is
        // folded into the body's FIRST decision (that decision's PASS
        // declines the effect): open a first-decision window for the body;
        // closing it marks the prompt the body parked as that decision, only
        // if it really is the first one (`game::optional_activation`). A mark
        // left from an earlier prompt that is no longer pending names nothing.
        self.sync_optional_activation_mark();
        let window = self.folded_optional_activation_window(&qe, attribution_source_card);
        let enclosing_window = self.open_optional_activation_window(window);
        let out = crate::replacement::with_effect_body(self, |game| game.run_queued_effect_inner(qe));
        self.close_optional_activation_window(enclosing_window);
        if is_pending_option_main {
            self.option_first_main_resolved = true;
        }
        self.current_dna_origin = prev_dna_origin;
        self.current_trigger_context = prev_trigger_context;
        self.current_effect_source_kind = prev_effect_source_kind;
        self.effect_source_permanent = prev_effect_source_permanent;
        self.effect_source_card = prev_effect_source_card;
        self.effect_source_player = prev_effect_source;
        out
    }

    /// The first-decision window for `qe`'s body when its "you may" is
    /// folded into that body's first decision (see
    /// `game::optional_activation`): an optional effect with no outer
    /// accept/decline prompt (`Effect::needs_outer_optional_prompt`) and no
    /// activation cost (declined at the pre-cost order prompt instead), or an
    /// effect flagged `Effect::optional_activation_folded` (a mandatory keyword
    /// body DCGO activates as an `IsOptional` `ActivateClass`). Granted
    /// inline bodies carry no `Effect` and are never folded. `None` when a
    /// prompt is already parked: the body then parks behind it.
    fn folded_optional_activation_window(
        &self,
        qe: &QueuedEffect,
        attribution_source_card: crate::card_source::CardHandle,
    ) -> Option<crate::game::optional_activation::OptionalActivationWindow> {
        if qe.granted_effect_id.is_some() || self.pending_selection.is_some() {
            return None;
        }
        let effects = self.effects_for_queued(qe)?;
        let effect = effects.get(qe.effect_slot as usize)?;
        let folded = effect.optional_activation_folded
            || (qe.is_optional
                && !effect.needs_outer_optional_prompt
                && effect.activation_cost_fn.is_none());
        if !folded {
            return None;
        }
        let mut cards = vec![qe.source_card, attribution_source_card];
        if let Some(top) = qe
            .source_permanent
            .and_then(|h| self.players.get(h.player as usize)?.battle_area.get(h.index as usize))
            .map(|p| p.top_card().handle())
        {
            cards.push(top);
        }
        Some(crate::game::optional_activation::OptionalActivationWindow {
            effect: crate::game::optional_activation::OptionalActivationEffect::of(qe),
            cards,
            state: crate::game::optional_activation::FirstDecision::Open,
        })
    }

    fn run_queued_effect_inner(&mut self, mut qe: QueuedEffect) {
        // §18-1-2 pending processing: the captured `schedule_delayed` body,
        // performed at its timing whatever happened to its source (§18-1-1)
        // -- no condition / cost / OPT / liveness gates.
        if let Some(payload) = qe.pending_processing.take() {
            crate::scheduled_effects::run_pending_processing(self, payload, qe.source_permanent);
            return;
        }
        // A captured Security-check observer whose source left its area
        // after the check can no longer activate (§15-4-4-5).
        if qe
            .trigger_context
            .as_ref()
            .is_some_and(|ctx| ctx.security_check_source_invalidated)
        {
            return;
        }
        // Track H §3 Phase 4i — granted-triggered-effect branch.
        // Granted bodies are inline closures with no Effect metadata
        // (no condition, pay_cost, optional, max_per_turn). We fetch
        // the body from `granted_effect_bodies` and invoke directly.
        // Selection-driving bodies that install a `PendingSelection`
        // park correctly — the standard selection resume path picks
        // them back up because the queue stays alive.
        if let Some(body_id) = qe.granted_effect_id {
            let body = self.granted_effect_bodies.get(body_id).cloned();
            let Some(body) = body else {
                return;
            };
            let mut ctx = EffectContext::new_with_source_kind(
                self,
                qe.source_card,
                qe.source_permanent,
                qe.source_kind,
                qe.controller,
            );
            crate::determinize::context_guard::check(ctx.game, "granted_effect_body");
            ctx.source_identity = qe.source_identity.flatten();
            body(&mut ctx);
            if !self.modifiers.contains_granted_triggered_body_id(body_id) {
                self.granted_effect_bodies.remove(body_id);
            }
            return;
        }
        // Track K cross-card refire support (from main): attribution
        // source falls back to the queued effect's primary source when
        // not overridden.
        let attribution_source_card = qe.attribution_source_card.unwrap_or(qe.source_card);
        let attribution_source_kind = qe.attribution_source_kind.unwrap_or(qe.source_kind);
        let Some(effects) = self.effects_for_queued(&qe) else {
            return;
        };
        let Some(effect) = effects.get(qe.effect_slot as usize) else {
            return;
        };

        if !self.queued_effect_source_is_live(&qe, effect) {
            return;
        }

        // DCGO `CardEffectCommons.CanActivateOnDeletion` (OnDeletion.cs): the
        // [On Deletion] bundle activates only while the deleted carrier's
        // top-most card is still in its former controller's trash. This is a
        // CanActivate check — re-evaluated at activation, not at queue time —
        // so if an earlier effect (the deleting effect's own body, or an
        // earlier OnDeletion clause) moves the top card out of trash before
        // this clause resolves, the clause is suppressed. Tokens leave no card
        // in trash but always activate (`if (card.IsToken) return true;`).
        if qe.timing == EffectTiming::OnDeletion {
            if let Some(snap) = qe
                .trigger_context
                .as_ref()
                .and_then(|t| t.deleted_object.as_ref())
            {
                if !snap.is_token {
                    let top = snap.top_card;
                    let owner = snap.former_controller;
                    let in_trash = self.player(owner).trash.iter().any(|c| c.handle() == top);
                    if !in_trash {
                        return; // suppressed: top card no longer in trash
                    }
                }
            }
        }

        if effect.max_per_turn > 0 && !qe.bypass_once_per_turn {
            if let Some(perm_handle) = qe.source_permanent {
                let opt_key = self.queued_opt_key(effect, &qe);
                let Some(activation_count) =
                    self.source_permanent_activation_count(perm_handle, qe.source_card, opt_key)
                else {
                    return;
                };
                if activation_count >= effect.max_per_turn {
                    return;
                }
            } else if let Some(owner) = self.security_opt_owner(&qe, effect) {
                let opt_key = self.queued_opt_key(effect, &qe);
                if self.player(owner).security_activation_count(qe.source_card, opt_key)
                    >= effect.max_per_turn
                {
                    return;
                }
            }
        }

        // Python parity (§2.5h): `_fire_security_skill` iterates
        // `effect_list(SecuritySkill)` and invokes the callback directly —
        // it never evaluates `effect.can_use_condition`. Matching that
        // behavior here so a conditional `[Security]` effect
        // (`[Security] If opp has a Digimon, delete it.`) fires with the
        // same semantics on both engines. The script is responsible for
        // any conditionality via an `if` inside its `process` closure.
        let skip_condition = qe.timing == EffectTiming::SecuritySkill;
        if !skip_condition {
            if let Some(cond) = &effect.condition {
                // The clause-level gate reads the gate view of the installed
                // trigger context; the body below reads it as is.
                let gate = self
                    .current_trigger_context
                    .as_ref()
                    .and_then(|context| self.gate_trigger_context(context));
                let passes = if let Some(gate) = gate {
                    // The guard restores the live context for the body.
                    let guard = TriggerContextGuard::install(self, Some(gate));
                    let ctx = EffectContext::new_with_source_kind(
                        &mut *guard.game,
                        attribution_source_card,
                        qe.source_permanent,
                        attribution_source_kind,
                        qe.controller,
                    );
                    cond(&ctx.as_read())
                } else {
                    let ctx = EffectContext::new_with_source_kind(
                        self,
                        attribution_source_card,
                        qe.source_permanent,
                        attribution_source_kind,
                        qe.controller,
                    );
                    cond(&ctx.as_read())
                };
                if !passes {
                    return;
                }
            }
        }
        // §15-7-4 (Ver. 4.3) "If executing an optional processing condition's
        // contents isn't possible, then the player can't choose to execute
        // them"; §15-7-2: then nothing after the condition is processed. An
        // OPTIONAL effect whose condition can't be executed now is dropped as
        // if declined -- no prompt was offered for it (the gates above call
        // the same check), so its payload must not run for free and its
        // [Once Per Turn] is not consumed. Evaluated here, at activation, not
        // at trigger time (DCGO `CanActivateCondition`, e.g. BT22_041.cs
        // `SecurityCards.Any()`). G-ENGINE-UNPAYABLE-OPTIONAL-CONDITION-OFFERED.
        if qe.is_optional && !self.queued_optional_condition_payable(&qe, effect) {
            return;
        }
        // Note: pay_cost_fn is NOT gated by skip_condition. For SecuritySkill
        // timing, pay_cost_fn still fires (intentional — pay-costs are
        // orthogonal to the condition-skipping behavior for security effects).
        //
        // Pay-cost hook — fires after condition passes, before process.
        // Triggered effects may install a PendingSelection while paying cost;
        // in that case park the queued effect and resume the process tail
        // after the selection chain resolves.
        if let Some(pay_cost) = &effect.pay_cost_fn {
            let mut ctx = EffectContext::new_with_source_kind(
                self,
                qe.attribution_source_card.unwrap_or(qe.source_card),
                qe.source_permanent,
                qe.attribution_source_kind.unwrap_or(qe.source_kind),
                qe.controller,
            );
            ctx.source_identity = qe.source_identity.flatten();
            if !pay_cost(&mut ctx) {
                return; // cost not paid; skip process (silent abort, mirrors failed condition)
            }
            if self.pending_selection.is_some() {
                if let Some(outer) = self.pending_pay_cost_effect.take() {
                    self.pending_pay_cost_stack.push(outer);
                }
                self.pending_pay_cost_effect = Some(PendingPayCostEffect {
                    queued_effect: qe.clone(),
                    declined: false,
                });
                return;
            }
        }

        // Activation-cost hook — distinct from pay_cost_fn (Phase 2 Track B).
        // Runs on triggered-ability resolution between the condition gate
        // and the body process closure. Failure path:
        //   - body process does NOT run
        //   - OPT slot IS consumed for the same activation key, so a card
        //     that can't pay its cost this trigger doesn't get to retry on
        //     a fresh trigger event in the same turn (Working Rule 17 — no
        //     silent retries; Track C may reshape OPT keying in a follow-up
        //     but the semantic is "cost-failed firings count toward the OPT
        //     cap identically to successful firings").
        // Success path: the body MUST run even when the activation cost
        // legitimately removed the source permanent (e.g. "return this
        // Tamer to the bottom of the deck"). The standard source-liveness
        // re-check in `run_queued_effect_process_tail` would reject this
        // case, so we route through
        // `run_queued_effect_process_tail_after_activation_cost` which
        // keeps OPT bookkeeping but skips the source-is-live gate (the
        // cost just established that the trigger fired and the source
        // intentionally left).
        let mut activation_cost_paid = false;
        if effect.activation_cost_fn.is_some() {
            let max_per_turn = effect.max_per_turn;
            let opt_key = self.queued_opt_key(effect, &qe);
            // Re-lookup is necessary because invoking the closure needs
            // `&mut self`, which conflicts with the borrow into `effects`.
            let cost_outcome = {
                let Some(effects) = self.effects_for_queued(&qe) else {
                    return;
                };
                let Some(effect) = effects.get(qe.effect_slot as usize) else {
                    return;
                };
                let Some(activation_cost) = &effect.activation_cost_fn else {
                    return;
                };
                let mut ctx = EffectContext::new_with_source_kind(
                    self,
                    qe.attribution_source_card.unwrap_or(qe.source_card),
                    qe.source_permanent,
                    qe.attribution_source_kind.unwrap_or(qe.source_kind),
                    qe.controller,
                );
            ctx.source_identity = qe.source_identity.flatten();
                activation_cost(&mut ctx)
            };
            if !cost_outcome {
                if max_per_turn > 0 && !qe.bypass_once_per_turn {
                    if let Some(perm_handle) = qe.source_permanent {
                        self.record_source_permanent_activation(
                            perm_handle,
                            qe.source_card,
                            opt_key,
                        );
                    } else if self.security_card_holder(&qe).is_some() {
                        self.player_mut(qe.controller)
                            .record_security_activation(qe.source_card, opt_key);
                    }
                }
                return;
            }
            activation_cost_paid = true;
        }

        let event_delay_source = self.event_gated_delay_source(&qe);
        let start_delay_source = self.native_start_delay_cleanup_source(&qe);
        if activation_cost_paid {
            self.run_queued_effect_process_tail_after_activation_cost(&qe);
        } else {
            self.run_queued_effect_process_tail(&qe);
        }
        self.trash_event_gated_delay_after_activation(event_delay_source);
        self.cleanup_native_start_delay_after_activation(start_delay_source);
    }

    /// Variant of [`Self::run_queued_effect_process_tail`] used after a
    /// successful `activation_cost_fn`. Skips the source-liveness re-check
    /// because the cost may have intentionally removed the source (e.g.
    /// `return_self_to_deck_bottom_as_cost`); OPT bookkeeping is preserved
    /// so a successful firing counts toward the cap.
    fn run_queued_effect_process_tail_after_activation_cost(&mut self, qe: &QueuedEffect) {
        let Some(effects) = self.effects_for_queued(qe) else {
            return;
        };
        let Some(effect) = effects.get(qe.effect_slot as usize) else {
            return;
        };
        let opt_key = self.queued_opt_key(effect, &qe);
        if effect.max_per_turn > 0 && !qe.bypass_once_per_turn {
            if let Some(perm_handle) = qe.source_permanent {
                let Some(activation_count) =
                    self.source_permanent_activation_count(perm_handle, qe.source_card, opt_key)
                else {
                    // Source removed by the cost — OPT bookkeeping not
                    // applicable, body still runs.
                    if let Some(process) = &effect.process {
                        let mut ctx = EffectContext::new_with_source_kind(
                            self,
                            qe.attribution_source_card.unwrap_or(qe.source_card),
                            qe.source_permanent,
                            qe.attribution_source_kind.unwrap_or(qe.source_kind),
                            qe.controller,
                        );
            ctx.source_identity = qe.source_identity.flatten();
                        process(&mut ctx);
                    }
                    return;
                };
                if activation_count >= effect.max_per_turn {
                    return;
                }
                self.record_source_permanent_activation(perm_handle, qe.source_card, opt_key);
            }
        }

        if let Some(process) = &effect.process {
            let source_card_handle = qe.attribution_source_card.unwrap_or(qe.source_card);
            let card_name = self
                .card_data_for_handle(source_card_handle)
                .map(|cd| cd.card_name.clone())
                .unwrap_or_else(|| qe.card_id.clone());
            let summary = (!effect.name.is_empty()).then(|| effect.name.clone());
            let seq = self.next_event_seq();
            self.events.push(crate::events::GameEvent::EffectActivated {
                seq,
                player: qe.controller,
                source_card_id: qe.card_id.clone(),
                source_card_name: card_name,
                source_slot: qe.source_permanent.map(|p| p.index),
                timing: format!("{:?}", qe.timing),
                summary,
            });
            let mut ctx = EffectContext::new_with_source_kind(
                self,
                source_card_handle,
                qe.source_permanent,
                qe.attribution_source_kind.unwrap_or(qe.source_kind),
                qe.controller,
            );
            ctx.source_identity = qe.source_identity.flatten();
            process(&mut ctx);
        }
    }

    fn run_queued_effect_process_tail(&mut self, qe: &QueuedEffect) {
        let Some(effects) = self.effects_for_queued(qe) else {
            return;
        };
        let Some(effect) = effects.get(qe.effect_slot as usize) else {
            return;
        };

        if !self.queued_effect_source_is_live(qe, effect) {
            return;
        }

        let opt_key = self.queued_opt_key(effect, &qe);
        if effect.max_per_turn > 0 && !qe.bypass_once_per_turn {
            if let Some(perm_handle) = qe.source_permanent {
                let Some(activation_count) =
                    self.source_permanent_activation_count(perm_handle, qe.source_card, opt_key)
                else {
                    return;
                };
                if activation_count >= effect.max_per_turn {
                    return;
                }
                self.record_source_permanent_activation(perm_handle, qe.source_card, opt_key);
            } else if let Some(owner) = self.security_opt_owner(qe, effect) {
                // A {Security} effect's card is not on a permanent: its
                // [X Per Turn] count is keyed by the security card
                // (G-ENGINE-SECURITY-ZONE-OPT-UNTRACKED).
                if self.player(owner).security_activation_count(qe.source_card, opt_key)
                    >= effect.max_per_turn
                {
                    return;
                }
                self.player_mut(owner)
                    .record_security_activation(qe.source_card, opt_key);
            }
        }

        if let Some(process) = &effect.process {
            let source_card_handle = qe.attribution_source_card.unwrap_or(qe.source_card);
            let card_name = self
                .card_data_for_handle(source_card_handle)
                .map(|cd| cd.card_name.clone())
                .unwrap_or_else(|| qe.card_id.clone());
            let summary = (!effect.name.is_empty()).then(|| effect.name.clone());
            let seq = self.next_event_seq();
            self.events.push(crate::events::GameEvent::EffectActivated {
                seq,
                player: qe.controller,
                source_card_id: qe.card_id.clone(),
                source_card_name: card_name,
                source_slot: qe.source_permanent.map(|p| p.index),
                timing: format!("{:?}", qe.timing),
                summary,
            });
            let mut ctx = EffectContext::new_with_source_kind(
                self,
                source_card_handle,
                qe.source_permanent,
                qe.attribution_source_kind.unwrap_or(qe.source_kind),
                qe.controller,
            );
            ctx.source_identity = qe.source_identity.flatten();
            process(&mut ctx);
        }
    }

    fn event_gated_delay_source(&self, qe: &QueuedEffect) -> Option<(PlayerId, u16, EffectTiming)> {
        if qe.timing != EffectTiming::DelayEffect
            || !qe
                .trigger_context
                .as_ref()
                .is_some_and(|ctx| ctx.event_card.read().is_some())
        {
            return None;
        }
        let handle = qe.source_permanent?;
        let perm = self
            .players
            .get(handle.player as usize)?
            .battle_area
            .get(handle.index as usize)?;
        // Layer-2 zombie-permanent guard. A transient zombie (e.g. a
        // carrier between `play_from_materials`'s `Pending` park and its
        // resume) trips `top_card()`'s panic; gracefully report no source.
        // Mirrors `enqueue_from_permanent` (effect_queue.rs ~line 1550) and
        // `queued_effect_source_is_live` (effect_queue.rs ~line 2444). See
        // `G-PERMANENT-EMPTY-DURING-MATERIAL-EXTRACTION` in
        // `qa/archetype-qa/engine-gaps.md`.
        if perm.card_sources.is_empty() {
            return None;
        }
        let OptionState::Delayed {
            owner,
            trigger: DelayTrigger::OnEvent(timing),
            ..
        } = perm.option_state
        else {
            return None;
        };
        if perm.top_card().handle() != qe.source_card {
            return None;
        }
        Some((owner, qe.source_card.0, timing))
    }

    fn native_start_delay_cleanup_source(
        &mut self,
        qe: &QueuedEffect,
    ) -> Option<(PlayerId, u16, u16, u64)> {
        if qe.timing != EffectTiming::DelayEffect {
            return None;
        }
        let effects = self.effects_for_card(&qe.card_id, qe.source_card)?;
        let effect = effects.get(qe.effect_slot as usize)?;
        if effect.delay_cost_in_body || effect.ordinary_field_option {
            return None;
        }
        let handle = qe.source_permanent?;
        let perm = self
            .players
            .get(handle.player as usize)?
            .battle_area
            .get(handle.index as usize)?;
        let OptionState::Delayed {
            trigger: DelayTrigger::StartOfYourNextTurn,
            trash_on_turn,
            ..
        } = perm.option_state
        else {
            return None;
        };
        if trash_on_turn <= self.turn_count || perm.card_sources.last()?.handle() != qe.source_card
        {
            return None;
        }
        // A native body can remove and re-place this physical Option. Pin
        // the old permanent, not merely the card or its next due turn.
        let identity = match perm.battle_identity {
            Some(identity) => identity,
            None => {
                let identity = self.next_battle_identity;
                self.next_battle_identity =
                    identity.checked_add(1).expect("stack identity exhausted");
                self.player_mut(handle.player).battle_area[handle.index as usize].battle_identity =
                    Some(identity);
                identity
            }
        };
        Some((handle.player, qe.source_card.0, trash_on_turn, identity))
    }

    fn cleanup_native_start_delay_after_activation(
        &mut self,
        source: Option<(PlayerId, u16, u16, u64)>,
    ) {
        let Some((owner, card, next_turn, carrier_identity)) = source else {
            return;
        };
        if self.pending_selection.is_some() {
            let cleanup = DelayedOptionLifecycleResume {
                turn: next_turn,
                kind: DelayedOptionLifecycleResumeKind::CapturedStartTurnDelay { carrier_identity },
                pending_delete_key: Some((owner, card)),
                skip_key: None,
            };
            // This body can be selected after the outer StartTurn resume
            // was parked by TriggerOrder. Finish its inner cost cleanup
            // before that outer continuation advances into draw/main.
            if let Some(outer) = self.pending_delayed_option_lifecycle.replace(cleanup) {
                self.pending_delayed_option_lifecycle_stack.push(outer);
            }
        } else if let Some(handle) = self
            .find_delayed_permanent_by_key(
                (owner, card),
                next_turn,
                &[DelayTrigger::StartOfYourNextTurn],
            )
            .filter(|h| {
                self.player(h.player).battle_area[h.index as usize].battle_identity
                    == Some(carrier_identity)
            })
        {
            self.delete_permanent_with_cause(handle, ReplacementCause::Cost);
        }
    }

    fn trash_event_gated_delay_after_activation(
        &mut self,
        source: Option<(PlayerId, u16, EffectTiming)>,
    ) {
        let Some((owner, card_index, timing)) = source else {
            return;
        };
        if self.pending_selection.is_some() {
            self.park_delayed_option_lifecycle(DelayedOptionLifecycleResume {
                turn: u16::MAX,
                kind: DelayedOptionLifecycleResumeKind::Event { timing },
                pending_delete_key: Some((owner, card_index)),
                skip_key: None,
            });
            return;
        }
        let Some(handle) = self.find_event_gated_delay_permanent(owner, card_index, timing) else {
            return;
        };
        self.delete_permanent_with_cause(handle, ReplacementCause::Cost);
    }

    fn find_event_gated_delay_permanent(
        &self,
        owner: PlayerId,
        card_index: u16,
        timing: EffectTiming,
    ) -> Option<PermanentHandle> {
        for (index, perm) in self.player(owner).battle_area.iter().enumerate() {
            // Layer-2 zombie-permanent guard. The iter scans EVERY perm in
            // battle_area; a single zombie (empty `card_sources`) trips
            // `top_card()`'s panic. Skip the zombie and continue. Mirrors
            // `enqueue_from_permanent` and `queued_effect_source_is_live`.
            // See `G-PERMANENT-EMPTY-DURING-MATERIAL-EXTRACTION` in
            // `qa/archetype-qa/engine-gaps.md`.
            if perm.card_sources.is_empty() {
                continue;
            }
            if perm.top_card().card_index != card_index {
                continue;
            }
            if matches!(
                perm.option_state,
                OptionState::Delayed {
                    owner: delayed_owner,
                    trigger: DelayTrigger::OnEvent(event_timing),
                    ..
                } if delayed_owner == owner && event_timing == timing
            ) {
                return Some(PermanentHandle {
                    player: owner,
                    index: index as u8,
                });
            }
        }
        None
    }

    /// Leaving the battle area or becoming a DNA material makes the carrier
    /// a new card (15-4-4-3). Do not revive its pending field effects merely
    /// because the same physical source later reappears in a live stack.
    /// OnDeletion snapshots intentionally activate from the deleted object;
    /// zone-scoped entries without a field carrier retain their own liveness.
    pub(crate) fn invalidate_pending_field_effects(&mut self, carriers: &[PermanentHandle]) {
        self.effect_queue.retain_mut(|qe| {
            let source_changed = qe.source_permanent.is_some_and(|h| carriers.contains(&h));
            // Pending processing outlives its source: it is performed at its
            // timing (§18-1-1), not activated from the carrier (15-4-4-3).
            // The carrier is a new card now, so the body no longer refers to
            // it (and the stale slot must not address whatever shifts in).
            if source_changed && qe.pending_processing.is_some() {
                qe.source_permanent = None;
                return true;
            }
            !source_changed
                || (qe.timing == EffectTiming::OnDeletion
                    && qe
                        .trigger_context
                        .as_ref()
                        .is_some_and(|ctx| ctx.deleted_object.is_some()))
        });
    }

    fn queued_effect_source_is_live(
        &self,
        qe: &QueuedEffect,
        effect: &crate::effect::Effect,
    ) -> bool {
        if qe.timing == EffectTiming::OnDiscardDeck && effect.trash_zone {
            let player = &self.players[qe.controller as usize];
            return qe.trigger_context.as_ref().and_then(|ctx| ctx.deck_trash_generation)
                .is_some_and(|generation| player.trash_entry_generations.get(&qe.source_card).copied() == Some(generation))
                && player.trash.iter().any(|c| c.handle() == qe.source_card);
        }
        if qe
            .trigger_context
            .as_ref()
            .is_some_and(|ctx| ctx.security_check_source_invalidated)
        {
            return false;
        }
        if let Some(generation) = qe
            .trigger_context
            .as_ref()
            .and_then(|ctx| ctx.security_check_face_generation)
        {
            if !qe
                .source_permanent
                .and_then(|h| {
                    self.players[h.player as usize]
                        .battle_area
                        .get(h.index as usize)
                })
                .is_some_and(|perm| perm.face_generation == generation)
            {
                return false;
            }
        }
        // A digivolution card's OWN "when this card is trashed from
        // digivolution cards" effect (`enqueue_from_trashed_source`: the
        // inherited effect, `source_permanent: None`) pends on the card in the
        // trash. The trigger waits for the effect that trashed the card
        // (§15-8-3-2); if the card has left the trash by the time it would
        // activate it is a new card (§3-1-3-1-1) and the pending effect can no
        // longer activate (§15-4-4-3). Official Q&A Q6396: BT25-083 trashes
        // P-180 from digivolution cards as a cost and then uses it -- a used
        // Option is in no area, then is placed under a Digimon -- so P-180's
        // trashed-from-digivolution-cards effect can't activate. Card handles
        // are unique per game, so the owner's trash is found by scanning both.
        // G-ENGINE-USED-OPTION-FIRES-ITS-TRASHED-FROM-SOURCES-TRIGGER.
        if qe.source_permanent.is_none()
            && qe.timing == EffectTiming::OnDigivolutionCardTrashed
            && effect.inherited
        {
            return self
                .players
                .iter()
                .any(|p| p.trash.iter().any(|c| c.handle() == qe.source_card));
        }
        // A {Trash}-zone trigger (`scope: trash`) pends on the card in the
        // trash, with no field carrier. CR 4.3 15-14-3-1: it can trigger and
        // activate "while the card with the effect is in your trash". Once the
        // card has left the trash it is a new card (3-1-3-1) and the pending
        // effect can no longer be activated (15-4-4-3) -- also when the card
        // has come back since: its entry generation no longer matches the one
        // recorded when it triggered. DCGO `IsExistOnTrashActivate`. Before
        // 2026-11 these entries fell through the "no source permanent => live"
        // default below, so Cherubimon (BT26-078) still granted <Rush> and
        // <Execute> after Chronomon: Holy Mode (BT26-016) had returned it to
        // the deck. This gate serves staging (`queued_effect_index_is_live`,
        // so a dead entry is not offered) and activation alike.
        if let Some(generation) = qe.trash_zone_generation {
            let player = &self.players[qe.controller as usize];
            return player.trash.iter().any(|c| c.handle() == qe.source_card)
                && player.trash_entry_generations.get(&qe.source_card).copied() == generation;
        }
        // Source permanent may have been deleted by a prior effect in this
        // batch or by a parked pay-cost selection callback. Skip silently —
        // matches Python behavior.
        let Some(perm_handle) = qe.source_permanent else {
            return true;
        };
        // **Post-batched-deletion bypass (2026-05-23).** `OnDeletion`
        // entries enqueued by `delete_permanents_batch` carry the
        // `deleted_object` snapshot in their trigger context. The
        // batched flow trashes the carrier *before* the drain runs, so
        // the standard "is permanent still on field" check fails for
        // every batched OnDeletion entry. Bypass when the trigger
        // context proves this is a post-deletion fire: handler bodies
        // either read live state (gracefully bail when the carrier is
        // gone) or read the snapshot via `ctx.deleted_self_*()`.
        if qe.timing == EffectTiming::OnDeletion {
            if let Some(snap) = qe
                .trigger_context
                .as_ref()
                .and_then(|t| t.deleted_object.as_ref())
            {
                // §15-4-4-3: "When a card with an effect that's pending
                // activation becomes a NEW CARD before the effect activates,
                // the effect can no longer be activated." A card that CHANGES
                // AREAS becomes a new card, so a sibling trigger that moved the
                // carrier since the batch trashed it has made this entry MISS
                // TIMING.
                //
                // The motivating case is EX12-047 Amaterasumon, whose deletion
                // raises `<Ascension>` and `[On Deletion]` simultaneously.
                // §15-4-3-5-1 lets the controller pick the activation order, and
                // that pick is a FORFEIT: taking `<Ascension>` first places the
                // card on the security stack, so the pending `[On Deletion]`
                // is lost. Bypassing unconditionally handed the controller both
                // halves of a choice the rules make exclusive.
                //
                // Still a BYPASS of the on-field test, which is what this
                // branch exists for: the batched flow trashes the carrier
                // before the drain runs, so "is the permanent still on the
                // field" is false for every batched OnDeletion entry. We only
                // add the question it was missing -- is the card still where
                // the deletion left it?
                //
                // TOKENS are exempt: a token does not change areas when it
                // leaves the field, it CEASES TO EXIST and never lands in the
                // trash. It therefore never "becomes a new card", and its
                // `[On Deletion]` still resolves -- Petrification's "trash your
                // top security card" and Familiar's -3000 DP both depend on
                // this. Without the exemption the trash test below reads every
                // token as having been moved.
                if snap.is_token {
                    return true;
                }
                return self
                    .players
                    .get(snap.former_controller as usize)
                    .is_some_and(|p| p.trash.iter().any(|c| c.handle() == snap.top_card));
            }
        }
        if perm_handle.index == BREEDING_TARGET as u8 {
            return self
                .players
                .get(perm_handle.player as usize)
                .and_then(|p| p.breeding_area.as_ref())
                .is_some_and(|perm| {
                    // Defensive: empty `card_sources` (zombie permanent) →
                    // no top match. See `G-PERMANENT-EMPTY-DURING-BATCH-DELETION`.
                    let top_matches = !qe.allow_below_top_liveness
                        && perm
                            .card_sources
                            .last()
                            .is_some_and(|c| c.card_index == qe.source_card.0);
                    let below_top_source_matches = perm
                        .card_sources
                        .iter()
                        .take(perm.card_sources.len().saturating_sub(1))
                        .any(|c| c.card_index == qe.source_card.0);
                    let inherited_source_matches =
                        below_top_source_matches && qe.allow_below_top_liveness && effect.inherited;
                    top_matches || inherited_source_matches
                });
        }
        let Some(perm) = self
            .players
            .get(perm_handle.player as usize)
            .and_then(|p| p.battle_area.get(perm_handle.index as usize))
        else {
            return false;
        };
        // A zombie permanent (`card_sources` empty) has no live source — bail.
        // Matches the same pattern in `top_card_handle` /
        // `enqueue_from_permanent`. See `G-PERMANENT-EMPTY-DURING-BATCH-DELETION`
        // for the original surfacing.
        let Some(perm_top) = perm.card_sources.last() else {
            return false;
        };
        // Also skip if the specific source card has been shuffled out of the
        // top-card slot (e.g. permanent digivolved mid-batch).
        // Phase 8 Task 4: a sideways-inherited effect's source_card is a card
        // in `linked_cards`, not the top card — accept either.
        // Phase 8 Task 5: a Training-sideways effect's source_card lives on a
        // different `OptionState::Training` permanent the same owner controls;
        // scan the owner's battle_area for it.
        let top_matches = !qe.allow_below_top_liveness && perm_top.card_index == qe.source_card.0;
        let linked_matches = perm
            .linked_cards
            .iter()
            .any(|c| c.card_index == qe.source_card.0);
        let below_top_source_matches = perm
            .card_sources
            .iter()
            .take(perm.card_sources.len().saturating_sub(1))
            .any(|c| c.card_index == qe.source_card.0);
        let inherited_source_matches =
            below_top_source_matches && qe.allow_below_top_liveness && effect.inherited;
        // `<Succession>`: a copied effect is live only while its card is STILL
        // the adopted source (DCGO `ValidCardSourceAtActivate`).
        let adopted_source_matches = below_top_source_matches
            && qe.allow_below_top_liveness
            && !effect.inherited
            && Game::is_adoptable_effect(effect)
            && self.is_adopted_source_card(perm_handle, qe.source_card);
        let training_matches = self
            .players
            .get(perm_handle.player as usize)
            .map(|p| {
                p.battle_area.iter().any(|pp| {
                    // Defensive: skip zombie permanents in the Training scan.
                    let Some(pp_top) = pp.card_sources.last() else {
                        return false;
                    };
                    if pp_top.card_index != qe.source_card.0 {
                        return false;
                    }
                    let crate::permanent::OptionState::Training { trained, .. } = pp.option_state
                    else {
                        return false;
                    };
                    trained.map_or(true, |binding| {
                        binding.handle == perm_handle && perm_top.handle() == binding.top_card
                    })
                })
            })
            .unwrap_or(false);
        top_matches
            || linked_matches
            || inherited_source_matches
            || adopted_source_matches
            || training_matches
    }

    /// Resolve the once-per-turn counter key for an effect. A multi-timing
    /// OPT cluster sets `Effect::shared_opt_group` so all of its timings draw
    /// on one counter; otherwise the per-slot `effect_slot` is the key.
    /// `G-OPT-MULTI-TIMING-SHARED-LOCKOUT`.
    fn opt_slot_key(effect: &crate::effect::Effect, effect_slot: u8) -> u8 {
        effect.shared_opt_group.unwrap_or(effect_slot)
    }

    /// The controller whose security stack holds `qe`'s source card, if it is
    /// there.
    fn security_card_holder(&self, qe: &QueuedEffect) -> Option<PlayerId> {
        self.players
            .get(qe.controller as usize)
            .is_some_and(|p| p.security.iter().any(|c| c.handle() == qe.source_card))
            .then_some(qe.controller)
    }

    /// The player whose security stack holds the card of a `{Security}`
    /// (security-zone) entry, when that entry's [X Per Turn] is counted on the
    /// security card rather than a permanent: no source permanent, a
    /// security-zone effect, and the card still in its controller's security
    /// stack. G-ENGINE-SECURITY-ZONE-OPT-UNTRACKED.
    fn security_opt_owner(
        &self,
        qe: &QueuedEffect,
        effect: &crate::effect::Effect,
    ) -> Option<PlayerId> {
        if qe.source_permanent.is_some() || !effect.security {
            return None;
        }
        self.security_card_holder(qe)
    }

    /// Refund one use of a `{Security}` effect counted on its security card
    /// (the `refund_opt` step for a clause with no source permanent).
    pub(crate) fn unrecord_security_card_activation(
        &mut self,
        player: PlayerId,
        card: CardHandle,
        key: u8,
    ) {
        if let Some(p) = self.players.get_mut(player as usize) {
            if p.security.iter().any(|c| c.handle() == card) {
                p.unrecord_security_activation(card, key);
            }
        }
    }

    /// [`Game::opt_slot_key`] for a queued entry, with a `<Succession>`-adopted
    /// copy moved onto its own counter (`Game::opt_key_for_source`).
    fn queued_opt_key(&self, effect: &crate::effect::Effect, qe: &QueuedEffect) -> u8 {
        let key = Self::opt_slot_key(effect, qe.effect_slot);
        match qe.source_permanent {
            Some(perm) if qe.allow_below_top_liveness => {
                self.opt_key_for_source(perm, qe.source_card, effect.inherited, effect.linked, key)
            }
            _ => key,
        }
    }

    fn source_permanent_activation_count(
        &self,
        handle: PermanentHandle,
        source_card: CardHandle,
        effect_slot: u8,
    ) -> Option<u8> {
        if handle.index == BREEDING_TARGET as u8 {
            return self
                .players
                .get(handle.player as usize)
                .and_then(|p| p.breeding_area.as_ref())
                .map(|perm| perm.activation_count(source_card, effect_slot));
        }
        self.players
            .get(handle.player as usize)
            .and_then(|p| p.battle_area.get(handle.index as usize))
            .map(|perm| perm.activation_count(source_card, effect_slot))
    }

    fn record_source_permanent_activation(
        &mut self,
        handle: PermanentHandle,
        source_card: CardHandle,
        effect_slot: u8,
    ) {
        if handle.index == BREEDING_TARGET as u8 {
            if let Some(perm) = self
                .players
                .get_mut(handle.player as usize)
                .and_then(|p| p.breeding_area.as_mut())
            {
                perm.record_activation(source_card, effect_slot);
            }
            return;
        }
        if let Some(perm) = self
            .players
            .get_mut(handle.player as usize)
            .and_then(|p| p.battle_area.get_mut(handle.index as usize))
        {
            perm.record_activation(source_card, effect_slot);
        }
    }

    /// Refund one recorded activation — DCGO `ActivateClass.RemoveUse()`.
    /// Driven by the DSL `refund_opt` step when an optional once-per-turn
    /// body executed nothing (G-OPT-REFUND-ON-DECLINE).
    pub(crate) fn unrecord_source_permanent_activation(
        &mut self,
        handle: PermanentHandle,
        source_card: CardHandle,
        effect_slot: u8,
    ) {
        if handle.index == BREEDING_TARGET as u8 {
            if let Some(perm) = self
                .players
                .get_mut(handle.player as usize)
                .and_then(|p| p.breeding_area.as_mut())
            {
                perm.unrecord_activation(source_card, effect_slot);
            }
            return;
        }
        if let Some(perm) = self
            .players
            .get_mut(handle.player as usize)
            .and_then(|p| p.battle_area.get_mut(handle.index as usize))
        {
            perm.unrecord_activation(source_card, effect_slot);
        }
    }

    fn resume_queued_effect_process_tail(&mut self, qe: QueuedEffect) {
        let prev_effect_source = self.effect_source_player;
        let prev_effect_source_card = self.effect_source_card;
        let prev_effect_source_permanent = self.effect_source_permanent;
        let prev_effect_source_kind = self.current_effect_source_kind;
        let prev_trigger_context = self.current_trigger_context.clone();
        let attribution_source_card = qe.attribution_source_card.unwrap_or(qe.source_card);
        self.effect_source_player = Some(qe.controller);
        self.effect_source_card = Some(attribution_source_card);
        self.effect_source_permanent = qe.source_permanent;
        self.current_effect_source_kind = Some(qe.attribution_source_kind.unwrap_or(qe.source_kind));
        self.current_trigger_context = qe.trigger_context.clone();
        let event_delay_source = self.event_gated_delay_source(&qe);
        let start_delay_source = self.native_start_delay_cleanup_source(&qe);
        crate::replacement::with_effect_body(self, |game| game.run_queued_effect_process_tail(&qe));
        self.trash_event_gated_delay_after_activation(event_delay_source);
        self.cleanup_native_start_delay_after_activation(start_delay_source);
        self.current_trigger_context = prev_trigger_context;
        self.current_effect_source_kind = prev_effect_source_kind;
        self.effect_source_permanent = prev_effect_source_permanent;
        self.effect_source_card = prev_effect_source_card;
        self.effect_source_player = prev_effect_source;
    }

    pub(crate) fn resume_pending_pay_cost_effect(&mut self) {
        while self.pending_selection.is_none() {
            if self.pending_pay_cost_effect.is_none() {
                self.pending_pay_cost_effect = self.pending_pay_cost_stack.pop();
            }
            let Some(pending) = self.pending_pay_cost_effect.take() else {
                return;
            };
            if !pending.declined {
                self.resume_queued_effect_process_tail(pending.queued_effect);
            }
        }
    }

    pub(crate) fn complete_effect_security_removal(
        &mut self,
        mut pending: PendingEffectSecurityRemoval,
    ) {
        let mut completed_digivolve: Option<(PermanentHandle, crate::card_source::CardHandle)> =
            None;
        let mut completed_security_placement: Option<(PlayerId, crate::card_source::CardHandle)> =
            None;
        let removed_card = self
            .pending_security
            .as_ref()
            .map(|security| security.card.handle());
        if matches!(pending.destination, SecurityRemovalDestination::Trash)
            && !pending.discard_security_fired
        {
            if let Some(security) = self.pending_security.as_ref() {
                if !security.played {
                    let card = security.card.handle();
                    pending.discard_security_fired = true;
                    self.enqueue_triggered(
                        EffectTiming::OnDiscardSecurity,
                        TriggerSource::SecurityDiscarded {
                            affected_player: pending.defender,
                            source_player: pending.source_player,
                            card,
                            cause: pending.cause,
                        },
                    );
                    // Move the discarded security card into trash BEFORE
                    // draining `OnDiscardSecurity` so self-play-from-trash
                    // effects (e.g. BT13-098, BT22-034) find the card in trash
                    // even when `draining_deferred == 0`.
                    if let Some(security) = self.pending_security.take() {
                        let owner = security.card.owner;
                        self.player_mut(owner).put_in_trash(security.card);
                    }
                    // See `fire_effect_security_removal` (15-8-3-2).
                    self.maybe_drain_effect_queue();
                    if self.pending_selection.is_some() {
                        self.pending_effect_security_removal.push(pending);
                        return;
                    }
                }
            }
        }
        if let Some(mut security) = self.pending_security.take() {
            if !security.played {
                // G-DSL-SECURITY-TOP-AS-SOURCE: an effect placing a security
                // card "face down" under a permanent (BT26-025) — consumed for
                // every destination so a stale flag never leaks.
                if std::mem::take(&mut self.pending_security_source_face_down)
                    && matches!(
                        pending.destination,
                        SecurityRemovalDestination::BottomSource(_)
                            | SecurityRemovalDestination::TopSource(_)
                    )
                {
                    security.card.face_down = true;
                }
                match pending.destination {
                    SecurityRemovalDestination::Trash => {
                        let owner = security.card.owner;
                        self.player_mut(owner).put_in_trash(security.card);
                    }
                    SecurityRemovalDestination::Hand(owner) => {
                        self.remember_belief_security_hand_return(owner, security.card.card_index);
                        self.player_mut(owner).put_in_hand(security.card);
                        // An effect moved the removed security card to hand;
                        // hand-gain observers run after this removal resolves.
                        self.fire_on_add_to_hand_by_effect(owner);
                    }
                    SecurityRemovalDestination::Deck { owner, to_bottom } => {
                        self.remember_belief_security_deck_return(
                            owner,
                            security.card.card_index,
                            to_bottom,
                        );
                        // Route to the owner's deck. Digi-Eggs go to the
                        // digitama deck. Deck top = Vec end (drawn first);
                        // deck bottom = index 0 — matching `move_card_to_deck`.
                        let is_egg = security.card.card_kind(&self.card_data)
                            == crate::enums::CardKind::DigiEgg;
                        self.player_mut(owner)
                            .put_in_deck_or_digi_egg_deck(security.card, is_egg, to_bottom);
                        if !is_egg {
                            self.note_effect_deck_add_if_resolving();
                        }
                    }
                    SecurityRemovalDestination::BottomSource(target) => {
                        // Effect-driven placement (only `place_as_source_observed`
                        // routes a security card here): note the host's
                        // `OnAddDigivolutionCards` batch once the card is seated.
                        // G-ENGINE-ON-ADD-DIGIVOLUTION-CARDS.
                        let placed = security.card.handle();
                        let cause_card = self.pending_security_source_cause_card.take();
                        let mut seated = false;
                        if self.is_token_source_destination(target) {
                            let owner = security.card.owner;
                            self.player_mut(owner).put_in_trash(security.card);
                        } else if target.index == crate::action::space::BREEDING_TARGET as u8 {
                            if let Some(breeding) =
                                self.player_mut(target.player).breeding_area.as_mut()
                            {
                                breeding.push_under(security.card);
                                seated = true;
                            } else {
                                let owner = security.card.owner;
                                self.player_mut(owner).put_in_trash(security.card);
                            }
                        } else if let Some(perm) = self
                            .player_mut(target.player)
                            .battle_area
                            .get_mut(target.index as usize)
                        {
                            perm.push_under(security.card);
                            seated = true;
                        } else {
                            let owner = security.card.owner;
                            self.player_mut(owner).put_in_trash(security.card);
                        }
                        if seated {
                            self.note_effect_added_sources(
                                target,
                                vec![placed],
                                crate::trigger_context::EffectAttribution {
                                    controller: pending.source_player,
                                    source_card: cause_card.into(),
                                    source_permanent: None,
                                },
                            );
                        }
                    }
                    // Top-position sibling of BottomSource: insert directly
                    // beneath the target's active top card
                    // (`push_as_top_source`). Same fallbacks (missing target
                    // → owner's trash). G-DSL-PLACE-AS-TOP-SOURCE.
                    SecurityRemovalDestination::TopSource(target) => {
                        let placed = security.card.handle();
                        let cause_card = self.pending_security_source_cause_card.take();
                        let mut seated = false;
                        if self.is_token_source_destination(target) {
                            let owner = security.card.owner;
                            self.player_mut(owner).put_in_trash(security.card);
                        } else if target.index == crate::action::space::BREEDING_TARGET as u8 {
                            if let Some(breeding) =
                                self.player_mut(target.player).breeding_area.as_mut()
                            {
                                breeding.push_as_top_source(security.card);
                                seated = true;
                            } else {
                                let owner = security.card.owner;
                                self.player_mut(owner).put_in_trash(security.card);
                            }
                        } else if let Some(perm) = self
                            .player_mut(target.player)
                            .battle_area
                            .get_mut(target.index as usize)
                        {
                            perm.push_as_top_source(security.card);
                            seated = true;
                        } else {
                            let owner = security.card.owner;
                            self.player_mut(owner).put_in_trash(security.card);
                        }
                        if seated {
                            self.note_effect_added_sources(
                                target,
                                vec![placed],
                                crate::trigger_context::EffectAttribution {
                                    controller: pending.source_player,
                                    source_card: cause_card.into(),
                                    source_permanent: None,
                                },
                            );
                        }
                    }
                    SecurityRemovalDestination::Digivolve {
                        player,
                        target,
                        turn,
                    } => {
                        if let Some(perm) = self
                            .player_mut(target.player)
                            .battle_area
                            .get_mut(target.index as usize)
                        {
                            let event_card = security.card.handle();
                            perm.digivolve(security.card, turn);
                            // CR 4.3 §8-1-3-3: the draw belongs to the
                            // digivolution procedure, including results from
                            // security, and precedes When Digivolving effects.
                            let _ = self.draw_one_for_player(player);
                            completed_digivolve = Some((target, event_card));
                        } else {
                            let owner = security.card.owner;
                            self.player_mut(owner).put_in_trash(security.card);
                        }
                    }
                    SecurityRemovalDestination::Security {
                        player,
                        position,
                        face_up,
                    } => {
                        let placed_card = security.card.handle();
                        let face_up_key = security.card.card_index;
                        match position {
                            crate::enums::StackPosition::Top => {
                                self.player_mut(player).put_on_security_top(security.card);
                            }
                            crate::enums::StackPosition::Bottom => {
                                self.player_mut(player).insert_in_security(0, security.card);
                            }
                            crate::enums::StackPosition::Random => {
                                use rand::Rng;
                                let len = self.player(player).security.len();
                                let idx = if len == 0 {
                                    0
                                } else {
                                    self.rng.gen_range(0..=len)
                                };
                                self.player_mut(player).insert_in_security(idx, security.card);
                            }
                        }
                        if face_up {
                            self.player_mut(player).face_up_security.insert(face_up_key);
                        }
                        completed_security_placement = Some((player, placed_card));
                    }
                }
            }
        }

        self.pending_security = pending.previous_pending_security;

        if let Some((player, placed_card)) = completed_security_placement {
            self.fire_on_place_security(player, pending.source_player, placed_card);
        }

        if let Some((target, event_card)) = completed_digivolve {
            self.enqueue_triggered(
                EffectTiming::WhenDigivolving,
                TriggerSource::Permanent(target),
            );
            self.drain_effect_queue();

            self.enqueue_triggered(
                EffectTiming::OnDigivolve,
                TriggerSource::Digivolved {
                    player: target.player,
                    permanent: target,
                    card: event_card,
                    effect_initiated: true,
                    dna_origin: false,
                },
            );
            self.drain_effect_queue();
        }

        self.enqueue_triggered(
            EffectTiming::OnOwnSecurityRemoved,
            TriggerSource::SecurityRemoved {
                affected_player: pending.defender,
                observer_player: pending.defender,
                source_player: pending.source_player,
                card: removed_card.unwrap_or(crate::card_source::CardHandle(0)),
                cause: pending.cause,
            },
        );
        // 15-8-3-2: "trigger-type effects can't activate during the processing
        // for a rule or effect". When the removal happens INSIDE a resolving
        // effect body (the queued-effect deferred scope), the security-removed
        // observers stay queued until that body has finished — e.g. EX13-037
        // Dynasmon's [When Digivolving] trashes its own top security, then
        // buffs and checks "if you have 3 or fewer security cards" BEFORE its
        // own "When security stacks are removed from" observer resolves.
        // Outside any effect scope this drains immediately, as before.
        // G-ENGINE-SECURITY-REMOVED-OBSERVER-MID-EFFECT.
        self.maybe_drain_effect_queue();

        if pending.defender != pending.observer_player {
            self.enqueue_triggered(
                EffectTiming::OnOpponentSecurityRemoved,
                TriggerSource::SecurityRemoved {
                    affected_player: pending.defender,
                    observer_player: pending.observer_player,
                    source_player: pending.source_player,
                    card: removed_card.unwrap_or(crate::card_source::CardHandle(0)),
                    cause: pending.cause,
                },
            );
            self.maybe_drain_effect_queue();
        }
    }

    pub(crate) fn resume_pending_effect_security_removal(&mut self) {
        while self.pending_selection.is_none() {
            let Some(pending) = self.pending_effect_security_removal.pop() else {
                return;
            };
            self.complete_effect_security_removal(pending);
        }
    }

    pub(crate) fn fire_effect_security_removal(
        &mut self,
        defender: PlayerId,
        observer_player: PlayerId,
        source_player: PlayerId,
        cause: crate::trigger_context::EventCause,
        card: crate::card_source::CardSource,
        destination: SecurityRemovalDestination,
    ) {
        let card_handle = card.handle();
        let previous_pending = self.pending_security.replace(PendingSecurity {
            defender,
            card,
            played: false,
        });

        // Every caller of this function is an EFFECT removal: tag the
        // OnLoseSecurity trigger contexts (built at enqueue time) so
        // `event_is_effect_initiated` reads true. G-ENGINE-LOSE-SECURITY-BY-EFFECT.
        self.pending_security_loss_effect_initiated = true;
        self.enqueue_triggered(
            EffectTiming::OnLoseSecurity,
            TriggerSource::SecurityRevealed {
                defender,
                card: card_handle,
            },
        );
        self.pending_security_loss_effect_initiated = false;
        // 15-8-3-2: inside a resolving effect body (deferred scope) the
        // observers — and any SIBLING trigger already queued, e.g. EX13-036
        // Kentaurosmon's second [When Digivolving] — must wait until the body
        // finishes. G-ENGINE-SECURITY-REMOVED-OBSERVER-MID-EFFECT.
        self.maybe_drain_effect_queue();

        let pending = PendingEffectSecurityRemoval {
            defender,
            observer_player,
            source_player,
            cause,
            destination,
            previous_pending_security: previous_pending,
            discard_security_fired: false,
        };

        if self.pending_selection.is_some() {
            self.pending_effect_security_removal.push(pending);
            return;
        }
        self.complete_effect_security_removal(pending);
    }

    /// Install a `TriggerOrder` selection offering `bundle` indices as
    /// resolution picks. `allow_decline_all` enables PASS = decline every
    /// remaining optional trigger controlled by `chooser`.
    ///
    /// Bundle size is capped at `HAND_MAIN_LIMIT` (30) to fit the reused
    /// 30-59 action ID range. If the caller passes more, the overflow
    /// entries are auto-fired in collection order after the prompt
    /// resolves — documented-worst-case behavior, not expected in practice.
    /// True when a lone OPTIONAL queued effect should install an explicit
    /// outer accept/decline prompt (`G-OUTER-OPTIONAL-NOT-INSTALLED`). Two
    /// conditions must both hold: the DSL lowering flagged this effect with
    /// `needs_outer_optional_prompt` (its body's first step is mandatory),
    /// AND the effect would actually do something if run — i.e. its source is
    /// live, its OPT counter is not exhausted, and its `condition` passes.
    /// An optional effect whose preconditions already fail must not prompt.
    fn queued_effect_wants_outer_optional_prompt(&mut self, qe: &QueuedEffect) -> bool {
        if qe.trigger_context.as_ref().is_some_and(|c| !c.simultaneous_play_members.is_empty()) {
            // Each simultaneous subject can make the shared optional effect
            // actionable. Keep its outer decline choice if ANY subject does.
            return self.matching_simultaneous_play_contexts(qe).into_iter().any(|member| {
                let mut single = qe.clone();
                single.trigger_context = Some(member);
                self.queued_effect_wants_outer_optional_prompt(&single)
            });
        }
        // Granted inline bodies have no Effect metadata and never carry the
        // outer-prompt flag — never prompt for them.
        if qe.granted_effect_id.is_some() {
            return false;
        }
        let Some(effects) = self.effects_for_queued(qe) else {
            return false;
        };
        let Some(effect) = effects.get(qe.effect_slot as usize) else {
            return false;
        };
        if !effect.needs_outer_optional_prompt {
            return false;
        }
        if !self.queued_effect_source_is_live(qe, effect) {
            return false;
        }
        if effect.max_per_turn > 0 && !qe.bypass_once_per_turn {
            if let Some(perm_handle) = qe.source_permanent {
                let opt_key = self.queued_opt_key(effect, &qe);
                match self.source_permanent_activation_count(perm_handle, qe.source_card, opt_key) {
                    Some(count) if count >= effect.max_per_turn => return false,
                    None => return false,
                    _ => {}
                }
            } else if let Some(owner) = self.security_opt_owner(&qe, effect) {
                let opt_key = self.queued_opt_key(effect, &qe);
                if self.player(owner).security_activation_count(qe.source_card, opt_key)
                    >= effect.max_per_turn
                {
                    return false;
                }
            }
        }
        // SecuritySkill effects skip the condition gate (Python parity, see
        // `run_queued_effect_inner`). For every other timing, an unsatisfied
        // condition means the body would no-op — do not prompt.
        let attribution_source_card = qe.attribution_source_card.unwrap_or(qe.source_card);
        let attribution_source_kind = qe.attribution_source_kind.unwrap_or_else(|| self.queued_effect_activation_kind(qe));
        // Install the queued effect's trigger context BEFORE evaluating the
        // condition / outer_optional_guard closures. DSL predicates like
        // `event_target_owner`, `event_target_kind`, `event_card_color_has`,
        // and deleted-object snapshots read `current_trigger_context`. The
        // real evaluation path (`run_queued_effect` → `run_queued_effect_inner`)
        // sets it before the body's condition gate; if the outer-prompt
        // decision uses the ambient (likely `None` or stale) context, the
        // condition fails here even though it would pass at body run time,
        // and the optional prompt is silently skipped — the body then
        // auto-fires inside `run_queued_effect`. The RAII guard restores
        // the previous value even on panic. See
        // `G-OUTER-OPTIONAL-TRIGGER-CTX` (proposal
        // `fix-outer-optional-prompt-trigger-ctx`).
        if qe.timing != EffectTiming::SecuritySkill {
            if let Some(cond) = &effect.condition {
                let gate = qe
                    .trigger_context
                    .as_ref()
                    .and_then(|context| self.gate_trigger_context(context));
                let guard =
                    TriggerContextGuard::install(self, gate.or_else(|| qe.trigger_context.clone()));
                let rctx = EffectReadContext::new_with_source_kind(
                    &*guard.game,
                    attribution_source_card,
                    qe.source_permanent,
                    attribution_source_kind,
                    qe.controller,
                );
                if !cond(&rctx) {
                    return false;
                }
            }
        }
        let guard = TriggerContextGuard::install(self, qe.trigger_context.clone());
        let rctx = EffectReadContext::new_with_source_kind(
            &*guard.game,
            attribution_source_card,
            qe.source_permanent,
            attribution_source_kind,
            qe.controller,
        );
        // Body-actionability guard: when the body's first step is a
        // selection, only prompt if it has at least one candidate — DCGO
        // does not prompt for an optional ability with no legal target.
        // Must see the same trigger context as the condition above so a
        // guard predicate that itself references event_* fields evaluates
        // consistently.
        if let Some(outer_guard) = &effect.outer_optional_guard {
            if !outer_guard(&rctx) {
                return false;
            }
        }
        // §15-7-4 (Ver. 4.3): an optional processing condition that can't be
        // executed can't be chosen, so no "you may" prompt is installed (and
        // no `optional_decision_mark` set); `run_queued_effect_inner` then
        // drops the effect as if declined instead of running its payload
        // for free. G-ENGINE-UNPAYABLE-OPTIONAL-CONDITION-OFFERED.
        if let Some(cost_guard) = &effect.optional_condition_guard {
            if !cost_guard.holds(&rctx) {
                return false;
            }
        }
        true
    }

    /// Install an outer accept/decline `PendingSelection` for a single
    /// OPTIONAL triggered effect. ACCEPT runs the queued effect's body;
    /// PASS/decline skips it cleanly. `G-OUTER-OPTIONAL-NOT-INSTALLED`.
    fn install_outer_optional_trigger_selection(&mut self, mut qe: QueuedEffect) {
        // The prompt outlives a DNA digivolve's drain scope; carry its DNA
        // bit onto the parked effect, as `install_trigger_order_selection`
        // does, so "if DNA digivolving" still holds after ACCEPT (BT16-077).
        if qe.dna_origin_context.is_none() {
            qe.dna_origin_context = self.current_dna_origin;
        }
        let chooser = qe.controller;
        let source_card = qe.source_card;
        let source_permanent = qe.source_permanent;
        let source_kind = qe.source_kind;
        let prompt = format!("You may activate {}'s triggered effect", qe.card_id);
        let qe_for_resume = qe.clone();

        let previous_phase = self.current_phase;
        self.current_phase = GamePhase::EffectChoice;
        let declined_timing = qe.timing;
        let declined_permanent = qe.source_permanent;

        self.pending_selection = Some(PendingSelection {
            card_choice: None,
            zone_owner: None,
            kind: SelectionKind::Replacement,
            selecting_player: chooser,
            previous_phase,
            valid_action_ids: vec![REPLACEMENT_ACCEPT],
            is_optional: true,
            prompt,
            effect_choices: None,
            source_card,
            source_permanent,
            source_kind,
            // ACCEPT: the parked QueuedEffect is moved into this `FnOnce`
            // and its body runs. The generic resolver drains the queue after.
            callback: Box::new(move |game: &mut Game, _action_id: u16| {
                game.run_queued_effect(qe);
            }),
            // DECLINE: the QueuedEffect (already removed from `effect_queue`)
            // is simply dropped; its body never runs. The generic resolver
            // resumes draining the rest of the queue.
            //
            // One exception has to be recorded rather than dropped: a
            // turn-scheduled `<Delay>`. Its carrier is trashed by the turn scan
            // AFTER the body runs, because the trash is the §16-17-2 cost — so a
            // decline must suppress that trash too (§15-7-2). `note_declined_delay`
            // leaves the key for `resolve_delayed_options_matching` /
            // `resume_pending_delayed_option_lifecycle` to reschedule instead.
            on_decline: Some(Box::new(move |game: &mut Game| {
                game.note_declined_delay(declined_timing, declined_permanent);
            })),
        });
        self.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::OuterOptionalTrigger(
                crate::resume::OuterOptionalTriggerState {
                    queued_effect: qe_for_resume,
                    outer_conts: Vec::new(),
                },
            )],
        });
    }

    pub(crate) fn run_outer_optional_trigger_step(
        &mut self,
        state: crate::resume::OuterOptionalTriggerState,
        is_pass: bool,
    ) {
        if is_pass {
            // Mirror the `on_decline` closure above — the resume path is the
            // one a parked selection actually takes.
            self.note_declined_delay(
                state.queued_effect.timing,
                state.queued_effect.source_permanent,
            );
            return;
        }
        self.run_queued_effect(state.queued_effect);
    }

    /// Record that a turn-scheduled `<Delay>`'s §16-17-2 cost was declined, so
    /// the turn scan reschedules its carrier instead of trashing it.
    ///
    /// A no-op for every other timing: only `DelayEffect` has a carrier the
    /// scan deletes on the effect's behalf.
    pub(crate) fn note_declined_delay(
        &mut self,
        timing: EffectTiming,
        source_permanent: Option<crate::permanent::PermanentHandle>,
    ) {
        if timing != EffectTiming::DelayEffect {
            return;
        }
        let Some(handle) = source_permanent else {
            return;
        };
        let Some(perm) = self
            .player(handle.player)
            .battle_area
            .get(handle.index as usize)
        else {
            return;
        };
        // Start-turn Delay entries are captured into the simultaneous pool
        // and their next window is already advanced. A decline runs neither
        // DSL cost nor native cleanup, so no serial-scan key must survive.
        if matches!(perm.option_state, crate::permanent::OptionState::Delayed {
            trigger: crate::enums::DelayTrigger::StartOfYourNextTurn,
            trash_on_turn,
            ..
        } if trash_on_turn > self.turn_count)
        {
            return;
        }
        // Same stable key the scan uses: an Option has no digivolution stack,
        // so its bottom card is the Option itself.
        // ONLY the turn-scheduled triggers need this. An `OnEvent` Delay already
        // survives a decline correctly (its carrier is not deleted by a scan),
        // and a `MainPhaseActivated` one is never auto-resolved at all — setting
        // the flag for those would leave a STALE key behind, since nothing
        // consumes it, and the next ACCEPT on the same Option would then be
        // mistaken for a decline and skip the cost trash.
        let is_turn_scheduled = matches!(
            perm.option_state,
            crate::permanent::OptionState::Delayed {
                trigger: crate::enums::DelayTrigger::EndOfThisTurn
                    | crate::enums::DelayTrigger::EndOfAllTurns
                    | crate::enums::DelayTrigger::EndOfOpponentsTurn
                    | crate::enums::DelayTrigger::EndOfYourNextTurn
                    | crate::enums::DelayTrigger::StartOfYourNextTurn,
                ..
            }
        );
        if !is_turn_scheduled {
            return;
        }
        let Some(bottom) = perm.card_sources.first() else {
            return;
        };
        self.declined_delay_option = Some((handle.player, bottom.card_index));
    }

    fn install_trigger_order_selection(
        &mut self,
        chooser: PlayerId,
        bundle: &[usize],
        allow_decline_all: bool,
    ) {
        debug_assert!(
            !bundle.is_empty(),
            "install_trigger_order_selection requires at least one trigger"
        );

        // Map each bundle position to an action ID in the 30-59 range.
        // action_id = HAND_EFFECT_START + position.
        if self.current_dna_origin.is_some() {
            for &qe_idx in bundle {
                if let Some(qe) = self.effect_queue.get_mut(qe_idx) {
                    if qe.dna_origin_context.is_none() {
                        qe.dna_origin_context = self.current_dna_origin;
                    }
                }
            }
        }
        let capped = bundle.len().min(HAND_MAIN_LIMIT);
        let offered: Vec<usize> = bundle[..capped].to_vec();
        let mut valid_action_ids: Vec<u16> = Vec::with_capacity(capped);
        let mut choices: Vec<EffectChoiceEntry> = Vec::with_capacity(capped);
        for pos in 0..capped {
            let qe_idx = bundle[pos];
            let qe = &self.effect_queue[qe_idx];
            let action_id = HAND_EFFECT_START + pos as u16;
            // Pending processing (§18-1-2) has no `Effect`: its metadata and
            // label come from the payload, so its branch never reads as the
            // source card's printed slot-0 effect.
            let observation_metadata = match &qe.pending_processing {
                Some(payload) => payload.observation_metadata(),
                None => self
                    .effects_for_queued(qe)
                    .and_then(|effects| {
                        effects
                            .get(qe.effect_slot as usize)
                            .map(|effect| effect.observation_metadata)
                    })
                    .unwrap_or_default(),
            };
            // Which KEYWORD this branch is, if any -- the only thing that tells
            // the branches of a same-card trigger stack apart (see
            // `EffectChoiceEntry::keyword`). Two sources, because a keyword
            // reaches the queue two different ways:
            //   * `qe.keyword_effect` -- the carrier gained the keyword from a
            //     filtered-target aura, so no card's effect list contains this
            //     body at all (G-ENGINE-AURA-GRANT-NO-TRIGGER).
            //   * `Effect::granted_keyword` -- the card's own printed keyword,
            //     which the DSL authors as a `kind: grant_keyword` clause
            //     (EX12-065's `<Fortitude>` is effect slot 0).
            //   * `Effect::keyword_source` -- a body SYNTHESIZED by
            //     `keyword_to_auto_effect` and appended to the card's effect
            //     list by `effects_for_card` (EX12-065's slots 6 and 7). These
            //     carry no `granted_keyword`, because they ARE the keyword's
            //     behaviour rather than a clause granting it.
            // Aura first: a granted body is not addressable through the card's
            // effect list, so the slot lookup would miss it. Then, within the
            // slot lookup, `granted_keyword` before `keyword_source` -- a
            // `kind: grant_keyword` clause names the keyword the author wrote,
            // and only synthesized bodies ever set `keyword_source`, so the two
            // never both apply to one effect.
            let keyword = qe.keyword_effect.or_else(|| {
                self.effects_for_queued(qe).and_then(|effects| {
                    effects
                        .get(qe.effect_slot as usize)
                        .and_then(|effect| effect.granted_keyword.or(effect.keyword_source))
                })
            });
            debug_assert!(action_id < HAND_EFFECT_END);
            valid_action_ids.push(action_id);
            choices.push(EffectChoiceEntry {
                count_choice: None,
                label: match &qe.pending_processing {
                    Some(payload) => {
                        format!("{} slot - ({})", qe.card_id, payload.describe(self))
                    }
                    None => format!(
                        "{} slot {} ({})",
                        qe.card_id,
                        qe.effect_slot,
                        if qe.is_optional {
                            "optional"
                        } else {
                            "mandatory"
                        },
                    ),
                },
                action_id,
                source_card: Some(qe.source_card),
                source_kind: Some(qe.source_kind),
                timing: Some(qe.timing),
                is_optional: qe.is_optional,
                keyword,
                observation_metadata,
            });
        }

        // Provenance: point at the first queued effect's source. This is a
        // debug aid — the selection itself doesn't need a true source.
        let head_qe = &self.effect_queue[bundle[0]];
        let source_card = head_qe.source_card;
        let source_permanent = head_qe.source_permanent;
        let source_kind = head_qe.source_kind;

        let previous_phase = self.current_phase;
        self.current_phase = GamePhase::EffectChoice;

        self.pending_selection = Some(PendingSelection {
            card_choice: None,
            zone_owner: None,
            kind: SelectionKind::TriggerOrder,
            selecting_player: chooser,
            previous_phase,
            valid_action_ids,
            is_optional: allow_decline_all,
            prompt: format!(
                "Choose which triggered effect to resolve next ({} pending)",
                capped,
            ),
            effect_choices: Some(choices),
            source_card,
            source_permanent,
            source_kind,
            callback: Box::new({
                let bundle = offered.clone();
                move |game: &mut Game, action_id: u16| {
                    let pos = action_id.saturating_sub(HAND_EFFECT_START) as usize;
                    // The prompt's position -> the queue index it offered
                    // (single-threaded + paused selection: the queue hasn't
                    // shifted).
                    if let Some(&idx) = bundle.get(pos) {
                        if let Some(qe) = game.effect_queue.remove(idx) {
                            game.run_picked_trigger(qe, bundle.len() > 1);
                        }
                    }
                    // Generic resolver will call `drain_effect_queue` after we
                    // return — no need to drain from inside the callback.
                }
            }),
            on_decline: if allow_decline_all {
                let bundle = offered.clone();
                Some(Box::new(move |game: &mut Game| {
                    Self::drop_declined_trigger_bundle(game, &bundle);
                    // Drain is the generic resolver's responsibility.
                }))
            } else {
                None
            },
        });
        self.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::TriggerOrderSelection(
                crate::resume::TriggerOrderSelectionState {
                    chooser,
                    allow_decline_all,
                    bundle: offered,
                    outer_conts: Vec::new(),
                },
            )],
        });
    }

    /// Decline-all on a `TriggerOrder`: drop the OPTIONAL entries among the
    /// offered queue indices (an all-optional bundle by construction).
    fn drop_declined_trigger_bundle(game: &mut Game, bundle: &[usize]) {
        let mut idxs: Vec<usize> = bundle
            .iter()
            .copied()
            .filter(|&i| game.effect_queue.get(i).is_some_and(|qe| qe.is_optional))
            .collect();
        idxs.sort_unstable();
        for i in idxs.into_iter().rev() {
            game.effect_queue.remove(i);
        }
    }

    pub(crate) fn run_trigger_order_selection_step(
        &mut self,
        state: crate::resume::TriggerOrderSelectionState,
        action_id: u16,
        is_pass: bool,
    ) {
        if is_pass {
            if state.allow_decline_all {
                Self::drop_declined_trigger_bundle(self, &state.bundle);
            }
            return;
        }

        let pos = action_id.saturating_sub(HAND_EFFECT_START) as usize;
        if let Some(&idx) = state.bundle.get(pos) {
            if let Some(qe) = self.effect_queue.remove(idx) {
                self.run_picked_trigger(qe, state.bundle.len() > 1);
            }
        }
    }

    /// Run the entry picked from a `TriggerOrder`. Picking only decides the
    /// ORDER (§15-4-3-5-1): an OPTIONAL effect keeps its "you may" decision
    /// (§15-7), so when the single-trigger path would have parked an outer
    /// accept / decline prompt (`queued_effect_wants_outer_optional_prompt`)
    /// or a pre-cost decline (an optional effect with an `activation_cost`
    /// whose condition passes), the pick parks the accept / decline prompt
    /// instead: accept runs `run_queued_effect`, decline drops the entry.
    /// `gate_optional` is false for a one-entry `TriggerOrder`: that prompt
    /// IS the pre-cost decline gate, and its pick is the acceptance.
    fn run_picked_trigger(&mut self, qe: QueuedEffect, gate_optional: bool) {
        if gate_optional && self.install_single_trigger_optional_gate(&qe) == OptionalGate::Parked
        {
            return;
        }
        self.run_queued_effect(qe);
    }

    /// Which "you may" prompt a lone OPTIONAL effect (a single queued
    /// trigger, a `TriggerOrder` pick, a refired effect) must park before its
    /// body, or `None` when it runs at once: a mandatory effect, an optional
    /// one whose decision is its body's own first declinable step, or one
    /// that would not do anything (failed condition, spent OPT, dead source,
    /// unpayable optional processing condition -- §15-7-4, Ver. 4.3).
    /// The two shapes are mutually exclusive in practice: a cost-bearing
    /// optional effect gets exactly one decline gate (the pre-cost one), a
    /// cost-free one exactly one (the outer prompt).
    fn single_trigger_optional_prompt(
        &mut self,
        qe: &QueuedEffect,
    ) -> Option<SingleTriggerOptionalPrompt> {
        if !qe.is_optional {
            return None;
        }
        // §15-7-4 (Ver. 4.3): an optional effect whose processing condition
        // cannot be paid right now (e.g. `activation_cost: { suspend_self }`
        // on a `CannotSuspend` carrier) must never surface an outer/pre-cost
        // accept/decline prompt; `run_queued_effect` will drop it silently.
        if let Some(effects) = self.effects_for_queued(qe) {
            if let Some(effect) = effects.get(qe.effect_slot as usize) {
                if !self.queued_optional_condition_payable(qe, effect) {
                    return None;
                }
            }
        }
        // Single trigger with activation_cost_fn + optional: true → the
        // player can decline the activation cost itself (e.g. "By returning
        // this Tamer to the bottom of the deck, you may …"); without a prompt
        // the cost would fire automatically. Only when the cost is payable
        // (§15-7-4) and the condition (if any) currently passes: if the
        // condition would suppress the effect anyway, it silently skips.
        let has_payable_activation_cost = self
            .effects_for_queued(qe)
            .and_then(|effects| {
                effects.get(qe.effect_slot as usize).map(|effect| {
                    effect.activation_cost_fn.is_some()
                        && self.queued_optional_condition_payable(qe, effect)
                })
            })
            .unwrap_or(false);
        if has_payable_activation_cost && self.queued_entry_condition_passes(qe) {
            return Some(SingleTriggerOptionalPrompt::PreCost);
        }
        // G-OUTER-OPTIONAL-NOT-INSTALLED: an optional effect whose body's
        // first step is mandatory surfaces an explicit outer accept / decline.
        if self.queued_effect_wants_outer_optional_prompt(qe) {
            return Some(SingleTriggerOptionalPrompt::Outer);
        }
        None
    }

    /// The optional-decision gate of a lone OPTIONAL effect that is about to
    /// run outside a queue bundle (§15-7; §15-15-7-4 for a refired effect).
    /// When [`Self::single_trigger_optional_prompt`] asks for a prompt, park
    /// the accept / decline (`ResumeFrame::OuterOptionalTrigger`: ACCEPT runs
    /// `run_queued_effect` on the carried entry, decline drops it) and return
    /// [`OptionalGate::Parked`]; otherwise [`OptionalGate::NotNeeded`] and the
    /// caller runs the effect. A pre-cost decline parks as the same outer
    /// prompt here (the entry is not in `effect_queue`, so the queue drain's
    /// one-entry `TriggerOrder` shape does not apply); accepting it pays the
    /// activation cost inside `run_queued_effect`.
    pub(crate) fn install_single_trigger_optional_gate(
        &mut self,
        effect: &QueuedEffect,
    ) -> OptionalGate {
        if self.single_trigger_optional_prompt(effect).is_none() {
            return OptionalGate::NotNeeded;
        }
        self.install_outer_optional_trigger_selection(effect.clone());
        OptionalGate::Parked
    }

    /// §15-7-4 (Ver. 4.3) "If executing an optional processing condition's
    /// contents isn't possible, then the player can't choose to execute
    /// them." Can the queued effect's optional processing condition — its
    /// lifted activation cost (`ActivationCostKind::is_payable`) and its
    /// leading cost steps (`Effect::optional_condition_guard`, evaluated by
    /// `Game::cost_guard_holds_at`) — be executed right now? Owner ruling
    /// 2026-10-10 #6: a trigger whose condition can't be paid is not offered.
    /// `G-ENGINE-UNPAYABLE-OPTIONAL-CONDITION-OFFERED`.
    pub(crate) fn queued_optional_condition_payable(
        &self,
        qe: &QueuedEffect,
        effect: &crate::effect::Effect,
    ) -> bool {
        if let Some(kind) = effect.activation_cost_kind {
            if !kind.is_payable(self, qe.source_permanent) {
                return false;
            }
        }
        if let Some(guard) = &effect.optional_condition_guard {
            let source = qe.attribution_source_card.unwrap_or(qe.source_card);
            if !self.cost_guard_holds_at(guard, source, qe.source_permanent, qe.controller) {
                return false;
            }
        }
        true
    }

    /// Resolve any pending selection — `TriggerOrder`, `Target`, `Hand`,
    /// `OppField`, etc. Factored here so the effect-queue module owns the
    /// validate → take → invoke → drain sequence that every selection kind
    /// needs.
    ///
    /// Specifically:
    /// 1. Validate `player` matches `selecting_player`.
    /// 2. Validate `action_id` is either in `valid_action_ids` or is PASS
    ///    with `is_optional` set.
    /// 3. Take the selection out of `Game` and restore the previous phase
    ///    *before* invoking the callback, so the callback can inspect
    ///    `current_phase` or install a follow-up selection cleanly.
    /// 4. Fire the appropriate callback (main / `on_decline`).
    /// 5. Resume draining the effect queue — unless the callback installed
    ///    a new `pending_selection`, in which case draining is deferred
    ///    until that one resolves.
    pub(crate) fn resolve_generic_selection(
        &mut self,
        player: PlayerId,
        action_id: u16,
    ) -> Result<(), crate::selection::SelectionError> {
        self.resolve_selection_with_lifecycle(player, action_id, true)
    }

    /// Resolve only an isolated payment probe's selected callback and payment
    /// continuations. Waiting sibling effects and the enclosing action's
    /// lifecycle must not run before the proposed evolution has paid its cost.
    pub(crate) fn resolve_payment_probe_selection(
        &mut self,
        player: PlayerId,
        action_id: u16,
    ) -> Result<(), crate::selection::SelectionError> {
        self.resolve_selection_with_lifecycle(player, action_id, false)
    }

    fn dispatch_selection_continuations(&mut self, payment_hooks_before: usize,
        payment_owner: Option<crate::card_source::CardHandle>,
        mut digivolve_scope_order: Vec<crate::card_source::CardHandle>,
        declined: bool,
        payment_aborted: bool,
        recovery_abort: bool,
    ) {
        for scope in &self.effect_digivolve_scopes {
            if !digivolve_scope_order.contains(&scope.declaration.result_card) {
                digivolve_scope_order.push(scope.declaration.result_card);
            }
        }
        let hooks = std::mem::take(&mut self.after_selection_resume_hooks.0);
        let mut indexed: Vec<_> = hooks.into_iter().enumerate().collect();
        // Nested evolution payments finish before their enclosing payment.
        // Preserve other continuation kinds and the original index used to
        // attribute this selection's payment outcome. Scope depth is live
        // typed ownership, not prompt text or a permanent's shifting index.
        let chain_positions: Vec<_> = indexed
            .iter()
            .enumerate()
            .filter_map(|(slot, (_, hook))| {
                matches!(
                    hook,
                    crate::resume::AfterSelectionHook::DigivolveReducerChain { .. }
                )
                .then_some(slot)
            })
            .collect();
        let depth = |hook: &crate::resume::AfterSelectionHook| match hook {
            crate::resume::AfterSelectionHook::DigivolveReducerChain { state, .. } => state
                .effect
                .as_ref()
                .and_then(|effect| {
                    digivolve_scope_order
                        .iter()
                        .rposition(|card| *card == effect.result_card)
                })
                .map_or(0, |index| index + 1),
            _ => 0,
        };
        // Stable insertion swaps only reducer slots; repeated parking
        // therefore cannot invert nested ownership on the next decision.
        for right in 1..chain_positions.len() {
            let mut at = right;
            while at > 0
                && depth(&indexed[chain_positions[at]].1)
                    > depth(&indexed[chain_positions[at - 1]].1)
            {
                indexed.swap(chain_positions[at], chain_positions[at - 1]);
                at -= 1;
            }
        }
        crate::game_actions::effect_dna::order_nested_dna_payment_hooks(&mut indexed);
        for (index, mut hook) in indexed {
            if index < payment_hooks_before
                && (recovery_abort || (payment_aborted && payment_owner.is_none()))
            {
                self.fail_owned_choice_payment_hook(&mut hook);
            }
            // Passing an immediate replacement declines that replacement,
            // not the enclosing evolution used to pay this cost. Its
            // declaration still commits after the remaining window closes.
            if index < payment_hooks_before && (declined || payment_aborted) {
                if let crate::resume::AfterSelectionHook::DigivolveReducerChain {
                    state,
                    paid,
                    ..
                } = &mut hook
                {
                    if payment_owner.is_none() || payment_owner == Some(state.result_card()) {
                        *paid = false;
                    }
                }
            }
            self.run_after_selection_hook(hook);
        }
    }

    fn resolve_selection_with_lifecycle(
        &mut self,
        player: PlayerId,
        action_id: u16,
        resume_lifecycle: bool,
    ) -> Result<(), crate::selection::SelectionError> {
        use crate::selection::SelectionError;

        let sel = self
            .pending_selection
            .as_ref()
            .ok_or(SelectionError::NoPendingSelection)?;
        if sel.selecting_player != player {
            return Err(SelectionError::WrongPlayer);
        }
        let is_pass = action_id == PASS;
        let recovery_abort = sel.card_choice.as_ref().is_some_and(|owner| {
            owner.recovery(self) == crate::owned_card_choice::CardChoiceRecovery::Impossible
        });
        if let Some(owner) = &sel.card_choice {
            if !owner.valid_action_ids(self).contains(&action_id) { return Err(SelectionError::InvalidAction); }
        } else {
            if is_pass && !sel.is_optional { return Err(SelectionError::InvalidAction); }
            if !is_pass && !sel.valid_action_ids.contains(&action_id) { return Err(SelectionError::InvalidAction); }
        }
        // Impossible owned choices finish through cleanup instead of a result
        // callback. Reject before prepare_resolution clears the resolved pin.
        if recovery_abort {
            crate::determinize::context_guard::check_world_continuation(self, "owned_choice_recovery");
        }
        // Page navigation is presentation state only. Do not run payment hooks,
        // triggers, turn checks, or any other post-selection lifecycle.
        if crate::owned_card_choice::prepare_resolution(self, action_id)? {
            return Ok(());
        }
        if self.navigate_play_cost_order(action_id) {
            return Ok(());
        }
        if crate::replacement::navigate_replacement_order(self, action_id)
            || crate::count_choice::navigate_count_choice(self, action_id)
        {
            return Ok(());
        }
        // The structured executor bypasses raw result callbacks. Reject an
        // existing world obligation before consuming its prompt or entering
        // resolution scopes, including when the stored stack is cloned.
        // Legality and presentation navigation retain their contract above.
        if self.pending_selection_resume.is_some() {
            crate::determinize::context_guard::check_world_continuation(self, "selection_resume");
        }
        // Raw result closures have no audited context-read facts. Check the
        // current context before consuming the prompt or entering deferred
        // scopes. Navigation above never invokes a result body. Structured
        // resume contexts and opaque captures require their own proof; this
        // invocation boundary alone does not authorize any projection.
        if self.pending_selection_resume.is_none()
            && !recovery_abort
            && (!is_pass || self.pending_selection.as_ref().is_some_and(|sel| sel.on_decline.is_some()))
        {
            crate::determinize::context_guard::check(self, "selection_result");
        }
        // Publication is a callback-to-enclosing-tail channel, not ambient
        // game state. Start a fresh channel for this resolution and preserve
        // a nested caller's publication until control returns to that caller.
        let enclosing_tail_publication = self.dsl_resolved_tail_bindings.take();
        let was_attack_pending = self.pending_attack.is_some();

        // §18-3 / gap G-ENGINE-INFINITE-LOOP-SILENTLY-CLEARED: a player
        // decision resolves here (page navigation returned above).
        // - The far `MAX_CHAIN_DEPTH` backstop counts resolutions between
        //   decisions, so ANY decision restarts the chain count -- at 1, not
        //   0, when a chain is running, keeping the "inside a chain" marker
        //   that attack-cancel and until-condition re-evaluation read.
        // - The loop-signature watch starts over only after a DECLINABLE
        //   decision: §18-3-3-3's stop is the player's optional decision, so a
        //   loop whose repetitions only ask forced questions is still one
        //   neither player can stop (§18-3-2) and keeps its watch.
        let mark = self.optional_decision_mark.take();
        self.optional_activation_mark = None;
        let declinable = self.pending_selection.as_ref().is_some_and(|sel| {
            crate::game::infinite_loop::selection_can_stop_a_loop(sel, mark.as_ref())
        });
        if declinable {
            self.reset_loop_watch();
        }
        if self.effect_chain_depth > 0 {
            self.effect_chain_depth = 1;
        }
        // §9-1-5: whatever scopes the in-flight Option's body was started under
        // have unwound while its selection waited; the resolving callback
        // opens its own deferred scope, so the body has finished once the drain
        // is back at the depth we are at NOW (see `option_body_outer_deferred`).
        if self.option_body_pending {
            self.option_body_outer_deferred = self.draining_deferred;
        }

        // Take the selection, restore phase, invoke the appropriate callback.
        let sel = self.pending_selection.take().expect("checked Some above");
        let resume = self.pending_selection_resume.take();
        let raw_continuations = resume.is_none();
        let raw_hooks_before = self.after_selection_resume_hooks.0.len();
        let raw_scope_order = self.effect_digivolve_scopes.iter().map(|scope| scope.declaration.result_card).collect();
        let raw_declined = is_pass && sel.kind != crate::selection::SelectionKind::Replacement;
        let mut raw_aborted = false;
        self.current_phase = sel.previous_phase;
        // G-ENGINE-TURN-END-MID-EFFECT: the callback and every post-callback
        // continuation below (pay-cost tails, parked security removals,
        // scheduled drains, pending-attack resume, ...) are the rest of the
        // effect's processing; hold `check_turn_end` until they have run.
        self.selection_resolution_depth = self.selection_resolution_depth.saturating_add(1);
        // Wrap the callback in a deferred-drain scope (post-2026-05-23
        // G-DSL-OUTER-TAIL-NESTED-PARK fix). While the callback runs,
        // `fire_on_*` observer helpers go through `maybe_drain_effect_queue`
        // and only enqueue; the exit below flushes any accumulated queue.
        // Matches DCGO's pattern of deferring trigger drains until after
        // the resolving coroutine returns to its caller.
        self.enter_deferred_drain();
        if let Some(stack) = resume {
            // Coexistence switch (make-engine-cloneable Phase 2): a card ported
            // to the resumable VM carries its continuation as data — run it
            // instead of the legacy `sel.callback`. The abort-flag scoping
            // mirrors the on_decline path below.
            // Only hooks armed for THIS selection inherit its payment
            // outcome. A declined outer gate may install another payment's
            // hook while run_resume advances the chain.
            let payment_hooks_before = self.after_selection_resume_hooks.0.len();
            let payment_owner = self.digivolve_selection_owner(&stack);
            // A failed inner declaration may remove its live scope while this
            // selection runs; retain its ownership rank for the waiting hooks.
            let mut digivolve_scope_order: Vec<_> = self.effect_digivolve_scopes.iter()
                .map(|scope| scope.declaration.result_card).collect();
            let prev_aborted = std::mem::replace(&mut self.dsl_clause_aborted, false);
            if recovery_abort {
                self.decline_pending_pay_cost();
                self.resolved_card_choice = None;
                self.dsl_clause_aborted = true;
                crate::dsl_cards::step::selections::abandon_owned_choice(self, stack);
                if let Some((tail, _, _)) = self.dsl_outer_tail.take() {
                    crate::dsl_cards::step::cleanup_aborted_steps(self, &tail);
                }
            } else {
                crate::dsl_cards::step::selections::run_resume(self, stack, action_id, is_pass);
            }
            let payment_aborted = self.dsl_clause_aborted;
            self.dsl_clause_aborted = prev_aborted;
            // Run continuations that wrappers (play-cost / reducer /
            // digixros-leave / partition-second-play) deferred because this
            // selection was resume-driven — their closure was bypassed by
            // run_resume. Each hook is plain data (`AfterSelectionHook`);
            // a hook that installs another resume-driven selection re-arms by
            // pushing onto the (now-drained) channel for the next resolution.
            self.dispatch_selection_continuations(payment_hooks_before, payment_owner, digivolve_scope_order,
                is_pass && sel.kind != crate::selection::SelectionKind::Replacement, payment_aborted, recovery_abort);
        } else if recovery_abort {
            self.decline_pending_pay_cost();
            self.resolved_card_choice = None;
            if let Some((tail, _, _)) = self.dsl_outer_tail.take() {
                crate::dsl_cards::step::cleanup_aborted_steps(self, &tail);
            }
        } else if is_pass {
            if let Some(on_decline) = sel.on_decline {
                // Scope the cost-pay abort flag to this on_decline. Save
                // and clear on entry, restore on exit — so a NESTED decline
                // (rare: inner clause's decline fires from inside an outer
                // accept callback) doesn't leak its abort state up to the
                // outer continuation, and a stale flag from a prior decline
                // cannot suppress this one. The flag itself is set by the
                // install_select_* on_decline closures (cost-pay aborts) and
                // checked by the DSL step runner.
                let prev_aborted = std::mem::replace(&mut self.dsl_clause_aborted, false);
                on_decline(self);
                raw_aborted = self.dsl_clause_aborted;
                self.dsl_clause_aborted = prev_aborted;
            }
        } else {
            let prev_aborted = std::mem::replace(&mut self.dsl_clause_aborted, false);
            (sel.callback)(self, action_id);
            raw_aborted = self.dsl_clause_aborted;
            self.dsl_clause_aborted = prev_aborted;
        }
        if raw_continuations {
            self.dispatch_selection_continuations(raw_hooks_before, None, raw_scope_order,
                raw_declined, raw_aborted, recovery_abort);
        }
        // All typed/callback tails and selection-owned hooks have consumed
        // their publication. Restore the caller before lifecycle drains can
        // start another activation and accidentally merge this selection's
        // private bindings into that activation's continuation.
        self.dsl_resolved_tail_bindings = enclosing_tail_publication;
        if !resume_lifecycle {
            // The caller is searching payment branches on a clone. Preserve
            // queued siblings and enclosing attack/security/Option/turn state;
            // normal commit resolution will resume those after evolution.
            self.draining_deferred = self.draining_deferred.saturating_sub(1);
            self.selection_resolution_depth = self.selection_resolution_depth.saturating_sub(1);
            return Ok(());
        }
        // G-ENGINE-DECODE-ON-PLAY-BEFORE-CARRIER-LEAVES: when this selection
        // was the last nested pick of a replacement process (e.g. <Decode>'s
        // source pick, which PLAYS a Digimon), the parked replacement's commit
        // — the original event completing, e.g. the carrier leaving — is
        // still part of the same immediate-effect processing (§16-36; an
        // immediate effect's processing completes before waiting triggered
        // effects resolve). Commit it INSIDE the deferred-drain scope so
        // triggers the process raised (the played Digimon's [On Play]) wait
        // until the carrier has actually left.
        if self.pending_selection.is_none() && !self.parked_replacement.is_empty() {
            crate::replacement::try_drain_parked_replacement_with_guard(self);
        }
        self.exit_deferred_drain_and_flush();

        // Phase C §4.4: drain parked-replacement slot (if any). If the
        // resolved selection was a callback inside a replacement-process,
        // its body wrote the outcome via EffectContext::cancel_leave() etc.;
        // commit it now via commit_deferred_outcome.
        //
        // Skip when the just-run callback installed a fresh selection — that
        // path is the OUTER accept callback parking the inner select; the
        // drain belongs to whichever callback resolves WITHOUT nesting again.
        if self.pending_selection.is_none() {
            crate::replacement::try_drain_parked_replacement_with_guard(self);
        }

        if self.pending_selection.is_none() {
            self.resume_pending_pay_cost_effect();
        }

        if self.pending_selection.is_none() {
            self.resume_pending_effect_security_removal();
        }

        // If the callback parked a fresh selection, leave the drainer alone.
        // Otherwise resume — this covers both the normal post-callback case
        // and the `TriggerOrder` "continue picking the next bundle entry"
        // flow, so callers don't have to remember to drain.
        if self.pending_selection.is_none() {
            self.drain_effect_queue();
        }

        // Phase D Task 6: a deferred deletion (e.g. printed `<Save>` parked a
        // mid-OnDeletion Tamer-pick) resumes here once the parked selection
        // resolves AND the post-callback drain settled without re-parking.
        // `resume_pending_deletion` is a no-op when no deferral is parked.
        // Skip when the post-callback drain itself parked a new selection
        // (e.g. an OnAnyDeletion observer asking for a target) — the new
        // selection drives the resume of its own drain through this same
        // hook on its eventual resolution.
        if self.pending_selection.is_none() {
            self.resume_pending_deletion();
        }

        if self.pending_selection.is_none() {
            self.resume_pending_overclock_attack();
        }

        // After any post-callback draining, re-enter the security state
        // machine if a check is mid-resolve (RUST_PYTHON_PARITY §2.5j).
        // Idempotent when `security_resolution.is_none()`; safe to call
        // unconditionally. Nested selections (the callback installed a
        // further select) leave `pending_selection = Some(...)` so the
        // advance guards re-pause cleanly.
        if self.pending_selection.is_none() {
            self.advance_security_resolution();
        }
        // Phase 8 Task 2: re-enter Option dispose if the resolved selection
        // was parked inside an OptionMain body. Standard Options trash after
        // the body finishes; Delay/Link/Training hook here in Tasks 3-5.
        if self.pending_selection.is_none() {
            self.advance_pending_option();
        }
        if self.pending_selection.is_none() {
            self.resume_pending_option_placed_link();
        }
        if self.pending_selection.is_none() {
            self.finish_pending_option_placed_turn_check();
        }
        if self.pending_selection.is_none() {
            self.resume_pending_delayed_option_lifecycle();
        }
        if self.pending_selection.is_none() {
            self.resume_pending_turn_boundary();
        }
        // Parked Breeding → Main advance (user bug 2026-07-09): a breeding
        // action (HATCH / MOVE_FROM_BREEDING) whose trigger drain installed a
        // selection deferred `enter_main_phase`. Now that the selection has
        // settled (and any nested drains above did not re-park), perform the
        // advance so the turn machine never re-exposes a phantom second
        // Breeding phase. Runs BEFORE the final `check_turn_end` so a
        // negative-memory swing observed after entering Main still ends the
        // turn through the normal Main-phase path.
        if self.pending_selection.is_none() {
            self.resume_pending_enter_main();
        }
        // Some attack-time selections, especially optional pre-declare
        // replacements, park `pending_attack` before declaration commits. Once
        // the selection callback and any nested drains settle, resume the
        // attack state machine so callers using the normal action decoder do
        // not get a Main-phase mask while an attack is still pending.
        if self.pending_selection.is_none() && self.pending_attack.is_some() {
            self.advance_pending_attack();
        }
        self.selection_resolution_depth = self.selection_resolution_depth.saturating_sub(1);
        if self.pending_selection.is_none()
            && ((self.current_phase == crate::enums::GamePhase::Main && !was_attack_pending)
                || self.turn_end_check_deferred)
        {
            self.check_turn_end();
        }
        // The end of turn parked by its `[End of Your Turn]` pool continues
        // once this resolution has unwound (§6-6-2: all processing resolved),
        // after the turn-end check above, which belongs to the ending turn:
        // the same point at which an end-of-turn attack's end (below) and the
        // `EndOfTurnAction` PASS continue it, so the next turn starts the
        // same way whichever of them ends the turn. An attack declared in the
        // pool (an end-of-turn attack keyword, §16-44-2 / §16-38-2 / §16-33-2
        // / §16-34-2) holds it until the attack has ended.
        if self.pending_selection.is_none() {
            self.resume_pending_end_turn();
        }
        // §16-44-1: an end-of-turn attack that ended inside this resolution
        // lets the end of turn continue now that the resolution has unwound.
        self.settle_end_of_turn_attack();
        Ok(())
    }

    /// Post-drain Option resolution hook, invoked from
    /// `resolve_generic_selection` after the effect queue is fully drained.
    ///
    /// Only the `MainEffectDrain` phase dispatches through this hook: when an
    /// OptionMain body parks a selection, this function is re-entered after
    /// selection resolution to commit the Option's disposal (trash, or subtype
    /// branch via `dispose_option`).
    ///
    /// Other phases are pass-through:
    /// - `LinkSelectHost`: host-select unwind happens in the
    ///   `install_link_host_selection` callback directly (calls
    ///   `attach_linked_card`). The arm here exists only to prevent silent
    ///   drops if a future path accidentally routes through advance.
    /// - `Disposing`: populated by Task 6 (WhenWouldBeTrashed replacement
    ///   window for Option self-trash).
    /// - `Done`: terminal.
    fn advance_pending_option(&mut self) {
        if !self.effect_queue.is_empty() {
            return;
        }
        let Some(pending) = self.pending_option.as_ref() else {
            // The body CLAIMED `pending_option` (`place_self_under_permanent`,
            // `add_this_option_to_hand`, a link plug-in) while a selection was
            // parked. The board-wide OnUseOption observers are still owed —
            // fire them now that the claimed body has finished.
            // (`resolve_generic_selection`'s tail owns `check_turn_end`
            // here, exactly as it did when this arm returned early before.)
            if self.on_use_option_armed.is_some() {
                self.fire_on_use_option_observers();
            }
            return;
        };
        match pending.resolution_phase {
            crate::selection::OptionResolutionPhase::MainEffectDrain => {
                // The body's selection chain has cleared: fire the armed
                // board-wide OnUseOption observers (DCGO stacks them and runs
                // the body inline; BT3-096 Q&A — "after activating the used
                // Option card's [Main] effect"). A parked observer prompt
                // resumes into the `OnUseOptionDrain` arm below.
                if self.on_use_option_armed.is_some() {
                    self.fire_on_use_option_observers();
                    if self.pending_selection.is_some() {
                        return;
                    }
                }
                self.finish_option_after_body();
            }
            crate::selection::OptionResolutionPhase::OnUseOptionDrain => {
                // An OnUseOption observer's prompt (e.g. Mimi's optional
                // suspend-cost gate) has resolved — continue into arts /
                // disposal exactly as the synchronous path does.
                self.finish_option_after_body();
            }
            crate::selection::OptionResolutionPhase::ArtsSelectTarget => {
                // Arts selection callbacks finish the flow directly.
            }
            crate::selection::OptionResolutionPhase::LinkSelectHost => {
                // Unwind happens in install_link_host_selection's callback
                // (calls attach_linked_card directly). This arm exists to
                // prevent silent drops if routing drifts; the normal flow
                // doesn't reach here.
            }
            crate::selection::OptionResolutionPhase::Disposing => {
                // Task 6: an optional `WhenWouldBeTrashed` replacement
                // installed a PendingSelection during `dispose_option`'s
                // Standard arm. Now that the selection has resolved, the
                // accept-side callback wrote the outcome into
                // `replacement_pending_outcome` (None if declined — meaning
                // the original trash should proceed). Take the parked
                // pending_option back and commit the outcome via the
                // shared helper, then cleanup and advance the turn state.
                let pending = self
                    .pending_option
                    .take()
                    .expect("parked by dispose_option");
                let outcome = self
                    .replacement_pending_outcome
                    .take()
                    .unwrap_or(crate::replacement::ReplacementOutcome::None);
                self.commit_option_trash_outcome(pending, outcome);
                self.check_turn_end();
            }
            crate::selection::OptionResolutionPhase::Done => {
                // Terminal; no-op.
            }
        }
    }

    /// Fire the board-wide `OnUseOption` observers ("when a player uses an
    /// Option card" — BT3-096 Mimi Tachikawa, BT25-091 Monica Simmons) for
    /// the Option use armed by `use_option_from`, AFTER the Option's own body
    /// has fully resolved. DCGO `UseOptionClass.UseOption` STACKS the
    /// `OnUseOption` skill infos (`StackSkillInfos` → `PutStackedSkill`) and
    /// runs `OptionSkill` inline, so the stacked observers resolve once the
    /// body is done; the official BT3-096 Q&A: "It can be activated after
    /// activating the used Option card's [Main] effect."
    ///
    /// Consumes `on_use_option_armed` (exactly-once across the synchronous
    /// and selection-resume paths) and moves a still-present `pending_option`
    /// into `OnUseOptionDrain` so `advance_pending_option` does not re-enter
    /// the `MainEffectDrain` arm after an observer's prompt resolves.
    pub(crate) fn fire_on_use_option_observers(&mut self) {
        let Some((player, card)) = self.on_use_option_armed.take() else {
            return;
        };
        if let Some(p) = self.pending_option.as_mut() {
            p.resolution_phase = crate::selection::OptionResolutionPhase::OnUseOptionDrain;
        }
        // One board-wide scan (both battle areas) carrying the using player
        // and the used card, so an observer can gate on "when YOU use [TS]
        // trait Option cards" (`event_target_owner: you` +
        // `event_card_trait_has: TS`, BT25-091) — DCGO
        // `CanTriggerWhenOwnerUseOption(hashtable, OptionTrigger, ..)` reads
        // the same two facts off its hashtable. The used card is still the
        // in-flight `pending_option` (or already linked / placed), which the
        // handle resolvers now see. G-ENGINE-ON-USE-OPTION-EVENT-CARD.
        self.enqueue_triggered(
            EffectTiming::OnUseOption,
            TriggerSource::OptionUsed { player, card },
        );
        self.drain_effect_queue();
    }

    /// Dispose the used Option as soon as its `[Main]` (`OptionMain`) body
    /// has fully resolved — BEFORE the rules check and the triggered effects
    /// that body caused.
    ///
    /// §9-1-5 (Ver. 4.3): "A used Option card is immediately trashed as
    /// pending processing as soon as the timing when its 1st [Main] effect
    /// has been resolved, unless that Option card is considered to be placed
    /// in an area. Other effects and rule checks don't interrupt the period
    /// between [Main] effect activation and trashing." The trash is therefore
    /// not one of its user's orderable items: no `TriggerOrder` is offered,
    /// whoever's triggers are pending (this reverses the 18-1-2 reading of
    /// `G-ENGINE-OPTION-TRASH-TURN-PLAYER-ORDER`;
    /// F-ENGINE-EFFECT-USED-OPTION-MAIN-IS-ORDERABLE). DCGO agrees
    /// (`CardController.cs` `UseOptionClass.UseOption`): `AddTrashCard(card)`
    /// runs straight after the `OptionSkill` resolution, while the triggers
    /// stacked during the body resolve only after `UseOption` returns —
    /// including the `OnUseOption` observers it stacked before the body,
    /// which is why those are ENQUEUED here (not drained) and so resolve after
    /// the disposal too.
    ///
    /// No-op unless `option_body_pending` is set, a `MainEffectDrain`
    /// `pending_option` is in flight, no `OptionMain` entry for it is still
    /// queued, and no selection is parked. G-ENGINE-OPTION-TRASH-AFTER-TRIGGERED-EFFECTS.
    pub(crate) fn complete_option_body_if_done(&mut self) {
        if !self.option_body_pending || self.pending_selection.is_some() {
            return;
        }
        let Some(pending) = self.pending_option.as_ref() else {
            // The body CLAIMED the card (placed it under a Digimon, added it
            // to hand, linked it). Nothing to dispose; the observers are
            // still owed.
            self.option_body_pending = false;
            if let Some((player, card)) = self.on_use_option_armed.take() {
                self.enqueue_triggered(
                    EffectTiming::OnUseOption,
                    TriggerSource::OptionUsed { player, card },
                );
            }
            return;
        };
        if pending.resolution_phase != crate::selection::OptionResolutionPhase::MainEffectDrain {
            return;
        }
        // §9-1-5 "as soon as the timing when its 1st [Main] effect has been
        // resolved": the FIRST body entry decides, not the last -- an Option
        // with two `[Main]` effects is trashed after the first; the second
        // still resolves afterwards, as the pending effect of a card in the
        // trash (§9-1-4 keeps the card out of every area only during the 1st).
        // A body that never went through the queue (no `OptionMain` effect: a
        // placed Delay / Training Option, a TS Option with no [Main]) has
        // nothing to wait for.
        let card = pending.card.handle();
        if !self.option_first_main_resolved
            && self
                .effect_queue
                .iter()
                .any(|q| q.timing == EffectTiming::OptionMain && q.source_card == card)
        {
            return;
        }
        if let Some((player, used)) = self.on_use_option_armed.take() {
            self.enqueue_triggered(
                EffectTiming::OnUseOption,
                TriggerSource::OptionUsed { player, card: used },
            );
        }
        if self.pending_option_can_arts_digivolve() && self.install_arts_digivolve_selection() {
            self.option_body_pending = false;
            return;
        }
        self.option_body_pending = false;
        self.dispose_option();
    }

    /// Index of the queued `OptionMain` body of the Option currently being
    /// used (`pending_option`), while it has not run yet. `None` once the body
    /// has been popped, or when no Option use is in flight.
    ///
    /// The drain gives that entry absolute priority — see the call site in
    /// `drain_effect_queue_inner` for the rules citation
    /// (G-ENGINE-USED-OPTION-BODY-VS-PENDING-SIBLING-TRIGGER).
    fn queued_option_main_index(&self) -> Option<usize> {
        let card = self.pending_option.as_ref()?.card.handle();
        self.effect_queue
            .iter()
            .position(|q| q.timing == EffectTiming::OptionMain && q.source_card == card)
    }

    /// Shared post-body tail of an Option use: offer <Arts Digivolve>, then
    /// dispose per subtype (trash / park as Delay / Link host-select /
    /// Training). Reached from `advance_pending_option` once the body AND the
    /// OnUseOption observers have drained.
    fn finish_option_after_body(&mut self) {
        // Dispatch on the card's subtype flags. Standard → trash;
        // Delay → park on field (Task 3). Link / Training land in
        // Tasks 4-5 via the same dispatcher.
        if self.pending_option_can_arts_digivolve() && self.install_arts_digivolve_selection() {
            return;
        }
        self.dispose_option();
        if self.pending_selection.is_none() {
            self.check_turn_end();
        }
    }
}

/// Match an effect's timing + legacy bool flags against the triggering
/// timing. Mirrors the filter the legacy `fire_*` loops applied.
fn timing_flag_matches(effect: &crate::effect::Effect, timing: EffectTiming) -> bool {
    match timing {
        EffectTiming::OnPlay => effect.on_play,
        EffectTiming::OnAttack => effect.on_attack,
        EffectTiming::OnDeletion => effect.on_deletion,
        _ => effect.timing == timing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::debug_runner::{make_test_card, DebugRunner};

    /// Far chain-depth backstop. §18-3-2 (Comprehensive Rules Ver. 4.3): "If
    /// an infinite loop occurs and neither player has the ability to stop it,
    /// that game ends in a draw." A chain that has resolved `MAX_CHAIN_DEPTH`
    /// entries with no player decision is treated as such a loop: the next
    /// drain step emits `GameEvent::InfiniteLoop` and ends the game in a draw.
    /// (This test used to assert the opposite -- a SILENT clear of the queue
    /// with the game going on, gap G-ENGINE-INFINITE-LOOP-SILENTLY-CLEARED,
    /// which no rule allows.)
    #[test]
    fn chain_depth_backstop_ends_in_an_infinite_loop_draw() {
        let mut r = DebugRunner::builder()
            .add_card(make_test_card("TEST-006", "TestSix"))
            .start();
        r.place_on_field(0, "TEST-006", Some(0));

        // Simulate having just finished MAX_CHAIN_DEPTH chained resolutions
        // with no decision in between.
        r.game.effect_chain_depth = MAX_CHAIN_DEPTH;

        // Enqueue a fresh mandatory trigger; single-bundle, would normally
        // auto-fire. Past the backstop the game ends instead.
        r.game.enqueue_triggered(
            EffectTiming::EndOfYourTurn,
            TriggerSource::PlayerBattleArea(0),
        );
        let memory_before = r.game.memory;
        let cp = r.game.events.len();

        r.game.drain_effect_queue();

        let events = &r.game.events[cp..];
        let loop_at = events
            .iter()
            .position(|e| {
                matches!(
                    e,
                    crate::events::GameEvent::InfiniteLoop { backstop: true, .. }
                )
            })
            .unwrap_or_else(|| panic!("an InfiniteLoop event: {events:?}"));
        let over_at = events
            .iter()
            .position(|e| {
                matches!(
                    e,
                    crate::events::GameEvent::GameOver {
                        winner: None,
                        reason: crate::game::TerminalOutcomeReason::InfiniteLoopDraw,
                        ..
                    }
                )
            })
            .unwrap_or_else(|| panic!("a GameOver draw: {events:?}"));
        assert!(loop_at < over_at, "the loop event precedes the GameOver");
        assert!(r.game.game_over);
        assert_eq!(r.game.winner, None, "§18-3-2: the game is a draw");
        assert_eq!(
            r.game.terminal_outcome_reason,
            Some(crate::game::TerminalOutcomeReason::InfiniteLoopDraw)
        );
        assert!(r.game.pending_selection.is_none());
        assert_eq!(
            r.game.memory, memory_before,
            "the effect past the backstop must not have fired"
        );
    }

    /// Stable intra-bundle ordering: when the turn player has multiple
    /// permanents each with one mandatory trigger, the bundle entries appear
    /// in battle_area order. Verified by inspecting `effect_queue` before
    /// the drainer consumes it.
    #[test]
    fn bundle_preserves_battle_area_order() {
        let mut r = DebugRunner::builder()
            .add_card(make_test_card("TEST-006", "TestSix"))
            .add_card(make_test_card("TEST-008", "TestEight"))
            .start();
        let _h0 = r.place_on_field(0, "TEST-006", Some(0));
        let _h1 = r.place_on_field(0, "TEST-008", Some(0));
        let _h2 = r.place_on_field(0, "TEST-006", Some(0));

        r.game.enqueue_triggered(
            EffectTiming::EndOfYourTurn,
            TriggerSource::PlayerBattleArea(0),
        );

        assert_eq!(r.game.effect_queue.len(), 3);
        assert_eq!(
            r.game.effect_queue[0].card_id, "TEST-006",
            "first slot of battle_area comes first"
        );
        assert_eq!(r.game.effect_queue[1].card_id, "TEST-008");
        assert_eq!(r.game.effect_queue[2].card_id, "TEST-006");
    }
}
