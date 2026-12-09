//! Semantic validator — runs after YAML parse, before lowering (Phase 2+).
//!
//! Checks:
//! - modifier / keyword / expiry strings resolve to engine enums
//! - declarative-clause body schemas deserialize per-kind via `typed_body`
//! - `raw_rust:` references resolve in the registry

use crate::clause::{ClauseSpec, DeclarativeKind, TriggeredClause};
use crate::errors::ValidationError;
use crate::raw_rust_registry::RawRustRegistry;
use crate::spec::CardSpec;
use crate::step::{BindingRef, StepSpec, StructuredBindingRef};
use std::collections::BTreeSet;

#[path = "validator_evolution_costs.rs"]
mod evolution_costs;

#[cfg(test)]
#[path = "validator_cost_predicate_tests.rs"]
mod cost_predicate_tests;

#[cfg(test)]
#[path = "validator_candidate_tests.rs"]
mod candidate_predicate_tests;

pub struct ValidationContext<'a> {
    pub raw_rust: &'a dyn RawRustRegistry,
}

pub fn validate(spec: &CardSpec, ctx: &ValidationContext<'_>) -> Result<(), Vec<ValidationError>> {
    let mut errors = Vec::new();
    if let Some(rule) = &spec.deck_rule {
        if let Err(message) = rule.validate() {
            errors.push(ValidationError {
                card_id: spec.card.clone(),
                path: "deck_rule".into(),
                message,
            });
        }
    }

    // Validate the card's top-level clauses plus the per-face clauses of a
    // DUAL card (`dual.digimon.effects` / `dual.option.effects`,
    // `G-DSL-DUAL-PER-FACE-EFFECTS`). All three lists share the exact same
    // per-clause semantic checks; only the error-path prefix differs.
    let mut all_clauses: Vec<(String, &ClauseSpec)> = spec
        .effects
        .iter()
        .enumerate()
        .map(|(i, c)| (format!("effects[{i}]"), c))
        .collect();
    if let Some(dual) = &spec.dual {
        all_clauses.extend(
            dual.digimon
                .effects
                .iter()
                .enumerate()
                .map(|(i, c)| (format!("dual.digimon.effects[{i}]"), c)),
        );
        all_clauses.extend(
            dual.option
                .effects
                .iter()
                .enumerate()
                .map(|(i, c)| (format!("dual.option.effects[{i}]"), c)),
        );
    }

    for (prefix, clause) in &all_clauses {
        let prefix = prefix.clone();
        match clause {
            ClauseSpec::Triggered(t) => {
                validate_triggered(t, &prefix, &spec.card, ctx, &mut errors)
            }
            ClauseSpec::Declarative(d) => {
                if let Some(active_when) = &d.active_when {
                    validate_predicate(
                        active_when,
                        &format!("{prefix}.active_when"),
                        &spec.card,
                        ctx,
                        &mut errors,
                    );
                }
                match d.typed_body() {
                    Err(e) => {
                        errors.push(ValidationError {
                            card_id: spec.card.clone(),
                            path: prefix.clone(),
                            message: format!("declarative body schema: {e}"),
                        });
                        continue;
                    }
                    Ok(body) => match d.kind {
                        DeclarativeKind::RawRust => {
                            if let crate::clause::TypedDeclarativeBody::RawRust(b) = body {
                                if !ctx.raw_rust.contains_fn(&b.fn_name) {
                                    errors.push(ValidationError {
                                        card_id: spec.card.clone(),
                                        path: format!("{prefix}.fn"),
                                        message: format!("unknown raw_rust fn: {}", b.fn_name),
                                    });
                                }
                            }
                        }
                        DeclarativeKind::CostReduction => {
                            if let crate::clause::TypedDeclarativeBody::CostReduction(b) = body {
                                if b.set_cost.is_some()
                                    && (b.amount.is_some()
                                        || b.when_any_ally_digivolves_into.is_some())
                                {
                                    errors.push(ValidationError{card_id:spec.card.clone(),path:prefix.clone(),message:"set_cost cannot combine with an amount or digivolve trigger".into()});
                                }
                                if let Some(pred) = &b.when_any_ally_played {
                                    validate_predicate(
                                        pred,
                                        &format!("{prefix}.when_any_ally_played"),
                                        &spec.card,
                                        ctx,
                                        &mut errors,
                                    );
                                }
                                if let Some(pred) = &b.when_any_ally_used {
                                    validate_predicate(
                                        pred,
                                        &format!("{prefix}.when_any_ally_used"),
                                        &spec.card,
                                        ctx,
                                        &mut errors,
                                    );
                                }
                                if let Some(pred) = &b.condition {
                                    validate_predicate(
                                        pred,
                                        &format!("{prefix}.condition"),
                                        &spec.card,
                                        ctx,
                                        &mut errors,
                                    );
                                }
                                if let Some(formula) = &b.amount {
                                    validate_formula(
                                        formula,
                                        &format!("{prefix}.amount"),
                                        &spec.card,
                                        ctx,
                                        &mut errors,
                                    );
                                }
                                for (k, step) in b.pay_cost.iter().flatten().enumerate() {
                                    validate_step(
                                        step,
                                        &format!("{prefix}.pay_cost[{k}]"),
                                        &spec.card,
                                        ctx,
                                        &mut errors,
                                    );
                                }
                                if let Some(pay_cost) = &b.pay_cost {
                                    let mut scope = BTreeSet::new();
                                    validate_steps_binding_scope(
                                        pay_cost,
                                        &format!("{prefix}.pay_cost"),
                                        &spec.card,
                                        &mut scope,
                                        &mut errors,
                                    );
                                }
                            }
                        }
                        DeclarativeKind::Replacement => {
                            if let crate::clause::TypedDeclarativeBody::Replacement(b) = body {
                                for (k, step) in b.process.iter().enumerate() {
                                    validate_step(
                                        step,
                                        &format!("{prefix}.process[{k}]"),
                                        &spec.card,
                                        ctx,
                                        &mut errors,
                                    );
                                }
                                let mut scope = BTreeSet::new();
                                validate_steps_binding_scope(
                                    &b.process,
                                    &format!("{prefix}.process"),
                                    &spec.card,
                                    &mut scope,
                                    &mut errors,
                                );
                            }
                        }
                        DeclarativeKind::Delay => {
                            if let crate::clause::TypedDeclarativeBody::Delay(b) = body {
                                for (k, step) in b.process.iter().enumerate() {
                                    validate_step(
                                        step,
                                        &format!("{prefix}.process[{k}]"),
                                        &spec.card,
                                        ctx,
                                        &mut errors,
                                    );
                                }
                                let mut scope = BTreeSet::new();
                                validate_steps_binding_scope(
                                    &b.process,
                                    &format!("{prefix}.process"),
                                    &spec.card,
                                    &mut scope,
                                    &mut errors,
                                );
                            }
                        }
                        DeclarativeKind::FloodGate => {
                            if let crate::clause::TypedDeclarativeBody::FloodGate(b) = body {
                                if !is_known_modifier(&b.modifier) {
                                    errors.push(ValidationError {
                                        card_id: spec.card.clone(),
                                        path: format!("{prefix}.modifier"),
                                        message: format!("unknown modifier: {}", b.modifier),
                                    });
                                }
                                if b.target.is_none() && b.target_player.is_none() {
                                    errors.push(ValidationError {
                                        card_id: spec.card.clone(),
                                        path: prefix.clone(),
                                        message: "flood_gate requires target or target_player"
                                            .into(),
                                    });
                                }
                                if b.target_player.is_some()
                                    && is_permanent_activation_modifier(&b.modifier)
                                {
                                    errors.push(ValidationError {
                                        card_id: spec.card.clone(),
                                        path: format!("{prefix}.target_player"),
                                        message: format!(
                                            "{} requires a permanent target, not target_player",
                                            b.modifier
                                        ),
                                    });
                                }
                                if let Some(target) = &b.target {
                                    validate_predicate(
                                        target,
                                        &format!("{prefix}.target"),
                                        &spec.card,
                                        ctx,
                                        &mut errors,
                                    );
                                }
                                if let Some(expiry) = &b.expiry {
                                    if !is_known_expiry(expiry) {
                                        errors.push(ValidationError {
                                            card_id: spec.card.clone(),
                                            path: format!("{prefix}.expiry"),
                                            message: format!("unknown expiry: {expiry}"),
                                        });
                                    }
                                }
                            }
                        }
                        DeclarativeKind::Aura => {
                            if let crate::clause::TypedDeclarativeBody::Aura(b) = &body {
                                // PUPPETS-G008 security-DP auras ("all of your
                                // opponent's Security Digimon get -3000 DP",
                                // ST19-03 / EX7-024 / ST3-12 idiom) are NOT
                                // target-permanent auras: lowering
                                // (digimon-engine `lower_aura.rs::lower_all`)
                                // routes them to the attacker's
                                // `security_dp_adjustment` chain and IGNORES
                                // `target`/`target_player` entirely — its doc
                                // says "the YAML author should leave them
                                // unset". So the target requirement is waived
                                // for that shape, and conversely a target on
                                // that shape is dead YAML worth flagging.
                                let is_security_dp_aura = b.applies_to_opponent_security_dp
                                    == Some(true)
                                    || b.applies_to_own_security_dp == Some(true);
                                if is_security_dp_aura {
                                    if b.target.is_some() || b.target_player.is_some() {
                                        errors.push(ValidationError {
                                            card_id: spec.card.clone(),
                                            path: format!("{prefix}.target"),
                                            message: "security-DP aura (applies_to_*_security_dp) \
                                                      ignores target/target_player — leave them unset"
                                                .to_string(),
                                        });
                                    }
                                } else if b.target.is_none() && b.target_player.is_none() {
                                    errors.push(ValidationError {
                                        card_id: spec.card.clone(),
                                        path: format!("{prefix}.target"),
                                        message: "aura requires target or target_player"
                                            .to_string(),
                                    });
                                }
                                if b.dp_modifier.is_none()
                                    && b.security_attack.is_none()
                                    && b.grant_keyword.is_none()
                                    && b.grant_traits.is_empty()
                                    && b.modifier.is_none()
                                    && b.effect_immunity.is_none()
                                    && b.dna_material_identity.is_none()
                                    && b.source_card_trash_protection.is_none()
                                {
                                    errors.push(ValidationError {
                                        card_id: spec.card.clone(),
                                        path: prefix.clone(),
                                        message: "aura requires a payload: dp_modifier, security_attack, grant_keyword, grant_traits, modifier, effect_immunity, or dna_material_identity"
                                            .to_string(),
                                    });
                                }
                                if let Some(filter) = &b.source_card_trash_protection {
                                    validate_predicate(
                                        filter,
                                        &format!("{prefix}.source_card_trash_protection"),
                                        &spec.card,
                                        ctx,
                                        &mut errors,
                                    );
                                    if b.while_condition.is_some()
                                        || b.applies_to_opponent_security_dp == Some(true)
                                        || b.applies_to_own_security_dp == Some(true)
                                    {
                                        errors.push(ValidationError { card_id: spec.card.clone(), path: prefix.clone(), message: "source_card_trash_protection requires an ordinary declarative aura".to_string() });
                                    }
                                }
                                // G-DNA-MATERIAL-TREATED-AS-FOR-TARGET: a
                                // self-aura payload ("This Digimon is also
                                // treated as …") naming a result and at least
                                // one of level / name.
                                if b.modifier.as_deref() == Some("DnaMaterialIdentity") {
                                    errors.push(ValidationError {
                                        card_id: spec.card.clone(),
                                        path: format!("{prefix}.modifier"),
                                        message: "DnaMaterialIdentity needs its payload: author it as dna_material_identity: { for_result, level, name }"
                                            .to_string(),
                                    });
                                }
                                if let Some(d) = &b.dna_material_identity {
                                    let path = format!("{prefix}.dna_material_identity");
                                    let is_self_target =
                                        b.target.as_ref().map(|t| t.is_empty()).unwrap_or(true);
                                    if !is_self_target
                                        || b.target_player.is_some()
                                        || b.while_condition.is_some()
                                    {
                                        errors.push(ValidationError {
                                            card_id: spec.card.clone(),
                                            path: path.clone(),
                                            message: "dna_material_identity is a self-aura payload: use target: {}, no target_player, no while_condition"
                                                .to_string(),
                                        });
                                    }
                                    if d.for_result.trim().is_empty() {
                                        errors.push(ValidationError {
                                            card_id: spec.card.clone(),
                                            path: format!("{path}.for_result"),
                                            message: "dna_material_identity.for_result must name the DNA result card"
                                                .to_string(),
                                        });
                                    }
                                    let name_empty = d
                                        .name
                                        .as_ref()
                                        .map(|n| n.trim().is_empty())
                                        .unwrap_or(true);
                                    if d.level.is_none() && name_empty {
                                        errors.push(ValidationError {
                                            card_id: spec.card.clone(),
                                            path,
                                            message:
                                                "dna_material_identity needs a level and/or a name"
                                                    .to_string(),
                                        });
                                    }
                                }
                                for (i, t) in b.grant_traits.iter().enumerate() {
                                    if t.trim().is_empty() {
                                        errors.push(ValidationError {
                                            card_id: spec.card.clone(),
                                            path: format!("{prefix}.grant_traits[{i}]"),
                                            message:
                                                "grant_traits entries must be non-empty trait names"
                                                    .to_string(),
                                        });
                                    }
                                }
                                // `effect_immunity` lowers on both self-aura and
                                // filtered-target declarative-tick paths
                                // (G-DSL-AURA-EFFECT-IMMUNITY, EX8-029).
                                if b.effect_immunity.is_some() {
                                    if b.target_player.is_some() {
                                        errors.push(ValidationError {
                                            card_id: spec.card.clone(),
                                            path: format!("{prefix}.effect_immunity"),
                                            message:
                                                "effect_immunity is a permanent-aura payload: omit target_player"
                                                    .to_string(),
                                        });
                                    }
                                    if b.while_condition.is_some() {
                                        errors.push(ValidationError {
                                            card_id: spec.card.clone(),
                                            path: format!("{prefix}.effect_immunity"),
                                            message:
                                                "effect_immunity does not support while_condition; gate it with active_when (re-evaluated each tick)"
                                                    .to_string(),
                                        });
                                    }
                                }
                                // `modifier_from` scopes the named `modifier`
                                // grant; it lowers on the declarative-tick
                                // path only (G-ENGINE-STACKED-CARD-RETURN-
                                // PROTECTION).
                                if b.modifier_from.is_some()
                                    && (b.modifier.is_none() || b.while_condition.is_some())
                                {
                                    errors.push(ValidationError {
                                        card_id: spec.card.clone(),
                                        path: format!("{prefix}.modifier_from"),
                                        message:
                                            "modifier_from requires `modifier` and does not support while_condition (gate with active_when)"
                                                .to_string(),
                                    });
                                }
                                // unify-dsl-scalar-and-comparators: `dp_modifier`
                                // is now a `FormulaSpec`. A bare `Literal` is a
                                // static grant and needs no validation; the
                                // dynamic-DP-aura restrictions apply only when
                                // the value is a real (non-literal) formula.
                                if let Some(formula) = dynamic_aura_formula(&b.dp_modifier) {
                                    validate_formula(
                                        formula,
                                        &format!("{prefix}.dp_modifier"),
                                        &spec.card,
                                        ctx,
                                        &mut errors,
                                    );
                                    if let Some(target) = &b.target {
                                        if predicate_depends_on_dp(target) {
                                            errors.push(ValidationError {
                                                card_id: spec.card.clone(),
                                                path: format!("{prefix}.dp_modifier"),
                                                message: "dynamic DP aura cannot use a DP-dependent target predicate"
                                                    .to_string(),
                                            });
                                        }
                                    }
                                    if let Some(active_when) = &d.active_when {
                                        if predicate_depends_on_dp(active_when) {
                                            errors.push(ValidationError {
                                                card_id: spec.card.clone(),
                                                path: format!("{prefix}.dp_modifier"),
                                                message: "dynamic DP aura cannot use a DP-dependent active_when predicate"
                                                    .to_string(),
                                            });
                                        }
                                    }
                                    if formula_uses_dp_aggregate(formula) {
                                        errors.push(ValidationError {
                                            card_id: spec.card.clone(),
                                            path: format!("{prefix}.dp_modifier"),
                                            message:
                                                "dynamic DP aura cannot use a DP aggregate formula"
                                                    .to_string(),
                                        });
                                    }
                                }
                                if let Some(formula) = dynamic_aura_formula(&b.security_attack) {
                                    validate_formula(
                                        formula,
                                        &format!("{prefix}.security_attack"),
                                        &spec.card,
                                        ctx,
                                        &mut errors,
                                    );
                                }
                                if let Some(modifier) = &b.modifier {
                                    if !is_known_modifier(modifier) {
                                        errors.push(ValidationError {
                                            card_id: spec.card.clone(),
                                            path: format!("{prefix}.modifier"),
                                            message: format!("unknown modifier: {modifier}"),
                                        });
                                    }
                                }
                                if let Some(gk) = &b.grant_keyword {
                                    if !is_known_keyword(&gk.keyword) {
                                        errors.push(ValidationError {
                                            card_id: spec.card.clone(),
                                            path: format!("{prefix}.grant_keyword.keyword"),
                                            message: format!("unknown keyword: {}", gk.keyword),
                                        });
                                    }
                                }
                                if let Some(target) = &b.target {
                                    validate_predicate(
                                        target,
                                        &format!("{prefix}.target"),
                                        &spec.card,
                                        ctx,
                                        &mut errors,
                                    );
                                }
                            }
                        }
                        DeclarativeKind::GrantKeyword => {
                            if let crate::clause::TypedDeclarativeBody::GrantKeyword(b) = body {
                                if !is_known_keyword(&b.keyword) {
                                    errors.push(ValidationError {
                                        card_id: spec.card.clone(),
                                        path: format!("{prefix}.keyword"),
                                        message: format!("unknown keyword: {}", b.keyword),
                                    });
                                }
                                if let Some(filter) = &b.overclock_cost_filter {
                                    if !b.keyword.eq_ignore_ascii_case("Overclock") {
                                        errors.push(ValidationError {
                                            card_id: spec.card.clone(),
                                            path: format!("{prefix}.overclock_cost_filter"),
                                            message: "overclock_cost_filter is only valid for keyword: Overclock"
                                                .to_string(),
                                        });
                                    }
                                    validate_predicate(
                                        filter,
                                        &format!("{prefix}.overclock_cost_filter"),
                                        &spec.card,
                                        ctx,
                                        &mut errors,
                                    );
                                }
                            }
                        }
                        _ => {}
                    },
                }
            }
        }
    }

    // The new affordability leaves can occur in any typed predicate or
    // formula, including fields the legacy semantic visitor does not walk.
    evolution_costs::validate_card(spec, ctx, &mut errors);

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Extract the dynamic (non-literal) formula from a unified magnitude field
/// (unify-dsl-scalar-and-comparators). Returns `None` for an absent value or a
/// bare `Literal` (a static grant), so the dynamic-aura validation rules fire
/// only for true runtime formulas.
fn dynamic_aura_formula(
    f: &Option<crate::formula::FormulaSpec>,
) -> Option<&crate::formula::FormulaSpec> {
    match f {
        Some(spec) if !matches!(spec, crate::formula::FormulaSpec::Literal(_)) => Some(spec),
        _ => None,
    }
}

fn predicate_depends_on_dp(pred: &crate::predicate::PredicateSpec) -> bool {
    pred.dp_eq.is_some()
        || pred.dp_lte.is_some()
        || pred.dp_gte.is_some()
        || pred.all_of.iter().any(predicate_depends_on_dp)
        || pred.any_of.iter().any(predicate_depends_on_dp)
        || pred.none_of.iter().any(predicate_depends_on_dp)
        || pred.not.as_deref().is_some_and(predicate_depends_on_dp)
        || pred
            .any_permanent
            .as_deref()
            .is_some_and(|ex| predicate_depends_on_dp(&ex.predicate))
        || pred
            .any_field_permanent
            .as_deref()
            .is_some_and(|ex| predicate_depends_on_dp(&ex.predicate))
        || pred
            .no_permanent
            .as_deref()
            .is_some_and(|ex| predicate_depends_on_dp(&ex.predicate))
        || pred
            .all_permanents
            .as_deref()
            .is_some_and(|ex| predicate_depends_on_dp(&ex.predicate))
        || pred
            .count_lte
            .as_ref()
            .is_some_and(|agg| predicate_depends_on_dp(&agg.filter))
        || pred
            .count_gte
            .as_ref()
            .is_some_and(|agg| predicate_depends_on_dp(&agg.filter))
        || pred
            .level_sum_gte
            .as_ref()
            .is_some_and(|agg| predicate_depends_on_dp(&agg.filter))
        || pred
            .has_inherited
            .as_deref()
            .is_some_and(predicate_depends_on_dp)
}

fn validate_triggered(
    t: &TriggeredClause,
    prefix: &str,
    card_id: &str,
    ctx: &ValidationContext<'_>,
    errors: &mut Vec<ValidationError>,
) {
    if let Some(cond) = &t.condition {
        validate_predicate(cond, &format!("{prefix}.condition"), card_id, ctx, errors);
    }
    if t.opt_group.is_some() && !t.once_per_turn && !matches!(t.max_per_turn, Some(n) if n > 0) {
        errors.push(ValidationError {
            card_id: card_id.into(),
            path: format!("{prefix}.opt_group"),
            message: "opt_group requires once_per_turn or max_per_turn".into(),
        });
    }
    if let Some(aw) = &t.active_when {
        validate_predicate(aw, &format!("{prefix}.active_when"), card_id, ctx, errors);
    }
    if let Some(ti) = &t.trigger_if {
        validate_predicate(ti, &format!("{prefix}.trigger_if"), card_id, ctx, errors);
        // An activation-type effect is declared, not triggered (§15-8-4): it
        // has no trigger condition for `trigger_if` to qualify.
        use crate::clause::{Timing, TimingSet};
        let timings: Vec<Timing> = match &t.when {
            TimingSet::Single(x) => vec![*x],
            TimingSet::Multi(v) => v.clone(),
        };
        if let Some(bad) = timings.iter().find(|x| {
            matches!(
                x,
                Timing::Main | Timing::MainFromHand | Timing::MainOnField | Timing::MainFromTrash
            )
        }) {
            errors.push(ValidationError {
                card_id: card_id.to_string(),
                path: format!("{prefix}.trigger_if"),
                message: format!(
                    "trigger_if qualifies a trigger-type effect's trigger condition (§15-8-3-1); `{bad:?}` is an activation-type timing (§15-8-4) -- use `condition` / `active_when`"
                ),
            });
        }
    }
    for (i, step) in t.process.iter().enumerate() {
        let sp = format!("{prefix}.process[{i}]");
        validate_step(step, &sp, card_id, ctx, errors);
    }
    let mut scope = BTreeSet::new();
    validate_steps_binding_scope(
        &t.process,
        &format!("{prefix}.process"),
        card_id,
        &mut scope,
        errors,
    );
}

/// Both cost-aware evolution predicates are read-only. Their formulas must
/// have the same interpretation in candidate probing and the mutable commit.
/// Validate this independently of process binding scope, since trigger gates
/// and declarative clauses also contain these predicates.
fn validate_evolution_predicate_cost(
    cost: &crate::step::CostDelta,
    prefix: &str,
    card_id: &str,
    ctx: &ValidationContext<'_>,
    errors: &mut Vec<ValidationError>,
) {
    if let crate::step::CostDelta::Reduce { reduce } = cost {
        let path = format!("{prefix}.reduce");
        validate_formula(reduce, &path, card_id, ctx, errors);
        // Legacy commit callbacks use FormulaExtensionRegistry whereas
        // immutable predicate evaluation uses EngineRawRustRegistry.
        fn contains_raw_callback(value: &serde_json::Value) -> bool {
            match value {
                serde_json::Value::Object(fields) => fields.contains_key("raw_rust")
                    || fields.values().any(contains_raw_callback),
                serde_json::Value::Array(values) => values.iter().any(contains_raw_callback),
                _ => false,
            }
        }
        if contains_raw_callback(&serde_json::to_value(reduce).expect("formula serializes")) {
            errors.push(ValidationError {
                card_id: card_id.into(),
                path,
                message: "cost-aware evolution predicates require declarative cost formulas; raw-Rust callbacks do not share a read-only evaluation contract".into(),
            });
        }
    }
}

fn validate_predicate(
    pred: &crate::predicate::PredicateSpec,
    prefix: &str,
    card_id: &str,
    ctx: &ValidationContext<'_>,
    errors: &mut Vec<ValidationError>,
) {
    for (field, dp) in [
        ("level_lte", &pred.level_lte),
        ("level_gte", &pred.level_gte),
        ("play_cost_lte", &pred.play_cost_lte),
        ("play_or_use_cost_lte", &pred.play_or_use_cost_lte),
        ("dp_eq", &pred.dp_eq),
        ("dp_lte", &pred.dp_lte),
        ("dp_gte", &pred.dp_gte),
        ("stack_size_lte", &pred.stack_size_lte),
        ("stack_size_gte", &pred.stack_size_gte),
        ("materials_count_lte", &pred.materials_count_lte),
        ("materials_count_gte", &pred.materials_count_gte),
        ("memory_lte", &pred.memory_lte),
        ("memory_gte", &pred.memory_gte),
        ("own_memory_lte", &pred.own_memory_lte),
        ("own_memory_gte", &pred.own_memory_gte),
        ("security_count_lte", &pred.security_count_lte),
        ("security_count_gte", &pred.security_count_gte),
        ("total_security_count_lte", &pred.total_security_count_lte),
        ("total_security_count_gte", &pred.total_security_count_gte),
        ("total_security_count_eq", &pred.total_security_count_eq),
        (
            "face_up_security_count_lte",
            &pred.face_up_security_count_lte,
        ),
        (
            "face_up_security_count_gte",
            &pred.face_up_security_count_gte,
        ),
        (
            "opponent_face_up_security_count_lte",
            &pred.opponent_face_up_security_count_lte,
        ),
        (
            "opponent_face_up_security_count_gte",
            &pred.opponent_face_up_security_count_gte,
        ),
    ] {
        if let Some(crate::predicate::DpConstraint::Formula(formula)) = dp {
            validate_formula(formula, &format!("{prefix}.{field}"), card_id, ctx, errors);
        }
    }
    if let Some(kw) = &pred.has_keyword {
        if !is_known_keyword(kw) {
            errors.push(ValidationError {
                card_id: card_id.into(),
                path: format!("{prefix}.has_keyword"),
                message: format!("unknown keyword: {kw}"),
            });
        }
    }
    if let Some(level_aggregate) = pred.level_matches_aggregate {
        if !matches!(
            level_aggregate.selector,
            crate::formula::AggregateSelector::LowestLevel
                | crate::formula::AggregateSelector::HighestLevel
        ) {
            errors.push(ValidationError {
                card_id: card_id.into(),
                path: format!("{prefix}.level_matches_aggregate.selector"),
                message: "level_matches_aggregate selector must be lowest_level or highest_level"
                    .into(),
            });
        }
    }
    if let Some(materials_aggregate) = pred.materials_count_matches_aggregate {
        if !matches!(
            materials_aggregate.selector,
            crate::formula::AggregateSelector::FewestMaterials
        ) {
            errors.push(ValidationError {
                card_id: card_id.into(),
                path: format!("{prefix}.materials_count_matches_aggregate.selector"),
                message: "materials_count_matches_aggregate selector must be fewest_materials"
                    .into(),
            });
        }
    }
    for (i, sub) in pred.all_of.iter().enumerate() {
        validate_predicate(sub, &format!("{prefix}.all_of[{i}]"), card_id, ctx, errors);
    }
    for (i, sub) in pred.any_of.iter().enumerate() {
        validate_predicate(sub, &format!("{prefix}.any_of[{i}]"), card_id, ctx, errors);
    }
    for (i, sub) in pred.none_of.iter().enumerate() {
        validate_predicate(sub, &format!("{prefix}.none_of[{i}]"), card_id, ctx, errors);
    }
    if let Some(sub) = &pred.not {
        validate_predicate(sub, &format!("{prefix}.not"), card_id, ctx, errors);
    }
    if let Some(sub) = &pred.returned_card_matching {
        validate_predicate(
            sub,
            &format!("{prefix}.returned_card_matching"),
            card_id,
            ctx,
            errors,
        );
    }
    if let Some(sub) = &pred.trashed_hand_card_matching {
        validate_predicate(
            sub,
            &format!("{prefix}.trashed_hand_card_matching"),
            card_id,
            ctx,
            errors,
        );
    }
    if let Some(ssc) = &pred.self_source_count {
        if let Some(filter) = &ssc.filter {
            validate_predicate(
                filter,
                &format!("{prefix}.self_source_count.filter"),
                card_id,
                ctx,
                errors,
            );
        }
        validate_formula(
            &ssc.value,
            &format!("{prefix}.self_source_count.value"),
            card_id,
            ctx,
            errors,
        );
    }
    if let Some(ex) = &pred.any_permanent {
        validate_predicate(
            &ex.predicate,
            &format!("{prefix}.any_permanent"),
            card_id,
            ctx,
            errors,
        );
    }
    if let Some(ex) = &pred.any_field_permanent {
        validate_predicate(
            &ex.predicate,
            &format!("{prefix}.any_field_permanent"),
            card_id,
            ctx,
            errors,
        );
    }
    if let Some(ex) = &pred.no_permanent {
        validate_predicate(
            &ex.predicate,
            &format!("{prefix}.no_permanent"),
            card_id,
            ctx,
            errors,
        );
    }
    if let Some(ex) = &pred.all_permanents {
        validate_predicate(
            &ex.predicate,
            &format!("{prefix}.all_permanents"),
            card_id,
            ctx,
            errors,
        );
    }
    if let Some(agg) = &pred.count_lte {
        if let crate::predicate::DpConstraint::Formula(formula) = &agg.n {
            validate_formula(
                formula,
                &format!("{prefix}.count_lte.n"),
                card_id,
                ctx,
                errors,
            );
        }
        validate_predicate(
            &agg.filter,
            &format!("{prefix}.count_lte.filter"),
            card_id,
            ctx,
            errors,
        );
    }
    if let Some(agg) = &pred.count_gte {
        if let crate::predicate::DpConstraint::Formula(formula) = &agg.n {
            validate_formula(
                formula,
                &format!("{prefix}.count_gte.n"),
                card_id,
                ctx,
                errors,
            );
        }
        validate_predicate(
            &agg.filter,
            &format!("{prefix}.count_gte.filter"),
            card_id,
            ctx,
            errors,
        );
    }
    if let Some(agg) = &pred.level_sum_gte {
        if let crate::predicate::DpConstraint::Formula(formula) = &agg.n {
            validate_formula(
                formula,
                &format!("{prefix}.level_sum_gte.n"),
                card_id,
                ctx,
                errors,
            );
        }
        validate_predicate(
            &agg.filter,
            &format!("{prefix}.level_sum_gte.filter"),
            card_id,
            ctx,
            errors,
        );
    }
    if let Some(inner) = &pred.cost_target_permanent {
        validate_predicate(inner, &format!("{prefix}.cost_target_permanent"), card_id, ctx, errors);
    }
    if let Some(inh) = &pred.has_inherited {
        validate_predicate(
            inh,
            &format!("{prefix}.has_inherited"),
            card_id,
            ctx,
            errors,
        );
    }
    if let Some(sc) = &pred.source_count {
        validate_predicate(
            &sc.filter,
            &format!("{prefix}.source_count.filter"),
            card_id,
            ctx,
            errors,
        );
    }
    if let Some(sc) = &pred.link_card_count {
        validate_predicate(
            &sc.filter,
            &format!("{prefix}.link_card_count.filter"),
            card_id,
            ctx,
            errors,
        );
    }
    if let Some(hdc) = &pred.has_digivolve_candidate {
        if hdc.zone.is_empty() {
            errors.push(ValidationError {
                card_id: card_id.to_string(),
                path: format!("{prefix}.has_digivolve_candidate.zone"),
                message: "has_digivolve_candidate.zone must list at least one of `hand` / `trash` / `reveal` / `material`"
                    .to_string(),
            });
        }
        for z in &hdc.zone {
            if !matches!(
                z,
                crate::predicate::Zone::Hand
                    | crate::predicate::Zone::Trash
                    | crate::predicate::Zone::Reveal
                    | crate::predicate::Zone::Material
            ) {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.has_digivolve_candidate.zone"),
                    message: format!(
                        "has_digivolve_candidate.zone only supports `hand` / `trash` / `reveal` / `material` (got {z:?})"
                    ),
                });
            }
        }
        if let Some(filter) = &hdc.filter {
            validate_predicate(
                filter,
                &format!("{prefix}.has_digivolve_candidate.filter"),
                card_id,
                ctx,
                errors,
            );
        }
    }
    if let Some(d) = &pred.distinct_named_count_gte {
        validate_predicate(
            &d.filter,
            &format!("{prefix}.distinct_named_count_gte.filter"),
            card_id,
            ctx,
            errors,
        );
    }
    if let Some(d) = &pred.distinct_colors_gte {
        validate_predicate(
            &d.filter,
            &format!("{prefix}.distinct_colors_gte.filter"),
            card_id,
            ctx,
            errors,
        );
    }
}

/// Context-free mode checks also required by the direct compiler/inline loader.
pub(crate) fn validate_scoped_step_modes(
    step: &StepSpec,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) {
    match step {
        StepSpec::AddModifier(args) => {
            if args.opponent_only && !matches!(args.modifier.as_str(),
                "CannotBeDestroyed" | "CannotBeDestroyedByEffect" |
                "CannotBeReturnedToDeck" | "CannotBeReturnedToHand" |
                "CannotBeTrashedByEffect" | "CannotBeDeDigivolved" | "ImmuneFromDPMinus") {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: format!("{prefix}.opponent_only"),
                    message: "opponent_only requires a supported opponent-effect protection modifier".into(),
                });
            }
        }
        StepSpec::SelectHand(args)
        | StepSpec::SelectTrash(args)
        | StepSpec::SelectReveal(args)
        | StepSpec::SelectSecurity(args) => {
            if args.continue_on_decline && (!matches!(step, StepSpec::SelectSecurity(_)) || !args.optional || args.cost) {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: format!("{prefix}.continue_on_decline"),
                    message: "continue_on_decline requires optional non-cost select_security".into(),
                });
            }
        }
        StepSpec::TrashBottomFaceDownSourceUnderTamer(args) => {
            if args.continue_on_decline && !args.optional {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: format!("{prefix}.continue_on_decline"),
                    message: "continue_on_decline requires optional: true (a mandatory Tamer pick has no decline)".into(),
                });
            }
        }
        _ => {}
    }
}

fn validate_step(
    step: &StepSpec,
    prefix: &str,
    card_id: &str,
    ctx: &ValidationContext<'_>,
    errors: &mut Vec<ValidationError>,
) {
    validate_scoped_step_modes(step, prefix, card_id, errors);
    match step {
        StepSpec::TrashFieldOption(args) => {
            validate_binding_ref(&args.target, &format!("{prefix}.target"), card_id, errors);
        }
        StepSpec::PlaceAsBottomSource(args) => {
            validate_binding_ref(&args.source, &format!("{prefix}.source"), card_id, errors);
            validate_binding_ref(&args.target, &format!("{prefix}.target"), card_id, errors);
        }
        StepSpec::PlaceDeckTopUnder(args) => {
            let path = format!("{prefix}.target");
            validate_binding_ref(&args.target, &path, card_id, errors);
            let card_only = match &args.target {
                BindingRef::Named(name) => matches!(name.as_str(), "self" | "event_card"),
                BindingRef::Structured(reference) => {
                    reference.top_of.is_some()
                        || reference.deck_top.is_some()
                        || reference.security_top.is_some()
                }
            };
            if card_only {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path,
                    message: "place_deck_top_under target must resolve to a permanent".into(),
                });
            }
            if args.count == 0 {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: format!("{prefix}.count"),
                    message: "place_deck_top_under count must be positive".into(),
                });
            }
        }
        StepSpec::PaySourcePrefix(args) => {
            validate_predicate(&args.host_filter, prefix, card_id, ctx, errors);
            if args.minimum == 0 || args.minimum > i64::MAX as u64 {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: prefix.into(),
                    message: "source-prefix minimum must be in 1..=i64::MAX".into(),
                });
            }
        }
        StepSpec::PlayToBreedingFromHand(args) => {
            validate_binding_ref(
                &args.hand_index,
                &format!("{prefix}.hand_index"),
                card_id,
                errors,
            );
        }
        StepSpec::PlayToBreedingFromTrash(args) => {
            validate_binding_ref(
                &args.trash_index,
                &format!("{prefix}.trash_index"),
                card_id,
                errors,
            );
        }
        StepSpec::Battle(args) => {
            validate_binding_ref(
                &args.attacker,
                &format!("{prefix}.attacker"),
                card_id,
                errors,
            );
            validate_binding_ref(
                &args.defender,
                &format!("{prefix}.defender"),
                card_id,
                errors,
            );
        }
        StepSpec::RefireEffect(args) => {
            validate_binding_ref(&args.source, &format!("{prefix}.source"), card_id, errors);
            if !matches!(
                args.timing.as_str(),
                "on_play"
                    | "when_digivolving"
                    | "on_play_or_when_digivolving"
                    | "on_deletion"
                    | "option_main"
            ) {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: format!("{prefix}.timing"),
                    message: format!(
                        "unsupported refire_effect timing: {}",
                        args.timing
                    ),
                });
            }
            if args.timing == "on_play_or_when_digivolving" && args.optional {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: format!("{prefix}.optional"),
                    message: "refire_effect optional: true is not supported with timing: on_play_or_when_digivolving; put optionality on the target selection or containing clause".to_string(),
                });
            }
        }
        StepSpec::RefireCardEffect(args) => {
            validate_binding_ref(&args.card, &format!("{prefix}.card"), card_id, errors);
            if !matches!(
                args.timing.as_str(),
                "on_play" | "when_digivolving" | "on_play_or_when_digivolving" | "on_deletion"
            ) {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: format!("{prefix}.timing"),
                    message: format!(
                        "unsupported refire_card_effect timing: {}",
                        args.timing
                    ),
                });
            }
        }
        StepSpec::AddDpModifier(args) => {
            validate_modifier_value(
                &args.value,
                &format!("{prefix}.value"),
                card_id,
                ctx,
                errors,
            );
            if !is_known_expiry(&args.expiry) {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: format!("{prefix}.expiry"),
                    message: format!("unknown expiry: {}", args.expiry),
                });
            }
        }
        StepSpec::AddModifier(args) => {
            if let crate::step::ModifierTarget::Filter(filter) = &args.target {
                validate_predicate(filter, &format!("{prefix}.target"), card_id, ctx, errors);
            }
            validate_modifier_value(
                &args.value,
                &format!("{prefix}.value"),
                card_id,
                ctx,
                errors,
            );
            if !is_known_modifier(&args.modifier) {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: format!("{prefix}.modifier"),
                    message: format!("unknown modifier: {}", args.modifier),
                });
            }
            if !is_known_expiry(&args.expiry) {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: format!("{prefix}.expiry"),
                    message: format!("unknown expiry: {}", args.expiry),
                });
            }
            // `synth_identity` is the structured payload for `TreatAsDigimon`
            // and is meaningless on any other modifier. Require it for
            // TreatAsDigimon (without it the modifier would install with an
            // empty payload and silently no-op) and forbid it elsewhere.
            match (args.modifier.as_str(), args.synth_identity.is_some()) {
                ("TreatAsDigimon", false) => errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: format!("{prefix}.synth_identity"),
                    message: "TreatAsDigimon requires a synth_identity payload \
                              (e.g. `synth_identity: { dp: 3000 }`)"
                        .into(),
                }),
                (m, true) if m != "TreatAsDigimon" => errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: format!("{prefix}.synth_identity"),
                    message: format!(
                        "synth_identity is only valid for modifier TreatAsDigimon, not {m}"
                    ),
                }),
                _ => {}
            }
            validate_modifier_payload(args, card_id, prefix, errors);
        }
        StepSpec::AddPlayerModifier(args) => {
            if !is_known_modifier(&args.modifier) {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: format!("{prefix}.modifier"),
                    message: format!("unknown modifier: {}", args.modifier),
                });
            }
            if is_permanent_activation_modifier(&args.modifier) {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: format!("{prefix}.modifier"),
                    message: format!(
                        "{} requires a permanent target, not add_player_modifier",
                        args.modifier
                    ),
                });
            }
            if !is_known_expiry(&args.expiry) {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: format!("{prefix}.expiry"),
                    message: format!("unknown expiry: {}", args.expiry),
                });
            }
        }
        StepSpec::GrantKeyword(args) => {
            if !is_known_keyword(&args.keyword) {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: format!("{prefix}.keyword"),
                    message: format!("unknown keyword: {}", args.keyword),
                });
            }
            if !is_known_expiry(&args.expiry) {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: format!("{prefix}.expiry"),
                    message: format!("unknown expiry: {}", args.expiry),
                });
            }
        }
        StepSpec::RawRust(raw) => {
            if !ctx.raw_rust.contains_fn(&raw.fn_name) {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: format!("{prefix}.fn"),
                    message: format!("unknown raw_rust fn: {}", raw.fn_name),
                });
            }
        }
        StepSpec::PlaceOnSecurity(args) => {
            // collapse §3.3 — validate the source binding (card / permanent).
            // `self`/`self_option` markers carry no binding to check.
            match &args.source {
                crate::step::SecuritySource::Card { card } => {
                    validate_binding_ref(card, &format!("{prefix}.source.card"), card_id, errors);
                }
                crate::step::SecuritySource::Permanent { permanent } => {
                    validate_binding_ref(
                        permanent,
                        &format!("{prefix}.source.permanent"),
                        card_id,
                        errors,
                    );
                }
                crate::step::SecuritySource::Marker(_) => {}
            }
        }
        StepSpec::SecurityPlaceStackedCard(args) => {
            validate_binding_ref(&args.carrier, &format!("{prefix}.carrier"), card_id, errors);
            if args.source.is_none() && args.source_index_from_top.is_none() {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: prefix.into(),
                    message: "security_place_stacked_card requires source or source_index_from_top"
                        .into(),
                });
            }
            if let Some(source) = &args.source {
                validate_binding_ref(source, &format!("{prefix}.source"), card_id, errors);
            }
        }
        StepSpec::SecurityPlaceTopStackedCard(args) | StepSpec::SecurityPlaceTopCard(args) => {
            validate_binding_ref(&args.carrier, &format!("{prefix}.carrier"), card_id, errors);
        }
        StepSpec::TrashTopNDigivolutionCardsOfEach(args) => {
            validate_formula(&args.n, &format!("{prefix}.n"), card_id, ctx, errors);
        }
        StepSpec::TrashOpponentHandToCount(args) => {
            validate_formula(
                &args.target_count,
                &format!("{prefix}.target_count"),
                card_id,
                ctx,
                errors,
            );
        }
        StepSpec::DeDigivolve(args) => {
            validate_binding_ref(&args.target, &format!("{prefix}.target"), card_id, errors);
            // unify-dsl-scalar-and-comparators: `amount` is one `FormulaSpec`
            // field (a bare int or a formula); the old "amount vs amount_fn,
            // not both" mutual-exclusion check no longer applies.
            if let Some(formula) = &args.amount {
                validate_formula(formula, &format!("{prefix}.amount"), card_id, ctx, errors);
            }
            if args.declared
                && !args
                    .amount
                    .as_ref()
                    .is_some_and(|f| !matches!(f, crate::formula::FormulaSpec::Literal(_)))
            {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.declared"),
                    message: "de_digivolve `declared: true` needs a formula `amount` (a literal amount is already declared)".to_string(),
                });
            }
        }
        StepSpec::SearchOwnSecurityStack(args) => {
            validate_predicate(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                ctx,
                errors,
            );
            if args.on_select.is_empty() {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: format!("{prefix}.on_select"),
                    message: "search_own_security_stack requires a non-empty on_select body".into(),
                });
            }
            for (k, s) in args.on_select.iter().enumerate() {
                validate_step(s, &format!("{prefix}.on_select[{k}]"), card_id, ctx, errors);
            }
            if let Some(no_match) = &args.on_no_match {
                for (k, s) in no_match.iter().enumerate() {
                    validate_step(
                        s,
                        &format!("{prefix}.on_no_match[{k}]"),
                        card_id,
                        ctx,
                        errors,
                    );
                }
            }
        }
        StepSpec::SelectOwnPermanent(args) | StepSpec::SelectOpponentPermanent(args) => {
            validate_predicate(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                ctx,
                errors,
            );
        }
        StepSpec::SelectHand(args)
        | StepSpec::SelectTrash(args)
        | StepSpec::SelectReveal(args)
        | StepSpec::SelectSecurity(args) => {
            validate_predicate(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                ctx,
                errors,
            );
        }
        StepSpec::UseOptionFromHand(args) => {
            validate_predicate(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                ctx,
                errors,
            );
        }
        StepSpec::UseOptionFromTrash(args) => {
            validate_predicate(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                ctx,
                errors,
            );
        }
        StepSpec::SelectRevealBuckets(args) => {
            if args.buckets.is_empty() {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: format!("{prefix}.buckets"),
                    message: "select_reveal_buckets requires at least one bucket".into(),
                });
            }
            let mut seen = std::collections::BTreeSet::new();
            for (i, bucket) in args.buckets.iter().enumerate() {
                if !seen.insert(bucket.bind_as.clone()) {
                    errors.push(ValidationError {
                        card_id: card_id.into(),
                        path: format!("{prefix}.buckets[{i}].bind_as"),
                        message: format!(
                            "select_reveal_buckets duplicate bucket bind_as: {}",
                            bucket.bind_as
                        ),
                    });
                }
                let min = bucket.min.unwrap_or(0);
                let max = bucket.max.unwrap_or(1);
                if min > max {
                    errors.push(ValidationError {
                        card_id: card_id.into(),
                        path: format!("{prefix}.buckets[{i}]"),
                        message: format!(
                            "select_reveal_buckets bucket {} has min greater than max",
                            bucket.bind_as
                        ),
                    });
                }
                if let Some(filter) = &bucket.filter {
                    validate_predicate(
                        filter,
                        &format!("{prefix}.buckets[{i}].filter"),
                        card_id,
                        ctx,
                        errors,
                    );
                }
            }
        }
        StepSpec::SelectMaterial(args) => {
            validate_predicate(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                ctx,
                errors,
            );
        }
        StepSpec::SelectMaterials(args) => {
            let names: std::collections::HashSet<String> = args
                .named_groups
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect();
            if args.require_max && args.named_groups.is_empty()
                && args.uniqueness != Some(crate::alt_path::DistinctBy::Name)
                || !args.named_groups.is_empty()
                    && (args.uniqueness.is_some() || args.same_by.is_some())
                || args.named_groups.iter().any(|s| s.trim().is_empty())
                || names.len() != args.named_groups.len()
            {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.named_groups"),
                    message: "named_groups must contain distinct nonempty names, cannot combine with uniqueness/same_by, and require_max needs named_groups or uniqueness: name".to_string(),
                });
            }
            if let crate::step::CountBound::Formula { formula } = &args.max {
                validate_formula(
                    formula,
                    &format!("{prefix}.max.formula"),
                    card_id,
                    ctx,
                    errors,
                );
            }
            validate_predicate(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                ctx,
                errors,
            );
            // G-ENGINE-SAME-LEVEL-SOURCE-PAIR-SELECTION: `same_by` and
            // `uniqueness` are opposite pick-set constraints.
            if args.same_by.is_some() && args.uniqueness.is_some() {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.same_by"),
                    message: "select_materials: `same_by` and `uniqueness` are mutually exclusive"
                        .to_string(),
                });
            }
            if let crate::step::CountBound::Literal(max) = &args.max {
                if args.min > *max {
                    errors.push(ValidationError {
                        card_id: card_id.to_string(),
                        path: format!("{prefix}.min"),
                        message: format!("select_materials: min {} exceeds max {}", args.min, max),
                    });
                }
            }
        }
        StepSpec::SelectUnionZone(args) => {
            validate_predicate(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                ctx,
                errors,
            );
            if let Some(zf) = &args.zone_filters {
                for (label, pred) in [
                    ("hand", &zf.hand),
                    ("trash", &zf.trash),
                    ("material", &zf.material),
                ] {
                    if let Some(pred) = pred {
                        validate_predicate(
                            pred,
                            &format!("{prefix}.zone_filters.{label}"),
                            card_id,
                            ctx,
                            errors,
                        );
                    }
                }
            }
            if let Some(pred) = &args.material_carrier_filter {
                validate_predicate(
                    pred,
                    &format!("{prefix}.material_carrier_filter"),
                    card_id,
                    ctx,
                    errors,
                );
            }
        }
        StepSpec::SelectZoneCards(args) => {
            if args.zones.is_empty() {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.zones"),
                    message: "select_zone_cards needs at least one zone".to_string(),
                });
            }
            if args.max == 0 || args.min > args.max {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.max"),
                    message: "select_zone_cards needs 0 < max and min <= max".to_string(),
                });
            }
            if let Some(budget) = &args.play_cost_budget {
                validate_formula(
                    budget,
                    &format!("{prefix}.play_cost_budget"),
                    card_id,
                    ctx,
                    errors,
                );
            }
            validate_predicate(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                ctx,
                errors,
            );
        }
        StepSpec::ReturnTopStackedToDeck(args) => {
            validate_formula(
                &args.count,
                &format!("{prefix}.count"),
                card_id,
                ctx,
                errors,
            );
        }
        StepSpec::SelectCountCappedMulti(args) => {
            // Mirrors the compile-time check: the runtime only scans hand /
            // trash / battle_area; any other zone silently installed nothing.
            if !matches!(
                args.zone,
                crate::predicate::Zone::Hand
                    | crate::predicate::Zone::Trash
                    | crate::predicate::Zone::BattleArea
            ) {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.zone"),
                    message: format!(
                        "select_count_capped_multi supports zone hand, trash or battle_area \
                         (got {:?}); use select_own_sources / select_materials for \
                         digivolution cards",
                        args.zone
                    ),
                });
            }
            if let crate::step::CountBound::Formula { formula } = &args.max {
                validate_formula(
                    formula,
                    &format!("{prefix}.max.formula"),
                    card_id,
                    ctx,
                    errors,
                );
            }
            validate_predicate(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                ctx,
                errors,
            );
        }
        StepSpec::SelectOpponentSources(args) => {
            // G-DSL-SELECT-SOURCES-FORMULA-COUNT: formula-valued counts
            // validate like `select_count_capped_multi`'s `max`.
            if let crate::step::CountBound::Formula { formula } = &args.min {
                validate_formula(
                    formula,
                    &format!("{prefix}.min.formula"),
                    card_id,
                    ctx,
                    errors,
                );
            }
            if let crate::step::CountBound::Formula { formula } = &args.max {
                validate_formula(
                    formula,
                    &format!("{prefix}.max.formula"),
                    card_id,
                    ctx,
                    errors,
                );
            }
        }
        StepSpec::RepeatEffectChoice(args) => {
            validate_formula(
                &args.count,
                &format!("{prefix}.count"),
                card_id,
                ctx,
                errors,
            );
            for (k, s) in args.body.iter().enumerate() {
                validate_step(s, &format!("{prefix}.body[{k}]"), card_id, ctx, errors);
            }
        }
        StepSpec::If(i) => {
            if let Ok(condition) =
                serde_yml::from_value::<crate::predicate::PredicateSpec>(i.condition.clone())
            {
                validate_predicate(
                    &condition,
                    &format!("{prefix}.condition"),
                    card_id,
                    ctx,
                    errors,
                );
            }
            for (k, s) in i.then.iter().enumerate() {
                validate_step(s, &format!("{prefix}.then[{k}]"), card_id, ctx, errors);
            }
            if let Some(else_) = &i.else_ {
                for (k, s) in else_.iter().enumerate() {
                    validate_step(s, &format!("{prefix}.else[{k}]"), card_id, ctx, errors);
                }
            }
        }
        StepSpec::ForEach(f) => {
            validate_predicate(&f.over, &format!("{prefix}.over"), card_id, ctx, errors);
            for (k, s) in f.body.iter().enumerate() {
                validate_step(s, &format!("{prefix}.body[{k}]"), card_id, ctx, errors);
            }
        }
        StepSpec::ReturnAllToDeck(a) => {
            validate_predicate(&a.over, &format!("{prefix}.over"), card_id, ctx, errors);
            if !matches!(a.position, crate::step::StackPosition::Top | crate::step::StackPosition::Bottom) {
                errors.push(ValidationError{card_id:card_id.to_string(),path:format!("{prefix}.position"),message:"simultaneous deck returns require top or bottom".into()});
            }
        }
        StepSpec::SuspendAndCancelAllMatchingLeaves(a) => {
            validate_binding_ref(&a.target,&format!("{prefix}.target"),card_id,errors);
            validate_predicate(&a.filter,&format!("{prefix}.filter"),card_id,ctx,errors);
        }
        StepSpec::TrashTopSecurityAndCancelReplacement(a) => {
            if let Some(filter) = &a.all_matching {
                validate_predicate(filter, &format!("{prefix}.all_matching"), card_id, ctx, errors);
                validate_post_payment_plural_filter(
                    filter, &format!("{prefix}.all_matching"), card_id, errors,
                );
            }
        }
        StepSpec::DeleteAllPermanents(a) | StepSpec::ReturnAllToHand(a) => {
            validate_predicate(&a.over, &format!("{prefix}.over"), card_id, ctx, errors);
        }
        StepSpec::PerSelected(ps) => {
            for (k, s) in ps.body.iter().enumerate() {
                validate_step(s, &format!("{prefix}.body[{k}]"), card_id, ctx, errors);
            }
        }
        StepSpec::ScheduleDelayed(sd) => {
            for (k, s) in sd.body.iter().enumerate() {
                validate_step(s, &format!("{prefix}.body[{k}]"), card_id, ctx, errors);
            }
        }
        StepSpec::AsSelectingPlayer(args) => {
            for (k, s) in args.body.iter().enumerate() {
                validate_step(s, &format!("{prefix}.body[{k}]"), card_id, ctx, errors);
            }
        }
        StepSpec::Optional(optional) => {
            for (k, s) in optional.0.iter().enumerate() {
                validate_step(s, &format!("{prefix}.optional[{k}]"), card_id, ctx, errors);
            }
        }
        StepSpec::SelectEffectChoice(args) => {
            for (k, cond) in args.legal_when.iter().flatten().enumerate() {
                validate_predicate(
                    cond,
                    &format!("{prefix}.legal_when[{k}]"),
                    card_id,
                    ctx,
                    errors,
                );
            }
        }
        _ => {}
    }
}

/// A plural security-prevention filter is evaluated by the departure batch
/// finalizer with the paying source and replacement cause, but no `Bindings`
/// or effect-result log. An in-scope local binding is therefore still unsafe.
///
/// Walk the serialized *typed* predicate so dependencies inside all nested
/// predicates, aggregate filters, legacy/canonical scalar comparators and
/// compound formulas receive the same check. Inspect schema keys and specific
/// formula-selector payloads only; ordinary name/trait/text strings are data.
fn validate_post_payment_plural_filter(
    filter: &crate::predicate::PredicateSpec,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) {
    fn reject(path: String, card_id: &str, errors: &mut Vec<ValidationError>) {
        errors.push(ValidationError {
            card_id: card_id.into(),
            path,
            message: "post-payment plural filter cannot reference local bindings or effect results; use subject, source, or global state predicates".into(),
        });
    }

    fn walk(
        value: &serde_json::Value,
        prefix: &str,
        card_id: &str,
        errors: &mut Vec<ValidationError>,
    ) {
        match value {
            serde_json::Value::Object(fields) => {
                for (field, value) in fields {
                    let path = format!("{prefix}.{field}");
                    // Only string operands are binding names in comparisons.
                    // Other operands are literals, not nested predicates.
                    if matches!(field.as_str(), "equals" | "not_equals") {
                        if value.as_array().is_some_and(|values| {
                            values.iter().any(serde_json::Value::is_string)
                        }) {
                            reject(path, card_id, errors);
                        }
                        continue;
                    }
                    let unsupported = match field.as_str() {
                        // Predicate leaves and formula leaves that always read
                        // the local binding map, even for magic-looking names.
                        "binding_exists" | "binding_present" | "binding_absent"
                        | "binding_count_eq" | "level_eq_binding" | "level_lte_binding"
                        | "level_gte_binding" | "color_matches_binding" | "name_matches_binding" | "not_in_binding"
                        | "name_not_in_binding" | "of_permanent" | "binding_owner"
                        | "binding_card_kind" | "binding_card_color" | "binding_card_name_is"
                        | "binding_dp" | "binding_play_cost" | "binding_value" => true,
                        // `source` has an explicit carrier fallback in the
                        // evaluator; other names require the local binding map.
                        "can_digivolve_onto" | "can_digivolve_onto_ignoring_level" => {
                            !matches!(value.as_str(), Some("source" | "event_target"))
                        }
                        "can_digivolve_onto_with_cost" => !matches!(
                            value.get("target").and_then(serde_json::Value::as_str),
                            Some("source" | "event_target")
                        ),
                        "dna_hand_candidate" | "dna_trash_candidate" => {
                            value.get("result").is_some() || value.get("field").is_some()
                        }
                        "dna_field_pair" => {
                            value.get("result").is_some()
                                || value.get("first").is_some()
                                || value.get("second").is_some()
                        }
                        // Only event_target has a global trigger-context
                        // fallback in reference_play_cost. replacement_subject
                        // and ordinary names are still local bindings here.
                        "play_cost_eq_binding" => {
                            value.get("binding").and_then(serde_json::Value::as_str)
                                != Some("event_target")
                        }
                        // Result-log predicates: reject both true and false,
                        // since absence of the log cannot establish either.
                        "effect_suspended_any_own_digimon"
                        | "effect_suspended_any_opponent_digimon" | "effect_returned_any_card"
                        | "effect_trashed_any_hand_card" | "effect_deleted_any_own_digimon"
                        | "effect_deleted_any_opponent_digimon"
                        | "effect_deleted_any_opponent_permanent"
                        | "effect_trashed_any_source"
                        | "effect_played_any_digimon"
                        | "effect_digivolved_any_digimon" | "effect_added_any_card_to_hand"
                        | "color_matches_returned_card" | "name_matches_returned_card"
                        | "returned_card_matching"
                        | "trashed_hand_card_matching" | "effect_deleted_opponent_digimon_dp_gte" => true,
                        // These two per-selectors read the same lost result log.
                        "per" => matches!(value.as_str(),
                            Some("returned_card_color_count" | "returned_card_count" | "effect_suspended_count" | "effect_deleted_count")),
                        "last_deleted_dp" => true,
                        // Formula targets may explicitly name the carrier or
                        // current subject; other target names require bindings.
                        "source_stack_count" | "source_stack_dp_sum" => {
                            value.get("target").and_then(serde_json::Value::as_str)
                                .is_some_and(|target| !matches!(target, "self" | "target" | "source"))
                        }
                        _ => false,
                    };
                    if unsupported {
                        reject(path, card_id, errors);
                    } else {
                        walk(value, &path, card_id, errors);
                    }
                }
            }
            serde_json::Value::Array(values) => {
                for (index, value) in values.iter().enumerate() {
                    walk(value, &format!("{prefix}[{index}]"), card_id, errors);
                }
            }
            _ => {}
        }
    }

    let value = serde_json::to_value(filter).expect("typed predicate serializes");
    walk(&value, prefix, card_id, errors);
}

fn validate_steps_binding_scope(
    steps: &[StepSpec],
    prefix: &str,
    card_id: &str,
    scope: &mut BTreeSet<String>,
    errors: &mut Vec<ValidationError>,
) {
    for (i, step) in steps.iter().enumerate() {
        validate_step_binding_scope(step, &format!("{prefix}[{i}]"), card_id, scope, errors);
    }
}

fn validate_step_binding_scope(
    step: &StepSpec,
    prefix: &str,
    card_id: &str,
    scope: &mut BTreeSet<String>,
    errors: &mut Vec<ValidationError>,
) {
    match step {
        StepSpec::AddDpModifier(args) => {
            validate_modifier_value_binding_scope(
                &args.value,
                &format!("{prefix}.value"),
                card_id,
                scope,
                errors,
            );
        }
        StepSpec::AddModifier(args) => {
            if let crate::step::ModifierTarget::Filter(filter) = &args.target {
                validate_predicate_binding_scope(
                    filter,
                    &format!("{prefix}.target"),
                    card_id,
                    scope,
                    errors,
                );
            }
            validate_modifier_value_binding_scope(
                &args.value,
                &format!("{prefix}.value"),
                card_id,
                scope,
                errors,
            );
        }
        StepSpec::TrashTopNDigivolutionCardsOfEach(args) => {
            validate_formula_binding_scope(&args.n, &format!("{prefix}.n"), card_id, scope, errors);
        }
        StepSpec::SecurityPlaceStackedCard(args) => {
            declare_optional_binding(scope, &args.bind_success_as);
        }
        StepSpec::SecurityPlaceTopStackedCard(args) | StepSpec::SecurityPlaceTopCard(args) => {
            validate_binding_ref(&args.carrier, &format!("{prefix}.carrier"), card_id, errors);
            declare_optional_binding(scope, &args.bind_success_as);
        }
        StepSpec::TrashOpponentHandToCount(args) => {
            validate_formula_binding_scope(
                &args.target_count,
                &format!("{prefix}.target_count"),
                card_id,
                scope,
                errors,
            );
            // `bind_count_as` DECLARES a literal binding (the count trashed) for
            // consumption by LATER steps' `binding_value` formulas.
            // G-DSL-TRASH-COUNT-RESULT-BINDING.
            declare_optional_binding(scope, &args.bind_count_as);
        }
        StepSpec::TrashTopSecurity(args) => {
            for (f, key) in [(&args.count, "count"), (&args.leave, "leave")] {
                if let Some(f) = f {
                    validate_formula_binding_scope(
                        f,
                        &format!("{prefix}.{key}"),
                        card_id,
                        scope,
                        errors,
                    );
                }
            }
            // `bind_count_as` DECLARES the number of security cards actually
            // trashed. G-DSL-TRASH-TOP-SECURITY-COUNT-BINDING (BT26-083).
            declare_optional_binding(scope, &args.bind_count_as);
        }
        StepSpec::MoveMatchingSourcesUnderTamer(args) => {
            // `bind_count_as` DECLARES the number of cards moved, read by later
            // steps' `binding_value` formulas — e.g. BT21-092's follow-up
            // `affordable_with_cost: {reduce: {binding_value: moved_count}}`
            // pick filter. G-DSL-MOVE-SOURCES-COUNT-BINDING-SCOPE.
            declare_optional_binding(scope, &args.bind_count_as);
        }
        StepSpec::DeDigivolve(args) => {
            validate_binding_ref(&args.target, &format!("{prefix}.target"), card_id, errors);
            if let Some(formula) = &args.amount {
                validate_formula_binding_scope(
                    formula,
                    &format!("{prefix}.amount"),
                    card_id,
                    scope,
                    errors,
                );
            }
        }
        StepSpec::SelectOwnPermanent(args)
        | StepSpec::SelectOpponentPermanent(args)
        | StepSpec::SelectAnyPermanent(args) => {
            validate_predicate_binding_scope(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                scope,
                errors,
            );
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::SelectHand(args)
        | StepSpec::SelectTrash(args)
        | StepSpec::SelectReveal(args)
        | StepSpec::SelectSecurity(args) => {
            validate_predicate_binding_scope(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                scope,
                errors,
            );
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::UseOptionFromHand(args) => {
            validate_predicate_binding_scope(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                scope,
                errors,
            );
        }
        StepSpec::UseOptionFromTrash(args) => {
            validate_predicate_binding_scope(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                scope,
                errors,
            );
        }
        StepSpec::SelectDnaPair(args) => {
            validate_predicate_binding_scope(
                &args.left_filter,
                &format!("{prefix}.left_filter"),
                card_id,
                scope,
                errors,
            );
            // The right pick runs after the left one is bound, so its filter
            // may reference `bind_left_as` (e.g. `dna_field_pair { first }`).
            scope.insert(args.bind_left_as.clone());
            validate_predicate_binding_scope(
                &args.right_filter,
                &format!("{prefix}.right_filter"),
                card_id,
                scope,
                errors,
            );
            scope.insert(args.bind_right_as.clone());
        }
        StepSpec::SelectRevealBuckets(args) => {
            for (i, bucket) in args.buckets.iter().enumerate() {
                if let Some(filter) = &bucket.filter {
                    validate_predicate_binding_scope(
                        filter,
                        &format!("{prefix}.buckets[{i}].filter"),
                        card_id,
                        scope,
                        errors,
                    );
                }
            }
            for bucket in &args.buckets {
                scope.insert(bucket.bind_as.clone());
            }
        }
        StepSpec::SelectMaterial(args) => {
            validate_predicate_binding_scope(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                scope,
                errors,
            );
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::SelectMaterials(args) => {
            validate_predicate_binding_scope(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                scope,
                errors,
            );
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::TrashBottomFaceDownSourceUnderTamer(args) => {
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::SelectOwnSources(args) | StepSpec::SelectUnderTamerSources(args) => {
            validate_predicate_binding_scope(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                scope,
                errors,
            );
            let mut child = scope.clone();
            declare_optional_binding(&mut child, &args.bind_as);
            validate_steps_binding_scope(
                &args.then,
                &format!("{prefix}.then"),
                card_id,
                &mut child,
                errors,
            );
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::SelectOpponentSources(args) => {
            // G-DSL-SELECT-SOURCES-FORMULA-COUNT: binding refs inside the
            // formula bounds must resolve in the current scope (mirrors
            // `SelectCountCappedMulti`'s `max`).
            if let crate::step::CountBound::Formula { formula } = &args.min {
                validate_formula_binding_scope(
                    formula,
                    &format!("{prefix}.min.formula"),
                    card_id,
                    scope,
                    errors,
                );
            }
            if let crate::step::CountBound::Formula { formula } = &args.max {
                validate_formula_binding_scope(
                    formula,
                    &format!("{prefix}.max.formula"),
                    card_id,
                    scope,
                    errors,
                );
            }
            validate_predicate_binding_scope(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                scope,
                errors,
            );
            let mut child = scope.clone();
            declare_optional_binding(&mut child, &args.bind_as);
            validate_steps_binding_scope(
                &args.then,
                &format!("{prefix}.then"),
                card_id,
                &mut child,
                errors,
            );
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::DigiBurst(args) => {
            let mut child = scope.clone();
            declare_optional_binding(&mut child, &args.bind_as);
            validate_steps_binding_scope(
                &args.then,
                &format!("{prefix}.then"),
                card_id,
                &mut child,
                errors,
            );
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::SelectOpponentDpBudget(args) => {
            validate_predicate_binding_scope(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                scope,
                errors,
            );
            let mut child = scope.clone();
            declare_optional_binding(&mut child, &args.bind_as);
            validate_steps_binding_scope(
                &args.then,
                &format!("{prefix}.then"),
                card_id,
                &mut child,
                errors,
            );
            declare_optional_binding(scope, &args.bind_as);
        }
        // Play-cost-budget sibling of the DP-budget branch above. Same
        // binding-scope shape: `bind_as` is visible inside `then` and (once)
        // after the step. Added alongside the `play_cost_budget: FormulaSpec`
        // widening (P-094 Destromon).
        StepSpec::SelectOpponentPlayCostBudget(args) => {
            validate_predicate_binding_scope(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                scope,
                errors,
            );
            let mut child = scope.clone();
            declare_optional_binding(&mut child, &args.bind_as);
            validate_steps_binding_scope(
                &args.then,
                &format!("{prefix}.then"),
                card_id,
                &mut child,
                errors,
            );
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::SelectOwnBreedingPermanent(args) => {
            validate_predicate_binding_scope(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                scope,
                errors,
            );
            let mut child = scope.clone();
            declare_optional_binding(&mut child, &args.bind_as);
            validate_steps_binding_scope(
                &args.then,
                &format!("{prefix}.then"),
                card_id,
                &mut child,
                errors,
            );
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::SelectUnionZone(args) => {
            validate_predicate_binding_scope(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                scope,
                errors,
            );
            if let Some(zf) = &args.zone_filters {
                for (label, pred) in [
                    ("hand", &zf.hand),
                    ("trash", &zf.trash),
                    ("material", &zf.material),
                ] {
                    if let Some(pred) = pred {
                        validate_predicate_binding_scope(
                            pred,
                            &format!("{prefix}.zone_filters.{label}"),
                            card_id,
                            scope,
                            errors,
                        );
                    }
                }
            }
            if let Some(pred) = &args.material_carrier_filter {
                validate_predicate_binding_scope(
                    pred,
                    &format!("{prefix}.material_carrier_filter"),
                    card_id,
                    scope,
                    errors,
                );
            }
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::SelectOrderedPermutation(args) => {
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::SelectCountCappedMulti(args) => {
            if let crate::step::CountBound::Formula { formula } = &args.max {
                validate_formula_binding_scope(
                    formula,
                    &format!("{prefix}.max.formula"),
                    card_id,
                    scope,
                    errors,
                );
            }
            validate_predicate_binding_scope(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                scope,
                errors,
            );
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::SelectZoneCards(args) => {
            if let Some(budget) = &args.play_cost_budget {
                validate_formula_binding_scope(
                    budget,
                    &format!("{prefix}.play_cost_budget"),
                    card_id,
                    scope,
                    errors,
                );
            }
            validate_predicate_binding_scope(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                scope,
                errors,
            );
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::SelectEffectChoice(args) => {
            for (k, cond) in args.legal_when.iter().flatten().enumerate() {
                validate_predicate_binding_scope(
                    cond,
                    &format!("{prefix}.legal_when[{k}]"),
                    card_id,
                    scope,
                    errors,
                );
            }
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::RepeatEffectChoice(args) => {
            validate_formula_binding_scope(
                &args.count,
                &format!("{prefix}.count"),
                card_id,
                scope,
                errors,
            );
            let mut child = scope.clone();
            declare_optional_binding(&mut child, &args.bind_as);
            validate_steps_binding_scope(
                &args.body,
                &format!("{prefix}.body"),
                card_id,
                &mut child,
                errors,
            );
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::SearchOwnSecurityStack(args) => {
            validate_predicate_binding_scope(
                &args.filter,
                &format!("{prefix}.filter"),
                card_id,
                scope,
                errors,
            );
            let mut on_select_scope = scope.clone();
            declare_optional_binding(&mut on_select_scope, &args.bind_as);
            validate_steps_binding_scope(
                &args.on_select,
                &format!("{prefix}.on_select"),
                card_id,
                &mut on_select_scope,
                errors,
            );
            if let Some(no_match) = &args.on_no_match {
                let mut no_match_scope = scope.clone();
                validate_steps_binding_scope(
                    no_match,
                    &format!("{prefix}.on_no_match"),
                    card_id,
                    &mut no_match_scope,
                    errors,
                );
            }
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::RevealTopDeck(args) => {
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::TrashBottomSources(args) => {
            declare_optional_binding(scope, &args.bind_trashed_as);
        }
        // `bind_placed_as` names the placed card ONLY on a successful
        // placement — it is a legitimate optional binding for a downstream
        // `if { binding_present }` "If this effect placed" gate (EX7-044).
        StepSpec::PlaceAsBottomSource(args) => {
            for (side, reference) in [("source", &args.source), ("target", &args.target)] {
                if let BindingRef::Structured(StructuredBindingRef { top_of: Some(name), .. }) = reference {
                    report_if_undeclared_binding(
                        name,
                        &format!("{prefix}.{side}.top_of"),
                        card_id,
                        scope,
                        errors,
                    );
                }
            }
            declare_optional_binding(scope, &args.bind_placed_as);
        }
        StepSpec::PlaceDeckTopUnder(args) => {
            let name = match &args.target {
                BindingRef::Named(name)
                    if !matches!(
                        name.as_str(),
                        "self" | "this" | "carrier" | "source" | "event_target" | "event_card" | "attack_target"
                    ) => Some(name),
                BindingRef::Structured(reference) => reference
                    .permanent
                    .as_ref()
                    .or(reference.binding.as_ref())
                    .or(reference.of_permanent.as_ref())
                    .or(reference.played_carrier.as_ref()),
                _ => None,
            };
            if let Some(name) = name {
                report_if_undeclared_binding(
                    name,
                    &format!("{prefix}.target"),
                    card_id,
                    scope,
                    errors,
                );
            }
        }
        // Same success-only optional binding for a permanent placed into
        // security (BT25-044 "By placing 1 other Digimon as the top security
        // card, ..." -- G-DSL-PLACE-ON-SECURITY-OWNER-AND-SUCCESS).
        StepSpec::PlaceOnSecurity(args) => {
            declare_optional_binding(scope, &args.bind_placed_as);
        }
        StepSpec::PlayFromMaterials(args) => {
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::PlayFromHandFree(args) => {
            // The played permanent's `bind_as` becomes available to later
            // steps in the same body (e.g. `schedule_delete_played_at_turn_end`).
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::MoveFromBreeding(args) => {
            declare_optional_binding(scope, &args.bind_as);
        }
        // The merged (DNA-digivolved) permanent's `bind_as` is visible to later
        // steps in the same body (EX8-060 `may_attack_now: { attacker: .. }`).
        // G-DSL-DNA-RESULT-BINDING.
        StepSpec::EffectInitiatedDnaDigivolve(args) => {
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::PlayFromHand(args) => {
            // Cost-paying sibling of PlayFromHandFree: `bind_as` (honored only
            // on play_from_hand — the trash variants sharing these args reject
            // it at compile time) exposes the played permanent to later steps.
            // G-DSL-SECURITY-EOT-PLAY-AND-PLACE-SELF-UNDER (BT25-039).
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::AppFuse(args) => {
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::LinkCards(args) => {
            // The linked card(s) `bind_as` (a CardList, created only when ≥1
            // card is linked) gates downstream `if { binding_present }` tails
            // (BT25-060 Rebootmon's "if linked" follow-up).
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::PlayFromRevealedFree(args) => {
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::PlayToken(args) => {
            // The played token's `bind_as` becomes available to later
            // steps in the same body (e.g. `schedule_delete_played_at_turn_end`).
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::PlayUnionBoundFree(args) => {
            // The `binding` must name an in-scope `select_union_zone` bind_as.
            report_if_undeclared_binding(
                &args.binding,
                &format!("{prefix}.binding"),
                card_id,
                scope,
                errors,
            );
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::TrashUnionBound(args) => {
            report_if_undeclared_binding(
                &args.binding,
                &format!("{prefix}.binding"),
                card_id,
                scope,
                errors,
            );
        }
        StepSpec::ReturnUnionBoundToDeck(args) => {
            report_if_undeclared_binding(
                &args.binding,
                &format!("{prefix}.binding"),
                card_id,
                scope,
                errors,
            );
            if !matches!(
                args.position,
                crate::step::StackPosition::Top | crate::step::StackPosition::Bottom
            ) {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.position"),
                    message: "return_union_bound_to_deck supports only position: top | bottom"
                        .to_string(),
                });
            }
        }
        StepSpec::UseOptionBound(args) => {
            // The `binding` must name an in-scope `select_union_zone` bind_as.
            report_if_undeclared_binding(
                &args.binding,
                &format!("{prefix}.binding"),
                card_id,
                scope,
                errors,
            );
        }
        StepSpec::PlayOrUseFromSources(args) => {
            validate_binding_ref(&args.card, &format!("{prefix}.card"), card_id, errors);
        }
        StepSpec::PlaySecurityCard(args) => {
            validate_binding_ref(&args.card, &format!("{prefix}.card"), card_id, errors);
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::PlaySelfFromHand(args) => {
            declare_optional_binding(scope, &args.bind_as);
        }
        StepSpec::PlaceAsTopSource(args) => {
            declare_optional_binding(scope, &args.bind_placed_as);
        }
        StepSpec::BindPermanentProperty(args) => {
            scope.insert(args.bind_as.clone());
        }
        StepSpec::RawRust(raw) => {
            for binding in &raw.binds {
                scope.insert(binding.clone());
            }
        }
        StepSpec::If(i) => {
            if let Ok(condition) =
                serde_yml::from_value::<crate::predicate::PredicateSpec>(i.condition.clone())
            {
                validate_predicate_binding_scope(
                    &condition,
                    &format!("{prefix}.condition"),
                    card_id,
                    scope,
                    errors,
                );
            }
            let mut then_scope = scope.clone();
            validate_steps_binding_scope(
                &i.then,
                &format!("{prefix}.then"),
                card_id,
                &mut then_scope,
                errors,
            );
            if let Some(else_) = &i.else_ {
                let mut else_scope = scope.clone();
                validate_steps_binding_scope(
                    else_,
                    &format!("{prefix}.else"),
                    card_id,
                    &mut else_scope,
                    errors,
                );
                scope.extend(else_scope);
            }
            // Bindings declared inside `then`/`else` stay visible to LATER
            // steps: the runtime `Bindings` map is flat, so a `bind_as` in a
            // branch that executed is readable afterwards, and if the branch
            // didn't run the binding is simply absent — which is exactly what
            // trailing `binding_exists` / `binding_absent` guards test (see
            // AD1-024's executed-flag `refund_opt` guard). This mirrors the
            // maybe-bound visibility the optional Select*-with-`then` steps
            // already grant via their post-step `declare_optional_binding`.
            scope.extend(then_scope);
        }
        StepSpec::ReturnAllToDeck(args) => {
            validate_predicate_binding_scope(&args.over,&format!("{prefix}.over"),card_id,scope,errors);
        }
        StepSpec::SuspendAndCancelAllMatchingLeaves(args) => {
            validate_predicate_binding_scope(&args.filter,&format!("{prefix}.filter"),card_id,scope,errors);
        }
        StepSpec::TrashTopSecurityAndCancelReplacement(args) => {
            if let Some(filter) = &args.all_matching {
                validate_predicate_binding_scope(filter, &format!("{prefix}.all_matching"), card_id, scope, errors);
            }
        }
        StepSpec::DeleteAllPermanents(args) | StepSpec::ReturnAllToHand(args) => {
            validate_predicate_binding_scope(
                &args.over,
                &format!("{prefix}.over"),
                card_id,
                scope,
                errors,
            );
        }
        StepSpec::ForEach(args) => {
            validate_predicate_binding_scope(
                &args.over,
                &format!("{prefix}.over"),
                card_id,
                scope,
                errors,
            );
            let mut child = scope.clone();
            child.insert(args.bind_as.clone());
            validate_steps_binding_scope(
                &args.body,
                &format!("{prefix}.body"),
                card_id,
                &mut child,
                errors,
            );
            scope.insert(args.bind_as.clone());
        }
        StepSpec::PerSelected(args) => {
            report_if_undeclared_binding(
                &args.selection,
                &format!("{prefix}.selection"),
                card_id,
                scope,
                errors,
            );
            let mut child = scope.clone();
            child.insert(args.bind_as.clone());
            validate_steps_binding_scope(
                &args.body,
                &format!("{prefix}.body"),
                card_id,
                &mut child,
                errors,
            );
            scope.insert(args.bind_as.clone());
        }
        StepSpec::ScheduleDelayed(args) => {
            let mut child = scope.clone();
            validate_steps_binding_scope(
                &args.body,
                &format!("{prefix}.body"),
                card_id,
                &mut child,
                errors,
            );
        }
        StepSpec::ScheduleDeletePlayedAtTurnEnd(args) => {
            // The `binding` must name an in-scope permanent binding produced
            // by an earlier free-play step (PUPPETS-G003).
            report_if_undeclared_binding(
                &args.binding,
                &format!("{prefix}.binding"),
                card_id,
                scope,
                errors,
            );
        }
        StepSpec::AsSelectingPlayer(args) => {
            validate_steps_binding_scope(
                &args.body,
                &format!("{prefix}.body"),
                card_id,
                scope,
                errors,
            );
        }
        StepSpec::Optional(optional) => {
            validate_steps_binding_scope(
                &optional.0,
                &format!("{prefix}.optional"),
                card_id,
                scope,
                errors,
            );
        }
        _ => {}
    }
}

fn declare_optional_binding(scope: &mut BTreeSet<String>, binding: &Option<String>) {
    if let Some(binding) = binding {
        scope.insert(binding.clone());
    }
}

fn validate_modifier_value_binding_scope(
    value: &crate::formula::FormulaSpec,
    prefix: &str,
    card_id: &str,
    scope: &BTreeSet<String>,
    errors: &mut Vec<ValidationError>,
) {
    // unify-dsl-scalar-and-comparators: `value` is a `FormulaSpec`; a bare
    // `Literal` has no bindings, so validating it directly is a no-op.
    validate_formula_binding_scope(value, prefix, card_id, scope, errors);
}

fn validate_predicate_binding_scope(
    pred: &crate::predicate::PredicateSpec,
    prefix: &str,
    card_id: &str,
    scope: &BTreeSet<String>,
    errors: &mut Vec<ValidationError>,
) {
    for (field, dp) in [
        ("level_lte", &pred.level_lte),
        ("level_gte", &pred.level_gte),
        ("play_cost_lte", &pred.play_cost_lte),
        ("play_or_use_cost_lte", &pred.play_or_use_cost_lte),
        ("dp_eq", &pred.dp_eq),
        ("dp_lte", &pred.dp_lte),
        ("dp_gte", &pred.dp_gte),
        ("stack_size_lte", &pred.stack_size_lte),
        ("stack_size_gte", &pred.stack_size_gte),
        ("materials_count_lte", &pred.materials_count_lte),
        ("materials_count_gte", &pred.materials_count_gte),
        ("memory_lte", &pred.memory_lte),
        ("memory_gte", &pred.memory_gte),
        ("own_memory_lte", &pred.own_memory_lte),
        ("own_memory_gte", &pred.own_memory_gte),
        ("security_count_lte", &pred.security_count_lte),
        ("security_count_gte", &pred.security_count_gte),
        ("total_security_count_lte", &pred.total_security_count_lte),
        ("total_security_count_gte", &pred.total_security_count_gte),
        ("total_security_count_eq", &pred.total_security_count_eq),
    ] {
        if let Some(crate::predicate::DpConstraint::Formula(formula)) = dp {
            validate_formula_binding_scope(
                formula,
                &format!("{prefix}.{field}"),
                card_id,
                scope,
                errors,
            );
        }
    }

    for (field, binding) in [
        ("binding_exists", &pred.binding_exists),
        ("binding_present", &pred.binding_present),
        ("binding_absent", &pred.binding_absent),
        ("can_digivolve_onto", &pred.can_digivolve_onto),
        // G-DSL-CAN-DIGIVOLVE-ONTO-IGNORE-LEVEL-ROUTE-ONLY: same target names.
        ("can_digivolve_onto_ignoring_level", &pred.can_digivolve_onto_ignoring_level),
    ] {
        if let Some(binding) = binding {
            // `can_digivolve_onto: source` names the effect's own carrier
            // permanent ("THIS Digimon may digivolve into ..."), a magic name
            // that is never a `bind_as`. G-DSL-CAN-DIGIVOLVE-ONTO-SOURCE.
            if matches!(field, "can_digivolve_onto" | "can_digivolve_onto_ignoring_level")
                && (binding == "source" || binding == "event_target")
            {
                continue;
            }
            report_if_undeclared_binding(
                binding,
                &format!("{prefix}.{field}"),
                card_id,
                scope,
                errors,
            );
        }
    }
    if let Some(pair) = &pred.dna_field_pair {
        use crate::predicate::DnaFieldPairRole;
        // G-DSL-DNA-FIELD-PAIR-CANDIDATE: each stage names exactly the prior
        // picks it correlates with. A `result` stage may fix materials picked
        // before it (G-DSL-DNA-FIELD-PAIR-FIXED-MATERIALS): `first` / `second`
        // are optional there, `source` naming the effect's carrier.
        let is_result = pair.role == DnaFieldPairRole::Result;
        for (name, binding, required, allowed) in [
            ("result", &pair.result, !is_result, !is_result),
            ("first", &pair.first, pair.role == DnaFieldPairRole::Second,
                is_result || pair.role == DnaFieldPairRole::Second),
            ("second", &pair.second, false, is_result),
        ] {
            let path = format!("{prefix}.dna_field_pair.{name}");
            if (required && binding.is_none()) || (!allowed && binding.is_some()) {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: path.clone(),
                    message: format!(
                        "{name} binding is {} for {:?} candidates",
                        if required { "required" } else { "not allowed" },
                        pair.role
                    ),
                });
            }
            if let Some(binding) = binding {
                // A material may be the effect's own carrier, never a bind_as.
                if name != "result" && binding == "source" {
                    continue;
                }
                report_if_undeclared_binding(binding, &path, card_id, scope, errors);
            }
        }
    }
    // G-DSL-AFFORDABLE-WITH-COST: a formula reduction reads the same bindings
    // as the consuming verb's `cost_delta`, so they must be in scope here too.
    if let Some(crate::step::CostDelta::Reduce { reduce }) = &pred.affordable_with_cost {
        validate_formula_binding_scope(
            reduce,
            &format!("{prefix}.affordable_with_cost.reduce"),
            card_id,
            scope,
            errors,
        );
    }
    if let Some(bc) = &pred.binding_count_eq {
        report_if_undeclared_binding(
            &bc.binding,
            &format!("{prefix}.binding_count_eq.binding"),
            card_id,
            scope,
            errors,
        );
    }

    for (i, sub) in pred.all_of.iter().enumerate() {
        validate_predicate_binding_scope(
            sub,
            &format!("{prefix}.all_of[{i}]"),
            card_id,
            scope,
            errors,
        );
    }
    for (i, sub) in pred.any_of.iter().enumerate() {
        validate_predicate_binding_scope(
            sub,
            &format!("{prefix}.any_of[{i}]"),
            card_id,
            scope,
            errors,
        );
    }
    for (i, sub) in pred.none_of.iter().enumerate() {
        validate_predicate_binding_scope(
            sub,
            &format!("{prefix}.none_of[{i}]"),
            card_id,
            scope,
            errors,
        );
    }
    if let Some(sub) = &pred.not {
        validate_predicate_binding_scope(sub, &format!("{prefix}.not"), card_id, scope, errors);
    }
    if let Some(sub) = &pred.returned_card_matching {
        validate_predicate_binding_scope(
            sub,
            &format!("{prefix}.returned_card_matching"),
            card_id,
            scope,
            errors,
        );
    }
    if let Some(sub) = &pred.trashed_hand_card_matching {
        validate_predicate_binding_scope(
            sub,
            &format!("{prefix}.trashed_hand_card_matching"),
            card_id,
            scope,
            errors,
        );
    }
    if let Some(inner) = &pred.cost_target_permanent {
        validate_predicate_binding_scope(inner, &format!("{prefix}.cost_target_permanent"), card_id, scope, errors);
    }
    if let Some(inh) = &pred.has_inherited {
        validate_predicate_binding_scope(
            inh,
            &format!("{prefix}.has_inherited"),
            card_id,
            scope,
            errors,
        );
    }
    if let Some(hdc) = &pred.has_digivolve_candidate {
        if let Some(filter) = &hdc.filter {
            validate_predicate_binding_scope(
                filter,
                &format!("{prefix}.has_digivolve_candidate.filter"),
                card_id,
                scope,
                errors,
            );
        }
    }
    if let Some(ssc) = &pred.self_source_count {
        if let Some(filter) = &ssc.filter {
            validate_predicate_binding_scope(
                filter,
                &format!("{prefix}.self_source_count.filter"),
                card_id,
                scope,
                errors,
            );
        }
        validate_formula_binding_scope(
            &ssc.value,
            &format!("{prefix}.self_source_count.value"),
            card_id,
            scope,
            errors,
        );
    }
    for (field, ex) in [
        ("any_permanent", &pred.any_permanent),
        ("any_field_permanent", &pred.any_field_permanent),
        ("no_permanent", &pred.no_permanent),
        ("all_permanents", &pred.all_permanents),
    ] {
        if let Some(ex) = ex {
            validate_predicate_binding_scope(
                &ex.predicate,
                &format!("{prefix}.{field}"),
                card_id,
                scope,
                errors,
            );
        }
    }
    if let Some(agg) = &pred.count_lte {
        if let crate::predicate::DpConstraint::Formula(formula) = &agg.n {
            validate_formula_binding_scope(
                formula,
                &format!("{prefix}.count_lte.n"),
                card_id,
                scope,
                errors,
            );
        }
        validate_predicate_binding_scope(
            &agg.filter,
            &format!("{prefix}.count_lte.filter"),
            card_id,
            scope,
            errors,
        );
    }
    if let Some(agg) = &pred.count_gte {
        if let crate::predicate::DpConstraint::Formula(formula) = &agg.n {
            validate_formula_binding_scope(
                formula,
                &format!("{prefix}.count_gte.n"),
                card_id,
                scope,
                errors,
            );
        }
        validate_predicate_binding_scope(
            &agg.filter,
            &format!("{prefix}.count_gte.filter"),
            card_id,
            scope,
            errors,
        );
    }
    if let Some(agg) = &pred.level_sum_gte {
        if let crate::predicate::DpConstraint::Formula(formula) = &agg.n {
            validate_formula_binding_scope(
                formula,
                &format!("{prefix}.level_sum_gte.n"),
                card_id,
                scope,
                errors,
            );
        }
        validate_predicate_binding_scope(
            &agg.filter,
            &format!("{prefix}.level_sum_gte.filter"),
            card_id,
            scope,
            errors,
        );
    }
}

fn validate_formula_binding_scope(
    formula: &crate::formula::FormulaSpec,
    prefix: &str,
    card_id: &str,
    scope: &BTreeSet<String>,
    errors: &mut Vec<ValidationError>,
) {
    use crate::formula::{CompoundFormula, FormulaSpec};

    match formula {
        FormulaSpec::BindingDp { binding_dp } => {
            report_if_undeclared_binding(binding_dp, prefix, card_id, scope, errors);
        }
        FormulaSpec::BindingPlayCost { binding_play_cost } => {
            report_if_undeclared_binding(binding_play_cost, prefix, card_id, scope, errors);
        }
        FormulaSpec::BindingValue { binding_value } => {
            report_if_undeclared_binding(binding_value, prefix, card_id, scope, errors);
        }
        FormulaSpec::BasePerDelta { per, .. } => {
            validate_per_selector_binding_scope(
                per,
                &format!("{prefix}.per"),
                card_id,
                scope,
                errors,
            );
        }
        FormulaSpec::SourceStackDpSum {
            source_stack_dp_sum,
        } => {
            report_if_undeclared_formula_target(
                &source_stack_dp_sum.target,
                &format!("{prefix}.source_stack_dp_sum.target"),
                card_id,
                scope,
                errors,
            );
            if let Some(filter) = &source_stack_dp_sum.filter {
                validate_predicate_binding_scope(
                    filter,
                    &format!("{prefix}.source_stack_dp_sum.filter"),
                    card_id,
                    scope,
                    errors,
                );
            }
        }
        FormulaSpec::SourceStackCount { source_stack_count } => {
            report_if_undeclared_formula_target(
                &source_stack_count.target,
                &format!("{prefix}.source_stack_count.target"),
                card_id,
                scope,
                errors,
            );
            if let Some(filter) = &source_stack_count.filter {
                validate_predicate_binding_scope(
                    filter,
                    &format!("{prefix}.source_stack_count.filter"),
                    card_id,
                    scope,
                    errors,
                );
            }
        }
        FormulaSpec::Compound(CompoundFormula::FloorDiv(args))
        | FormulaSpec::Compound(CompoundFormula::Max(args))
        | FormulaSpec::Compound(CompoundFormula::Min(args))
        | FormulaSpec::Compound(CompoundFormula::Subtract(args))
        | FormulaSpec::Compound(CompoundFormula::Multiply(args)) => {
            for (i, arg) in args.iter().enumerate() {
                validate_formula_binding_scope(
                    arg,
                    &format!("{prefix}[{i}]"),
                    card_id,
                    scope,
                    errors,
                );
            }
        }
        FormulaSpec::Literal(_)
        | FormulaSpec::SourceDp { .. }
        | FormulaSpec::LastDeletedDp { .. }
        | FormulaSpec::SourceMaterialCount { .. }
        | FormulaSpec::EventTargetLevel { .. }
        | FormulaSpec::SourceColorCount { .. }
        | FormulaSpec::Compound(CompoundFormula::Aggregate(_))
        | FormulaSpec::Compound(CompoundFormula::AggregateScoped(_))
        | FormulaSpec::Compound(CompoundFormula::RawRust(_)) => {}
    }
}

fn validate_per_selector_binding_scope(
    per: &crate::formula::PerSelector,
    prefix: &str,
    card_id: &str,
    scope: &BTreeSet<String>,
    errors: &mut Vec<ValidationError>,
) {
    if let crate::formula::PerSelector::CardCountInZone(spec)
    | crate::formula::PerSelector::DistinctColorsCount(spec)
    | crate::formula::PerSelector::DistinctNamesCount(spec) = per
    {
        if let Some(filter) = &spec.filter {
            validate_predicate_binding_scope(
                filter,
                &format!("{prefix}.filter"),
                card_id,
                scope,
                errors,
            );
        }
    }
}

/// Formula `target:` strings (SourceStackCount / SourceStackDpSum) are
/// resolved at runtime by `resolve_formula_target` (digimon-engine
/// `dsl_cards/formula_eval.rs`), which reserves `"self"` / `"target"` /
/// `"source"` as magic names — `"source"` is the effect's source permanent,
/// `"self"`/`"target"` the formula's fallback target — and only falls back to
/// the user-binding map for other names. Only non-reserved names must
/// therefore resolve to a declared binding (BT20-037's `target: source` is
/// valid with no binding in scope).
fn report_if_undeclared_formula_target(
    target: &str,
    path: &str,
    card_id: &str,
    scope: &BTreeSet<String>,
    errors: &mut Vec<ValidationError>,
) {
    if matches!(target, "self" | "target" | "source") {
        return;
    }
    report_if_undeclared_binding(target, path, card_id, scope, errors);
}

fn report_if_undeclared_binding(
    binding: &str,
    path: &str,
    card_id: &str,
    scope: &BTreeSet<String>,
    errors: &mut Vec<ValidationError>,
) {
    if !scope.contains(binding) {
        errors.push(ValidationError {
            card_id: card_id.into(),
            path: path.into(),
            message: format!("undeclared binding referenced before declaration: {binding}"),
        });
    }
}

fn validate_binding_ref(
    binding_ref: &BindingRef,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) {
    let BindingRef::Structured(StructuredBindingRef {
        binding,
        permanent,
        source_permanent,
        of_permanent,
        top_of,
        deck_top,
        security_top,
        own_breeding,
        played_carrier,
        ..
    }) = binding_ref
    else {
        return;
    };

    if source_permanent.is_some() {
        errors.push(ValidationError {
            card_id: card_id.into(),
            path: prefix.into(),
            message: "source_permanent binding refs are not supported here".into(),
        });
    }

    let populated = [
        binding.is_some(),
        permanent.is_some(),
        of_permanent.is_some(),
        top_of.is_some(),
        deck_top.is_some(),
        security_top.is_some(),
        matches!(own_breeding, Some(true)),
        played_carrier.is_some(),
    ]
    .iter()
    .filter(|present| **present)
    .count();
    if populated == 0 {
        errors.push(ValidationError {
            card_id: card_id.into(),
            path: prefix.into(),
            message: "binding ref must name a binding".into(),
        });
    } else if populated > 1 {
        errors.push(ValidationError {
            card_id: card_id.into(),
            path: prefix.into(),
            message: "binding ref must use only one binding field".into(),
        });
    }
}

fn validate_modifier_value(
    value: &crate::formula::FormulaSpec,
    prefix: &str,
    card_id: &str,
    ctx: &ValidationContext<'_>,
    errors: &mut Vec<ValidationError>,
) {
    // unify-dsl-scalar-and-comparators: `value` is a `FormulaSpec`; validating
    // a bare `Literal` is a no-op, so call the formula validator directly.
    validate_formula(value, prefix, card_id, ctx, errors);
}

fn validate_formula(
    formula: &crate::formula::FormulaSpec,
    prefix: &str,
    card_id: &str,
    ctx: &ValidationContext<'_>,
    errors: &mut Vec<ValidationError>,
) {
    use crate::formula::{CompoundFormula, FormulaSpec};

    match formula {
        FormulaSpec::Compound(CompoundFormula::RawRust(name)) => {
            if !ctx.raw_rust.contains_fn(name) {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: prefix.into(),
                    message: format!("unknown raw_rust fn: {name}"),
                });
            }
        }
        FormulaSpec::Compound(CompoundFormula::FloorDiv(args))
        | FormulaSpec::Compound(CompoundFormula::Max(args))
        | FormulaSpec::Compound(CompoundFormula::Min(args))
        | FormulaSpec::Compound(CompoundFormula::Subtract(args))
        | FormulaSpec::Compound(CompoundFormula::Multiply(args)) => {
            for (i, arg) in args.iter().enumerate() {
                validate_formula(arg, &format!("{prefix}[{i}]"), card_id, ctx, errors);
            }
        }
        FormulaSpec::BasePerDelta { per, .. } => {
            validate_per_selector(per, &format!("{prefix}.per"), card_id, ctx, errors);
        }
        FormulaSpec::SourceStackDpSum {
            source_stack_dp_sum,
        } => {
            if let Some(filter) = &source_stack_dp_sum.filter {
                validate_predicate(
                    filter,
                    &format!("{prefix}.source_stack_dp_sum.filter"),
                    card_id,
                    ctx,
                    errors,
                );
            }
        }
        FormulaSpec::SourceStackCount { source_stack_count } => {
            if let Some(filter) = &source_stack_count.filter {
                validate_predicate(
                    filter,
                    &format!("{prefix}.source_stack_count.filter"),
                    card_id,
                    ctx,
                    errors,
                );
            }
        }
        FormulaSpec::Literal(_)
        | FormulaSpec::SourceDp { .. }
        | FormulaSpec::LastDeletedDp { .. }
        | FormulaSpec::SourceMaterialCount { .. }
        | FormulaSpec::EventTargetLevel { .. }
        | FormulaSpec::SourceColorCount { .. }
        | FormulaSpec::BindingDp { .. }
        | FormulaSpec::BindingValue { .. }
        | FormulaSpec::BindingPlayCost { .. }
        | FormulaSpec::Compound(CompoundFormula::Aggregate(_))
        | FormulaSpec::Compound(CompoundFormula::AggregateScoped(_)) => {}
    }
}

fn validate_per_selector(
    per: &crate::formula::PerSelector,
    prefix: &str,
    card_id: &str,
    ctx: &ValidationContext<'_>,
    errors: &mut Vec<ValidationError>,
) {
    if let crate::formula::PerSelector::CardCountInZone(spec)
    | crate::formula::PerSelector::DistinctColorsCount(spec)
    | crate::formula::PerSelector::DistinctNamesCount(spec) = per
    {
        if let Some(filter) = &spec.filter {
            validate_predicate(filter, &format!("{prefix}.filter"), card_id, ctx, errors);
        }
    }
    if let crate::formula::PerSelector::SourceStackCount(spec) = per {
        if let Some(filter) = &spec.filter {
            validate_predicate(filter, &format!("{prefix}.filter"), card_id, ctx, errors);
        }
    }
}

fn formula_uses_dp_aggregate(formula: &crate::formula::FormulaSpec) -> bool {
    use crate::formula::{AggregateSelector, CompoundFormula, FormulaSpec};

    match formula {
        FormulaSpec::Compound(CompoundFormula::Aggregate(
            AggregateSelector::HighestDp | AggregateSelector::LowestDp,
        )) => true,
        FormulaSpec::Compound(CompoundFormula::AggregateScoped(spec)) => {
            matches!(
                spec.selector,
                AggregateSelector::HighestDp | AggregateSelector::LowestDp
            )
        }
        FormulaSpec::Compound(
            CompoundFormula::FloorDiv(args)
            | CompoundFormula::Max(args)
            | CompoundFormula::Min(args)
            | CompoundFormula::Subtract(args)
            | CompoundFormula::Multiply(args),
        ) => args.iter().any(formula_uses_dp_aggregate),
        FormulaSpec::BasePerDelta { per, .. } => per_uses_dp_aggregate(per),
        FormulaSpec::SourceStackCount { .. } | FormulaSpec::SourceStackDpSum { .. } => false,
        FormulaSpec::Literal(_)
        | FormulaSpec::SourceDp { .. }
        | FormulaSpec::LastDeletedDp { .. }
        | FormulaSpec::SourceMaterialCount { .. }
        | FormulaSpec::EventTargetLevel { .. }
        | FormulaSpec::SourceColorCount { .. }
        | FormulaSpec::BindingDp { .. }
        | FormulaSpec::BindingValue { .. }
        | FormulaSpec::BindingPlayCost { .. }
        | FormulaSpec::Compound(CompoundFormula::Aggregate(_))
        | FormulaSpec::Compound(CompoundFormula::RawRust(_)) => false,
    }
}

fn per_uses_dp_aggregate(per: &crate::formula::PerSelector) -> bool {
    match per {
        crate::formula::PerSelector::CardCountInZone(spec)
        | crate::formula::PerSelector::DistinctColorsCount(spec)
        | crate::formula::PerSelector::DistinctNamesCount(spec) => spec
            .filter
            .as_deref()
            .is_some_and(predicate_uses_dp_aggregate),
        _ => false,
    }
}

fn predicate_uses_dp_aggregate(pred: &crate::predicate::PredicateSpec) -> bool {
    [&pred.dp_eq, &pred.dp_lte, &pred.dp_gte]
        .into_iter()
        .flatten()
        .any(|dp| {
            matches!(
                dp,
                crate::predicate::DpConstraint::Formula(formula)
                    if formula_uses_dp_aggregate(formula)
            )
        })
        || pred
            .all_of
            .iter()
            .chain(&pred.any_of)
            .chain(&pred.none_of)
            .any(predicate_uses_dp_aggregate)
        || pred.not.as_deref().is_some_and(predicate_uses_dp_aggregate)
        || pred
            .has_inherited
            .as_deref()
            .is_some_and(predicate_uses_dp_aggregate)
        || [
            &pred.any_permanent,
            &pred.any_field_permanent,
            &pred.no_permanent,
            &pred.all_permanents,
        ]
        .into_iter()
        .flatten()
        .any(|ex| predicate_uses_dp_aggregate(&ex.predicate))
        || [&pred.count_lte, &pred.count_gte, &pred.level_sum_gte]
            .into_iter()
            .flatten()
            .any(|agg| predicate_uses_dp_aggregate(&agg.filter))
}

fn is_known_modifier(name: &str) -> bool {
    KNOWN_MODIFIER_KEYS.iter().any(|k| *k == name)
}

/// Every modifier name the validator accepts. Must stay in lockstep with
/// `digimon_engine::dsl_cards::modifier_map::lookup_modifier_type`; the
/// parity test `validator_keys_match_engine_table` in the engine's
/// `modifier_map` module fails the build if the two diverge. Drift here
/// means the validator wrongly rejects YAML the engine would handle, or
/// vice-versa.
pub const KNOWN_MODIFIER_KEYS: &[&str] = &[
    // DP / cost / metadata
    "ChangeDp",
    "ChangeBaseDp",
    "DpFloor",
    "DontHaveDp",
    "ChangePlayCost",
    "ChangeDigivolveCost",
    "CannotReduceCost",
    // Destruction / removal protection
    "CannotBeDestroyed",
    "CannotBeDestroyedByBattle",
    "CannotBeDestroyedByEffect",
    "CannotBeDestroyedOutsideBattle",
    "CannotBeRemoved",
    "CannotBeReturnedToDeck",
    "CannotBeReturnedToHand",
    "CannotBeTrashedByEffect",
    "CannotBeDeDigivolved",
    // Attack restrictions / grants
    "CannotAttack",
    "CannotAttackPlayer",
    "VortexCanAttackPlayer",
    "CanAttackUnsuspended",
    "CanAttackUnsuspendedWithFewerSources",
    "BattleCompareDigivolutionCards",
    "CanAttackActivePlayer",
    "CannotAttackTarget",
    "CannotBeAttackedBySecurityAttackChanged",
    // Suspend / select / affect
    "CannotSuspend",
    "CannotUnsuspend",
    "CannotUnsuspendInUnsuspendPhase",
    "CannotBeSelectedByEffect",
    "CannotBeAffected",
    // Granted keywords
    "GrantBlocker",
    "GrantRush",
    "GrantJamming",
    "GrantPiercing",
    "GrantReboot",
    "GrantBlitz",
    "GrantAlliance",
    "GrantRaid",
    "GrantDecoy",
    "GrantVortex",
    "GrantOverclock",
    // End-of-turn attack / security
    "MayAttack",
    "ForceAttack",
    "SecurityAttackChange",
    "ChangeOwnSecurityDigimonDp",
    "SecurityDpChange",
    "ImmunityToOpponentEffects",
    "DontBattleSecurityDigimon",
    // Digivolution / color / level
    "CannotDigivolve",
    "CannotDigivolveAsTamer",
    "CanOnlyDigivolveInto",
    "CanOnlyDigivolveIntoNameContaining",
    "ChangeColor",
    "AddColor",
    "ChangeLevel",
    // Misc gates
    "CannotReturnToHand",
    "CannotTrash",
    "CannotBlock",
    "CannotBeBlocked",
    "CannotBeBlockedByNoSources",
    "DigisorptionMaySuspendOpponent",
    "CannotCounter",
    "DrawBlock",
    "MemoryBlock",
    "CannotPlayFromHand",
    "CannotUseOptionCards",
    // Phase 6 player-scoped flood gates
    "CannotPlayDigimonByEffect",
    "CannotPlayDigimonWithDPAtMost",
    "CannotPlayTamerByEffect",
    "CannotGainMemoryByEffect",
    "CannotGainMemoryExceptFromTamers",
    "CannotPlayFromTrash",
    "CannotReducePlayCost",
    "CannotReduceDigivolveCost",
    "OpponentCannotReduceDigivolveCost",
    "CannotActivateOnPlayEffects",
    "CannotActivateMainEffects",
    "CannotActivateWhenDigivolvingEffects",
    "CannotActivateWhenAttackingEffects",
    "CannotActivateSecurityEffects",
    "DoesNotActivateOptionSecurityEffects",
    "DoesNotActivateSecurityEffects",
    "CannotIgnoreDigivolutionRequirements",
    "CannotLeaveBattleAreaExceptDeletion",
    "CannotDigivolveDigimonByEffect",
    "CannotDrawByEffect",
    "CannotAddSecurityByEffect",
    "CannotTrashOpponentSecurity",
    "CannotReduceOpponentSecurity",
    "IgnoreColorRequirement",
    // Track C taxonomy completion (2026-05-06)
    "MayAttackPlayerOnly",
    "CannotMove",
    "CannotSwitchAttackTarget",
    "CanNotSwitchAttackTarget",
    "CannotBeRedirectedAsAttackTarget",
    "CanAttackTargetDefendingPermanent",
    "CannotAddMemory",
    "CannotAddSecurity",
    "ChangeEndTurnMinMemory",
    "ImmuneFromDPMinus",
    "ImmuneFromStackTrashing",
    "ImmuneFromStackReturn",
    "DisableEffect",
    "TreatAsDigimon",
    "ChangeCardDP",
    "ChangeOriginDP",
    "ChangeSAttack",
    "ChangeLinkCost",
    "ChangeLinkMax",
    "ChangeDPDeleteEffectMaxDP",
    "ChangePermanentLevel",
    "ChangeTraits",
    "ChangeBaseCardName",
    "SourceNameAliases",
    "ChangeBaseCardColor",
    "ChangeCardLevelForAssembly",
    "ChangeCardNamesForDigiXros",
    "DnaMaterialIdentity",
];

fn is_permanent_activation_modifier(name: &str) -> bool {
    matches!(
        name,
        "CannotActivateOnPlayEffects"
            | "CannotActivateWhenDigivolvingEffects"
            | "CannotActivateWhenAttackingEffects"
    )
}

fn is_known_keyword(name: &str) -> bool {
    KNOWN_KEYWORD_KEYS.iter().any(|k| *k == name)
}

/// Every keyword name the validator accepts. Must stay in lockstep with
/// `digimon_engine::dsl_cards::modifier_map::lookup_keyword`. `Delay` is
/// validator-only — it's a clause-kind sigil rather than a runtime
/// `Keyword` enum variant — so the engine-side parity test allowlists it.
pub const KNOWN_KEYWORD_KEYS: &[&str] = &[
    "Blocker",
    "SecurityAttackPlus",
    "SecurityAttackMinus",
    "Rush",
    "Jamming",
    "Piercing",
    "Reboot",
    "DeDigivolve",
    "DrawX",
    "Blitz",
    "Raid",
    "Alliance",
    "BlastDigivolve",
    "Save",
    "Fortitude",
    "Ascension",
    "Overclock",
    "Barrier",
    "Decoy",
    "Partition",
    "Vortex",
    "Collision",
    "Progress",
    "Evade",
    "Iceclad",
    "MaterialSave",
    "DigiBurst",
    // <Digisorption -N> (§16-10): `value:` is N (the reduction). The
    // runtime reads the printed keyword off the HAND card being digivolved
    // into (`try_prompt_digivolve_reducer_chain_mode`).
    "Digisorption",
    "Decode",
    "ArmorPurge",
    "Fragment",
    "Retaliation",
    // Scapegoat — replacement-type keyword (§16-32); aura-granted by
    // BT25-097 Guardian Palace. G-DSL-SCAPEGOAT-GRANT-KEYWORD.
    "Scapegoat",
    "Execute",
    "Engage",
    "Guard",
    // Training — real engine keyword (`Keyword::Training`, Phase F `[Main]`
    // active skill in digimon-engine `cards/keyword_effects.rs` + the
    // breeding-area emitter in `action/main_effect_select.rs`). Like
    // `Ascension` above, it is NOT mapped by `modifier_map::lookup_keyword`:
    // the runtime behavior is driven by the PRINTED keyword parse
    // (`card_data.rs::parse_printed_keywords`), so `lower_grant_keyword`
    // intentionally drops the DSL clause (returns None). The `grant_keyword:
    // Training` clause on cards like EX9-008 / EX9-060 exists as the visible
    // compiled-DSL declaration of the printed keyword (their behavioral
    // tests assert the compiled clause is present).
    "Training",
    // Validator-only sigil (engine side dispatches via clause kind, not a
    // runtime `Keyword` variant). Allowlisted on the engine parity test.
    "Delay",
];

/// Every snake_case expiry key the validator accepts. Must stay in lockstep
/// with `digimon_engine::dsl_cards::expiry_map::all_engine_expiry_keys()`;
/// the parity test in `code/digimon-engine/tests/dsl/expiry_parity.rs`
/// fails the build if the two lists diverge.
pub const KNOWN_EXPIRY_KEYS: &[&str] = &[
    "permanent",
    "end_of_turn",
    "end_of_opponents_turn",
    "end_of_your_turn",
    "end_of_opponents_next_turn",
    "end_of_your_next_turn",
    "end_of_attack",
    "end_of_battle",
    "until_leave_field",
    "until_condition",
];

fn is_known_expiry(name: &str) -> bool {
    KNOWN_EXPIRY_KEYS.contains(&name)
}

/// G-DSL-ADD-MODIFIER-NAME-COLOR-PAYLOAD: the typed `add_modifier` payload
/// must carry exactly one key, compatible with the modifier; and the
/// replace-style identity modifiers that are meaningless without a payload
/// (`ChangeBaseCardName`, `ChangeBaseCardColor`, `ChangeTraits`) require one,
/// so a spec can't install an entry that silently no-ops.
fn validate_modifier_payload(
    args: &crate::step::AddModifierArgs,
    card_id: &str,
    prefix: &str,
    errors: &mut Vec<ValidationError>,
) {
    let push = |errors: &mut Vec<ValidationError>, message: String| {
        errors.push(ValidationError {
            card_id: card_id.into(),
            path: format!("{prefix}.payload"),
            message,
        })
    };
    let m = args.modifier.as_str();
    let Some(p) = &args.payload else {
        if matches!(
            m,
            "ChangeBaseCardName" | "ChangeBaseCardColor" | "ChangeTraits"
        ) {
            push(
                errors,
                format!(
                    "{m} requires a payload (e.g. `payload: {{ name: Sukamon }}`, \
                     `payload: {{ colors: [white] }}`, `payload: {{ traits: [Holy] }}`)"
                ),
            );
        }
        return;
    };
    let keys: Vec<&str> = [
        p.name.as_ref().map(|_| "name"),
        p.colors.as_ref().map(|_| "colors"),
        p.dp.map(|_| "dp"),
        p.traits.as_ref().map(|_| "traits"),
    ]
    .into_iter()
    .flatten()
    .collect();
    if keys.len() != 1 {
        push(
            errors,
            format!(
                "add_modifier payload must set exactly one of name/colors/dp/traits, got {keys:?}"
            ),
        );
        return;
    }
    if p.replace_traits && p.traits.is_none() {
        push(
            errors,
            "payload.replace_traits is only valid with payload.traits".into(),
        );
    }
    let allowed: &[&str] = match keys[0] {
        "name" => &[
            "ChangeBaseCardName",
            "CanOnlyDigivolveInto",
            "CanOnlyDigivolveIntoNameContaining",
        ],
        "colors" => &["ChangeBaseCardColor", "AddColor"],
        "dp" => &["ChangeOriginDP", "ChangeCardDP"],
        _ => &["ChangeTraits"],
    };
    if !allowed.contains(&m) {
        push(
            errors,
            format!(
                "payload.{} is only valid for modifier {}, not {m}",
                keys[0],
                allowed.join(" / ")
            ),
        );
    }
    if p.colors.as_ref().is_some_and(|c| c.is_empty()) {
        push(errors, "payload.colors must list at least one color".into());
    }
    if p.name.as_ref().is_some_and(|n| n.trim().is_empty()) {
        push(errors, "payload.name must be non-empty".into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raw_rust_registry::StubRegistry;
    use crate::spec::CardSpec;

    #[test]
    fn formula_level_raw_rust_is_checked_against_registry() {
        let yaml = r#"
card: X-1
name: Test
kind: digimon
level: 3
color: [red]
cost: 3
dp: 2000
effects:
  - kind: cost_reduction
    when_playing_this: true
    amount_fn:
      raw_rust: unregistered_formula_fn
"#;
        let spec: CardSpec = serde_yml::from_str(yaml).unwrap();
        let reg = StubRegistry::empty();
        let errs = validate(&spec, &ValidationContext { raw_rust: &reg }).unwrap_err();
        assert!(errs
            .iter()
            .any(|e| e.message.contains("unregistered_formula_fn")));
    }

    #[test]
    fn formula_level_raw_rust_passes_when_registered() {
        let yaml = r#"
card: X-1
name: Test
kind: digimon
level: 3
color: [red]
cost: 3
dp: 2000
effects:
  - kind: cost_reduction
    when_playing_this: true
    amount_fn:
      raw_rust: registered_formula_fn
"#;
        let spec: CardSpec = serde_yml::from_str(yaml).unwrap();
        let reg = StubRegistry::with(["registered_formula_fn"]);
        assert!(validate(&spec, &ValidationContext { raw_rust: &reg }).is_ok());
    }

    #[test]
    fn battle_step_rejects_source_permanent_binding_ref_until_compiler_lowers_it() {
        let yaml = r#"
card: X-1
name: Test
kind: digimon
level: 6
color: [green]
cost: 12
dp: 12000
effects:
  - when: when_digivolving
    process:
      - battle:
          attacker: { source_permanent: picked }
          defender: target
"#;
        let spec: CardSpec = serde_yml::from_str(yaml).unwrap();
        let reg = StubRegistry::empty();
        let errs = validate(&spec, &ValidationContext { raw_rust: &reg }).unwrap_err();
        assert!(errs.iter().any(|e| {
            e.path.ends_with(".attacker")
                && e.message
                    .contains("source_permanent binding refs are not supported here")
        }));
    }

    #[test]
    fn filtered_count_predicate_raw_rust_is_validated() {
        let yaml = r#"
card: X-1
name: Test
kind: digimon
level: 3
color: [red]
cost: 3
dp: 2000
effects:
  - kind: cost_reduction
    when_playing_this: true
    amount_fn:
      base: 0
      per:
        card_count_in_zone:
          zone: trash
          of: any
          filter:
            dp_lte:
              formula:
                raw_rust: unregistered_filtered_formula_fn
      delta: 1
"#;
        let spec: CardSpec = serde_yml::from_str(yaml).unwrap();
        let reg = StubRegistry::empty();
        let errs = validate(&spec, &ValidationContext { raw_rust: &reg }).unwrap_err();
        assert!(errs
            .iter()
            .any(|e| e.message.contains("unregistered_filtered_formula_fn")));
    }

    #[test]
    fn level_matches_aggregate_rejects_dp_aggregate_selector() {
        let yaml = r#"
card: X-1
name: Test
kind: option
color: [red]
cost: 3
effects:
  - when: main_from_hand
    process:
      - select_opponent_permanent:
          bind_as: target
          prompt: Pick
          filter:
            level_matches_aggregate:
              selector: lowest_dp
              of: opponent
"#;
        let spec: CardSpec = serde_yml::from_str(yaml).unwrap();
        let reg = StubRegistry::empty();
        let errs = validate(&spec, &ValidationContext { raw_rust: &reg }).unwrap_err();
        assert!(errs
            .iter()
            .any(|e| e.path.contains("level_matches_aggregate.selector")));
    }

    #[test]
    fn dna_digivolve_result_bind_as_is_declared_for_later_steps() {
        // EX8-060 shape: `effect_initiated_dna_digivolve.bind_as` names the
        // merged permanent, so later steps (a `binding_present` condition and
        // `may_attack_now.attacker`) may read it (G-DSL-DNA-RESULT-BINDING).
        let yaml = r#"
card: X-1
name: Test
kind: option
color: [black]
cost: 0
effects:
  - when: main_from_hand
    process:
      - select_own_permanent:
          bind_as: dna_a
          prompt: A
          filter: { kind: digimon }
      - select_own_permanent:
          bind_as: dna_b
          prompt: B
          filter: { kind: digimon }
      - select_hand:
          of: you
          bind_as: dna_card
          prompt: Result
          filter: { kind: digimon }
      - effect_initiated_dna_digivolve:
          target_a: dna_a
          target_b: dna_b
          from_hand: dna_card
          cost: printed
          bind_as: dna_result
      - if:
          condition: { binding_present: dna_result }
          then:
            - may_attack_now:
                attacker: dna_result
                targets: any
                optional: true
                prompt: "That DNA digivolved Digimon may attack"
"#;
        let spec: CardSpec = serde_yml::from_str(yaml).unwrap();
        let reg = StubRegistry::empty();
        if let Err(errs) = validate(&spec, &ValidationContext { raw_rust: &reg }) {
            assert!(
                !errs.iter().any(|e| e.message.contains("undeclared binding")),
                "dna_result must be declared by the digivolve step: {errs:?}"
            );
        }
    }

    #[test]
    fn binding_formula_rejects_reference_before_bind_as_declaration() {
        let yaml = r#"
card: X-1
name: Test
kind: option
color: [black]
cost: 0
effects:
  - when: main_from_hand
    process:
      - select_hand:
          of: you
          bind_as: pick
          prompt: Pick
          filter:
            kind: digimon
            play_cost_lte:
              formula:
                binding_play_cost: source_digimon
      - select_own_permanent:
          bind_as: source_digimon
          prompt: Source
          filter: { kind: digimon }
"#;
        let spec: CardSpec = serde_yml::from_str(yaml).unwrap();
        let reg = StubRegistry::empty();
        let errs = validate(&spec, &ValidationContext { raw_rust: &reg }).unwrap_err();
        assert!(errs.iter().any(|e| {
            e.path.ends_with(".play_cost_lte")
                && e.message
                    .contains("undeclared binding referenced before declaration: source_digimon")
        }));
    }

    #[test]
    fn binding_formula_accepts_reference_after_bind_as_declaration() {
        let yaml = r#"
card: X-1
name: Test
kind: option
color: [black]
cost: 0
effects:
  - when: main_from_hand
    process:
      - select_own_permanent:
          bind_as: source_digimon
          prompt: Source
          filter: { kind: digimon }
      - select_hand:
          of: you
          bind_as: pick
          prompt: Pick
          filter:
            kind: digimon
            play_cost_lte:
              formula:
                binding_play_cost: source_digimon
"#;
        let spec: CardSpec = serde_yml::from_str(yaml).unwrap();
        let reg = StubRegistry::empty();
        assert!(validate(&spec, &ValidationContext { raw_rust: &reg }).is_ok());
    }

    #[test]
    fn treat_as_digimon_without_synth_identity_is_rejected() {
        let yaml = r#"
card: X-1
name: Test
kind: digimon
level: 5
color: [yellow]
cost: 7
dp: 7000
effects:
  - when: when_digivolving
    process:
      - add_modifier:
          target: self
          modifier: TreatAsDigimon
          value: 0
          expiry: end_of_turn
"#;
        let spec: CardSpec = serde_yml::from_str(yaml).unwrap();
        let reg = StubRegistry::empty();
        let errs = validate(&spec, &ValidationContext { raw_rust: &reg }).unwrap_err();
        assert!(errs.iter().any(|e| e
            .message
            .contains("TreatAsDigimon requires a synth_identity")));
    }

    #[test]
    fn synth_identity_on_non_treat_as_digimon_is_rejected() {
        let yaml = r#"
card: X-1
name: Test
kind: digimon
level: 5
color: [yellow]
cost: 7
dp: 7000
effects:
  - when: when_digivolving
    process:
      - add_modifier:
          target: self
          modifier: CannotDigivolve
          value: 0
          expiry: end_of_turn
          synth_identity:
            dp: 3000
"#;
        let spec: CardSpec = serde_yml::from_str(yaml).unwrap();
        let reg = StubRegistry::empty();
        let errs = validate(&spec, &ValidationContext { raw_rust: &reg }).unwrap_err();
        assert!(errs.iter().any(|e| e
            .message
            .contains("synth_identity is only valid for modifier TreatAsDigimon")));
    }

    fn payload_card(steps: &str) -> CardSpec {
        let yaml = format!(
            r#"
card: X-1
name: Test
kind: digimon
level: 5
color: [yellow]
cost: 7
dp: 7000
effects:
  - when: when_digivolving
    process:
{steps}
"#
        );
        serde_yml::from_str(&yaml).unwrap()
    }

    #[test]
    fn tamer_digivolution_prohibition_validates() {
        let spec = payload_card(
            r#"      - add_modifier:
          target: { of: opponent, is_suspended: true, kind: tamer }
          modifier: CannotDigivolveAsTamer
          value: 1
          expiry: end_of_opponents_turn
          continuous: true"#,
        );
        let reg = StubRegistry::empty();
        assert!(validate(&spec, &ValidationContext { raw_rust: &reg }).is_ok());
    }

    /// G-DSL-ADD-MODIFIER-NAME-COLOR-PAYLOAD: the EX13-031 shape validates.
    #[test]
    fn typed_modifier_payloads_validate() {
        let spec = payload_card(
            r#"      - add_modifier: { target: self, modifier: ChangeBaseCardName, value: 0, payload: { name: Sukamon }, expiry: end_of_opponents_turn }
      - add_modifier: { target: self, modifier: ChangeBaseCardColor, value: 0, payload: { colors: [white] }, expiry: end_of_opponents_turn }
      - add_modifier: { target: self, modifier: ChangeOriginDP, value: 0, payload: { dp: 3000 }, expiry: end_of_opponents_turn }
      - add_modifier: { target: self, modifier: ChangeTraits, value: 0, payload: { traits: [Holy], replace_traits: true }, expiry: end_of_turn }"#,
        );
        let reg = StubRegistry::empty();
        assert!(validate(&spec, &ValidationContext { raw_rust: &reg }).is_ok());
    }

    #[test]
    fn typed_modifier_payload_must_match_modifier() {
        let spec = payload_card(
            r#"      - add_modifier: { target: self, modifier: ChangeBaseCardColor, value: 0, payload: { name: Sukamon }, expiry: end_of_turn }"#,
        );
        let reg = StubRegistry::empty();
        let errs = validate(&spec, &ValidationContext { raw_rust: &reg }).unwrap_err();
        assert!(errs.iter().any(|e| e
            .message
            .contains("payload.name is only valid for modifier")));
    }

    #[test]
    fn typed_modifier_payload_needs_exactly_one_key() {
        let spec = payload_card(
            r#"      - add_modifier: { target: self, modifier: ChangeBaseCardName, value: 0, payload: { name: Sukamon, dp: 3000 }, expiry: end_of_turn }"#,
        );
        let reg = StubRegistry::empty();
        let errs = validate(&spec, &ValidationContext { raw_rust: &reg }).unwrap_err();
        assert!(errs.iter().any(|e| e.message.contains("exactly one of")));
    }

    #[test]
    fn change_base_card_name_without_payload_is_rejected() {
        let spec = payload_card(
            r#"      - add_modifier: { target: self, modifier: ChangeBaseCardName, value: 0, expiry: end_of_turn }"#,
        );
        let reg = StubRegistry::empty();
        let errs = validate(&spec, &ValidationContext { raw_rust: &reg }).unwrap_err();
        assert!(errs
            .iter()
            .any(|e| e.message.contains("ChangeBaseCardName requires a payload")));
    }

    /// PUPPETS-G008 security-DP auras (ST19-03 / EX7-024 / ST3-12 idiom):
    /// lowering ignores `target`/`target_player` on that path and documents
    /// that authors should leave them unset, so the target requirement is
    /// waived.
    #[test]
    fn security_dp_aura_without_target_is_accepted() {
        let yaml = r#"
card: X-1
name: Test
kind: digimon
level: 3
color: [yellow]
cost: 3
dp: 1000
effects:
  - kind: aura
    scope: inherited
    active_when: { your_turn: true }
    dp_modifier: -3000
    applies_to_opponent_security_dp: true
"#;
        let spec: CardSpec = serde_yml::from_str(yaml).unwrap();
        let reg = StubRegistry::empty();
        assert!(validate(&spec, &ValidationContext { raw_rust: &reg }).is_ok());
    }

    /// The inverse guard: a `target` on the security-DP path is dead YAML
    /// (ignored by `lower_aura::lower_all`) and must be flagged.
    #[test]
    fn security_dp_aura_with_target_is_rejected() {
        let yaml = r#"
card: X-1
name: Test
kind: digimon
level: 3
color: [yellow]
cost: 3
dp: 1000
effects:
  - kind: aura
    scope: inherited
    target: { kind: digimon }
    dp_modifier: -3000
    applies_to_opponent_security_dp: true
"#;
        let spec: CardSpec = serde_yml::from_str(yaml).unwrap();
        let reg = StubRegistry::empty();
        let errs = validate(&spec, &ValidationContext { raw_rust: &reg }).unwrap_err();
        assert!(errs
            .iter()
            .any(|e| e.message.contains("ignores target/target_player")));
    }

    /// A plain aura (no security-DP flag) still requires an explicit target
    /// or target_player — self-auras say `target: {}` (AD1-002 idiom).
    #[test]
    fn plain_aura_without_target_is_still_rejected() {
        let yaml = r#"
card: X-1
name: Test
kind: digimon
level: 3
color: [yellow]
cost: 3
dp: 1000
effects:
  - kind: aura
    dp_modifier: 1000
"#;
        let spec: CardSpec = serde_yml::from_str(yaml).unwrap();
        let reg = StubRegistry::empty();
        let errs = validate(&spec, &ValidationContext { raw_rust: &reg }).unwrap_err();
        assert!(errs
            .iter()
            .any(|e| e.message.contains("aura requires target or target_player")));
    }

    /// Training is a real engine keyword (Phase F `[Main]` active skill)
    /// whose runtime behavior rides on the printed-keyword parse; the DSL
    /// `grant_keyword: Training` clause (EX9-008 / EX9-060) is the visible
    /// declaration and must validate.
    #[test]
    fn grant_keyword_training_is_accepted() {
        let yaml = r#"
card: X-1
name: Test
kind: digimon
level: 3
color: [red]
cost: 3
dp: 1000
effects:
  - kind: grant_keyword
    keyword: Training
"#;
        let spec: CardSpec = serde_yml::from_str(yaml).unwrap();
        let reg = StubRegistry::empty();
        assert!(validate(&spec, &ValidationContext { raw_rust: &reg }).is_ok());
    }

    /// Bindings declared by `bind_as` inside an `if.then` branch stay
    /// visible to later steps (the runtime `Bindings` map is flat); trailing
    /// `binding_absent` guards over maybe-bound branch bindings are the
    /// AD1-024 executed-flag `refund_opt` idiom.
    #[test]
    fn binding_declared_in_if_then_is_visible_to_later_steps() {
        let yaml = r#"
card: X-1
name: Test
kind: digimon
level: 3
color: [blue]
cost: 3
dp: 1000
effects:
  - when: on_play
    process:
      - if:
          condition: { your_turn: true }
          then:
            - select_opponent_permanent:
                bind_as: branch_pick
                optional: true
                filter: { kind: digimon }
                prompt: Pick
      - if:
          condition: { binding_absent: branch_pick }
          then:
            - gain_memory: 1
"#;
        let spec: CardSpec = serde_yml::from_str(yaml).unwrap();
        let reg = StubRegistry::empty();
        assert!(validate(&spec, &ValidationContext { raw_rust: &reg }).is_ok());
    }

    /// A binding never declared anywhere earlier is still rejected — the
    /// if-branch propagation must not weaken the typo guard.
    #[test]
    fn binding_never_declared_is_still_rejected_after_if() {
        let yaml = r#"
card: X-1
name: Test
kind: digimon
level: 3
color: [blue]
cost: 3
dp: 1000
effects:
  - when: on_play
    process:
      - if:
          condition: { your_turn: true }
          then:
            - gain_memory: 1
      - if:
          condition: { binding_absent: never_bound }
          then:
            - gain_memory: 1
"#;
        let spec: CardSpec = serde_yml::from_str(yaml).unwrap();
        let reg = StubRegistry::empty();
        let errs = validate(&spec, &ValidationContext { raw_rust: &reg }).unwrap_err();
        assert!(errs.iter().any(|e| e
            .message
            .contains("undeclared binding referenced before declaration: never_bound")));
    }

    /// `source` / `self` / `target` are reserved formula-target names
    /// (`resolve_formula_target` in digimon-engine `formula_eval.rs`) — not
    /// user bindings. BT20-037's `source_stack_count: { target: source }`
    /// shape.
    #[test]
    fn source_stack_count_reserved_target_names_are_accepted() {
        let yaml = r#"
card: X-1
name: Test
kind: digimon
level: 7
color: [yellow]
cost: 15
dp: 15000
effects:
  - when: when_digivolving
    process:
      - select_count_capped_multi:
          of: opponent
          zone: battle_area
          max:
            formula:
              source_stack_count:
                target: source
                filter: { level_eq: 6 }
          filter: { kind: digimon }
          bind_as: suspended
          prompt: Pick
"#;
        let spec: CardSpec = serde_yml::from_str(yaml).unwrap();
        let reg = StubRegistry::empty();
        assert!(validate(&spec, &ValidationContext { raw_rust: &reg }).is_ok());
    }

    /// A non-reserved formula target must still resolve to a declared
    /// binding.
    #[test]
    fn source_stack_count_unknown_target_binding_is_still_rejected() {
        let yaml = r#"
card: X-1
name: Test
kind: digimon
level: 7
color: [yellow]
cost: 15
dp: 15000
effects:
  - when: when_digivolving
    process:
      - select_count_capped_multi:
          of: opponent
          zone: battle_area
          max:
            formula:
              source_stack_count:
                target: not_a_binding
                filter: { level_eq: 6 }
          filter: { kind: digimon }
          bind_as: suspended
          prompt: Pick
"#;
        let spec: CardSpec = serde_yml::from_str(yaml).unwrap();
        let reg = StubRegistry::empty();
        let errs = validate(&spec, &ValidationContext { raw_rust: &reg }).unwrap_err();
        assert!(errs.iter().any(|e| e
            .message
            .contains("undeclared binding referenced before declaration: not_a_binding")));
    }
}
