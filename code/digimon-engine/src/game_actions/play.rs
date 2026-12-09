//! Play / put-into-play operations (Tier 2) — `impl Game`, split by mechanic.

#![allow(unused_imports)]
use super::*;
use crate::card_data::*;
use crate::card_source::*;
use crate::combat::*;
use crate::digixros::*;
use crate::effect::*;
use crate::effect_context::*;
use crate::enums::*;
use crate::game::*;
use crate::modifiers::*;
use crate::permanent::*;
use crate::player::*;
use crate::replacement::*;
use crate::rules::*;
use crate::scheduled_effects::*;
use crate::selection::*;
use crate::token_registry::*;
use crate::trigger_context::*;
use rand::seq::SliceRandom;

impl Game {
    /// Card-aware PLAY prohibition across origin zones and costs. The controller
    /// is the native actor or causing effect controller, not the destination.
    /// Consult printed DP, never battle-area DP modifiers.
    pub(crate) fn card_data_play_is_prohibited(&self, controller: PlayerId, data: &CardData) -> bool {
        // A DUAL card prints "Can't play to the field." in place of a play
        // cost: it is digivolved with its Digimon information or used with its
        // Option information (CR 4-6-2), never played. DCGO
        // `CanPlayAsNewPermanent` requires `isPlayOption || !IsOption`, and a
        // DUAL's kinds contain Option. Game audit 2026-11-11: effects played
        // DUAL cards (Ceresmon BT26-032 via Sirenmon BT25-039, Jupitermon
        // BT26-033 via Minervamon BT24-041, ...) 149 times in 612 games.
        if data.card_kind == CardKind::Dual {
            return true;
        }
        // CR 7-1-1: playing places "a new card with a play cost" onto the
        // field. A Digi-Egg (hatched, never played) and an Option (used with
        // its use cost) have none. DCGO `CanPlayAsNewPermanent` requires
        // `HasPlayCost`. Rose Rave audit 2026-11-11: Rosemon BT26-049 could
        // play a Digi-Egg from hand, Crowmon BT26-076 / Pinamon BT26-005
        // offered Options and Eggs as "play from trash" picks.
        if matches!(data.card_kind, CardKind::DigiEgg | CardKind::Option) {
            return true;
        }
        if !matches!(data.card_kind, CardKind::Digimon | CardKind::Dual | CardKind::Token | CardKind::DigiEgg) {
            return false;
        }
        let Some(dp) = data.digimon_dp() else { return false; };
        self.modifiers.player_max_modifier_value(controller, ModifierType::CannotPlayDigimonWithDPAtMost)
            .is_some_and(|ceiling| i64::from(dp) <= i64::from(ceiling))
    }

    pub(crate) fn card_play_is_prohibited(&self, controller: PlayerId, card: &CardSource) -> bool {
        self.card_data.get(card.data_index)
            .is_none_or(|data| self.card_data_play_is_prohibited(controller, data))
    }

    /// Effect-play locks restrict the causing effect's controller, regardless of
    /// which player chooses the card, owns it, or receives the new permanent.
    /// Direct Game API callers without an executing effect retain the convention
    /// that the destination player is also the acting player. EffectContext callers
    /// explicitly scope their controller before reaching this gate.
    pub(crate) fn effect_play_is_prohibited(&self, destination: PlayerId, kind: CardKind) -> bool {
        let controller = self.effect_source_player.unwrap_or(destination);
        let modifier = match kind {
            CardKind::Digimon | CardKind::Dual | CardKind::Token => {
                ModifierType::CannotPlayDigimonByEffect
            }
            CardKind::Tamer => ModifierType::CannotPlayTamerByEffect,
            _ => return false,
        };
        self.modifiers.player_has(controller, modifier)
    }

    /// Play a card from hand to field for a player, paying the printed cost.
    ///
    /// Delegates to [`Self::play_from_hand_with_cost`] with
    /// `CostDelta::Reduce(0)` (pay the printed cost verbatim) and
    /// `PlaySource::ByHand` (standard player-action play).
    ///
    /// Does NOT call `check_turn_end`. Callers that want to end the turn when
    /// memory goes negative after OnPlay effects resolve should invoke
    /// `check_turn_end` explicitly.
    pub fn play_from_hand(&mut self, player_id: PlayerId, hand_index: usize) -> Option<usize> {
        self.play_from_hand_with_cost(
            player_id,
            hand_index,
            crate::enums::CostDelta::Reduce(0),
            PlaySource::ByHand,
        )
    }

    /// Generalization of `play_from_hand` — computes memory cost via the given
    /// `CostDelta` and plays the card. The caller's `CostDelta::Reduce(0)` is
    /// equivalent to paying the printed cost.
    ///
    /// Flow (matches Python):
    /// 1. Validate hand index and field capacity.
    /// 2. Read the card's printed play cost from `card_data`.
    /// 3. Resolve the requested cost against restrictions on play-cost reductions.
    /// 4. Call `pay_memory(effective_cost)`; if unaffordable, abort with `None`
    ///    and leave state unchanged.
    /// 5. Remove the card from hand, create a Permanent on the field.
    /// 6. Fire `OnPlay` effects via the registry.
    ///
    /// Returns `Some(field_index)` on success, `None` if the hand index is
    /// invalid, the battle area is full, or memory is insufficient.
    ///
    /// Does NOT call `check_turn_end`. Callers that want to end the turn when
    /// memory goes negative after OnPlay effects resolve should invoke
    /// `check_turn_end` explicitly.
    pub fn play_from_hand_with_cost(
        &mut self,
        player_id: PlayerId,
        hand_index: usize,
        cost_delta: crate::enums::CostDelta,
        source: PlaySource,
    ) -> Option<usize> {
        if self.game_over {
            return None;
        }
        // §18-3: a player's play is a decision; the loop watch starts over.
        if matches!(source, PlaySource::ByHand) {
            self.reset_loop_watch();
            self.note_turn_action();
        }
        self.play_from_hand_with_cost_result(player_id, hand_index, cost_delta, source, true)
            .into_option()
    }

    /// Play a card from `player`'s trash to field, paying the printed cost.
    ///
    /// Delegates to [`Self::play_from_trash_with_cost`] with
    /// `CostDelta::Reduce(0)` (pay the printed cost verbatim) and
    /// `PlaySource::ByEffect` (trash plays are always effect-driven).
    ///
    /// Does NOT call `check_turn_end`. Callers that want to end the turn when
    /// memory goes negative after OnPlay effects resolve should invoke
    /// `check_turn_end` explicitly.
    pub fn play_from_trash(&mut self, player_id: PlayerId, trash_index: usize) -> Option<usize> {
        self.play_from_trash_with_cost(
            player_id,
            trash_index,
            crate::enums::CostDelta::Reduce(0),
            PlaySource::ByEffect,
        )
    }

    /// Play a card from `player`'s trash. Like `play_from_hand_with_cost` but
    /// reads and removes from `player.trash`. Returns `Some(field_index)` on
    /// success, `None` if trash_index is invalid, battle area full, or memory
    /// insufficient.
    ///
    /// Does NOT call `check_turn_end`. Callers that want to end the turn when
    /// memory goes negative after OnPlay effects resolve should invoke
    /// `check_turn_end` explicitly.
    pub fn play_from_trash_with_cost(
        &mut self,
        player_id: PlayerId,
        trash_index: usize,
        cost_delta: crate::enums::CostDelta,
        source: PlaySource,
    ) -> Option<usize> {
        self.play_from_trash_with_cost_suppress(player_id, trash_index, cost_delta, source, false)
    }

    /// Whether the `CannotPlayFromTrash` lock on `effect_controller` covers an
    /// effect of theirs playing a card of `kind` from a trash. The lock's only
    /// producer is Gallantmon (BT23-014), printed "THEIR EFFECTS can't play
    /// Digimon or Tamers from the trash"; DCGO installs a `CanNotPutFieldClass`
    /// whose card condition is "in ANY trash and `IsDigimon || IsTamer`" and
    /// whose effect condition is `EffectSourceCard.Owner == card.Owner.Enemy`
    /// (BT23_014.cs:46-58), i.e. it binds the locked player's EFFECTS, wherever
    /// the played card lies. So `effect_controller` is the controller of the
    /// playing effect, never the owner of the trash being played from: the
    /// locked player's effect playing from the OTHER player's trash (Dragomon
    /// (EX5-060): "Your opponent plays ... from their trash") is refused, and
    /// Gallantmon's controller's effect playing from the locked player's trash
    /// is allowed.
    ///
    /// Covers Digimon, Tamers and DUAL cards (a DUAL's card kinds include
    /// Digimon and are fixed, so DCGO `IsDigimon` is always true for it:
    /// `CardKinds => _cEntity_Base.cardKind`, CardSource.cs:3606, `IsDigimon`,
    /// CardSource.cs:3519) and never an Option USE (CR 4.3 9-1-1: using is not
    /// playing, 7-1-1) nor a Digi-Egg. No card in the pool plays a Digi-Egg from
    /// a trash (cards.json effect-text search; BT26-005's revive excludes
    /// Digi-Eggs), so the Digi-Egg exclusion has no driver and is DCGO-derived.
    pub(crate) fn trash_play_lock_applies(
        &self,
        effect_controller: PlayerId,
        kind: CardKind,
    ) -> bool {
        matches!(kind, CardKind::Digimon | CardKind::Tamer | CardKind::Dual)
            && self
                .modifiers
                .player_has(effect_controller, ModifierType::CannotPlayFromTrash)
    }

    /// Why `player_id` can't play the card at `trash_index` of their trash
    /// right now, or `None` if nothing stops it before the cost is computed:
    /// the checks [`Self::play_from_trash_with_cost_suppress`] makes before
    /// it moves the card. Read-only, so a caller whose play did not happen
    /// can report the reason instead of silently doing nothing.
    pub(crate) fn trash_play_refusal(
        &self,
        player_id: PlayerId,
        trash_index: usize,
        source: PlaySource,
    ) -> Option<&'static str> {
        self.trash_play_refusal_inner(player_id, trash_index, source, false)
    }

    pub(crate) fn trash_play_refusal_inner(
        &self,
        player_id: PlayerId,
        trash_index: usize,
        source: PlaySource,
        bypass_trash_lock: bool,
    ) -> Option<&'static str> {
        let player = self.player(player_id);
        let Some(card) = player.trash.get(trash_index) else {
            return Some("the card is no longer in the trash");
        };
        // The playing effect's controller: `player_id` is the player whose
        // trash is played from and whose field receives the card, which is
        // not the effect's controller when the effect makes the OPPONENT play
        // from their own trash (EX5-060).
        let controller = if source == PlaySource::ByEffect {
            self.effect_source_player.unwrap_or(player_id)
        } else {
            player_id
        };
        if !bypass_trash_lock
            && self.trash_play_lock_applies(controller, card.card_kind(&self.card_data))
        {
            return Some("playing Digimon or Tamers from the trash is prohibited");
        }
        if player.battle_area.len() >= self.rules.field_slots as usize {
            return Some("the battle area is full");
        }
        if source == PlaySource::ByEffect
            && self.effect_play_is_prohibited(player_id, card.card_kind(&self.card_data))
        {
            return Some("playing this kind of card by effects is prohibited");
        }
        if self.card_play_is_prohibited(controller, card) {
            return Some("playing this card is prohibited");
        }
        None
    }

    /// As [`Self::play_from_trash_with_cost`], but threads a `suppress_on_play`
    /// flag (PUPPETS-G030). When `true`, the just-played permanent's own
    /// `[On Play]` effects are skipped for this play event only. Used by
    /// BT5-106's [Security] clause.
    pub fn play_from_trash_with_cost_suppress(
        &mut self,
        player_id: PlayerId,
        trash_index: usize,
        cost_delta: crate::enums::CostDelta,
        source: PlaySource,
        suppress_on_play: bool,
    ) -> Option<usize> {
        self.play_from_trash_with_cost_result_suppress(
            player_id,
            trash_index,
            cost_delta,
            source,
            suppress_on_play,
        )
        .into_option()
    }

    /// As [`Self::play_from_trash_with_cost_suppress`], but keeps the three
    /// outcomes apart: `Played`, `Pending` (the play parked on a decision --
    /// a cost-reduction prompt, a would-play window, a DigiXros pick -- and
    /// its own resume frame finishes it), or `Failed` (refused before the card
    /// moved, see [`Self::trash_play_refusal`], or rolled back to the trash).
    pub(crate) fn play_from_trash_with_cost_result_suppress(
        &mut self,
        player_id: PlayerId,
        trash_index: usize,
        cost_delta: crate::enums::CostDelta,
        source: PlaySource,
        suppress_on_play: bool,
    ) -> PlayFromHandCostResult {
        self.play_from_trash_with_cost_result_inner(
            player_id,
            trash_index,
            cost_delta,
            source,
            suppress_on_play,
            false,
        )
    }

    pub(crate) fn play_from_trash_with_cost_result_inner(
        &mut self,
        player_id: PlayerId,
        trash_index: usize,
        cost_delta: crate::enums::CostDelta,
        source: PlaySource,
        suppress_on_play: bool,
        bypass_trash_lock: bool,
    ) -> PlayFromHandCostResult {
        if self
            .trash_play_refusal_inner(player_id, trash_index, source, bypass_trash_lock)
            .is_some()
        {
            return PlayFromHandCostResult::Failed;
        }

        let card = self.player_mut(player_id).trash.remove(trash_index);
        self.player_mut(player_id).put_in_hand(card);
        let hand_index = self.player(player_id).hand.len() - 1;

        match self.play_from_hand_with_cost_result_from_origin_suppress(
            player_id,
            hand_index,
            cost_delta,
            source,
            false,
            PendingWouldPlayOrigin::Trash { index: trash_index },
            suppress_on_play,
        ) {
            PlayFromHandCostResult::Failed => {
                let card = self
                    .player_mut(player_id)
                    .hand
                    .pop()
                    .expect("invariant: card was just pushed to hand");
                self.player_mut(player_id).insert_in_trash(trash_index, card);
                PlayFromHandCostResult::Failed
            }
            other => other,
        }
    }

    /// Fire OnPlay effects for the permanent at `(player, field_index)`.
    /// Called by play_from_hand; can also be called directly by tests.
    ///
    /// Thin wrapper over the effect-queue drainer. Single-trigger cases fire
    /// in one step exactly like the old atomic loop; multi-trigger cases
    /// park on a `TriggerOrder` selection for the controller to order.
    pub fn fire_on_play(&mut self, player_id: PlayerId, field_index: usize) {
        if field_index >= self.players[player_id as usize].battle_area.len() {
            return;
        }
        let handle = PermanentHandle {
            player: player_id,
            index: field_index as u8,
        };
        self.enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(handle));
        // See G-DSL-OUTER-TAIL-NESTED-PARK fix note in
        // `fire_on_link_after_option_placed`.
        self.maybe_drain_effect_queue();
    }

    /// Fire the full play-event trigger bundle for the permanent at
    /// `(player_id, field_index)`: the played card's own `[On Play]`
    /// (timing `OnPlay`), plus the broadcast observers `OnEnterFieldAnyone`
    /// (anyone-reactive) and `OnAllyPlayed` (own-ally-reactive).
    ///
    /// All three trigger sources are enqueued BEFORE the queue drains —
    /// the helper wraps the four engine calls in
    /// `enter_deferred_drain()` / `exit_deferred_drain_and_flush()` so the
    /// played card's `[On Play]` and any observer `[All Turns]` triggers
    /// share a single drain. When the resulting bundle has ≥2 triggers
    /// for the active chooser, the drainer surfaces a `TriggerOrder`
    /// selection — restoring DCGO-aligned simultaneous-trigger ordering
    /// that the previous inline-`fire_on_play`-then-enqueue-observers
    /// pattern broke (the inline `fire_on_play` drained immediately,
    /// leaving observers in a follow-up drain that could not be reordered
    /// against the played card's own `[On Play]`).
    ///
    /// `suppress_on_play: true` skips ONLY the played card's own `[On Play]`
    /// broadcast — used by BT5-106's `[Security]` clause per
    /// PUPPETS-G030. Observer broadcasts (`OnEnterFieldAnyone` /
    /// `OnAllyPlayed`) are always enqueued.
    ///
    /// Also folds in the post-broadcast `mark_until_condition_dirty()` +
    /// `reevaluate_until_condition_modifiers_if_dirty()` calls every
    /// play-event call site needs; the helper is the single source of
    /// truth for "I just played a Digimon — fire all the play-event
    /// triggers and finalize state."
    pub fn fire_play_event_triggers(
        &mut self,
        player_id: PlayerId,
        field_index: usize,
        effect_initiated: bool,
        suppress_on_play: bool,
    ) {
        if field_index >= self.players[player_id as usize].battle_area.len() {
            return;
        }
        let entered = PermanentHandle {
            player: player_id,
            index: field_index as u8,
        };
        let entered_card = self.players[player_id as usize].battle_area[field_index]
            .top_card()
            .handle();

        // Tick declarative effects BEFORE checking [On Play] suppression or
        // enqueueing [On Play] triggers so continuous protections (Q28
        // Gankoomon X) and continuous [On Play] locks (EX8-029 Aegisdramon)
        // materialize onto the newly played permanent first.
        self.tick_declarative_effects();
        let suppressor = self.on_play_suppressor.take();
        let suppress_on_play = if suppress_on_play {
            match suppressor {
                Some((sp, sk)) => !self.permanent_is_unaffected_by_effect(entered, sp, sk),
                // No recorded suppressor (raw-rust / legacy callers):
                // preserve the unconditional skip.
                None => true,
            }
        } else {
            false
        };
        self.enter_deferred_drain();
        if !suppress_on_play {
            // `fire_on_play` uses `maybe_drain_effect_queue` internally,
            // which no-ops while `draining_deferred > 0` — so OnPlay
            // triggers enqueue but don't drain until the outer
            // `exit_deferred_drain_and_flush` below.
            //
            // Expose the effect-driven play source to the OnPlay trigger
            // context so a `played_by_effect` predicate can gate "if played
            // by an effect, …" (BT25-080). The flag is consumed when the
            // `Permanent` OnPlay trigger context is built; clear it right
            // after enqueue so no later trigger inherits it.
            self.pending_play_effect_initiated = effect_initiated;
            self.fire_on_play(player_id, field_index);
            self.pending_play_effect_initiated = false;
        }
        self.enqueue_triggered(
            EffectTiming::OnEnterFieldAnyone,
            TriggerSource::EnteredField {
                player: player_id,
                permanent: entered,
                card: entered_card,
                effect_initiated,
            },
        );
        self.enqueue_triggered(
            EffectTiming::OnAllyPlayed,
            TriggerSource::EnteredField {
                player: player_id,
                permanent: entered,
                card: entered_card,
                effect_initiated,
            },
        );
        self.exit_deferred_drain_and_flush();
        self.mark_until_condition_dirty();
        self.reevaluate_until_condition_modifiers_if_dirty();
    }

    /// Enqueue one explicitly simultaneous play event after all physical entries.
    pub(crate) fn fire_simultaneous_play_event_triggers(
        &mut self, entries: &[(PlayerId, u64, bool, bool, Option<(PlayerId, EffectSourceKind)>)],
    ) {
        self.enter_deferred_drain();
        let first = self.effect_queue.len();
        let previous_suppressor = self.on_play_suppressor.take();
        for &(player, identity, by_effect, suppress, suppressor) in entries {
            let Some(index) = self.player(player).battle_area.iter().position(|p| p.battle_identity == Some(identity)) else { continue; };
            self.on_play_suppressor = suppressor;
            self.fire_play_event_triggers(player, index, by_effect, suppress);
        }
        self.on_play_suppressor = previous_suppressor;
        self.collapse_simultaneous_play_event_batch(first);
        self.exit_deferred_drain_and_flush();
    }

    /// Activate a `[Main]` effect on the card at `player_id`'s hand slot
    /// `hand_index`. Returns `true` if a matching effect fired, `false` if no
    /// `EffectTiming::MainFromHand`/`OptionMain` effect on the card was legal.
    ///
    /// Consumes `HAND_EFFECT` action bits (30-59) that the mask emits. Memory
    /// cost, card movement, and any side effects are handled inside the
    /// effect's `process` closure — mirroring Python's
    /// `_execute_hand_main_effect`. First-match-wins: once an effect fires we
    /// stop iterating, matching the mask's own first-match-wins emission.
    ///
    /// Hand/Trash per-turn activation counters (§4.5c-residual 🟡) are not
    /// tracked here; see docs/RUST_PYTHON_PARITY.md §4.5c.
    pub fn activate_hand_main(&mut self, player_id: PlayerId, hand_index: usize) -> bool {
        // §1-2-2: a finished game accepts no action.
        if self.game_over {
            return false;
        }
        let (card_id, handle, card_kind) = {
            let player = match self.players.get(player_id as usize) {
                Some(p) => p,
                None => return false,
            };
            let card = match player.hand.get(hand_index) {
                Some(c) => c,
                None => return false,
            };
            (
                card.card_id(&self.card_data).to_string(),
                card.handle(),
                card.card_kind(&self.card_data),
            )
        };

        // Use `effects_for_card` rather than the raw registry so that
        // keyword-derived auto-installed effects are visible here. The
        // action mask uses the same accessor — without this, the mask
        // could emit a Hand [Main] bit for an auto-installed keyword
        // that this dispatcher could not honor.
        let effects = match self.effects_for_card(&card_id, handle) {
            Some(e) => e,
            None => return false,
        };

        let main_timing_matches = |timing: EffectTiming| {
            timing == EffectTiming::MainFromHand
                || (matches!(card_kind, CardKind::Option | CardKind::Dual)
                    && timing == EffectTiming::OptionMain)
        };

        for effect in effects.iter() {
            if !main_timing_matches(effect.timing) {
                continue;
            }
            if let Some(cond) = &effect.condition {
                let ctx = EffectReadContext::new(self, handle, None, player_id);
                if !cond(&ctx) {
                    continue;
                }
            }
            if let Some(process) = &effect.process {
                // One effect: triggers it causes wait until it has finished
                // (§15-8-3-2). G-ENGINE-INLINE-DRAIN-SIBLING-TRIGGERS.
                self.enter_deferred_drain();
                let mut ctx = EffectContext::new(self, handle, None, player_id);
                process(&mut ctx);
                self.exit_deferred_drain_and_flush();
            }
            return true;
        }
        false
    }

    /// Activate a `[Main]` effect on the permanent at `player_id`'s battle-area
    /// slot `field_index`. Returns `true` if a matching effect fired.
    ///
    /// Consumes `FIELD_EFFECT` bits at sub-slot `FIELD_EFFECT_SLOT_FOR_MAIN`
    /// (per-permanent base + 2). Walks the digivolution stack bottom-up,
    /// applying the inherited-vs-top filter used by
    /// [`Game::source_dp_contribution`] so a given Field [Main] effect only
    /// fires on the same source/position the mask emitted from. Honors OPT via
    /// [`Permanent::activation_count`] and records activation on success so a
    /// subsequent mask rebuild sees the bit suppressed.
    ///
    /// Mirrors Python's `_execute_field_main_effect`.
    pub fn activate_field_main(&mut self, player_id: PlayerId, field_index: usize) -> bool {
        // §1-2-2: a finished game accepts no action.
        if self.game_over {
            return false;
        }
        // Phase F Task 6 — breeding-area Training dispatch.
        //
        // `field_index == BREEDING_TARGET (=14)` routes to the breeding-area
        // path. The mask only emits this bit for `<Training>`-bearing
        // breeding-area carriers (RULES_CONTEXT 16-41 — only Training
        // activates from breeding); the dispatcher here independently
        // re-checks the gate (printed Training keyword on top + carrier not
        // suspended) and runs only the `<Training>` effect (filtered by
        // `effect.name == "<Training>"`) so a stale or hand-rolled
        // `MainOnField` on the same card cannot leak through.
        if field_index == crate::action::space::BREEDING_TARGET as usize {
            self.clear_main_declare_parks();
            return self.activate_breeding_main_training(player_id);
        }

        // PUPPETS-G009 — standard `<Delay>` `[Main]`-phase activation. A
        // parked `DelayTrigger::MainPhaseActivated` Option whose placing turn
        // has passed is activated by trashing it as the cost and running its
        // stored `<Delay>` body. Dispatched before the ordinary `MainOnField`
        // scan because the Delay body lives at `EffectTiming::DelayEffect`,
        // not `MainOnField`.
        let delay_handle = PermanentHandle {
            player: player_id,
            index: field_index as u8,
        };
        if self.delayed_option_main_activation_available(delay_handle) {
            self.clear_main_declare_parks();
            return self.activate_delayed_option_main(delay_handle);
        }

        if self.players.get(player_id as usize).is_none() {
            return false;
        }
        // The ONE match the mask emitted and `explain_action` labelled
        // (`main_effect_select::field_main_match`: first match across the
        // stack with the inherited/OPT/guard/condition/activation gates). A
        // second scan here could pick a different effect (it used to skip the
        // outer-optional and activation-cost gates the mask applies).
        let Some(target) = crate::action::main_effect_select::field_main_match(
            self,
            player_id,
            field_index,
        )
        .and_then(|m| m.field) else {
            return false;
        };
        let perm_handle = PermanentHandle {
            player: player_id,
            index: field_index as u8,
        };
        let source_handle = target.source_card;
        let card_id = self.players[player_id as usize].battle_area[field_index].card_sources
            [target.source_index]
            .card_id(&self.card_data)
            .to_string();
        // `effects_for_card`, as the mask: keyword-derived auto-installed
        // effects (printed `<Mind Link>` / `<Training>`) are visible here.
        let Some(effects) = self.effects_for_card(&card_id, source_handle) else {
            return false;
        };
        let Some(effect) = effects.get(target.slot) else {
            return false;
        };
        let opt_key = target.opt_key;
        // Main-declaration guard (owner ruling 2026-11-24): a declaration
        // that may give its use back is tracked until it settles; any other
        // [Main] drops the parks (`game::main_declare_guard`).
        if effect.main_refund_capable {
            self.begin_main_declaration(crate::game::main_declare_guard::MainDeclareKey {
                player: player_id,
                permanent: field_index as u8,
                source_card: source_handle,
                opt_key,
            });
        } else {
            self.clear_main_declare_parks();
        }
        // Python records activation before invoking the callback so a
        // panic inside the process still counts toward OPT. Mirror that.
        if let Some(perm) = self.players[player_id as usize]
            .battle_area
            .get_mut(field_index)
        {
            perm.record_activation(source_handle, opt_key);
        }
        // Printed "By <cost>, …" gate — an OPTIONAL PROCESSING
        // CONDITION (general_rule.pdf 15-7-1). 15-7-2: "If the content
        // of the optional processing conditions isn't executed, the
        // processing after the conditions can't be executed." The
        // triggered path pays this in
        // `effect_queue::run_queued_effect_inner`; the `[Main]` ACTION
        // path (this function, the FIELD_EFFECT +2 sub-slot the RL
        // decoder hits) used to skip it entirely, so a field `[Main]`
        // activated through the action space got its body for free.
        //
        // Matches the queue's failure semantics: the body does NOT run
        // and the OPT slot stays consumed (recorded just above), so a
        // cost-impossible activation cannot be retried this turn.
        // `G-ENGINE-MAIN-ON-FIELD-ACTIVATION-COST-UNPAID`.
        // The activated effect resolves as ONE effect: triggers it
        // causes (e.g. "when digivolution cards are trashed") wait
        // until it has finished (§15-8-3-2), exactly as a queued
        // effect's body does. G-ENGINE-INLINE-DRAIN-SIBLING-TRIGGERS.
        self.enter_deferred_drain();
        let mut paid = true;
        if let Some(activation_cost) = &effect.activation_cost_fn {
            let mut ctx = EffectContext::new(self, source_handle, Some(perm_handle), player_id);
            paid = activation_cost(&mut ctx);
        }
        if paid {
            if let Some(process) = &effect.process {
                let mut ctx = EffectContext::new(self, source_handle, Some(perm_handle), player_id);
                process(&mut ctx);
            }
        }
        self.exit_deferred_drain_and_flush();
        // A declaration that finished without a prompt (e.g. nothing to pick)
        // settles here; one that parked a prompt settles when it resolves.
        self.settle_main_declaration();
        paid
    }

    /// Activate a `[Main]` effect on the card at `player_id`'s trash slot
    /// `trash_index`. Returns `true` if a matching effect fired.
    ///
    /// Consumes `TRASH_EFFECT` action bits (1150-1194). Mirrors Python's
    /// `_execute_trash_main_effect`: memory cost and any card movement happen
    /// inside the effect's process closure, and there is no per-turn
    /// activation counter (§4.5c-residual 🟡).
    pub fn activate_trash_main(&mut self, player_id: PlayerId, trash_index: usize) -> bool {
        let (card_id, handle) = {
            let player = match self.players.get(player_id as usize) {
                Some(p) => p,
                None => return false,
            };
            let card = match player.trash.get(trash_index) {
                Some(c) => c,
                None => return false,
            };
            (card.card_id(&self.card_data).to_string(), card.handle())
        };

        // Use `effects_for_card` rather than the raw registry so that
        // keyword-derived auto-installed effects are visible here. The
        // action mask uses the same accessor — without this, the mask
        // could emit a Trash [Main] bit for an auto-installed keyword
        // that this dispatcher could not honor.
        let effects = match self.effects_for_card(&card_id, handle) {
            Some(e) => e,
            None => return false,
        };

        for effect in effects.iter() {
            if effect.timing != EffectTiming::MainFromTrash {
                continue;
            }
            if let Some(cond) = &effect.condition {
                let ctx = EffectReadContext::new(self, handle, None, player_id);
                if !cond(&ctx) {
                    continue;
                }
            }
            if let Some(process) = &effect.process {
                // One effect: triggers it causes wait until it has finished
                // (§15-8-3-2). G-ENGINE-INLINE-DRAIN-SIBLING-TRIGGERS.
                self.enter_deferred_drain();
                let mut ctx = EffectContext::new(self, handle, None, player_id);
                process(&mut ctx);
                self.exit_deferred_drain_and_flush();
            }
            return true;
        }
        false
    }
}
