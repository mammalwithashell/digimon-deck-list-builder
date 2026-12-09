//! Lower `CompiledDeclarativeClause::CostReduction`.
//!
//! Phase 3 supports literal and formula-backed amounts plus synchronous
//! `pay_cost` bodies. The engine's `scan_before_pay_cost_reduction` still
//! scans battle-area cards, so reducers authored for hand-only activation
//! rely on the engine-side scan semantics.

use std::sync::Arc;

use digimon_dsl::compiled::{CompiledFormula, CompiledPredicate, CompiledScope, CompiledStep};

use crate::card_source::CardHandle;
use crate::dsl_cards::formula_eval;
use crate::dsl_cards::predicate::{eval_predicate, PredicateSubject};
use crate::dsl_cards::raw_rust::EngineRawRustRegistry;
use crate::dsl_cards::step::{run_steps_with_runtime, RunOutcome, StepRuntime};
use crate::effect::Effect;
use crate::effect_context::EffectReadContext;
use crate::permanent::PermanentHandle;

fn evaluate_amount(
    formula: &CompiledFormula,
    rctx: &EffectReadContext<'_>,
    raw: &EngineRawRustRegistry,
) -> i32 {
    // Use the source permanent as the formula target when available.  When the
    // effect fires during `before_pay_cost` for a card still in hand,
    // `source_permanent` is `None`.  In that case we supply a sentinel handle
    // (`player=controller, index=255`).  Formulas that do not dereference the
    // target (e.g. `CardCountInZoneScoped`) evaluate correctly; formulas that
    // DO dereference it (e.g. `StackSize`, `MaterialCount`) call
    // `battle_area.get(255)` which returns `None` and safely short-circuit to 0.
    let target = rctx.source_permanent.unwrap_or(PermanentHandle {
        player: rctx.player,
        index: 255,
    });
    formula_eval::evaluate_read_with_raw(formula, rctx, target, raw)
}

pub fn lower(
    card: CardHandle,
    scope: CompiledScope,
    active_when: Option<CompiledPredicate>,
    condition: Option<CompiledPredicate>,
    once_per_turn: bool,
    amount: i32,
) -> Effect {
    lower_with_formula(
        card,
        scope,
        active_when,
        condition,
        once_per_turn,
        Some(CompiledFormula::Literal(amount)),
        vec![],
        Arc::new(EngineRawRustRegistry::new()),
        false,
        false,
        None,
        None,
        None,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn lower_with_formula(
    card: CardHandle,
    scope: CompiledScope,
    active_when: Option<CompiledPredicate>,
    condition: Option<CompiledPredicate>,
    once_per_turn: bool,
    amount_fn: Option<CompiledFormula>,
    mut pay_cost: Vec<CompiledStep>,
    raw: Arc<EngineRawRustRegistry>,
    optional: bool,
    when_playing_this: bool,
    when_any_ally_played: Option<CompiledPredicate>,
    when_any_ally_digivolves_into: Option<CompiledPredicate>,
    // When set, this reducer shares its once-per-turn accounting slot with any
    // sibling reducer carrying the same group id. Used to give the two
    // `scope: both` copies (FaceUp + Inherited) ONE shared OPT lockout so a
    // card cannot reduce a cost once as an active top and again the same turn
    // as a digivolution source. G-ENGINE-SHARED-OPT-SCOPE-BOTH-REDUCER.
    shared_opt_group: Option<u8>,
    bonus_condition: Option<CompiledPredicate>,
    bonus_amount: Option<i32>,
) -> Effect {
    let active_when = active_when.map(Arc::new);
    let condition = condition.map(Arc::new);
    let play_only = when_any_ally_played.is_some();
    let when_any_ally_played = when_any_ally_played.map(Arc::new);
    let when_any_ally_digivolves_into = when_any_ally_digivolves_into.map(Arc::new);
    let amount_fn = amount_fn.map(Arc::new);
    let bonus_condition = bonus_condition.map(Arc::new);
    for step in &mut pay_cost {
        if let CompiledStep::Suspend { target } = step {
            *step = CompiledStep::SuspendAsCost { target: target.clone() };
        }
    }
    let pay_cost: Arc<[CompiledStep]> = Arc::from(pay_cost);
    let runtime = StepRuntime::new(raw);
    let amount_runtime = runtime.clone();

    let mut builder = Effect::before_pay_cost(card).name("Cost reduction");
    if matches!(scope, CompiledScope::Inherited) {
        builder = builder.inherited();
    }
    // `{Security}` reducer (P-181 Royal Base): active only while its card is
    // placed FACE UP in the owner's security stack (CR 4.3 15-14-5-1). The
    // before-pay-cost scan reads the security stack for `security` effects and
    // never reads a `security` effect from the battle area / hand.
    // G-ENGINE-SECURITY-ZONE-COST-REDUCER.
    if matches!(scope, CompiledScope::Security) {
        builder = builder.security_zone();
    }
    if once_per_turn {
        builder = builder.once_per_turn();
    }
    if let Some(group) = shared_opt_group {
        builder = builder.shared_opt_group(group);
    }
    if optional {
        builder = builder.optional();
    }
    if when_playing_this {
        builder = builder.when_playing_this();
    }
    let condition_active_when = active_when.clone();
    let condition_condition = condition.clone();
    let condition_when_any = when_any_ally_played.clone();
    let condition_when_digivolve = when_any_ally_digivolves_into.clone();
    // Pay-cost actionability guard (`G-ENGINE-COST-REDUCTION-INTERACTIVE-DELETE-COST`).
    // DCGO gates an INTERACTIVE cost reducer's offer on
    // `CanActivateCondition = HasMatchConditionPermanent(...)` — the reducer is
    // not offered at all when the "by <verb> 1 of your ... Digimon" cost has no
    // eligible target (e.g. BT18-073 / BT13-083 / BT13-103's "by deleting 1 of
    // your [Composite/Gizmon/level-3] Digimon"). Without this gate the reducer
    // would surface a spurious accept prompt and, worse, a MANDATORY
    // `select_own_permanent` pay_cost with no candidates would run its tail
    // (the delete) as a no-op and credit the reduction for a cost never paid.
    // We derive the guard from the pay_cost's FIRST step (the cost selection);
    // it fires only for the single-pick selection kinds `first_step_candidate_guard`
    // recognises (`select_own/opponent/any_permanent`, `select_hand`,
    // `select_trash`).
    //
    // ONLY applied when that first select is MANDATORY. A DECLINABLE first step
    // (`pay_cost_self_gated` — e.g. BT12-112's optional "place 1 [Shoutmon]") is
    // its own opt-in/opt-out surface (the inner PASS is the decline), so
    // candidate-gating the OFFER there would change the self-gated flow; leave it
    // alone. Purpose-built interactive steps (`trash_bottom_face_down_source_under_tamer`)
    // are not recognised by `first_step_candidate_guard` and keep their runtime
    // `cost_unpayable` abort — no behavior change for them either.
    let pay_cost_guard = pay_cost
        .first()
        .filter(|_| {
            !crate::dsl_cards::lower_triggered::body_first_step_is_declinable(pay_cost.as_ref())
        })
        .and_then(crate::dsl_cards::lower_triggered::first_step_candidate_guard);
    let (deletion_cost_filter, pay_cost_fixed_deletion_credit) = match pay_cost.as_ref() {
        [CompiledStep::SelectOwnPermanent { filter, bind_as, then, selector: None, .. },
         deletion @ CompiledStep::DeleteForCostReduction { fixed_amount: Some(amount), .. }]
            if then.is_empty()
                && super::step::deletion_payment::selection_pays_deletion(
                    bind_as.as_deref(), then, std::slice::from_ref(deletion),
                ) =>
        {
            (Some(filter.clone()), i32::from(*amount))
        }
        _ => (None, 0),
    };
    let prefix_guard = pay_cost.first().and_then(|s| match s {
        CompiledStep::PaySourcePrefix {
            host_filter,
            minimum,
            ..
        } => Some((host_filter.clone(), *minimum)),
        _ => None,
    });
    builder = builder.condition(move |rctx| {
        if let Some(filter) = &deletion_cost_filter {
            if !(0..rctx.game.player(rctx.player).battle_area.len()).any(|index| {
                let payer = PermanentHandle { player: rctx.player, index: index as u8 };
                eval_predicate(filter, rctx, PredicateSubject::Permanent(payer))
                    && super::step::deletion_payment::can_pay(rctx, payer)
            }) {
                return false;
            }
        }
        if let Some((filter, minimum)) = &prefix_guard {
            if !crate::dsl_cards::step::source_prefix_payment::is_payable(rctx, filter, *minimum) {
                return false;
            }
        }
        if let Some(aw) = &condition_active_when {
            let subject = rctx
                .source_permanent
                .map(PredicateSubject::Permanent)
                .unwrap_or(PredicateSubject::None);
            if !eval_predicate(aw, rctx, subject) {
                return false;
            }
        }
        if let Some(c) = &condition_condition {
            if !eval_predicate(c, rctx, PredicateSubject::None) {
                return false;
            }
        }
        if let Some(wap) = &condition_when_any {
            // "would be PLAYED" — a digivolve cost is not a play.
            // G-COST-REDUCTION-ALLY-PLAYED-ON-DIGIVOLVE (ST20-12).
            if rctx.cost_is_digivolve {
                return false;
            }
            let Some(target) = rctx.cost_target_card else {
                return false;
            };
            if !played_card_is_controllers(rctx, target) {
                return false;
            }
            if !eval_predicate(wap, rctx, PredicateSubject::Card(target)) {
                return false;
            }
        }
        // G-COST-REDUCTION-DIGIVOLVE-INTO: fire only for a DIGIVOLVE cost
        // whose target (the card being digivolved into) matches.
        if let Some(wdi) = &condition_when_digivolve {
            if !rctx.cost_is_digivolve {
                return false;
            }
            let Some(target) = rctx.cost_target_card else {
                return false;
            };
            if !eval_predicate(wdi, rctx, PredicateSubject::Card(target)) {
                return false;
            }
        }
        // Do not offer when the interactive cost has no eligible target.
        if let Some(guard) = &pay_cost_guard {
            if !guard(rctx) {
                return false;
            }
        }
        true
    });
    builder = builder.cost_reduction_fn(move |rctx| {
        if let Some(aw) = &active_when {
            let subject = rctx
                .source_permanent
                .map(PredicateSubject::Permanent)
                .unwrap_or(PredicateSubject::None);
            if !eval_predicate(aw, rctx, subject) {
                return 0;
            }
        }
        if let Some(c) = &condition {
            if !eval_predicate(c, rctx, PredicateSubject::None) {
                return 0;
            }
        }
        if let Some(wap) = &when_any_ally_played {
            if rctx.cost_is_digivolve {
                return 0;
            }
            let Some(target) = rctx.cost_target_card else {
                return 0;
            };
            if !played_card_is_controllers(rctx, target) {
                return 0;
            }
            if !eval_predicate(wap, rctx, PredicateSubject::Card(target)) {
                return 0;
            }
        }
        if let Some(wdi) = &when_any_ally_digivolves_into {
            if !rctx.cost_is_digivolve {
                return 0;
            }
            let Some(target) = rctx.cost_target_card else {
                return 0;
            };
            if !eval_predicate(wdi, rctx, PredicateSubject::Card(target)) {
                return 0;
            }
        }
        if let (Some(bc), Some(ba)) = (&bonus_condition, bonus_amount) {
            let subject = rctx
                .source_permanent
                .map(PredicateSubject::Permanent)
                .unwrap_or(PredicateSubject::None);
            if eval_predicate(bc, rctx, subject) {
                return ba;
            }
        }
        amount_fn
            .as_ref()
            .map(|f| evaluate_amount(f, rctx, amount_runtime.raw()))
            .unwrap_or(0)
    });
    let pay_cost_self_suspend = pay_cost_is_self_suspend(&pay_cost);
    let pay_cost_starts_suspend = pay_cost_starts_with_self_suspend(&pay_cost);
    let digixros_extra_zones = extract_digixros_extra_zones(pay_cost.as_ref());
    let dynamic_play_credit_fn = build_dynamic_play_credit_fn(pay_cost.as_ref());
    // §15-7-4 (Ver. 4.3): an OPTIONAL reducer's "by X, reduce the cost" is an
    // optional processing condition; when X can't be executed (e.g. "by
    // trashing the bottom face-down card under a Tamer" with no face-down
    // card) the reducer can't be chosen, so it is not offered
    // (`Game::collect_before_pay_cost_reducers`). Same payability guard as the
    // triggered path. G-ENGINE-UNPAYABLE-OPTIONAL-CONDITION-OFFERED.
    if optional {
        if let Some(guard) = crate::dsl_cards::lower_triggered::leading_cost_guard(&pay_cost) {
            builder = builder.optional_condition_guard(guard);
        }
    }
    if !pay_cost.is_empty() {
        // When the `pay_cost` begins with a declinable (PASS-able) selection
        // — e.g. BT12-112's optional "place 1 [Shoutmon]" — running it
        // surfaces the player's own opt-in/opt-out, so the cost-reduction
        // dispatch can auto-apply it (the inner optional select IS the
        // acceptance prompt) instead of wrapping it in the redundant
        // "Use X to reduce play cost?" confirmation gate. Mandatory-cost
        // reducers (the self-suspend idiom below, "trash 2 cards", ...) leave
        // this `false` and keep their gate. Reuses the same first-step probe
        // as the triggered-effect outer-optional lowering for consistency.
        builder = builder.pay_cost_self_gated(
            crate::dsl_cards::lower_triggered::body_first_step_is_declinable(pay_cost.as_ref()),
        );
        // An INTERACTIVE pay_cost (its first step installs a selection — e.g.
        // `trash_bottom_face_down_source_under_tamer`) parks. The synchronous
        // digivolve / Option-use cost scan cannot host a park, so the engine
        // routes such a reducer through a dedicated interactive prompt.
        // `G-COST-REDUCTION-INTERACTIVE-PAY-COST`.
        builder = builder.pay_cost_interactive(pay_cost.iter().any(|step| {
            crate::dsl_cards::lower_triggered::body_first_step_installs_selection(
                std::slice::from_ref(step),
            )
        }));
        // Special-case the "by suspending this Tamer" idiom: a `pay_cost` of
        // a single self-targeted `suspend` must FAIL when the source is
        // already suspended (the cost is unpayable → reduction does not
        // apply). The generic `Suspend` step always reports success, so it
        // cannot express the gate; route through `suspend_self_as_cost`,
        // which returns `false` for an already-suspended source.
        // `G-COST-REDUCTION-DIGIVOLVE-INTO` (BT5-092).
        if pay_cost_self_suspend {
            builder = builder.pay_cost_fn(move |ctx| ctx.suspend_self_as_cost());
        } else {
            builder = builder.pay_cost_fn(move |ctx| {
                ctx.cost_unpayable = false;
                let mut bindings = crate::dsl_cards::bindings::Bindings::new();
                let mut body = pay_cost.as_ref().to_vec();
                if let Some(receipt) = ctx.game.active_cost_payment_receipt {
                    body.push(CompiledStep::CompleteCostPayment { receipt });
                }
                // An interactive payment resumes after the declaring DNA
                // operation has restored its caller's ambient context. Keep
                // the actual declaration origin with the parked payment body.
                let payment_runtime = runtime.clone().with_dna_origin(ctx.game.current_dna_origin);
                let outcome = run_steps_with_runtime(&body, ctx, &mut bindings, &payment_runtime);
                if matches!(outcome, RunOutcome::Parked) {
                    if let Some(crate::resume::ResumeFrame::RunTail {
                        decline: crate::resume::ResumeDecline::RunTail { aborts_clause, .. },
                        ..
                    }) = ctx
                        .game
                        .pending_selection_resume
                        .as_mut()
                        .and_then(|s| s.frames.last_mut())
                    {
                        *aborts_clause = true;
                    }
                }
                // A PARKED pay_cost (an interactive step like
                // `trash_bottom_face_down_source_under_tamer`'s Tamer pick) will
                // be paid when its selection resolves; it returns `false` here
                // and `apply_cost_reduction_candidate` credits the deferred
                // amount behind the park (play-from-hand path only). A
                // SYNCHRONOUS outcome means the cost completed — UNLESS a step
                // signalled it was unpayable (`cost_unpayable`), in which case
                // nothing was paid and the reduction must not be credited.
                // `G-COST-REDUCTION-INTERACTIVE-PAY-COST`.
                matches!(outcome, RunOutcome::Synchronous) && !ctx.cost_unpayable
            });
        }
    }
    let mut effect = builder.build();
    effect.known_payment_reduction = pay_cost_fixed_deletion_credit;
    effect.digixros_extra_zones = digixros_extra_zones;
    effect.dynamic_play_credit_fn = dynamic_play_credit_fn;
    // "would be PLAYED" answers a play cost only, never an Option use (CR 4.3
    // 7-1-1 vs 9-1-1). The DSL lowering re-scopes a `when_any_ally_used`
    // reducer (passed here as the same target predicate) to Option uses.
    // G-DSL-AFFORDABLE-WITH-COST-REDUCER-CREDIT (review).
    if play_only {
        effect.reducer_cost_scope = crate::effect::ReducerCostScope::PlayOnly;
    }
    // Data twin of the suspend-self pay_cost: lets the digivolve-path optional
    // reducer prompt ask "is this cost payable?" WITHOUT paying it, so an
    // already-suspended (or CannotSuspend) Tamer is never offered (DCGO
    // `CanActivateSuspendCostEffect` gates CanActivate). Only the data field is
    // set — no `activation_cost_fn` — so no triggered-effect path runs it.
    // `G-COST-REDUCTION-OPTIONAL-SYNC-PAY-COST-DIGIVOLVE` (P-200).
    if pay_cost_self_suspend || pay_cost_starts_suspend {
        effect.activation_cost_kind = Some(crate::effect::ActivationCostKind::SuspendSelf);
    }
    effect
}

/// `when_any_ally_played` is "when YOU would play ..." — the card whose cost
/// is being computed must belong to this reducer's controller. The
/// BeforePayCost scan walks BOTH players' fields, so without this an
/// opponent's matching play (e.g. P1 playing a green Tamer from hand during
/// P0's turn) was offered P0's reducer, with P1 as the selecting player
/// (BT14-046 Togemon). An unresolvable owner keeps the prior behaviour.
/// G-COST-REDUCTION-ALLY-PLAYED-OWNER.
fn played_card_is_controllers(rctx: &EffectReadContext<'_>, target: CardHandle) -> bool {
    rctx.game
        .owner_of_card(target)
        .is_none_or(|owner| owner == rctx.player)
}

/// True when `pay_cost` is exactly a single self-targeted `suspend` step —
/// the "by suspending this Tamer" cost idiom.
fn pay_cost_is_self_suspend(pay_cost: &[CompiledStep]) -> bool {
    use digimon_dsl::compiled::CompiledBindingRef;
    matches!(
        pay_cost,
        [CompiledStep::SuspendAsCost { target }]
            if matches!(target, CompiledBindingRef::Source | CompiledBindingRef::SelfRef)
    )
}

fn pay_cost_starts_with_self_suspend(pay_cost: &[CompiledStep]) -> bool {
    use digimon_dsl::compiled::CompiledBindingRef;
    matches!(
        pay_cost.first(),
        Some(CompiledStep::SuspendAsCost { target })
            if matches!(target, CompiledBindingRef::Source | CompiledBindingRef::SelfRef)
    )
}

fn extract_digixros_extra_zones(
    pay_cost: &[CompiledStep],
) -> Vec<crate::digixros::DigiXrosZoneAllowance> {
    use crate::digixros::{DigiXrosMaterialZone, DigiXrosZoneAllowance};
    use digimon_dsl::compiled::CompiledZone;

    let mut out = Vec::new();
    for step in pay_cost {
        if let CompiledStep::AllowDigixrosMaterialZone { zone, max_count } = step {
            let mapped = match zone {
                CompiledZone::Hand => Some(DigiXrosMaterialZone::Hand),
                CompiledZone::BattleArea => Some(DigiXrosMaterialZone::BattleArea),
                CompiledZone::Trash => Some(DigiXrosMaterialZone::Trash),
                CompiledZone::Material => Some(DigiXrosMaterialZone::UnderTamer),
                CompiledZone::Security => Some(DigiXrosMaterialZone::Security),
                _ => None,
            };
            if let Some(zone) = mapped {
                out.push(DigiXrosZoneAllowance {
                    zone,
                    max_count: *max_count,
                });
            }
        }
    }
    out
}

fn build_dynamic_play_credit_fn(pay_cost: &[CompiledStep]) -> Option<crate::effect::CostReductionFn> {
    // Pattern 1 (`BT10-093` Yuu Amano): SelectOwnSources + PerSelected { PreattachDigixrosMaterial }.
    if let [CompiledStep::SelectOwnSources {
        target: None,
        filter,
        max,
        ..
    }, CompiledStep::PerSelected { body, .. }] = pay_cost
    {
        let per_card_reduction: i32 = body
            .iter()
            .filter_map(|s| match s {
                CompiledStep::PreattachDigixrosMaterial { cost_delta, .. } if *cost_delta < 0 => {
                    Some(-i32::from(*cost_delta))
                }
                _ => None,
            })
            .sum();
        if per_card_reduction > 0 && *max > 0 {
            let filter = filter.clone();
            let max_cards = *max as usize;
            return Some(Box::new(move |rctx: &EffectReadContext<'_>| {
                let mut matches = 0usize;
                let ba = &rctx.game.player(rctx.player).battle_area;
                for (slot, perm) in ba.iter().enumerate() {
                    if perm.card_sources.len() < 2 {
                        continue;
                    }
                    let permanent = PermanentHandle {
                        player: rctx.player,
                        index: slot as u8,
                    };
                    for source_index in 0..perm.card_sources.len() - 1 {
                        let sref = crate::selection::SourceSelectionRef {
                            permanent,
                            field_index: slot as u8,
                            source_index,
                            card: perm.card_sources[source_index].handle(),
                        };
                        if eval_predicate(&filter, rctx, PredicateSubject::Source(sref)) {
                            matches += 1;
                            if matches >= max_cards {
                                return (max_cards as i32) * per_card_reduction;
                            }
                        }
                    }
                }
                (matches as i32) * per_card_reduction
            }));
        }
    }

    // Pattern 2 (`BT13-103` Kurata / `BT18-073`): SelectOwnPermanent + variable DeleteForCostReduction.
    if let [CompiledStep::SelectOwnPermanent {
        filter,
        bind_as,
        then,
        selector: None,
        ..
    }, deletion @ CompiledStep::DeleteForCostReduction {
        fixed_amount: None, ..
    }] = pay_cost
    {
        if then.is_empty()
            && super::step::deletion_payment::selection_pays_deletion(
                bind_as.as_deref(),
                then,
                std::slice::from_ref(deletion),
            )
        {
            let filter = filter.clone();
            return Some(Box::new(move |rctx: &EffectReadContext<'_>| {
                let ba = &rctx.game.player(rctx.player).battle_area;
                let mut best = 0i32;
                for index in 0..ba.len() {
                    let payer = PermanentHandle {
                        player: rctx.player,
                        index: index as u8,
                    };
                    if eval_predicate(&filter, rctx, PredicateSubject::Permanent(payer))
                        && super::step::deletion_payment::can_pay(rctx, payer)
                    {
                        let cost = i32::from(ba[index].top_card().play_cost(&rctx.game.card_data));
                        if cost > best {
                            best = cost;
                        }
                    }
                }
                best
            }));
        }
    }

    // Pattern 3 (`BT12-112` Shoutmon X7: Superior Mode): direct PreattachDigixrosMaterial in pay_cost.
    let direct_preattach: i32 = pay_cost
        .iter()
        .filter_map(|s| match s {
            CompiledStep::PreattachDigixrosMaterial { cost_delta, .. } if *cost_delta < 0 => {
                Some(-i32::from(*cost_delta))
            }
            _ => None,
        })
        .sum();
    if direct_preattach > 0 {
        return Some(Box::new(move |_: &EffectReadContext<'_>| direct_preattach));
    }

    None
}
