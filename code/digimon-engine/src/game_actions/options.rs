//! Option-card play operations (Tier 2) — `impl Game`.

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

/// make-engine-cloneable: resumable-VM frame state for the Plug-In Option
/// play-mode select ("play as [Main] vs plug in via Link"). Plain data mirroring
/// `install_option_mode_select`'s closure captures. An effect can play an option
/// (`use_option_from_hand`) so this CAN nest mid-clause → carries `outer_conts`.
#[derive(Debug, Clone)]
pub(crate) struct OptionModeSelectState {
    pub player_id: PlayerId,
    pub source: OptionSource,
    pub modes: Vec<OptionPlayMode>,
    pub cost_policy: OptionCostPolicy,
    pub outer_conts: Vec<crate::resume::OuterContinuation>,
}

impl Game {
    /// Resolve a parked Option play-mode select (resumable VM). Mirrors
    /// `install_option_mode_select`'s callback: decode the chosen mode index and
    /// play the option in that mode (defaulting to Standard on a stale index),
    /// then run any composed outer-clause tails.
    pub(crate) fn run_option_mode_select_step(
        &mut self,
        state: OptionModeSelectState,
        action_id: u16,
    ) {
        let index = action_id.saturating_sub(crate::action::space::HAND_EFFECT_START) as usize;
        let mode = state
            .modes
            .get(index)
            .copied()
            .unwrap_or(OptionPlayMode::Standard);
        let _ = self.play_option_core(state.player_id, state.source, Some(mode), state.cost_policy);
        crate::dsl_cards::step::selections::run_outer_conts(self, state.outer_conts);
    }

    /// Play an Option card from `player`'s hand.
    ///
    /// Pipeline:
    /// 1. Validate phase / hand index / card kind / color match.
    /// 2. Resolve the play mode — a dual-mode Plug-In Option (Standard
    ///    `[Main]` + Link) surfaces a mode-select prompt first.
    /// 3. Compute + pay the mode's cost (honors BeforePayCost reductions
    ///    for Standard; the flat link cost for Link).
    /// 4. Move card out of hand into `pending_option`.
    /// 5. Fire `OnUseOption`; for non-Link modes also fire the `OptionMain`
    ///    body. Drain the queue.
    /// 6. If a `PendingSelection` parked, return `Pending` — the caller
    ///    drives the selection; `dispose_option` re-enters via the
    ///    post-resolution path once it resolves.
    /// 7. Otherwise dispose per the resolved subtype and `check_turn_end`.
    pub fn play_option_from_hand(
        &mut self,
        player_id: PlayerId,
        hand_index: usize,
    ) -> OptionPlayResult {
        if self.game_over {
            return OptionPlayResult::Invalid;
        }
        // Defensive reset: a manual top-level Option play must never inherit a
        // stuck `effect_driven_option_use` lift from a previously-parked
        // effect-driven use (which keeps the flag set across `Pending` so its
        // own re-entries see the lifted gate). Clearing it here guarantees the
        // manual Main-phase gate is enforced for player-initiated Option plays.
        // `G-PLAY-OR-USE-FROM-HAND`.
        self.effect_driven_option_use = false;
        self.play_option_core(
            player_id,
            OptionSource::Hand(hand_index),
            None,
            OptionCostPolicy::Pay,
        )
    }

    /// Use an Option from hand without paying its use cost while preserving
    /// the normal Option lifecycle (OnUseOption, OptionMain/mode selection,
    /// and subtype disposal). Intended for card effects such as BT24-085.
    ///
    /// Effect-driven, so the Main-phase gate is lifted exactly like
    /// `use_option_from_hand_with_cost` (which this delegates to): BT24-085
    /// uses the Option from its [End of Your Turn] effect, i.e. during the
    /// End phase, where the gate previously returned `Invalid` and silently
    /// dropped the rest of the effect ("Then, 1 of your [TS] Digimon may
    /// attack"). G-ENGINE-TURN-END-MID-EFFECT.
    pub fn use_option_from_hand_without_paying_cost(
        &mut self,
        player_id: PlayerId,
        hand_index: usize,
    ) -> OptionPlayResult {
        self.use_option_from_hand_with_cost(player_id, hand_index, crate::enums::CostDelta::Free)
    }

    /// Use an Option from `player`'s hand with `cost_delta` applied to its
    /// printed use cost, preserving the full Option lifecycle (OnUseOption,
    /// OptionMain / mode selection, subtype disposal). The unified
    /// `play_or_use_from_hand_with_cost` helper routes Option-kind hand cards
    /// here for "play or use 1 … card with the cost reduced by N" effects
    /// (ST23-04 / ST23-08 / BT25-041). `G-PLAY-OR-USE-FROM-HAND`.
    ///
    /// The Main-phase gate is LIFTED for this call — the granting effect may
    /// fire from any timing (e.g. BT25-041's `[When Attacking]`) — via the
    /// transient `effect_driven_option_use` flag, restored on every exit path.
    pub fn use_option_from_hand_with_cost(
        &mut self,
        player_id: PlayerId,
        hand_index: usize,
        cost_delta: crate::enums::CostDelta,
    ) -> OptionPlayResult {
        let policy = match cost_delta {
            crate::enums::CostDelta::Free => OptionCostPolicy::Free,
            crate::enums::CostDelta::Reduce(n) => OptionCostPolicy::Reduce(n),
            crate::enums::CostDelta::Fixed(n) => OptionCostPolicy::Fixed(n),
        };
        let prev = self.effect_driven_option_use;
        self.effect_driven_option_use = true;
        let result = self.play_option_core(player_id, OptionSource::Hand(hand_index), None, policy);
        // Restore the flag UNLESS the play parked a selection — a parked
        // Option play re-enters `play_option_core` from the selection callback
        // (mode-select / OptionMain selection), which must still see the gate
        // lifted. The flag is cleared when the Option fully resolves
        // (`Trashed` / `Delayed` / `Linked` / `Training` / `Invalid`).
        if !matches!(result, OptionPlayResult::Pending) {
            self.effect_driven_option_use = prev;
        }
        result
    }

    /// Resolve an `OptionSource` to a borrowed `&CardSource` for validation
    /// (step 2 of `play_option_core`). Returns `None` when the index / handle
    /// no longer resolves. Origin-parameterized for Gap 2
    /// (`G-DSL-USE-OPTION-FROM-SOURCES`).
    pub(crate) fn option_source_card(
        &self,
        player_id: PlayerId,
        source: OptionSource,
    ) -> Option<&crate::card_source::CardSource> {
        match source {
            OptionSource::Hand(i) => self.player(player_id).hand.get(i),
            OptionSource::Trash(i) => self.player(player_id).trash.get(i),
            OptionSource::Revealed(h) => self.revealed_cards.iter().find(|c| c.handle() == h),
            // The Option may sit in the host's digivolution stack
            // (`card_sources`) OR its link cards (`linked_cards`) — BT25-085's
            // "digivolution cards" origin plus the linked-Option origin. Scan
            // both by handle. `G-DSL-USE-OPTION-FROM-SOURCES` facet 1.
            OptionSource::Source { host, card } => self
                .player(host.player)
                .battle_area
                .get(host.index as usize)
                .and_then(|perm| {
                    perm.card_sources
                        .iter()
                        .chain(perm.linked_cards.iter())
                        .find(|c| c.handle() == card)
                }),
        }
    }

    /// Remove the Option card from its source zone (step 5 of
    /// `play_option_core`), returning the owned `CardSource`. Origin-parameterized
    /// for Gap 2. For `Source` the card must be a DIGIVOLUTION source (never the
    /// top card of the stack) — a top-card removal would delete the host.
    pub(crate) fn remove_option_from_source(
        &mut self,
        player_id: PlayerId,
        source: OptionSource,
    ) -> Option<crate::card_source::CardSource> {
        match source {
            OptionSource::Hand(i) => {
                if i >= self.player(player_id).hand.len() {
                    return None;
                }
                self.remember_belief_public_hand_departure(player_id, i);
                Some(self.player_mut(player_id).hand.remove(i))
            }
            OptionSource::Trash(i) => (i < self.player(player_id).trash.len())
                .then(|| self.player_mut(player_id).trash.remove(i)),
            OptionSource::Revealed(h) => {
                let pos = self.revealed_cards.iter().position(|c| c.handle() == h)?;
                Some(self.revealed_cards.remove(pos))
            }
            // Lift the Option out of the carrier's digivolution stack
            // (`card_sources`) OR its link cards (`linked_cards`) by handle.
            // Using an Option out of a source stack is NOT a trash-from-
            // digivolution (no `OnDigivolutionCardTrashed` fires for a USE) —
            // the card just plays out of that zone and disposes normally after.
            // `G-DSL-USE-OPTION-FROM-SOURCES` facet 1.
            OptionSource::Source { host, card } => {
                let perm = self
                    .player_mut(host.player)
                    .battle_area
                    .get_mut(host.index as usize)?;
                if let Some(pos) = perm.card_sources.iter().position(|c| c.handle() == card) {
                    // Guard: never pull the top card (that is not a digivolution
                    // source — it would decapitate the host).
                    if pos + 1 == perm.card_sources.len() {
                        return None;
                    }
                    return Some(perm.card_sources.remove(pos));
                }
                let pos = perm.linked_cards.iter().position(|c| c.handle() == card)?;
                Some(perm.linked_cards.remove(pos))
            }
        }
    }

    /// Effect-driven Option USE from an arbitrary origin zone, with `cost_delta`
    /// applied to the printed use cost — the origin-parameterized generalization
    /// of `use_option_from_hand_with_cost` (Gap 2,
    /// `G-DSL-USE-OPTION-FROM-SOURCES`). Every origin (hand / trash / reveal
    /// pool / a permanent's digivolution stack) routes through the SAME
    /// `play_option_core` pipeline — correct [Main] resolution + `dispose_option`
    /// — so the only per-origin difference is validation + removal (handled by
    /// `option_source_card` / `remove_option_from_source`).
    ///
    /// Drivers: BT25-083 (trash, `Reduce(3)`), BT21-062 (hand-or-trash, `Free`),
    /// EX7-048 (reveal pool, `Free`), BT25-085 (digivolution sources, `Free`).
    ///
    /// The Main-phase gate is LIFTED via the transient `effect_driven_option_use`
    /// flag (kept set across a parked `Pending` so re-entries still see it),
    /// exactly like `use_option_from_hand_with_cost`.
    pub(crate) fn use_option_from(
        &mut self,
        player_id: PlayerId,
        source: OptionSource,
        cost_delta: crate::enums::CostDelta,
    ) -> OptionPlayResult {
        // No `CannotPlayFromTrash` check, for ANY origin: that lock (only
        // Gallantmon (BT23-014), "their effects can't play Digimon or Tamers
        // from the trash") restricts PLAYING Digimon/Tamer cards (CR 4.3
        // 7-1-1). Using an Option is not playing it (CR 4.3 9-1-1), and DCGO's
        // lock is a `CanNotPutFieldClass` on `IsDigimon || IsTamer`
        // (BT23_014.cs:46-49) read only by `CardSource.CanEnterField`, never by
        // the Option-use gate `CanNotPlayThisOption` (CardSource.cs:184).
        // See `Game::trash_play_lock_applies`.
        let policy = match cost_delta {
            crate::enums::CostDelta::Free => OptionCostPolicy::Free,
            crate::enums::CostDelta::Reduce(n) => OptionCostPolicy::Reduce(n),
            crate::enums::CostDelta::Fixed(n) => OptionCostPolicy::Fixed(n),
        };
        let prev = self.effect_driven_option_use;
        self.effect_driven_option_use = true;
        let result = self.play_option_core(player_id, source, None, policy);
        if !matches!(result, OptionPlayResult::Pending) {
            self.effect_driven_option_use = prev;
        }
        result
    }

    /// Use an Option card from `player`'s trash (effect-driven), paying its
    /// printed use cost.
    ///
    /// Same pipeline as `play_option_from_hand`, sourced from the trash zone.
    /// No play flood gate applies: `CannotPlayDigimonByEffect` is
    /// Digimon-only, and `CannotPlayFromTrash` (BT23-014, "can't play Digimon
    /// or Tamers from the trash") does not restrict an Option USE (CR 4.3
    /// 7-1-1 vs 9-1-1; see `use_option_from`). "Can't use Option cards" is
    /// enforced inside `play_option_core`.
    pub fn play_option_from_trash(
        &mut self,
        player_id: PlayerId,
        trash_index: usize,
    ) -> OptionPlayResult {
        self.play_option_core(
            player_id,
            OptionSource::Trash(trash_index),
            None,
            OptionCostPolicy::Pay,
        )
    }

    /// G-ENGINE-CANNOT-USE-OPTION-CARDS: whether `player_id` is currently
    /// barred from USING Option cards (EX1-072 "Your opponent can't use
    /// Option cards …"; DCGO `CanNotPlayClass(cardSource.IsOption)`). Gates
    /// every use path — the hand PLAY bit, effect-driven `use_option_*`, and
    /// hand Counter-timing Options. Linking a Plug-In from hand (§6-5-1-4, a
    /// separate main-phase action) and `[Security]` effects (official EX1-072
    /// Q&A) are not uses and stay legal.
    pub fn option_use_blocked(&self, player_id: PlayerId) -> bool {
        self.modifiers
            .player_has(player_id, crate::enums::ModifierType::CannotUseOptionCards)
    }

    /// Whether `player_id` may USE `card` (an Option card, or a DUAL card used
    /// as an Option) through a card effect right now -- the candidate-side
    /// mirror of the card checks `play_option_core` applies to an
    /// effect-driven use, so a pick never offers a card the commit refuses:
    ///
    /// - no "can't use Option cards" lock (`option_use_blocked`);
    /// - an authored Option has a `[Main]` body to resolve
    ///   (`option_has_active_main_effect`; an implementation-completeness
    ///   guard, not a rules gate);
    /// - the colour requirement is met (CR 4.3 4-22-1..3), or a `<Use Req.>`
    ///   / "ignore colour requirements" grant satisfies it
    ///   (`option_use_requirement_or_color_available`).
    ///
    /// Cost affordability and timing are the caller's concern (an effect may
    /// waive the cost, and the effect-driven use lifts the Main-phase gate).
    /// DCGO `CardSource.CanNotPlayThisOption` (CardSource.cs:184-246): a
    /// player / permanent / own `ICanNotPlayCardEffect`, or
    /// `!MatchColorRequirement` (CardSource.cs:253-309). The engine's only
    /// shipped Option "can't use" restriction is the player-wide
    /// `CannotUseOptionCards` (EX1-072, BT8-057).
    /// `G-ENGINE-EFFECT-OPTION-USE-COLOR-REQUIREMENT`.
    pub(crate) fn option_use_available_from_effect(
        &self,
        player_id: PlayerId,
        card: &crate::card_source::CardSource,
    ) -> bool {
        if !matches!(
            card.card_kind(&self.card_data),
            CardKind::Option | CardKind::Dual
        ) {
            return false;
        }
        if self.option_use_blocked(player_id) {
            return false;
        }
        let authored = self
            .effects_for_card(card.card_id(&self.card_data), card.handle())
            .unwrap_or_default();
        if !authored.is_empty()
            && !crate::action::mask::option_has_active_main_effect(card, self, player_id)
        {
            return false;
        }
        crate::action::mask::option_use_requirement_or_color_available(card, self, player_id)
    }

    /// Shared Option-play pipeline. Forks on source zone (hand vs trash)
    /// and on the resolved play mode (Standard / Delay / Link / Training).
    ///
    /// `chosen_mode` is `None` for a fresh play; for a dual-mode Plug-In
    /// Option the first call installs a mode-select `pending_selection` and
    /// returns `Pending`, and the selection callback re-enters with the
    /// chosen mode as `Some(_)`.
    pub(crate) fn play_option_core(
        &mut self,
        player_id: PlayerId,
        source: OptionSource,
        chosen_mode: Option<OptionPlayMode>,
        cost_policy: OptionCostPolicy,
    ) -> OptionPlayResult {
        // Always-fire (not gated on debug_assertions): re-entering
        // play_option_core with `pending_option` still set means the
        // single-occupancy slot is about to be overwritten, which
        // silently corrupts the prior in-flight Option's resolution.
        // Better to fail loudly so the crash recorder names both cards;
        // the wrapper converts the panic into a terminal step.
        {
            if let Some(pending) = self.pending_option.as_ref() {
                let pending_card_id = pending.card.card_id(&self.card_data).to_string();
                let incoming_card_id = match source {
                    OptionSource::Hand(i) => self
                        .player(player_id)
                        .hand
                        .get(i)
                        .map(|c| c.card_id(&self.card_data).to_string())
                        .unwrap_or_else(|| format!("hand[{}]:oob", i)),
                    OptionSource::Trash(i) => self
                        .player(player_id)
                        .trash
                        .get(i)
                        .map(|c| c.card_id(&self.card_data).to_string())
                        .unwrap_or_else(|| format!("trash[{}]:oob", i)),
                    OptionSource::Revealed(h) => self
                        .revealed_cards
                        .iter()
                        .find(|c| c.handle() == h)
                        .map(|c| c.card_id(&self.card_data).to_string())
                        .unwrap_or_else(|| format!("revealed[{:?}]:missing", h)),
                    OptionSource::Source { host, card } => self
                        .player(host.player)
                        .battle_area
                        .get(host.index as usize)
                        .and_then(|perm| {
                            perm.card_sources
                                .iter()
                                .chain(perm.linked_cards.iter())
                                .find(|c| c.handle() == card)
                        })
                        .map(|c| c.card_id(&self.card_data).to_string())
                        .unwrap_or_else(|| format!("source[{:?}]:missing", card)),
                };
                panic!(
                    "reentrant Option play while another is mid-resolution: \
                     player={:?} incoming_card={} from_source={:?} \
                     in_flight_card={} in_flight_resolution_phase={:?} \
                     in_counter_window={}",
                    player_id,
                    incoming_card_id,
                    source,
                    pending_card_id,
                    pending.resolution_phase,
                    self.in_counter_window,
                );
            }
        }

        // 1. Phase gate. Counter-window Option plays bypass the Main-phase
        // gate — they fire during the defender's Counter window, which
        // can be any phase the turn player attacked from. Spec §5.2.
        // An effect-driven Option USE ("you may play or use 1 … card") also
        // bypasses the gate: the granting effect may fire from any timing
        // (e.g. BT25-041's `[When Attacking]`), so the use must be legal
        // outside the Main phase. `G-PLAY-OR-USE-FROM-HAND`.
        if !self.in_counter_window
            && !self.effect_driven_option_use
            && self.current_phase != GamePhase::Main
        {
            return OptionPlayResult::Invalid;
        }

        // 2. Source validation + Option kind + color match.
        let source_kind = source.use_source();
        let (card_handle, printed_cost, card_id) = {
            let Some(card) = self.option_source_card(player_id, source) else {
                return OptionPlayResult::Invalid;
            };
            if card.card_kind(&self.card_data) != CardKind::Option
                && card.card_kind(&self.card_data) != CardKind::Dual
            {
                return OptionPlayResult::Invalid;
            }
            if self.in_counter_window {
                if !crate::action::mask::option_has_active_counter_effect(card, self, player_id) {
                    return OptionPlayResult::Invalid;
                }
            } else {
                let authored_effects = self
                    .effects_for_card(card.card_id(&self.card_data), card.handle())
                    .unwrap_or_default();
                if !authored_effects.is_empty()
                    && !crate::action::mask::option_has_active_main_effect(card, self, player_id)
                {
                    return OptionPlayResult::Invalid;
                }
            }
            // Colour requirement (CR 4.3 4-22-1..3), satisfied by a true
            // `<Use Req.>` or an "ignore colour requirements" grant. Checked for
            // EVERY cost policy: an effect-driven use ("use … without paying
            // the cost", "with the cost reduced by N") is still a use; only
            // activating an Option's effect without using it is exempt
            // (4-22-5). Official rulings Q1500 (BT6-112) and Q2785 (BT17-035).
            // DCGO `PlayOptionCards` (CardEffectCommons.cs:67-69) drops every
            // card with `CanNotPlayThisOption`, which includes
            // `!MatchColorRequirement` (CardSource.cs:238-243), whatever
            // `payCost` is. The check used to run only for
            // `OptionCostPolicy::Pay`, so a free/reduced effect-driven use
            // ignored colour. `G-ENGINE-EFFECT-OPTION-USE-COLOR-REQUIREMENT`.
            if !crate::action::mask::option_use_requirement_or_color_available(
                card, self, player_id,
            ) {
                return OptionPlayResult::Invalid;
            }
            (
                card.handle(),
                self.option_use_cost(card, player_id),
                card.card_id(&self.card_data).to_string(),
            )
        };

        // 3. Resolve the play mode. A dual-mode Plug-In Option (both a
        // Standard `[Main]` Option and a Link Option) surfaces a
        // mode-select prompt; its callback re-enters here with the chosen
        // mode. Cost, `OptionMain` firing, and disposal all fork on it.
        // G-ENGINE-CANNOT-USE-OPTION-CARDS: a counter-window use is always a
        // use; elsewhere only the Link mode (a link, not a use) survives — the
        // legal-mode set below already drops the use modes.
        if self.in_counter_window && self.option_use_blocked(player_id) {
            return OptionPlayResult::Invalid;
        }
        let mode = match chosen_mode {
            Some(mode) if !mode.is_link() && self.option_use_blocked(player_id) => {
                return OptionPlayResult::Invalid;
            }
            Some(mode) => mode,
            // Counter-window plays are always Standard counter Options;
            // dual-mode Plug-Ins are never counter Options.
            None if self.in_counter_window => OptionPlayMode::Standard,
            None => {
                let legal_modes = {
                    let Some(card) = self.option_source_card(player_id, source) else {
                        return OptionPlayResult::Invalid;
                    };
                    // Judged on the cost this use pays (CR 4.3 1-3-11-1,
                    // 4-2-3-1), not the unreduced use cost: an effect use
                    // "with the cost reduced by N" / "without paying the
                    // cost" was refused whenever the printed use cost alone
                    // was unpayable. G-DSL-AFFORDABLE-WITH-COST-REDUCER-CREDIT.
                    self.option_legal_play_modes_for_policy(card, player_id, source, cost_policy)
                };
                match legal_modes.as_slice() {
                    [] => return OptionPlayResult::Invalid,
                    [single] => *single,
                    _ => {
                        // Dual-mode: park a mode-select; the callback
                        // re-enters with the chosen mode.
                        self.install_option_mode_select(
                            player_id,
                            source,
                            card_handle,
                            legal_modes,
                            cost_policy,
                        );
                        return OptionPlayResult::Pending;
                    }
                }
            }
        };

        // 4. Compute + pay cost (Phase 5 BeforePayCost hooks). For a
        // dual-mode card the first call returns at the mode-select above,
        // so the BeforePayCost scan runs exactly once — on the re-entry
        // with the chosen mode.
        // Pass the option's hand/trash handle as the cost-target so target-
        // aware predicates and observers can fire — G-BEFORE-PAY-COST-DIGIVOLVE-TARGET.
        let cost_target_ctx = CostTargetContext {
            card: card_handle,
            from_hand: matches!(source, OptionSource::Hand(_)),
            is_digivolve: false,
            target_permanents: [None, None],
        };

        // G-COST-REDUCTION-INTERACTIVE-PAY-COST (Option-use half) — a
        // field-hosted OptionUse reducer whose `pay_cost` INSTALLS A SELECTION
        // (the interactive `trash_bottom_face_down_source_under_tamer` Tamer
        // pick, BT25-049 / BT25-090) cannot be resolved by the synchronous scan
        // below. Handle it through a dedicated interactive prompt FIRST: it runs
        // the parking pay_cost, credits the reduction into
        // `pending_interactive_option_use_reduction` on resolution, and
        // re-enters `play_option_core` with the same `(source, mode,
        // cost_policy)`. The interactive reducer is irrelevant to a Link play
        // (its use cost is the flat link cost), a Free (effect-driven) play or
        // a Fixed one (exactly N, field reductions ignored). It DOES apply to
        // an effect use "with the cost reduced by N" (`Reduce`): the flat N
        // stacks on the field reductions below, and DCGO's reduced use
        // (`PlayOptionCards(payCost: true)` after a -N ChangeCostClass,
        // ST23_04.cs:225-231) still runs the BeforePayCost reducers, e.g.
        // Armalizamon's (BT25_049.cs:123-224).
        // G-DSL-AFFORDABLE-WITH-COST-REDUCER-CREDIT. The reducer's
        // flood-gates / once-per-turn / activation count are
        // honored by the shared cost-reduction machinery. Runs only when there
        // is no pre-credited reduction pending (the re-entry sets it).
        //
        // EVERY such reducer is offered in turn, each once: DCGO applies each
        // [Once Per Turn] reducer through its own BeforePayCost activation
        // (Armalizamon BT25_049.cs:123-224; Tomoro Tenma BT25-090 the same
        // shape), so both apply to one use. `try_prompt_..` records each
        // reducer it offers in `interactive_option_use_reducers_processed`, so
        // the re-entry (after the accept/decline gate OR the parked Tamer pick
        // resolves) offers the NEXT one and never re-offers a declined one (no
        // infinite re-prompt on a 0-credit DECLINE). A mandatory reducer that
        // resolves synchronously returns `false` having recorded itself: loop.
        // G-DSL-AFFORDABLE-WITH-COST-REDUCER-CREDIT (review);
        // `G-COST-REDUCTION-INTERACTIVE-PAY-COST`.
        if matches!(cost_policy, OptionCostPolicy::Pay | OptionCostPolicy::Reduce(_))
            && !mode.is_link()
        {
            loop {
                let offered = self.interactive_option_use_reducers_processed.len();
                if self.try_prompt_interactive_option_use_cost_reducer(
                    player_id,
                    cost_target_ctx,
                    source,
                    mode,
                    cost_policy,
                ) {
                    self.interactive_option_use_reducer_prompted = true;
                    return OptionPlayResult::Pending;
                }
                if self.interactive_option_use_reducers_processed.len() == offered {
                    break;
                }
            }
        }
        // Pre-resolved interactive Option-use reduction (set by the prompt's
        // parked pay_cost success continuation, 0 otherwise). Consumed here.
        // Reset the prompted state in lock-step so the NEXT independent Option
        // play re-offers its reducers.
        let interactive_reduction =
            std::mem::take(&mut self.pending_interactive_option_use_reduction);
        self.interactive_option_use_reducer_prompted = false;
        self.interactive_option_use_reducers_processed.clear();

        let total_reduction = self.scan_before_pay_cost_reduction_with_target(
            player_id,
            CostReductionKind::OptionUse,
            Some(cost_target_ctx),
        ) + interactive_reduction;
        // Observer dispatch — G-BEFORE-PAY-COST-GAIN-MEMORY.
        self.scan_before_pay_cost_observers(player_id, Some(cost_target_ctx));
        let effective_cost = match mode {
            // Link Requirements: pay exactly the link cost (plus any
            // `ChangeLinkCost` modifier delta). The printed Option use cost
            // and BeforePayCost `OptionUse` reductions do not apply when
            // plugging the card in via Link Requirements.
            OptionPlayMode::Link { cost } => {
                (cost as i32 + self.modifiers.link_cost_delta_for_player(player_id)).max(0) as u16
            }
            // Standard / Delay / Training: effect-driven "without paying"
            // uses preserve the lifecycle but bypass the use-cost payment.
            _ if cost_policy == OptionCostPolicy::Free => 0,
            // Effect-driven "use … for exactly N memory" — ignore the printed
            // use cost and field reductions. `G-PLAY-OR-USE-FROM-HAND`.
            OptionPlayMode::Standard
            | OptionPlayMode::Delay(_)
            | OptionPlayMode::Training
            | OptionPlayMode::OrdinaryField
                if matches!(cost_policy, OptionCostPolicy::Fixed(_)) =>
            {
                let OptionCostPolicy::Fixed(n) = cost_policy else {
                    unreachable!()
                };
                n.max(0) as u16
            }
            // Effect-driven "use … with the cost reduced by N" — the flat N
            // stacks on top of the field-hosted BeforePayCost reductions, same
            // precedent as `CostDelta::Reduce` on the play half.
            // `G-PLAY-OR-USE-FROM-HAND`.
            OptionPlayMode::Standard
            | OptionPlayMode::Delay(_)
            | OptionPlayMode::Training
            | OptionPlayMode::OrdinaryField
                if matches!(cost_policy, OptionCostPolicy::Reduce(_)) =>
            {
                let OptionCostPolicy::Reduce(n) = cost_policy else {
                    unreachable!()
                };
                ((printed_cost as i32) - total_reduction - n as i32).max(0) as u16
            }
            // Standard / Delay / Training: ordinary play pays the printed
            // use cost, less any BeforePayCost reduction.
            _ => ((printed_cost as i32) - total_reduction).max(0) as u16,
        };
        if !self.pay_memory(effective_cost) {
            return OptionPlayResult::Invalid;
        }

        // 5. Remove from source zone, install PendingOption with the
        // resolved subtype (so `dispose_option` need not re-classify).
        let Some(card) = self.remove_option_from_source(player_id, source) else {
            // The source vanished between validation and removal (should not
            // happen — stable handles for reveal/source; the hand/trash indices
            // were validated above). Refund the paid cost and abort cleanly.
            self.gain_memory_for_player(player_id, effective_cost as i16);
            return OptionPlayResult::Invalid;
        };
        self.pending_option = Some(PendingOption {
            owner: player_id,
            card,
            source_kind,
            resolution_phase: OptionResolutionPhase::MainEffectDrain,
            subtype: mode.subtype(),
        });

        // 6. Arm the board-wide `OnUseOption` observers ("when a player uses
        // an Option card" — BT3-096 Mimi Tachikawa, BT25-091 Monica Simmons).
        // They fire AFTER this card's own body has fully resolved, NOT
        // before it: DCGO `UseOptionClass.UseOption` STACKS the OnUseOption
        // skill infos (`StackSkillInfos` → `PutStackedSkill`) and then runs
        // `OptionSkill` inline, so the stacked observers resolve once the
        // body is done; the official BT3-096 Q&A states it outright ("It can
        // be activated after activating the used Option card's [Main]
        // effect."). `fire_on_use_option_observers` consumes the flag from
        // both the synchronous path below and the selection-resume path
        // (`advance_pending_option`), so a body that parks a selection — or
        // CLAIMS `pending_option` (`place_self_under_permanent`) — still
        // fires the observers exactly once.
        self.on_use_option_armed = Some((player_id, card_handle));

        // Phase 9 Task 3 — Counter-window overlay: when this Option is
        // being played as a defender's counter, the `.counter()` +
        // CounterEffect-timing body fires BEFORE OptionMain. Drain each
        // bundle separately so the two fire in order (Counter then Main)
        // without prompting the defender with a synthetic TriggerOrder
        // choice. Spec §5.2.
        if self.in_counter_window {
            self.enqueue_counter_effect_from_pending(&card_id, card_handle, player_id);
            self.drain_effect_queue();
            // If the counter body parked a selection, yield — the
            // resumption path re-enters via `advance_pending_option`
            // which will fire OptionMain after the body's selection
            // resolves.
            if self.pending_selection.is_some() {
                return OptionPlayResult::Pending;
            }
        }

        // Fire the `OptionMain` body for the resolved mode. A Standard /
        // Delay / Training play runs the non-link `[Main]` body; a Link play
        // runs only the link-declaration effect (which may itself carry a
        // body — e.g. a Link Option whose `.link(..).process(..)` does the
        // plug-in's work). This split is what keeps a dual-mode Plug-In's
        // Standard `[Main]` body from firing on a Link play, and vice versa.
        // `option_body_pending` makes the drain dispose the Option the moment
        // this body resolves, before the rules check and the triggers it
        // caused (§9-1-5; `complete_option_body_if_done`).
        self.option_body_pending = true;
        // The body's baseline: an effect-driven use from inside a selection
        // callback starts with `draining_deferred > 0`; the body has finished
        // when the drain is back at THIS depth (§9-1-5, see the field).
        self.option_body_outer_deferred = self.draining_deferred;
        self.option_first_main_resolved = false;
        self.enqueue_option_main_from_pending(&card_id, card_handle, player_id, mode.is_link());
        self.drain_effect_queue();

        // 7. If an effect parked a selection, suspend and let the caller drive.
        // The resume path (`advance_pending_option`) fires the armed
        // `OnUseOption` observers once the body's selection chain clears.
        if self.pending_selection.is_some() {
            return OptionPlayResult::Pending;
        }

        // 7b/8. Body fully resolved. Normally the drain above already
        // disposed the Option (its loop-top hook); this explicit call covers
        // a body that never went through the queue (no `OptionMain` effect)
        // and a use made inside a deferred-drain scope (an effect-driven use
        // from a selection callback), where the hook is skipped. It enqueues
        // the board-wide OnUseOption observers (see step 6), offers
        // <Arts Digivolve>, then disposes per subtype (Standard → trash;
        // Delay → park on field; Link → install host-selection). A parked
        // prompt returns Pending and defers check_turn_end.
        self.complete_option_body_if_done();
        if self.pending_selection.is_some() {
            return OptionPlayResult::Pending;
        }
        // Resolve the observers + the triggers the body caused, now that the
        // Option has left the executing area.
        self.maybe_drain_effect_queue();
        if self.pending_selection.is_some() {
            return OptionPlayResult::Pending;
        }
        self.check_turn_end();
        OptionPlayResult::Trashed
    }

    /// G-COST-REDUCTION-INTERACTIVE-PAY-COST (Option-use half) — consult the
    /// field-hosted `BeforePayCost` reducers for the Option-use of
    /// `cost_target` for one whose `pay_cost` is INTERACTIVE (installs a
    /// selection — e.g. BT25-049 Armalizamon's
    /// `trash_bottom_face_down_source_under_tamer`). The synchronous scan
    /// cannot host a parking pay_cost, so such a reducer is handled here BEFORE
    /// the scan in `play_option_core`: run its pay_cost (which parks), wrap the
    /// parked selection's resolution to credit the reduction into
    /// `Game::pending_interactive_option_use_reduction`, and re-enter
    /// `play_option_core` with the same `(source, mode, cost_policy)`. Returns
    /// `true` (caller aborts; the callbacks re-enter) when such a reducer was
    /// offered; `false` when none qualifies (the synchronous scan then handles
    /// the rest as before).
    ///
    /// Mirrors `try_prompt_interactive_digivolve_cost_reducer`. Collects every
    /// qualifying interactive Option-use reducer not yet offered for this use
    /// (`interactive_option_use_reducers_processed`):
    /// - When 2+ interactive reducers qualify simultaneously (e.g. two copies
    ///   of Tomoro Tenma BT25-090, or Armalizamon BT25-049 + Tomoro Tenma),
    ///   installs a `SelectionKind::TriggerOrder` menu so the player chooses
    ///   which `BeforePayCost` reducer activates first (CR 4.3 §15-4-3; DCGO
    ///   `MultipleSkills`).
    /// - When exactly 1 interactive reducer remains, opens the accept/decline
    ///   gate (when optional and not needed) or runs its `pay_cost` directly.
    /// `play_option_core` calls again until none is left.
    pub(super) fn try_prompt_interactive_option_use_cost_reducer(
        &mut self,
        player_id: PlayerId,
        cost_target: CostTargetContext,
        source: OptionSource,
        mode: OptionPlayMode,
        cost_policy: OptionCostPolicy,
    ) -> bool {
        let candidates = self.collect_before_pay_cost_reducers(
            player_id,
            Some(cost_target),
            &[],
            CostReductionKind::OptionUse,
        );
        let interactive: Vec<CostReductionCandidate> = candidates
            .into_iter()
            .filter(|c| {
                c.pay_cost_interactive
                    && c.has_pay_cost
                    && !self.interactive_option_use_reducers_processed.contains(&c.key)
            })
            .collect();
        if interactive.is_empty() {
            return false;
        }

        if interactive.len() > 1 {
            let can_decline_all = interactive.iter().all(|c| c.optional)
                && !self.option_use_any_interactive_reducer_needed(
                    player_id,
                    cost_target,
                    cost_policy,
                );
            let previous_phase = self.current_phase;
            self.current_phase = GamePhase::EffectChoice;
            let choice_keys: Vec<CostReductionKey> =
                interactive.iter().map(|c| c.key.clone()).collect();
            let first_key = choice_keys[0].clone();
            let valid_action_ids: Vec<u16> = (0..interactive.len())
                .map(|i| crate::action::space::HAND_EFFECT_START + i as u16)
                .collect();
            let effect_choices: Vec<crate::selection::EffectChoiceEntry> = interactive
                .iter()
                .enumerate()
                .map(|(i, c)| crate::selection::EffectChoiceEntry {
                    count_choice: None,
                    label: format!("{} (-{})", c.label, c.amount),
                    action_id: crate::action::space::HAND_EFFECT_START + i as u16,
                    source_card: Some(c.key.source_card),
                    source_kind: Some(self.effect_source_kind_for_handle(c.key.source_card)),
                    timing: Some(crate::enums::EffectTiming::BeforePayCost),
                    is_optional: c.optional,
                    keyword: None,
                    observation_metadata: Default::default(),
                })
                .collect();
            let cb_keys = choice_keys.clone();
            let decline_keys = choice_keys.clone();
            let target_source_kind = self.effect_source_kind_for_handle(cost_target.card);
            self.pending_selection = Some(PendingSelection {
                card_choice: None,
                zone_owner: None,
                kind: SelectionKind::TriggerOrder,
                selecting_player: player_id,
                previous_phase,
                valid_action_ids,
                is_optional: can_decline_all,
                prompt: "Choose which Option-use cost reduction effect to activate".to_string(),
                effect_choices: Some(effect_choices),
                source_card: cost_target.card,
                source_permanent: None,
                source_kind: target_source_kind,
                callback: Box::new(move |game: &mut Game, action_id: u16| {
                    let idx = action_id
                        .saturating_sub(crate::action::space::HAND_EFFECT_START)
                        as usize;
                    let Some(chosen_key) = cb_keys.get(idx).cloned() else {
                        let _ = game.play_option_core(player_id, source, Some(mode), cost_policy);
                        return;
                    };
                    if !game.interactive_option_use_reducers_processed.contains(&chosen_key) {
                        game.interactive_option_use_reducers_processed
                            .push(chosen_key.clone());
                    }
                    let parked = game.run_interactive_option_use_reducer_pay_cost(
                        chosen_key,
                        cost_target,
                        player_id,
                        source,
                        mode,
                        cost_policy,
                    );
                    if !parked {
                        let _ = game.play_option_core(player_id, source, Some(mode), cost_policy);
                    }
                }),
                on_decline: can_decline_all.then(|| {
                    Box::new(move |game: &mut Game| {
                        for k in &decline_keys {
                            if !game.interactive_option_use_reducers_processed.contains(k) {
                                game.interactive_option_use_reducers_processed.push(k.clone());
                            }
                        }
                        let _ = game.play_option_core(player_id, source, Some(mode), cost_policy);
                    }) as crate::selection::DeclineCallback
                }),
            });
            self.pending_selection_resume = Some(crate::resume::ResumeStack {
                frames: vec![
                    crate::resume::ResumeFrame::InteractiveOptionUseCostReductionPrompt(
                        InteractiveOptionUseCostReductionPromptState {
                            player_id,
                            cost_target,
                            source,
                            mode,
                            cost_policy,
                            key: first_key,
                            choices: choice_keys,
                            outer_conts: Vec::new(),
                        },
                    ),
                ],
            });
            return true;
        }

        let candidate = interactive.into_iter().next().unwrap();
        let key = candidate.key.clone();
        let source_kind = self.effect_source_kind_for_handle(key.source_card);

        // CR 4.3 1-3-11-3: an optional reducer the declared use needs (the
        // use stays unpayable with every other reducer it applies, and is
        // payable with this one) must be performed -- it takes the mandatory
        // branch below, with no decline (DCGO `CanNoSelect`,
        // BT25_049.cs:135-150, 178). G-DSL-AFFORDABLE-WITH-COST-REDUCER-CREDIT.
        let needed = candidate.optional
            && self.option_use_reducer_needed(player_id, cost_target, cost_policy, &key);
        self.interactive_option_use_reducers_processed.push(key.clone());
        if candidate.optional && !needed {
            // Optional reducer → accept/decline gate first.
            let accept_key = key.clone();
            let previous_phase = self.current_phase;
            self.current_phase = GamePhase::EffectChoice;
            let label = candidate.label.clone();
            let amount = candidate.amount;
            self.pending_selection = Some(PendingSelection {
                card_choice: None,
                zone_owner: None,
                kind: SelectionKind::EffectChoice,
                selecting_player: player_id,
                previous_phase,
                valid_action_ids: vec![crate::action::space::HAND_EFFECT_START],
                is_optional: true,
                prompt: format!("Use {} to reduce Option-use cost?", label),
                effect_choices: Some(vec![crate::selection::EffectChoiceEntry {
                count_choice: None,
                    label: format!("{} (-{})", label, amount),
                    action_id: crate::action::space::HAND_EFFECT_START,
                    source_card: Some(key.source_card),
                    source_kind: Some(source_kind),
                    timing: Some(crate::enums::EffectTiming::BeforePayCost),
                    is_optional: true,
                    keyword: None,
                    observation_metadata: Default::default(),
                }]),
                source_card: key.source_card,
                source_permanent: key.source_permanent,
                source_kind,
                callback: Box::new(move |game: &mut Game, _action_id: u16| {
                    let parked = game.run_interactive_option_use_reducer_pay_cost(
                        accept_key,
                        cost_target,
                        player_id,
                        source,
                        mode,
                        cost_policy,
                    );
                    if !parked {
                        let _ = game.play_option_core(player_id, source, Some(mode), cost_policy);
                    }
                }),
                on_decline: Some(Box::new(move |game: &mut Game| {
                    let _ = game.play_option_core(player_id, source, Some(mode), cost_policy);
                })),
            });
            self.pending_selection_resume = Some(crate::resume::ResumeStack {
                frames: vec![
                    crate::resume::ResumeFrame::InteractiveOptionUseCostReductionPrompt(
                        InteractiveOptionUseCostReductionPromptState {
                            player_id,
                            cost_target,
                            source,
                            mode,
                            cost_policy,
                            key,
                            choices: Vec::new(),
                            outer_conts: Vec::new(),
                        },
                    ),
                ],
            });
            return true;
        }

        // Mandatory reducer — run the pay_cost directly; its own (parking)
        // selection IS the first prompt. If it PARKS, the continuation re-enters
        // `play_option_core` → abort here (return true). If it resolves
        // synchronously, the reduction was credited inline and the ORIGINAL
        // `play_option_core` frame continues — return false.
        self.run_interactive_option_use_reducer_pay_cost(
            key,
            cost_target,
            player_id,
            source,
            mode,
            cost_policy,
        )
    }

    pub(crate) fn run_interactive_option_use_cost_reduction_prompt_step(
        &mut self,
        state: InteractiveOptionUseCostReductionPromptState,
        action_id: u16,
        is_pass: bool,
    ) {
        if !state.choices.is_empty() {
            if is_pass {
                for k in state.choices {
                    if !self.interactive_option_use_reducers_processed.contains(&k) {
                        self.interactive_option_use_reducers_processed.push(k);
                    }
                }
                let _ = self.play_option_core(
                    state.player_id,
                    state.source,
                    Some(state.mode),
                    state.cost_policy,
                );
                return;
            }
            let idx =
                action_id.saturating_sub(crate::action::space::HAND_EFFECT_START) as usize;
            let Some(chosen_key) = state.choices.get(idx).cloned() else {
                let _ = self.play_option_core(
                    state.player_id,
                    state.source,
                    Some(state.mode),
                    state.cost_policy,
                );
                return;
            };
            if !self
                .interactive_option_use_reducers_processed
                .contains(&chosen_key)
            {
                self.interactive_option_use_reducers_processed
                    .push(chosen_key.clone());
            }
            let parked = self.run_interactive_option_use_reducer_pay_cost(
                chosen_key,
                state.cost_target,
                state.player_id,
                state.source,
                state.mode,
                state.cost_policy,
            );
            if !parked {
                let _ = self.play_option_core(
                    state.player_id,
                    state.source,
                    Some(state.mode),
                    state.cost_policy,
                );
            }
            return;
        }

        if is_pass {
            let _ = self.play_option_core(
                state.player_id,
                state.source,
                Some(state.mode),
                state.cost_policy,
            );
            return;
        }

        let parked = self.run_interactive_option_use_reducer_pay_cost(
            state.key,
            state.cost_target,
            state.player_id,
            state.source,
            state.mode,
            state.cost_policy,
        );
        if !parked {
            let _ = self.play_option_core(
                state.player_id,
                state.source,
                Some(state.mode),
                state.cost_policy,
            );
        }
    }

    /// Run a field-hosted interactive Option-use reducer's `pay_cost`. Returns
    /// `true` if it PARKED (the continuation that credits the reduction +
    /// re-enters `play_option_core` is wired behind the park), `false` if it
    /// resolved synchronously (the reduction was credited into
    /// `pending_interactive_option_use_reduction` iff actually paid; the CALLER
    /// drives the play — this does NOT re-enter on the synchronous path).
    /// `G-COST-REDUCTION-INTERACTIVE-PAY-COST`.
    #[allow(clippy::too_many_arguments)]
    fn run_interactive_option_use_reducer_pay_cost(
        &mut self,
        key: CostReductionKey,
        cost_target: CostTargetContext,
        player_id: PlayerId,
        source: OptionSource,
        mode: OptionPlayMode,
        cost_policy: OptionCostPolicy,
    ) -> bool {
        let amount = self
            .inspect_cost_reduction_candidate(&key, Some(cost_target))
            .unwrap_or(0);
        // `effects_for_card_owned` returns an OWNED Vec rebuilt each call, so move
        // the (non-`Clone`) boxed `pay_cost_fn` out of it.
        let Some(mut effects) = self.effects_for_card_owned(&key.card_id, key.source_card) else {
            return false;
        };
        let Some(effect) = effects.get_mut(key.effect_slot as usize) else {
            return false;
        };
        let max_per_turn = effect.max_per_turn;
        let Some(pay_cost_fn) = effect.pay_cost_fn.take() else {
            return false;
        };

        let pending_before = self.pending_selection.is_some();
        let (synchronous_ok, cost_unpayable) = {
            let mut ctx = EffectContext::new_with_cost_target(
                self,
                key.source_card,
                key.source_permanent,
                key.controller,
                cost_target.card,
                cost_target.from_hand,
            );
            ctx.cost_is_digivolve = cost_target.is_digivolve;
            let ok = pay_cost_fn(&mut ctx);
            (ok, ctx.cost_unpayable)
        };
        let parked = !pending_before && self.pending_selection.is_some();

        if parked {
            if max_per_turn > 0 {
                self.record_cost_reducer_activation(&key);
            }
            self.wrap_interactive_option_use_reducer_continuation(
                amount,
                player_id,
                source,
                mode,
                cost_policy,
            );
            return true;
        }

        if synchronous_ok && !cost_unpayable {
            if max_per_turn > 0 {
                self.record_cost_reducer_activation(&key);
            }
            self.pending_interactive_option_use_reduction += amount;
        }
        false
    }

    /// Wrap the parked pay_cost selection so its resolution credits `amount`
    /// into `pending_interactive_option_use_reduction` and re-enters
    /// `play_option_core`. `G-COST-REDUCTION-INTERACTIVE-PAY-COST`.
    fn wrap_interactive_option_use_reducer_continuation(
        &mut self,
        amount: i32,
        player_id: PlayerId,
        source: OptionSource,
        mode: OptionPlayMode,
        cost_policy: OptionCostPolicy,
    ) {
        let Some(mut pending) = self.pending_selection.take() else {
            return;
        };
        // Resume-aware (make-engine-cloneable Batch 2): defer onto the resume
        // channel when the parked select is data-driven (closure bypassed).
        if self.pending_selection_resume.is_some() || pending.card_choice.is_some() {
            self.pending_selection = Some(pending);
            self.after_selection_resume_hooks.0.push(
                crate::resume::AfterSelectionHook::InteractiveOptionUseReducer {
                    amount,
                    player_id,
                    source,
                    mode,
                    cost_policy,
                },
            );
            return;
        }
        let original_callback = pending.callback;
        pending.callback = Box::new(move |game: &mut Game, action_id: u16| {
            original_callback(game, action_id);
            game.resume_interactive_option_use_reducer_after_pending(
                amount,
                player_id,
                source,
                mode,
                cost_policy,
            );
        });
        let original_decline = pending.on_decline.take();
        pending.on_decline = original_decline.map(|orig| {
            Box::new(move |game: &mut Game| {
                orig(game);
                game.resume_interactive_option_use_reducer_after_pending(
                    amount,
                    player_id,
                    source,
                    mode,
                    cost_policy,
                );
            }) as crate::selection::DeclineCallback
        });
        self.pending_selection = Some(pending);
    }

    /// Resume the Option-use play after the interactive reducer's parked
    /// pay_cost resolves. If it installed a FURTHER selection, re-wrap; else
    /// credit the reduction and re-enter `play_option_core`.
    /// `G-COST-REDUCTION-INTERACTIVE-PAY-COST`.
    pub(crate) fn resume_interactive_option_use_reducer_after_pending(
        &mut self,
        amount: i32,
        player_id: PlayerId,
        source: OptionSource,
        mode: OptionPlayMode,
        cost_policy: OptionCostPolicy,
    ) {
        if self.pending_selection.is_some() {
            self.wrap_interactive_option_use_reducer_continuation(
                amount,
                player_id,
                source,
                mode,
                cost_policy,
            );
            return;
        }
        // The parked pay_cost resolved (the mandatory Tamer pick paid the cost).
        // Drain any VARIABLE `delete_for_cost_reduction` amount so it never leaks
        // into a later cost. `G-ENGINE-COST-REDUCTION-INTERACTIVE-DELETE-COST`.
        let variable = self
            .pending_cost_reduction_amount_override
            .take()
            .unwrap_or(0);
        self.pending_interactive_option_use_reduction += amount + variable;
        let _ = self.play_option_core(player_id, source, Some(mode), cost_policy);
    }

    /// Install the dual-mode mode-select prompt for a Plug-In Option that
    /// is both a Standard `[Main]` Option and a Link Option. `legal_modes`
    /// holds the modes the player may legally choose right now — this is
    /// reached only when there are two (a single legal mode plays
    /// directly). The selection callback re-enters `play_option_core` with
    /// the chosen mode. The mode-select surfaces as a normal
    /// `pending_selection`, so every legal play mode is exposed to the
    /// action space (no-approximations policy).
    pub(crate) fn install_option_mode_select(
        &mut self,
        player_id: PlayerId,
        source: OptionSource,
        card_handle: crate::card_source::CardHandle,
        legal_modes: Vec<OptionPlayMode>,
        cost_policy: OptionCostPolicy,
    ) {
        use crate::action::space::HAND_EFFECT_START;

        let mut valid_action_ids: Vec<u16> = Vec::with_capacity(legal_modes.len());
        let mut choices: Vec<crate::selection::EffectChoiceEntry> =
            Vec::with_capacity(legal_modes.len());
        for (i, mode) in legal_modes.iter().enumerate() {
            let action_id = HAND_EFFECT_START + i as u16;
            valid_action_ids.push(action_id);
            let label = match mode {
                OptionPlayMode::Link { cost } => {
                    format!("Plug in via Link Requirements (Cost {cost})")
                }
                _ => "Play as a [Main] Option".to_string(),
            };
            choices.push(crate::selection::EffectChoiceEntry {
                count_choice: None,
                label,
                action_id,
                source_card: Some(card_handle),
                source_kind: Some(EffectSourceKind::Option),
                timing: None,
                is_optional: false,
                keyword: None,
                observation_metadata: Default::default(),
            });
        }

        let modes = legal_modes;
        // make-engine-cloneable: capture the modes for the data frame before the
        // closure moves them.
        let modes_for_resume = modes.clone();
        let previous_phase = self.current_phase;
        self.current_phase = GamePhase::EffectChoice;
        self.pending_selection = Some(PendingSelection {
            card_choice: None,
            zone_owner: None,
            kind: SelectionKind::EffectChoice,
            selecting_player: player_id,
            previous_phase,
            valid_action_ids,
            is_optional: false,
            prompt: "Choose how to play this Plug-In Option".to_string(),
            effect_choices: Some(choices),
            source_card: card_handle,
            source_permanent: None,
            source_kind: EffectSourceKind::Option,
            callback: Box::new(move |game: &mut Game, action_id: u16| {
                let index = action_id.saturating_sub(HAND_EFFECT_START) as usize;
                let mode = modes
                    .get(index)
                    .copied()
                    .unwrap_or(OptionPlayMode::Standard);
                let _ = game.play_option_core(player_id, source, Some(mode), cost_policy);
            }),
            on_decline: None,
        });
        // Park the data frame: resolves via `run_option_mode_select_step`. An
        // effect-initiated option play can nest this mid-clause, so it threads
        // `outer_conts`.
        self.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::OptionModeSelect(
                OptionModeSelectState {
                    player_id,
                    source,
                    modes: modes_for_resume,
                    cost_policy,
                    outer_conts: Vec::new(),
                },
            )],
        });
    }

    /// Enqueue every `OptionMain` effect declared by `card_id` directly
    /// against the in-flight `pending_option` card. Options aren't on the
    /// battle area, so `TriggerSource::PlayerBattleArea` / `Permanent` can't
    /// find them — we push directly into `effect_queue` with the card handle
    /// and a `None` source permanent.
    pub(crate) fn enqueue_option_main_from_pending(
        &mut self,
        card_id: &str,
        card_handle: crate::card_source::CardHandle,
        owner: PlayerId,
        link_mode: bool,
    ) {
        let Some(effects) = self.effects_for_card(card_id, card_handle) else {
            return;
        };
        let tp = self.turn_player();
        let is_turn_player = owner == tp;
        for (slot, effect) in effects.iter().enumerate() {
            if effect.timing != EffectTiming::OptionMain {
                continue;
            }
            // Fork on the resolved play mode. A link-declaration effect
            // (`link_cost.is_some()` — DSL `link_requirement` or a
            // hand-written `.link(..).process(..)` Link Option) belongs to
            // the Link play; a non-link `OptionMain` effect is the Standard
            // `[Main]` body. Enqueuing only the matching set keeps a
            // dual-mode Plug-In's two bodies from cross-firing — and avoids
            // a spurious `TriggerOrder` prompt between them.
            if effect.link_cost.is_some() != link_mode {
                continue;
            }
            self.push_effect_with_identity(QueuedEffect {
                source_identity: None,
                source_card: card_handle,
                source_permanent: None,
                source_kind: EffectSourceKind::Option,
                attribution_source_card: None,
                attribution_source_kind: None,
                bypass_once_per_turn: false,
                controller: owner,
                timing: EffectTiming::OptionMain,
                trigger_context: None,
                effect_slot: slot as u8,
                is_optional: effect.optional,
                is_turn_player,
                card_id: card_id.to_string(),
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

    pub(crate) fn fire_on_link_after_option_placed(
        &mut self,
        host: PermanentHandle,
        linked_card: crate::card_source::CardHandle,
    ) {
        // Fire OnLink globally - every player's battle area scans for
        // OnLink-timed effects. Load-bearing for Appmon-trait cards. The
        // `Linked` trigger source carries the just-linked card so a
        // `WhenLinked` self-filter (`event_card == source_card`) can fire
        // for exactly the card that attached, not every sibling (design D6).
        for pid in 0..self.players.len() {
            self.enqueue_triggered(
                EffectTiming::OnLink,
                TriggerSource::Linked {
                    player: pid as PlayerId,
                    host,
                    card: linked_card,
                },
            );
        }
        // `maybe_drain` defers when inside a select-callback or outer-tail
        // scope (post-2026-05-23 G-DSL-OUTER-TAIL-NESTED-PARK fix). The
        // scope's exit hook flushes the queue at a safe checkpoint.
        // Behavior is unchanged at top-level callers (counter is 0).
        self.maybe_drain_effect_queue();
        if self.pending_selection.is_some() {
            self.pending_option_placed_turn_check = true;
            return;
        }

        // Link lifecycle complete — check if memory state demands turn transition.
        // The Standard Option path hits this via `advance_pending_option`; the
        // Link path bypasses that dispatcher (host-select callback calls this
        // directly), so we must invoke `check_turn_end` ourselves.
        self.check_turn_end();
    }
}
