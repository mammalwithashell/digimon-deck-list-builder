//! Replacement-process outcome steps.
//!
//! These are thin DSL verbs over the engine's existing replacement outcome
//! APIs. During a synchronous replacement body the dispatcher has not created
//! `Game::parked_replacement` yet, so we write a temporary outcome bridge.
//! During a parked selection callback the normal `EffectContext::*_replacement`
//! methods write directly to `Game::parked_replacement`.

use digimon_dsl::compiled::{CompiledStep, CompiledZone};

use crate::dsl_cards::binding_ref::{resolve_binding_ref, ResolvedBinding};
use crate::dsl_cards::bindings::Bindings;
use crate::effect_context::EffectContext;
use crate::enums::Zone;
use crate::replacement::{ReplacementOutcome, ReplacementSubject};

pub fn try_run(step: &CompiledStep, ctx: &mut EffectContext<'_>, bindings: &mut Bindings) -> bool {
    match step {
        CompiledStep::SuspendAndCancelAllMatchingLeaves { target, .. } => {
            if let Some(ResolvedBinding::Permanent(payer)) = resolve_binding_ref(target, ctx, bindings) {
                if ctx.can_affect_permanent(payer) {
                    if let Some(card) = ctx.game.suspend_state_only(payer) {
                        ctx.game.enqueue_on_suspend(payer, card, true);
                        ctx.game.reevaluate_until_condition_modifiers();
                        set_outcome(ctx, ReplacementOutcome::Cancelled);
                    }
                }
            }
            true
        }
        CompiledStep::CancelReplacement => {
            set_outcome(ctx, ReplacementOutcome::Cancelled);
            true
        }
        CompiledStep::TrashOwnLinkCardAndCancelLeave => {
            // Gap 3a — the leaving permanent is the replacement subject, bound
            // as `replacement_subject` by lower_replacement. Install the
            // link-card-trash selection; its callback trashes the chosen card
            // and cancels the leave. With no subject (shouldn't happen for a
            // leave replacement) this no-ops and the leave proceeds.
            if let Some(host) = bindings.get_permanent("replacement_subject") {
                ctx.trash_own_link_card_and_cancel_leave(host);
            }
            true
        }
        CompiledStep::TrashOwnLinkCardMatchingAndCancelLeave { filter } => {
            // BT26 <Detach ([X] trait)> — as above, but only link cards matching
            // `filter` are offered (DCGO `DetachProcess` `cardCondition`).
            if let Some(host) = bindings.get_permanent("replacement_subject") {
                let cards = matching_link_cards(ctx, bindings, host, filter);
                ctx.trash_own_link_card_among_and_cancel_leave(host, cards);
            }
            true
        }
        CompiledStep::PlaceLinkCardAsBottomSourceAndCancelLeave => {
            // EX11-027 — sibling of the trash cost: place a chosen link card of
            // the leaving permanent (the `replacement_subject`) under it as the
            // bottom digivolution card and cancel the leave.
            if let Some(host) = bindings.get_permanent("replacement_subject") {
                ctx.place_link_card_as_bottom_source_and_cancel_leave(host);
            }
            true
        }
        CompiledStep::TrashOptionFromOwnDigivolutionCardsAndCancelLeave => {
            // EX7-048 — the protect-OTHERS cost: trash 1 Option from the
            // CARRIER'S digivolution cards, then cancel the leave. The carrier is
            // the effect's own `source_permanent` (NOT the replacement subject —
            // the subject is the OTHER permanent being protected). With no carrier
            // this no-ops and the leave proceeds (should not happen for a live
            // leave replacement).
            if let Some(carrier) = ctx.source_permanent {
                ctx.trash_own_digivolution_option_and_cancel_leave(carrier);
            }
            true
        }
        CompiledStep::DeleteSelfAndCancelLeave | CompiledStep::DeleteSelfAndCancelAllMatchingLeaves => {
            delete_carrier_and_cancel_after_payment(ctx);
            true
        }
        CompiledStep::TrashTopSecurityAndCancelReplacement { of, .. } => {
            let player = crate::dsl_cards::step::resolve_player(ctx, *of);
            if ctx.trash_top_security_and_cancel_current_replacement(player) {
                set_outcome(ctx, ReplacementOutcome::Cancelled);
            }
            true
        }
        CompiledStep::FlipTopFaceUpSecurityFaceDownAndCancelReplacement { of } => {
            let player = crate::dsl_cards::step::resolve_player(ctx, *of);
            if ctx.flip_top_face_up_security_face_down(player) {
                bindings.record_flipped_security(1);
                set_outcome(ctx, ReplacementOutcome::Cancelled);
            }
            true
        }
        CompiledStep::TrashSelfFromSecurityAndCancelReplacement => {
            if ctx.trash_security_card(ctx.player, ctx.source_card) {
                set_outcome(ctx, ReplacementOutcome::Cancelled);
            }
            true
        }
        CompiledStep::TrashBreedingSelfAndCancelReplacement => {
            let handle = crate::permanent::PermanentHandle {
                player: ctx.player,
                index: crate::action::space::BREEDING_TARGET as u8,
            };
            if ctx.trash_breeding_permanent(handle) {
                set_outcome(ctx, ReplacementOutcome::Cancelled);
            }
            true
        }
        CompiledStep::MoveBreedingSelfAndCancelAllMatchingLeaves { .. } => {
            if ctx.move_from_breeding_by_effect(ctx.player) {
                set_outcome(ctx, ReplacementOutcome::Cancelled);
            }
            true
        }
        CompiledStep::CancelAllMatchingLeaves { .. } => {
            set_outcome(ctx, ReplacementOutcome::Cancelled);
            true
        }
        CompiledStep::PlacePermanentBottomSecurityAndCancelReplacement {
            of,
            target,
            to_owner,
            face_up,
            all_matching: _,
        } => {
            if let Some(ResolvedBinding::Permanent(handle)) =
                resolve_binding_ref(target, ctx, bindings)
            {
                let Some((owner, card)) = ctx
                    .game
                    .player(handle.player)
                    .battle_area
                    .get(handle.index as usize)
                    .map(|p| (p.top_card().owner, p.top_card().handle()))
                else {
                    return true;
                };
                // `to_owner`: the placed card's OWNER's security (§3-1-3-8 —
                // BT24-040 names no stack; owner ruling 2026-10-20).
                let player = if *to_owner {
                    owner
                } else {
                    crate::dsl_cards::step::resolve_player(ctx, *of)
                };
                ctx.game.security_placement_receipts.push((card.0, false));
                if *face_up {
                    let _ = ctx.place_permanent_on_security(
                        player,
                        handle,
                        crate::enums::StackPosition::Bottom,
                        true,
                    );
                } else {
                    ctx.place_sourceless_permanent_bottom_security(player, handle);
                }
                let finalize = [CompiledStep::SecurityPlacementCancelFinalize { card: card.0 }];
                super::run_steps_with_runtime(
                    &finalize,
                    ctx,
                    &mut Bindings::new(),
                    &super::StepRuntime::default(),
                );
            }
            true
        }
        CompiledStep::SecurityPlacementCancelFinalize { card } => {
            let processed = ctx
                .game
                .security_placement_receipts
                .iter()
                .rposition(|(c, _)| c == card)
                .map(|i| ctx.game.security_placement_receipts.remove(i).1);
            if processed == Some(true) {
                set_outcome(ctx, ReplacementOutcome::Cancelled);
            }
            true
        }
        CompiledStep::PlacePermanentOnSecurityAndHandleReplacement {
            of,
            target,
            position,
            face_up,
        } => {
            let player = crate::dsl_cards::step::resolve_player(ctx, *of);
            if let Some(ResolvedBinding::Permanent(handle)) =
                resolve_binding_ref(target, ctx, bindings)
            {
                let position = crate::dsl_cards::step::map_stack_position(*position);
                if ctx.place_permanent_on_security_and_handle_current_replacement(
                    player, handle, position, *face_up,
                ) {
                    set_outcome(ctx, ReplacementOutcome::CustomHandled);
                }
            }
            true
        }
        CompiledStep::HandleReplacement => {
            set_outcome(ctx, ReplacementOutcome::CustomHandled);
            true
        }
        CompiledStep::RedirectReplacement { zone } => {
            if let Some(zone) = lower_zone(*zone) {
                set_outcome(ctx, ReplacementOutcome::Redirected(zone));
            }
            true
        }
        CompiledStep::SubstituteReplacement { subject } => {
            if let Some(subject) = resolve_replacement_subject(subject, ctx, bindings) {
                set_outcome(ctx, ReplacementOutcome::Substituted(subject));
            }
            true
        }
        CompiledStep::ReduceLinkCost { amount } => {
            // Gap 5 — reduce the in-flight `WhenWouldLink` link cost. This does
            // NOT set a replacement outcome: the link still resolves (the
            // replacement stays `None`), but `commit_digimon_link` then pays the
            // reduced cost. One-shot mutation of `pending_digimon_link.cost`.
            ctx.reduce_pending_link_cost(*amount);
            true
        }
        _ => false,
    }
}

/// `host`'s link cards matching the card predicate `filter` (BT26 Detach).
pub(crate) fn matching_link_cards(
    ctx: &EffectContext<'_>,
    bindings: &Bindings,
    host: crate::permanent::PermanentHandle,
    filter: &digimon_dsl::compiled::CompiledPredicate,
) -> Vec<crate::card_source::CardHandle> {
    let read = ctx.as_read();
    matching_link_cards_read(&read, bindings, host, filter)
}

/// Read-context form of [`matching_link_cards`] (the replacement preflight).
pub(crate) fn matching_link_cards_read(
    read: &crate::effect_context::EffectReadContext<'_>,
    bindings: &Bindings,
    host: crate::permanent::PermanentHandle,
    filter: &digimon_dsl::compiled::CompiledPredicate,
) -> Vec<crate::card_source::CardHandle> {
    let Some(perm) = read
        .game
        .player(host.player)
        .battle_area
        .get(host.index as usize)
    else {
        return Vec::new();
    };
    perm.linked_cards
        .iter()
        .map(|c| c.handle())
        .filter(|h| {
            crate::dsl_cards::predicate::eval_predicate_with_bindings(
                filter,
                read,
                crate::dsl_cards::predicate::PredicateSubject::Card(*h),
                Some(bindings),
            )
        })
        .collect()
}

pub(super) fn set_outcome(ctx: &mut EffectContext<'_>, outcome: ReplacementOutcome) {
    if ctx.game.has_active_parked_replacement() {
        match outcome {
            ReplacementOutcome::None => {}
            ReplacementOutcome::Cancelled => ctx.cancel_leave(),
            ReplacementOutcome::Redirected(zone) => ctx.redirect_replacement(zone),
            ReplacementOutcome::Substituted(subject) => ctx.substitute_replacement(subject),
            ReplacementOutcome::CustomHandled => ctx.handle_replacement(),
        }
    } else {
        ctx.game.dsl_replacement_outcome = Some(outcome);
    }
}

fn resolve_replacement_subject(
    subject: &digimon_dsl::compiled::CompiledBindingRef,
    ctx: &EffectContext<'_>,
    bindings: &Bindings,
) -> Option<ReplacementSubject> {
    match resolve_binding_ref(subject, ctx, bindings)? {
        ResolvedBinding::Permanent(h) => Some(ReplacementSubject::Permanent(h)),
        _ => None,
    }
}

fn lower_zone(zone: CompiledZone) -> Option<Zone> {
    match zone {
        CompiledZone::Hand => Some(Zone::Hand),
        CompiledZone::Deck => Some(Zone::Deck),
        CompiledZone::Trash => Some(Zone::Trash),
        CompiledZone::BattleArea => Some(Zone::BattleArea),
        CompiledZone::Security => Some(Zone::Security),
        CompiledZone::Breeding => Some(Zone::BreedingArea),
        CompiledZone::Reveal => Some(Zone::Reveal),
        CompiledZone::DigiEggDeck => Some(Zone::DigitamaDeck),
        CompiledZone::Material => None,
    }
}

/// Pay the carrier's own deletion before preventing another departure.
/// A fresh receipt and result environment exclude prior or nested deletions.
/// The ordinary DSL continuation parks the finalizer behind payment choices.
pub(crate) fn delete_carrier_and_cancel_after_payment(ctx: &mut EffectContext<'_>) {
    let Some(carrier) = ctx.source_permanent else { return; };
    let members = ctx.game.current_trigger_context.as_ref().map(|c|c.replacement_deletion_members.clone()).unwrap_or_default();
    let profile = paid_prevention_profile(ctx);
    let Some((receipt, payer)) = start_deletion_payment(ctx, carrier) else { return; };
    let step=if members.is_empty(){CompiledStep::PaidDeletionPreventionFinalize{receipt,payer}}
        else{
            let Some((filter,protect_all,cause,cause_player))=profile else { return; };
            CompiledStep::PaidDeletionBatchPreventionFinalize{receipt,payer,members,filter,protect_all,cause,cause_player}
        };
    let steps = [step];
    super::run_steps_with_runtime(&steps, ctx, &mut Bindings::new(), &super::StepRuntime::default());
}

/// Scapegoat pays with a selected Digimon while retaining the keyword carrier
/// as the effect source. Its protection remains on the current parent subject.
pub(crate) fn delete_selected_and_cancel_after_payment(
    ctx: &mut EffectContext<'_>, payer_handle: crate::permanent::PermanentHandle,
) {
    let Some((receipt,payer)) = start_deletion_payment(ctx,payer_handle) else { return; };
    super::run_steps_with_runtime(
        &[CompiledStep::PaidDeletionPreventionFinalize{receipt,payer}],
        ctx, &mut Bindings::new(), &super::StepRuntime::default(),
    );
}

pub(super) fn start_deletion_payment(
    ctx: &mut EffectContext<'_>, payer_handle: crate::permanent::PermanentHandle,
) -> Option<(u64,(u8,u16,u64))> {
    if !ctx.can_affect_permanent(payer_handle) { return None; }
    let top = ctx.game.player(payer_handle.player).battle_area.get(payer_handle.index as usize)?.top_card().handle().0;
    let payer = (payer_handle.player, top, ctx.game.capture_digivolve_host_identity(payer_handle));
    let receipt = ctx.game.open_deletion_receipt();
    // A resumed replacement may still carry the initiating opponent's ambient
    // attribution. Payment is this keyword carrier's effect, never the payer's.
    let previous = (ctx.game.effect_source_player, ctx.game.effect_source_card, ctx.game.effect_source_permanent);
    ctx.game.effect_source_player = Some(ctx.player);
    ctx.game.effect_source_card = Some(ctx.source_card);
    ctx.game.effect_source_permanent = ctx.source_permanent;
    ctx.game.delete_permanents_batch_with_receipt(
        vec![payer_handle], crate::replacement::ReplacementCause::OwnEffect, Some(receipt));
    (ctx.game.effect_source_player, ctx.game.effect_source_card, ctx.game.effect_source_permanent) = previous;
    Some((receipt,payer))
}

fn paid_prevention_profile(ctx:&EffectContext<'_>)->Option<(digimon_dsl::compiled::CompiledPredicate,bool,digimon_dsl::compiled::CompiledReplacementCause,Option<u8>)> {
    use crate::replacement::ReplacementCause as R;
    use digimon_dsl::compiled::CompiledReplacementCause as C;
    let c=ctx.game.current_trigger_context.as_ref()?;
    let (card,id,slot,keyword)=c.replacement_paid_prevention.as_ref()?;
    let (cause,player)=c.replacement_deletion_cause?;
    let cause=match cause {R::Battle=>C::Battle,R::OwnEffect|R::DigiXros=>C::OwnEffect,R::OpponentEffect=>C::OpponentEffect,
        R::SecurityCheck=>C::SecurityCheck,R::Cost|R::Rule=>C::Cost,R::Overclock=>C::Overclock};
    let effects=match keyword {
        Some(k)=>std::sync::Arc::new(crate::cards::keyword_effects::keyword_to_auto_effect(*k,*card)),
        None=>ctx.game.effects_for_card(id,*card)?,
    };
    let effect=effects.get(*slot as usize)?;
    Some((effect.paid_prevention_filter.clone().unwrap_or_default(),effect.paid_prevention_all,cause,player))
}
