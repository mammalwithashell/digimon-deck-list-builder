//! Binding-consuming zone-move step lowering. Phase 2b covers
//! `AddToHandFromDeck`, `AddToHandFromTrash`, and the reveal-pool / security-mark
//! family added in Task 5.

use digimon_dsl::compiled::{
    CompiledBindingRef, CompiledFormula, CompiledPredicate, CompiledStep, CompiledZone,
};
use std::sync::Arc;

use crate::dsl_cards::binding_ref::{resolve_binding_ref, ResolvedBinding};
use crate::dsl_cards::bindings::Bindings;
use crate::dsl_cards::formula_eval;
use crate::dsl_cards::predicate::{eval_predicate_with_bindings, PredicateSubject};
use crate::dsl_cards::step::{resolve_player, run_steps_with_runtime, StepRuntime};
use crate::effect_context::{EffectContext, EffectReadContext};
use crate::enums::{GamePhase, PlayerId};
use crate::permanent::PermanentHandle;
use crate::selection::{PendingSelection, SelectionKind, UnionZoneOrigin};

fn singleton_card(resolved: ResolvedBinding) -> Option<crate::card_source::CardHandle> {
    match resolved {
        ResolvedBinding::Card(h) => Some(h),
        ResolvedBinding::CardList(cards) if cards.len() == 1 => cards.first().copied(),
        _ => None,
    }
}

/// collapse §2.1 — flatten a binding into all its card handles (a single
/// `Card` → one handle; a `CardList` → every handle, in pick order). Used by
/// the reveal-pool move verbs so an "add/trash/return up to N" bucket bound to
/// a multi-card list moves ALL its cards, not just the first (fixes EX5-015's
/// single-card cap and is the multi-card half of `reveal_search`).
fn resolved_cards(resolved: ResolvedBinding) -> Vec<crate::card_source::CardHandle> {
    match resolved {
        ResolvedBinding::Card(h) => vec![h],
        ResolvedBinding::CardList(cards) => cards,
        _ => Vec::new(),
    }
}

fn install_may_add_top_security_to_hand(
    ctx: &mut EffectContext<'_>,
    target_player: PlayerId,
    cost: bool,
) {
    let security_len = ctx.game.player(target_player).security.len();
    if security_len == 0 {
        if cost {
            ctx.game.dsl_clause_aborted = true;
        }
        return;
    }

    let top_index = security_len - 1;
    let top_card = ctx.game.player(target_player).security[top_index].handle();
    let Some(owner) = crate::owned_card_choice::OwnedCardChoice::security(
        ctx.game, target_player, vec![top_index], true,
    ) else { return; };
    let valid_action_ids = owner.valid_action_ids(ctx.game);
    let selecting_player = ctx.override_selecting_player().unwrap_or(ctx.player);
    let controller = ctx.player;
    let override_pin = ctx.override_selecting_player();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let previous_phase = ctx.game.current_phase;
    // Resumable-VM (make-engine-cloneable): capture for the data frame parked
    // alongside the closure below.
    let trigger_context = ctx.game.current_trigger_context.clone();

    ctx.game.current_phase = GamePhase::SelectSecurity;
    ctx.game.pending_selection = Some(PendingSelection {
        card_choice: Some(owner),
        zone_owner: Some(target_player),
        kind: SelectionKind::Security,
        selecting_player,
        previous_phase,
        valid_action_ids,
        is_optional: true,
        prompt: "Add top security to hand".to_string(),
        effect_choices: None,
        source_card,
        source_permanent,
        source_kind,
        callback: Box::new(move |game, _action_id| {
            // The actor may add only the physical top presented by this page.
            if game.player(target_player).security.last().map(|card| card.handle()) != Some(top_card) {
                return;
            }
            let mut cb_ctx = EffectContext::new_with_source_kind_and_override(
                game,
                source_card,
                source_permanent,
                source_kind,
                controller,
                override_pin,
            );
            cb_ctx.add_top_security_to_hand(target_player);
        }),
        on_decline: Some(Box::new(move |game| {
            if cost {
                game.dsl_clause_aborted = true;
            }
        })),
    });
    // Park the data frame alongside the closure (coexistence): driven by
    // run_resume's Security{post:Some(AddTopToHand)} arm. `inner_tail` is empty —
    // this step has no tail of its own; the clause's following steps are composed
    // onto the frame's `outer_conts` by the dispatcher's park_pending_selection_tail.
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
                select_kind: crate::resume::ResumeSelectKind::Security {
                    of_player: target_player,
                    post: Some(crate::resume::SecurityPostAction::AddTopToHand),
                },
                bind_as: None,
                inner_tail: Arc::new(Vec::new()),
                outer_conts: Vec::new(),
                bindings: Bindings::new(),
                runtime: StepRuntime::default(),
                trigger_context,
                decline: crate::resume::ResumeDecline::RunTail {
                    tail: Arc::new(Vec::new()),
                    aborts_clause: cost,
                },
            }],
        });
    }
}

/// Returns `true` if `step` is a zone-move family handled here. Unknown
/// steps fall through (the caller may try other families).
///
/// Changed in Task 5: third parameter is now `&mut Bindings` so that
/// `RevealTopDeck` can produce a named binding for the revealed card.
pub fn try_run(
    step: &CompiledStep,
    ctx: &mut EffectContext<'_>,
    bindings: &mut Bindings,
    runtime: &StepRuntime,
) -> bool {
    match step {
        CompiledStep::PlayToBreedingFromHand { of, hand_index } => {
            let player = resolve_player(ctx, *of);
            // Only an actual selected hand binding is meaningful here. Resolve
            // its pinned identity again after any intervening prompt.
            if let Some(ResolvedBinding::HandIndex(owner, index)) = resolve_binding_ref(hand_index, ctx, bindings) {
                if owner == player {
                    let _ = ctx.play_to_breeding_from_hand(player, index as usize);
                }
            }
            true
        }
        CompiledStep::PlayToBreedingFromTrash { of, trash_index } => {
            let player = resolve_player(ctx, *of);
            // The binding addresses the card by trash index, or by card handle
            // (`select_trash` binds a TrashIndex; re-resolve after any prompt).
            let located = match resolve_binding_ref(trash_index, ctx, bindings) {
                Some(ResolvedBinding::TrashIndex(owner, i)) => Some((owner, i as usize)),
                Some(ResolvedBinding::Card(h)) => {
                    ctx.game.player(player).trash.iter().position(|c| c.handle() == h).map(|i| (player, i))
                }
                _ => None,
            };
            if let Some((owner, index)) = located {
                if owner == player {
                    let _ = ctx.play_to_breeding_from_trash(player, index);
                }
            }
            true
        }
        CompiledStep::BounceSelf => {
            let _ = ctx.bounce_self();
            true
        }
        CompiledStep::PlaceSelfAtSecurity { position, face_up } => {
            let position = super::map_stack_position(*position);
            let _ = ctx.place_self_at_security(position, *face_up);
            true
        }
        CompiledStep::PlaceSelfOptionAtSecurity { position, face_up } => {
            let position = super::map_stack_position(*position);
            let _ = ctx.place_self_option_at_security(position, *face_up);
            true
        }
        CompiledStep::AddToHandFromTrash { of, card } => {
            let Some(resolved) = resolve_binding_ref(card, ctx, bindings) else {
                return true;
            };
            let p = resolve_player(ctx, *of);
            // Resolve the trash slot → CardHandle → engine API. If the
            // binding is a CardHandle directly, pass it through.
            let (owner, handle) = match resolved {
                ResolvedBinding::TrashIndex(owner, i) => {
                    let handle = ctx
                        .game
                        .player(owner)
                        .trash
                        .get(i as usize)
                        .map(|cs| cs.handle());
                    (owner, handle)
                }
                ResolvedBinding::Card(h) => (p, Some(h)),
                _ => (p, None),
            };
            if let Some(h) = handle {
                if ctx.add_to_hand_from_trash(owner, h) {
                    bindings.record_added_to_hand(h);
                }
            }
            true
        }
        CompiledStep::AddToHandFromSecurity { of, card } => {
            let Some(resolved) = resolve_binding_ref(card, ctx, bindings) else {
                return true;
            };
            let p = resolve_player(ctx, *of);
            if let ResolvedBinding::Card(h) = resolved {
                if ctx.add_to_hand_from_security(p, h) {
                    bindings.record_added_to_hand(h);
                }
            }
            true
        }
        CompiledStep::AddTopSecurityToHand { of } => {
            let p = resolve_player(ctx, *of);
            if let Some(card) = ctx.game.player(p).security.last().map(|c| c.handle()) {
                if ctx.add_top_security_to_hand(p) {
                    bindings.record_added_to_hand(card);
                }
            }
            true
        }
        // EX11-025 FunBeemon "Add your top face-down security card to the hand":
        // the first FACE-DOWN card from the top (the stack's last element) —
        // face-up cards (CR 3-7-4 / 15-14-5) are skipped, never taken. DCGO
        // walks `SecurityCards` and takes the first `IsFlipped` (face-down)
        // card. No-op when the stack holds no face-down card.
        CompiledStep::AddTopFaceDownSecurityToHand { of } => {
            let p = resolve_player(ctx, *of);
            let target = {
                let player = ctx.game.player(p);
                player
                    .security
                    .iter()
                    .rev()
                    .find(|c| !player.face_up_security.contains(&c.card_index))
                    .map(|c| c.handle())
            };
            if let Some(card) = target {
                if ctx.add_to_hand_from_security(p, card) {
                    bindings.record_added_to_hand(card);
                }
            }
            true
        }
        CompiledStep::AddBottomSecurityToHand { of } => {
            let p = resolve_player(ctx, *of);
            ctx.add_bottom_security_to_hand(p);
            true
        }
        CompiledStep::MayAddTopSecurityToHand { of, cost } => {
            let p = resolve_player(ctx, *of);
            install_may_add_top_security_to_hand(ctx, p, *cost);
            true
        }
        CompiledStep::AddToHandFromDeck { of, card } => {
            // Phase 2b has no way to bind a deck card (no SelectDeck variant
            // and RevealTopDeck binds into the reveal pool, not deck). The
            // only reachable case is a direct Card(handle) binding, which a
            // future step could set up. Keep behaviour strict: no-op unless
            // we have a concrete CardHandle.
            let Some(resolved) = resolve_binding_ref(card, ctx, bindings) else {
                return true;
            };
            let p = resolve_player(ctx, *of);
            if let ResolvedBinding::Card(h) = resolved {
                if ctx.add_to_hand_from_deck(p, h) {
                    bindings.record_added_to_hand(h);
                }
            }
            true
        }

        // ── Task 5: reveal-pool consumers ────────────────────────────────────
        CompiledStep::AddToHandFromReveal { of, card } => {
            let Some(resolved) = resolve_binding_ref(card, ctx, bindings) else {
                return true;
            };
            let p = resolve_player(ctx, *of);
            for h in resolved_cards(resolved) {
                if ctx.add_to_hand_from_reveal(p, h) {
                    bindings.record_added_to_hand(h);
                }
            }
            true
        }

        CompiledStep::AddThisOptionToHand => {
            ctx.add_pending_security_to_hand();
            true
        }

        CompiledStep::Recover { of, count } => {
            let p = resolve_player(ctx, *of);
            ctx.recover_from_deck(p, *count);
            true
        }

        CompiledStep::TrashFromReveal { of, card } => {
            let Some(resolved) = resolve_binding_ref(card, ctx, bindings) else {
                return true;
            };
            let p = resolve_player(ctx, *of);
            for h in resolved_cards(resolved) {
                ctx.trash_from_reveal(p, h);
            }
            true
        }

        CompiledStep::TrashSelectedSourcesAsCost {
            source_refs,
            min_count,
            is_digi_burst,
        } => {
            let Some(selected) = bindings.get_source_refs(source_refs) else {
                ctx.cost_unpayable = true;
                return true;
            };
            let required = min_count.map(usize::from).unwrap_or(selected.len());
            // A declared short payment (e.g. optional 0/1 picks for a cost of
            // two) is a decline; do not move even those selected cards.
            if selected.len() < required || selected.iter().any(|source| {
                ctx.source_card_trash_blocked(source.permanent, source.card)
                    || !ctx.game.player(source.permanent.player).battle_area
                        .get(source.permanent.index as usize).is_some_and(|perm| {
                            perm.card_sources.iter().take(perm.card_sources.len().saturating_sub(1))
                                .any(|card| card.handle() == source.card)
                        })
            }) {
                ctx.cost_unpayable = true;
                return true;
            }
            // The selected cards are trashed at the same time: one event
            // (§15-5-2).
            let event = ctx.game.begin_source_move_event();
            let prev_digi_burst = ctx.game.pending_digi_burst_source_trash;
            ctx.game.pending_digi_burst_source_trash = *is_digi_burst;
            let paid: Vec<_> = selected
                .into_iter()
                .filter(|source| ctx.trash_card_source(source.permanent, source.card))
                .collect();
            ctx.game.pending_digi_burst_source_trash = prev_digi_burst;
            ctx.game.end_source_move_event(event);
            ctx.cost_unpayable = paid.len() < required;
            if !paid.is_empty() {
                bindings.record_trashed_sources(paid.len());
            }
            // Publish actual removals for per-card effects, formulas, and
            // outer continuations. The binding never claims a refused trash.
            bindings.insert_source_refs(source_refs, paid);
            true
        }

        CompiledStep::TrashSelectedSources { source_refs } => {
            if let Some(source_refs) = bindings.get_source_refs(source_refs) {
                // The selected cards are trashed at the same time: one event
                // (§15-5-2).
                let event = ctx.game.begin_source_move_event();
                let mut trashed = 0usize;
                for source_ref in source_refs {
                    // Soft-fail bool discarded per
                    // `fix-trash-card-source-stale-handle`: any pick that
                    // went stale between SourceMulti submit and this loop
                    // silently no-ops. Subsequent picks in the loop still
                    // get their own trash attempt. Mirrors DCGO
                    // `SelectTrashDigivolutionCards` per-permanent
                    // interleave + `ITrashDigivolutionCards` filter-then-
                    // trash-survivors shape.
                    if ctx.trash_card_source(source_ref.permanent, source_ref.card) {
                        trashed += 1;
                    }
                }
                if trashed > 0 {
                    bindings.record_trashed_sources(trashed);
                }
                ctx.game.end_source_move_event(event);
            }
            true
        }

        // G-ENGINE-SAME-LEVEL-SOURCE-PAIR-SELECTION — trash a
        // `select_materials` card-list binding from `target`'s digivolution
        // cards. Same per-card soft-fail contract as `TrashSelectedSources`;
        // `trash_card_source` honors `ImmuneFromStackTrashing`.
        CompiledStep::TrashSelectedMaterials { target, cards } => {
            let Some(ResolvedBinding::Permanent(carrier)) =
                resolve_binding_ref(target, ctx, bindings)
            else {
                return true;
            };
            let Some(resolved) = resolve_binding_ref(cards, ctx, bindings) else {
                return true;
            };
            // One effect step: one event (§15-5-2).
            let event = ctx.game.begin_source_move_event();
            let mut trashed = 0usize;
            for card in resolved_cards(resolved) {
                if ctx.trash_card_source(carrier, card) {
                    trashed += 1;
                }
            }
            if trashed > 0 {
                bindings.record_trashed_sources(trashed);
            }
            ctx.game.end_source_move_event(event);
            true
        }

        CompiledStep::PlaceSelectedCardUnderTamer {
            card,
            tamer,
            face_down,
            bind_as,
        } => {
            let Some(ResolvedBinding::Permanent(tamer)) = resolve_binding_ref(tamer, ctx, bindings)
            else {
                return true;
            };
            if let Some(card) =
                place_selected_card_under_tamer(ctx, bindings, card, tamer, *face_down)
            {
                if let Some(name) = bind_as {
                    bindings.insert_card(name, card);
                }
            }
            true
        }

        CompiledStep::MoveSelfOptionUnderPermanent { target, face_down } => {
            // G-MOVE-SELF-OPTION-UNDER-PERMANENT: relocate THIS effect's source
            // Option (an in-battle-area field Option) face-down under the chosen
            // own permanent. Fires neither OnOptionTrashed nor
            // OnDigivolutionCardTrashed. No-op (silent) when the target binding
            // is unset / not a permanent — the caller's tail (draw + memory)
            // must NOT run unless the relocate succeeded, so the YAML gates the
            // draw/memory on this step via the engine's success here.
            if let Some(ResolvedBinding::Permanent(target_handle)) =
                resolve_binding_ref(target, ctx, bindings)
            {
                let _ = ctx.move_self_option_under_permanent(target_handle, *face_down);
            }
            true
        }

        CompiledStep::PlaceSelfUnderPermanent { target, face_down } => {
            // G-OPTION-PLACE-SELF-UNDER-PERMANENT-DSL: place THIS effect's
            // source Option as the bottom digivolution card of the chosen own
            // permanent. Composes with the [Main] Option-play path — the
            // engine primitive claims the in-flight `pending_option`, so the
            // later `dispose_option` finds nothing and the Option is seated
            // (face-up by default) instead of trashed. No-op (silent) when
            // the target binding is unset / not a permanent — the preceding
            // select self-skipped with no candidate (DCGO: the placement
            // select is mandatory IF a candidate exists, silently skipped if
            // none), and the Option then disposes normally.
            if let Some(ResolvedBinding::Permanent(target_handle)) =
                resolve_binding_ref(target, ctx, bindings)
            {
                let _ = ctx.place_self_under_permanent(target_handle, *face_down);
            }
            true
        }

        CompiledStep::PlaceSelectedSourcesUnderTamer {
            source_refs,
            tamer,
            bind_count_as,
        } => {
            let Some(ResolvedBinding::Permanent(tamer)) = resolve_binding_ref(tamer, ctx, bindings)
            else {
                return true;
            };
            let moved = bindings
                .get_source_refs(source_refs)
                .map(|refs| ctx.move_selected_sources_under_tamer(refs, tamer))
                .unwrap_or(0);
            if let Some(name) = bind_count_as {
                bindings.insert_literal(name, moved as i64);
            }
            true
        }

        CompiledStep::MoveMatchingSourcesUnderTamer {
            from,
            tamer,
            filter,
            bind_count_as,
        } => {
            let Some(ResolvedBinding::Permanent(from)) = resolve_binding_ref(from, ctx, bindings)
            else {
                return true;
            };
            let Some(ResolvedBinding::Permanent(tamer)) = resolve_binding_ref(tamer, ctx, bindings)
            else {
                return true;
            };
            let source_card = ctx.source_card;
            let source_permanent = ctx.source_permanent;
            let source_kind = ctx.source_kind;
            let player = ctx.player;
            let filter = filter.clone();
            let filter_bindings = bindings.clone();
            let moved =
                ctx.move_all_matching_sources_under_tamer(from, tamer, move |game, card| {
                    let read = EffectReadContext::new_with_source_kind(
                        game,
                        source_card,
                        source_permanent,
                        source_kind,
                        player,
                    );
                    eval_predicate_with_bindings(
                        &filter,
                        &read,
                        PredicateSubject::Card(card),
                        Some(&filter_bindings),
                    )
                });
            if let Some(name) = bind_count_as {
                bindings.insert_literal(name, moved as i64);
            }
            true
        }

        // G-DSL-COST-RETURN-SELF-DIGI-CARD-BY-NAME — return each selected
        // digivolution source card to its OWNER's hand (a return, not a
        // trash: fires no `OnDigivolutionCardTrashed`).
        CompiledStep::ReturnSelectedSourcesToHand { source_refs } => {
            if let Some(source_refs) = bindings.get_source_refs(source_refs) {
                for source_ref in source_refs {
                    ctx.return_card_source_to_hand(source_ref.permanent, source_ref.card);
                }
            }
            true
        }

        // G-RETURN-SELECTED-SOURCE-TO-DECK-BOTTOM — deck-routing sibling of
        // `ReturnSelectedSourcesToHand`: return each selected digivolution
        // source card to its OWNER's deck (top or bottom). A return, not a
        // trash: fires no `OnDigivolutionCardTrashed`.
        CompiledStep::ReturnSelectedMaterialsToDeck {
            target,
            cards,
            position,
        } => {
            let Some(ResolvedBinding::Permanent(carrier)) =
                resolve_binding_ref(target, ctx, bindings)
            else {
                return true;
            };
            let Some(resolved) = resolve_binding_ref(cards, ctx, bindings) else {
                return true;
            };
            let to_bottom =
                super::map_stack_position(*position) == crate::enums::StackPosition::Bottom;
            let event = ctx.game.begin_source_move_event();
            for card in resolved_cards(resolved) {
                if ctx.return_card_source_to_deck(carrier, card, to_bottom) {
                    bindings.record_returned_to_deck(card);
                }
            }
            ctx.game.end_source_move_event(event);
            true
        }
        CompiledStep::ReturnSelectedSourcesToDeck {
            source_refs,
            position,
        } => {
            let to_bottom =
                super::map_stack_position(*position) == crate::enums::StackPosition::Bottom;
            if let Some(source_refs) = bindings.get_source_refs(source_refs) {
                // The selected cards are returned at the same time: one event
                // (§15-5-2), whose observers wait for the effect (§15-8-3-2).
                let event = ctx.game.begin_source_move_event();
                for source_ref in source_refs {
                    ctx.return_card_source_to_deck(
                        source_ref.permanent,
                        source_ref.card,
                        to_bottom,
                    );
                }
                ctx.game.end_source_move_event(event);
            }
            true
        }

        // G-ENGINE-BATTLE-COMPARE-SOURCE-COUNT (EX13-076) — return EVERY
        // digivolution card of the target (its stack below the top card) to
        // the owners' deck, bottom-most source first. A return, not a trash.
        // Gated on the effect being able to affect the target (immunity).
        CompiledStep::ReturnAllSourcesToDeck { target, position } => {
            let to_bottom =
                super::map_stack_position(*position) == crate::enums::StackPosition::Bottom;
            if let Some(ResolvedBinding::Permanent(h)) = resolve_binding_ref(target, ctx, bindings)
            {
                if ctx.can_affect_permanent(h) {
                    let sources: Vec<crate::card_source::CardHandle> = ctx
                        .game
                        .player(h.player)
                        .battle_area
                        .get(h.index as usize)
                        .map(|perm| {
                            perm.card_sources
                                .iter()
                                .take(perm.card_sources.len().saturating_sub(1))
                                .map(|c| c.handle())
                                .collect()
                        })
                        .unwrap_or_default();
                    // Every digivolution card is returned at the same time:
                    // one event (§15-5-2).
                    let event = ctx.game.begin_source_move_event();
                    for card in sources {
                        ctx.return_card_source_to_deck(h, card, to_bottom);
                    }
                    ctx.game.end_source_move_event(event);
                }
            }
            true
        }

        CompiledStep::PlaySelectedSourcesFree { source_refs } => {
            if let Some(source_refs) = bindings.get_source_refs(source_refs) {
                ctx.play_selected_sources_without_cost(source_refs);
            }
            true
        }

        CompiledStep::ReturnToDeckFromReveal { of, card, position } => {
            let Some(resolved) = resolve_binding_ref(card, ctx, bindings) else {
                return true;
            };
            let p = resolve_player(ctx, *of);
            for h in resolved_cards(resolved) {
                if ctx.return_to_deck_from_reveal(p, h, super::map_stack_position(*position)) {
                    bindings.record_returned_to_deck(h);
                }
            }
            true
        }

        CompiledStep::RevealSecurity { of } => {
            let player = resolve_player(ctx, *of);
            ctx.game.reveal_security(player);
            true
        }
        CompiledStep::RevealTopDeck {
            of,
            count,
            zone,
            bind_as,
        } => {
            let p = resolve_player(ctx, *of);
            let handles = match zone {
                Some(CompiledZone::DigiEggDeck) => ctx.reveal_top_digitama(p, *count),
                _ => ctx.reveal_top_deck(p, *count),
            };
            // Single-card reveal with a bind_as name: expose the card to
            // downstream steps via a named binding.
            if *count == 1 {
                if let Some(name) = bind_as {
                    if let Some(&h) = handles.first() {
                        bindings.insert_card(name, h);
                    }
                }
            } else if let Some(name) = bind_as {
                bindings.insert_card_list(name, handles);
            }
            // Other reveal zones still use the normal deck path until they
            // have card-shaped fixtures.
            true
        }

        CompiledStep::PlaceRemainderOnDeck { of, position } => {
            let p = resolve_player(ctx, *of);
            ctx.place_remainder_on_deck(p, super::map_stack_position(*position));
            true
        }

        CompiledStep::TrashFromHandByIndex { of, hand_index } => {
            let Some(resolved) = resolve_binding_ref(hand_index, ctx, bindings) else {
                return true;
            };
            let p = resolve_player(ctx, *of);
            if let ResolvedBinding::HandIndex(owner, i) = resolved {
                debug_assert_eq!(
                    owner, p,
                    "trash_from_hand_by_index used a binding from a different player than `of`"
                );
                // Record the trashed identity so the `trashed_hand_card_matching`
                // / `effect_trashed_any_hand_card` result predicates can read
                // it (P-212). G-DSL-EFFECT-TRASHED-HAND-CARD.
                if let Some(trashed) = ctx.trash_from_hand_by_index(owner, i as usize) {
                    bindings.record_trashed_from_hand(trashed);
                }
            }
            true
        }

        CompiledStep::TrashHandList { of, cards } => {
            let Some(ResolvedBinding::CardList(handles)) = resolve_binding_ref(cards, ctx, bindings)
            else {
                return true;
            };
            let p = resolve_player(ctx, *of);
            for handle in handles {
                if let Some(idx) = ctx
                    .game
                    .player(p)
                    .hand
                    .iter()
                    .position(|c| c.handle() == handle)
                {
                    if let Some(trashed) = ctx.trash_from_hand_by_index(p, idx) {
                        bindings.record_trashed_from_hand(trashed);
                    }
                }
            }
            true
        }

        CompiledStep::ReturnSelfFromTrashToDeck { position } => {
            let card = ctx.source_card;
            let owner = ctx
                .game
                .players
                .iter()
                .enumerate()
                .find_map(|(pid, p)| {
                    p.trash
                        .iter()
                        .any(|c| c.handle() == card)
                        .then_some(pid as crate::enums::PlayerId)
                });
            if let Some(owner) = owner {
                let to_bottom =
                    super::map_stack_position(*position) == crate::enums::StackPosition::Bottom;
                let moved = if to_bottom {
                    ctx.return_trash_cards_to_deck_bottom(owner, &[card])
                } else {
                    ctx.return_trash_cards_to_deck_top(owner, &[card])
                };
                for h in moved {
                    bindings.record_returned_to_deck(h);
                }
            }
            true
        }

        CompiledStep::TrashUnionBound { binding } => {
            if let Some((card, origin, owner)) = bindings.get_union_card(binding) {
                match origin {
                    UnionZoneOrigin::Hand => {
                        if let Some(index) = ctx
                            .game
                            .player(owner)
                            .hand
                            .iter()
                            .position(|source| source.handle() == card)
                        {
                            if let Some(trashed) = ctx.trash_from_hand_by_index(owner, index) {
                                bindings.record_trashed_from_hand(trashed);
                            }
                        }
                    }
                    UnionZoneOrigin::Material { carrier, .. } => {
                        // Soft-fail bool discarded — see TrashSelectedSources
                        // above. Single-card union bindings (EX11-038) trash
                        // the picked card if still present; silently no-op
                        // if an intervening effect already removed it.
                        if ctx.trash_card_source(carrier, card) {
                            bindings.record_trashed_sources(1);
                        }
                    }
                    UnionZoneOrigin::Trash => {
                        // Already in trash; a trash-origin union binding is a
                        // paid cost with no additional zone move.
                    }
                }
            }
            true
        }

        // G-DSL-RETURN-UNION-BOUND-TO-DECK (EX7-043 Tankmon): return a
        // `select_union_zone`-bound card from its TRUE origin zone to the
        // top/bottom of its owner's deck. A return, not a trash — no
        // `OnDiscardHand` / `OnDigivolutionCardTrashed` fires. The moved
        // handle is recorded so `returned_card_matching` /
        // `effect_returned_any_card` predicates can inspect it.
        CompiledStep::ReturnUnionBoundToDeck { binding, position } => {
            let to_bottom =
                super::map_stack_position(*position) == crate::enums::StackPosition::Bottom;
            if let Some((card, origin, owner)) = bindings.get_union_card(binding) {
                let moved = match origin {
                    UnionZoneOrigin::Hand => ctx.return_hand_card_to_deck(owner, card, to_bottom),
                    UnionZoneOrigin::Trash => {
                        let moved = if to_bottom {
                            ctx.return_trash_cards_to_deck_bottom(owner, &[card])
                        } else {
                            ctx.return_trash_cards_to_deck_top(owner, &[card])
                        };
                        !moved.is_empty()
                    }
                    UnionZoneOrigin::Material { carrier, .. } => {
                        ctx.return_card_source_to_deck(carrier, card, to_bottom)
                    }
                };
                if moved {
                    bindings.record_returned_to_deck(card);
                }
            }
            true
        }

        CompiledStep::MarkSecurityFaceUp { of, card } => {
            let Some(resolved) = resolve_binding_ref(card, ctx, bindings) else {
                return true;
            };
            let p = resolve_player(ctx, *of);
            if let ResolvedBinding::Card(h) = resolved {
                // `mark_security_face_up` needs a &CardSource, but we only hold
                // a CardHandle. Search the target player's security zone for the
                // matching CardSource and clone it (CardSource: Clone) to avoid
                // aliasing `ctx.game` while calling the &mut method.
                //
                // Direct approach: `mark_security_face_up` sets
                // `player.face_up_security.insert(card.card_index)` and
                // `card_index == h.0` (CardHandle wraps the card_index as u16).
                // We replicate that here to avoid the intermediate clone dance.
                let in_security = ctx
                    .game
                    .player(p)
                    .security
                    .iter()
                    .any(|cs| cs.handle() == h);
                if in_security {
                    ctx.game.player_mut(p).face_up_security.insert(h.0);
                }
            }
            true
        }
        CompiledStep::FlipSecurityFaceUp { of } => {
            let p = resolve_player(ctx, *of);
            if ctx.flip_security_face_up(p) {
                bindings.record_flipped_security(1);
            }
            true
        }
        CompiledStep::FlipTopFaceUpSecurityFaceDown { of } => {
            let p = resolve_player(ctx, *of);
            if ctx.flip_top_face_up_security_face_down(p) {
                bindings.record_flipped_security(1);
            }
            true
        }
        CompiledStep::PlacePermanentOnSecurityObserved {
            of,
            target,
            position,
            face_up,
            include_sources,
        } => {
            let player = resolve_player(ctx, *of);
            if let Some(ResolvedBinding::Permanent(handle)) =
                resolve_binding_ref(target, ctx, bindings)
            {
                let position = super::map_stack_position(*position);
                if *include_sources {
                    if ctx.can_affect_permanent(handle) {
                        let _ = ctx.game.place_permanent_on_security_observed(
                            player, handle, position, *face_up, ctx.player,
                        );
                    }
                } else {
                    let _ = ctx.place_permanent_on_security(player, handle, position, *face_up);
                }
            }
            true
        }
        CompiledStep::SecurityPlaceStackedCard {
            bind_success_as: _,
            to_owner,
            carrier,
            source,
            source_index_from_top,
            of,
            position,
            face_up,
        } => {
            let target_player = resolve_player(ctx, *of);
            let position = super::map_stack_position(*position);
            let Some(ResolvedBinding::Permanent(carrier)) =
                resolve_binding_ref(carrier, ctx, bindings)
            else {
                return true;
            };
            let source_card = selected_security_source(ctx, bindings, carrier, source, *source_index_from_top);
            if let Some(source_card) = source_card {
                let target_player = if *to_owner {
                    let Some(owner) = ctx.game.player(carrier.player).battle_area
                        .get(carrier.index as usize)
                        .and_then(|p| p.card_sources.iter().find(|c| c.handle() == source_card))
                        .map(|c| c.owner) else { return true; };
                    owner
                } else { target_player };
                let _ = ctx.security_place_stacked_card(
                    carrier,
                    source_card,
                    target_player,
                    position,
                    *face_up,
                );
            }
            true
        }
        CompiledStep::SecurityPlaceTopStackedCard {
            bind_success_as: _,
            to_owner,
            carrier,
            of,
            position,
            face_up,
        } => {
            let target_player = resolve_player(ctx, *of);
            if let Some(ResolvedBinding::Permanent(carrier)) =
                resolve_binding_ref(carrier, ctx, bindings)
            {
                let target_player = if *to_owner {
                    ctx.game.player(carrier.player).battle_area
                        .get(carrier.index as usize).map(|p| p.top_card().owner)
                        .unwrap_or(target_player)
                } else { target_player };
                let position = super::map_stack_position(*position);
                let _ =
                    ctx.security_place_top_stacked_card(carrier, target_player, position, *face_up);
            }
            true
        }
        CompiledStep::SecurityPlaceTopCard {
            bind_success_as: _,
            to_owner,
            carrier,
            of,
            position,
            face_up,
        } => {
            let target_player = resolve_player(ctx, *of);
            if let Some(ResolvedBinding::Permanent(carrier)) =
                resolve_binding_ref(carrier, ctx, bindings)
            {
                let target_player = if *to_owner {
                    ctx.game.player(carrier.player).battle_area
                        .get(carrier.index as usize).map(|p| p.top_card().owner)
                        .unwrap_or(target_player)
                } else { target_player };
                let position = super::map_stack_position(*position);
                let _ = ctx.security_place_top_card(carrier, target_player, position, *face_up);
            }
            true
        }
        CompiledStep::ReturnAllTrashToDeckBottom { of } => {
            let player = resolve_player(ctx, *of);
            // The helper returns every moved card handle; record them in the
            // per-effect result log so a later `returned_card_matching` /
            // `effect_returned_any_card` predicate can inspect this return.
            // G-ANY-RETURNED-CARD-PREDICATE.
            let moved = ctx.return_all_trash_to_deck_bottom(player);
            for h in moved {
                bindings.record_returned_to_deck(h);
            }
            true
        }
        CompiledStep::ReturnTrashListToDeckBottom { of, cards, to_top } => {
            // G-ZONE-TRASH-TO-DECK / G-ZONE-SELECTED-TRASH-TO-DECK-TOP — move
            // exactly the bound card list out of trash to the deck top or
            // bottom, leaving the rest of the trash untouched. Accepts a
            // card-list binding (e.g. from `select_count_capped_multi`), a
            // single card, or a `select_trash` slot index.
            let player = resolve_player(ctx, *of);
            let handles: Vec<_> = match resolve_binding_ref(cards, ctx, bindings) {
                Some(ResolvedBinding::CardList(v)) => v,
                Some(ResolvedBinding::Card(h)) => vec![h],
                Some(ResolvedBinding::TrashIndex(owner, i)) => ctx
                    .game
                    .player(owner)
                    .trash
                    .get(i as usize)
                    .map(|cs| cs.handle())
                    .into_iter()
                    .collect(),
                _ => Vec::new(),
            };
            let moved = if *to_top {
                ctx.return_trash_cards_to_deck_top(player, &handles)
            } else {
                ctx.return_trash_cards_to_deck_bottom(player, &handles)
            };
            for h in moved {
                bindings.record_returned_to_deck(h);
            }
            true
        }
        CompiledStep::ReturnHandListToDeck { of, cards, to_top } => {
            // G-DSL-BLIND-OPP-HAND-PLACE (BT13-033) — move exactly the bound
            // hand cards out of `of`'s hand to the bottom (or top) of their
            // owners' decks, in pick order. A return, not a trash: no
            // `OnDiscardHand`. Each moved card is recorded so
            // `effect_returned_any_card` sees it.
            let player = resolve_player(ctx, *of);
            let handles: Vec<_> = match resolve_binding_ref(cards, ctx, bindings) {
                Some(ResolvedBinding::CardList(v)) => v,
                Some(ResolvedBinding::Card(h)) => vec![h],
                _ => Vec::new(),
            };
            for h in handles {
                if ctx.return_hand_card_to_deck(player, h, !*to_top) {
                    bindings.record_returned_to_deck(h);
                }
            }
            true
        }
        CompiledStep::MoveTrashCardToDeckTop { of, card } => {
            // G-ZONE-SELECTED-TRASH-TO-DECK-TOP — move exactly the one bound
            // trash card to the TOP of its owner's deck. `of` identifies whose
            // trash currently holds the card; the engine routes the card back
            // to its OWNER's deck.
            let Some(resolved) = resolve_binding_ref(card, ctx, bindings) else {
                return true;
            };
            let player = resolve_player(ctx, *of);
            let (owner, handle) = match resolved {
                ResolvedBinding::TrashIndex(owner, i) => {
                    let handle = ctx
                        .game
                        .player(owner)
                        .trash
                        .get(i as usize)
                        .map(|cs| cs.handle());
                    (owner, handle)
                }
                ResolvedBinding::Card(h) => (player, Some(h)),
                _ => (player, None),
            };
            if let Some(h) = handle {
                if ctx.move_trash_card_to_deck_top(owner, h) {
                    bindings.record_returned_to_deck(h);
                }
            }
            true
        }
        CompiledStep::TrashTopNDigivolutionCardsOfEach { of, n } => {
            let player = resolve_player(ctx, *of);
            let n = formula_to_u8(n, ctx, bindings);
            let trashed = ctx.trash_top_n_digivolution_cards_of_each(player, n);
            if trashed > 0 {
                bindings.record_trashed_sources(trashed);
            }
            true
        }
        CompiledStep::TrashTopStackedSources {
            target,
            count,
            include_top_card,
        } => {
            if let Some(ResolvedBinding::Permanent(target)) =
                resolve_binding_ref(target, ctx, bindings)
            {
                let count = formula_to_u8(count, ctx, bindings);
                let trashed = ctx.trash_top_n_stacked_sources(target, count, *include_top_card);
                if trashed > 0 {
                    bindings.record_trashed_sources(trashed);
                }
            }
            true
        }
        CompiledStep::TrashOpponentHandToCount {
            opponent,
            target_count,
            bind_count_as,
        } => {
            let opponent = resolve_player(ctx, *opponent);
            let target_count = formula_to_u8(target_count, ctx, bindings);
            let installed = ctx.trash_opponent_hand_to_count_bound(
                opponent,
                target_count,
                bind_count_as.clone(),
            );
            // No selection installed (hand already ≤ target) → the DSL body
            // continues synchronously with THIS `bindings` env, so bind the
            // 0-count here. When a selection installs, the count is published
            // at the resume terminal via `dsl_resolved_tail_bindings` instead.
            // G-DSL-TRASH-COUNT-RESULT-BINDING.
            if !installed {
                if let Some(name) = bind_count_as {
                    bindings.insert_literal(name, 0);
                }
            }
            true
        }
        CompiledStep::SearchOwnSecurityStack {
            filter,
            prompt,
            bind_as,
            optional,
            on_select,
            on_no_match,
        } => {
            install_search_own_security_stack(
                ctx,
                bindings,
                runtime,
                filter,
                prompt,
                bind_as.clone(),
                *optional,
                on_select.clone(),
                on_no_match.clone(),
            );
            true
        }

        _ => false,
    }
}

pub(super) fn selected_security_source(
    ctx: &EffectContext<'_>,
    bindings: &Bindings,
    carrier: PermanentHandle,
    source: &Option<digimon_dsl::compiled::CompiledBindingRef>,
    source_index_from_top: Option<u8>,
) -> Option<crate::card_source::CardHandle> {
    source.as_ref().and_then(|source| match resolve_binding_ref(source, ctx, bindings) {
        Some(ResolvedBinding::Card(card)) => Some(card),
        _ => None,
    }).or_else(|| source_index_from_top.and_then(|i| source_from_top(ctx, carrier, i)))
}

fn source_from_top(
    ctx: &EffectContext<'_>,
    carrier: PermanentHandle,
    index_from_top: u8,
) -> Option<crate::card_source::CardHandle> {
    let perm = ctx
        .game
        .player(carrier.player)
        .battle_area
        .get(carrier.index as usize)?;
    let top_stacked_offset = 2usize + index_from_top as usize;
    let idx = perm.card_sources.len().checked_sub(top_stacked_offset)?;
    Some(perm.card_sources[idx].handle())
}

fn place_selected_card_under_tamer(
    ctx: &mut EffectContext<'_>,
    bindings: &Bindings,
    card_ref: &CompiledBindingRef,
    tamer: PermanentHandle,
    face_down: bool,
) -> Option<crate::card_source::CardHandle> {
    if let Some(name) = binding_name(card_ref) {
        if let Some((card, origin, owner)) = bindings.get_union_card(name) {
            if owner == ctx.player {
                return ctx.place_union_card_under_tamer(card, origin, tamer, face_down);
            }
            return None;
        }
    }

    let resolved = resolve_binding_ref(card_ref, ctx, bindings)?;
    match resolved {
        ResolvedBinding::HandIndex(owner, index) if owner == ctx.player => {
            ctx.place_hand_card_under_tamer(index as usize, tamer, face_down)
        }
        ResolvedBinding::TrashIndex(owner, index) if owner == ctx.player => {
            ctx.place_trash_card_under_tamer(index as usize, tamer, face_down)
        }
        // A single bound card handle, OR a singleton card-LIST (a
        // `select_reveal` / `select_reveal_buckets` `bind_as` stores its pick as
        // a one-element list — G-DSL-PLACE-REVEALED-CARD-UNDER-TAMER).
        other @ (ResolvedBinding::Card(_) | ResolvedBinding::CardList(_)) => {
            let card = singleton_card(other)?;
            if let Some(index) = ctx
                .game
                .player(ctx.player)
                .hand
                .iter()
                .position(|candidate| candidate.handle() == card)
            {
                return ctx.place_hand_card_under_tamer(index, tamer, face_down);
            }
            if let Some(index) = ctx
                .game
                .player(ctx.player)
                .trash
                .iter()
                .position(|candidate| candidate.handle() == card)
            {
                return ctx.place_trash_card_under_tamer(index, tamer, face_down);
            }
            // Reveal-pool source (G-DSL-PLACE-REVEALED-CARD-UNDER-TAMER): the
            // card was bound by a `select_reveal` / `select_reveal_buckets`
            // pick and still lives in the transient reveal pool. ST23-06
            // Gekkomon "place 1 such card face down under any of your [Glowing
            // Dawn] trait Tamers".
            if ctx
                .game
                .revealed_cards
                .iter()
                .any(|candidate| candidate.handle() == card)
            {
                return ctx.place_revealed_card_under_tamer(card, tamer, face_down);
            }
            None
        }
        _ => None,
    }
}

fn binding_name(card_ref: &CompiledBindingRef) -> Option<&str> {
    match card_ref {
        CompiledBindingRef::Named(name)
        | CompiledBindingRef::Binding(name)
        | CompiledBindingRef::Permanent(name)
        | CompiledBindingRef::OfPermanent(name) => Some(name),
        _ => None,
    }
}

fn formula_to_u8(formula: &CompiledFormula, ctx: &EffectContext<'_>, bindings: &Bindings) -> u8 {
    let target = ctx.source_permanent.unwrap_or(PermanentHandle {
        player: ctx.player,
        index: 0,
    });
    formula_eval::evaluate_with_bindings(formula, ctx, target, Some(bindings))
        .clamp(0, u8::MAX as i32) as u8
}

fn security_matches(
    filter: &CompiledPredicate,
    game: &crate::game::Game,
    source_card: crate::card_source::CardHandle,
    source_permanent: Option<PermanentHandle>,
    player: PlayerId,
    card: crate::card_source::CardHandle,
    bindings: &Bindings,
) -> bool {
    let read = EffectReadContext::new(game, source_card, source_permanent, player);
    eval_predicate_with_bindings(filter, &read, PredicateSubject::Card(card), Some(bindings))
}

#[allow(clippy::too_many_arguments)]
fn install_search_own_security_stack(
    ctx: &mut EffectContext<'_>,
    bindings: &mut Bindings,
    runtime: &StepRuntime,
    filter: &CompiledPredicate,
    prompt: &str,
    bind_as: Option<String>,
    optional: bool,
    on_select: Vec<CompiledStep>,
    on_no_match: Option<Vec<CompiledStep>>,
) {
    let player = ctx.player;
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let filter_for_precheck = filter.clone();
    let eligible: Vec<_> = ctx.game.player(player).security.iter().enumerate().filter_map(|(index, card)| {
        security_matches(
            &filter_for_precheck,
            ctx.game,
            source_card,
            source_permanent,
            player,
            card.handle(),
            bindings,
        ).then_some(index)
    }).collect();
    let has_match = !eligible.is_empty();

    if ctx.game.player(player).security.is_empty() {
        if let Some(no_match) = on_no_match {
            run_steps_with_runtime(&no_match, ctx, bindings, runtime);
        }
        return;
    }

    super::selections::install_select_security(
        ctx, digimon_dsl::compiled::CompiledPlayerRef::You, CompiledPredicate::default(), bind_as,
        prompt.to_string(), optional || !has_match, true,
        if has_match { Vec::new() } else { on_no_match.unwrap_or_default() },
        on_select, bindings.clone(), runtime.clone(),
    );
    if let Some(mut pending) = ctx.game.pending_selection.take() {
        if let Some(owner) = pending.card_choice.as_mut() {
            owner.set_security_dsl_filter(filter.clone(), bindings.clone(), crate::resume::ResumeProvenance {
                source_card, source_permanent, source_kind: ctx.source_kind, controller: player,
                override_pin: ctx.override_selecting_player(),
            });
            owner.grant_security_inspection(player, &eligible);
            pending.valid_action_ids = owner.valid_action_ids(ctx.game);
        }
        ctx.game.pending_selection = Some(pending);
    }
}
