//! DSL → engine lowering. Phase 1c: declarative clauses only.
//!
//! `DslCardEffect` wraps a `digimon_dsl::CompiledCard` and emits engine
//! `Effect`s at `effects()` time. Triggered clauses, identity, alt_paths,
//! and raw_rust are skipped in Phase 1c (Phase 2 owns them).

pub mod binding_ref;
pub mod bindings;
pub mod context_liveness;
pub(crate) mod construction_facts;
pub mod expiry_map;
pub mod formula_eval;
pub mod formula_registry;
pub mod lower_alt_path_registration;
pub mod lower_aura;
pub mod lower_cost_reduction;
pub mod lower_delay;
pub mod lower_flood_gate;
pub mod lower_grant_keyword;
pub mod lower_partition;
pub mod lower_replacement;
pub mod lower_triggered;
pub mod modifier_map;
pub mod predicate;
pub mod raw_rust;
pub(crate) mod source_stats;
pub mod step;
pub mod timing_map;
pub mod trigger_map;

use std::sync::Arc;

use digimon_dsl::compiled::{CompiledCard, CompiledCardKind, CompiledPredicate};
use digimon_dsl::CardRegistry as DslCardRegistry;

use crate::card_source::CardHandle;
use crate::cards::CardEffectRegistry;
use crate::dsl_cards::predicate::{eval_predicate, PredicateSubject};
use crate::dsl_cards::raw_rust::EngineRawRustRegistry;
use crate::effect::{CardEffect, Effect};
use crate::enums::{Expiry, ModifierType};
use crate::modifiers::ModifierPayload;

pub struct DslCardEffect {
    compiled: Arc<digimon_dsl::registry::CardSlot>,
    raw: Arc<EngineRawRustRegistry>,
}

impl DslCardEffect {
    pub fn new(compiled: Arc<CompiledCard>) -> Self {
        Self::new_with_raw(compiled, Arc::new(EngineRawRustRegistry::new()))
    }

    pub fn new_with_raw(compiled: Arc<CompiledCard>, raw: Arc<EngineRawRustRegistry>) -> Self {
        Self {
            compiled: Arc::new(digimon_dsl::registry::CardSlot::eager(compiled)),
            raw,
        }
    }

    pub fn new_slot_with_raw(
        compiled: Arc<digimon_dsl::registry::CardSlot>,
        raw: Arc<EngineRawRustRegistry>,
    ) -> Self {
        Self { compiled, raw }
    }

    pub fn compiled(&self) -> &CompiledCard {
        self.compiled.get()
    }

    /// Return the ACE overflow threshold for this card, if any.
    /// Engine ACE integration reads this value to check whether a
    /// Digimon can overflow memory during an attack.
    pub fn ace_overflow(&self) -> Option<i32> {
        self.compiled.get().ace_overflow
    }
}

/// Whether a clause explicitly specifies or references the breeding area
/// (CR 4.3 §3-4-7-4 "Effects on cards in breeding areas can't trigger or
/// activate, except for effects that explicitly specify or reference breeding
/// areas"; §3-4-7-6 / §3-4-7-7 for their trigger and activation conditions).
///
/// The authoring convention for a printed `[Breeding]` scope is a positive
/// `in_breeding: true` (or `zone: [breeding]`) leaf in the clause's OWN gate:
/// `active_when`, `condition`, `trigger_if`, a per-timing condition, or an
/// aura's `while_condition` (BT13-007 King Drasil_7D6, BT20-083 Omekamon's
/// inherited effect). Only the gate's top level and its `all_of` / `any_of`
/// branches are read: a leaf under `not` is the opposite (EX2-007, BT9-047
/// guard with `not: { in_breeding: true }`), and a leaf inside a nested
/// existential describes some other card, not where this effect lives.
/// A process step that merely targets the breeding area (BT13-093's
/// `select_own_breeding_permanent`) does not make the effect one that can
/// trigger from there.
pub(crate) fn clause_references_breeding_area(
    clause: &digimon_dsl::compiled::CompiledClause,
) -> bool {
    use digimon_dsl::compiled::{CompiledClause, CompiledDeclarativeClause as D};
    let gates: Vec<&Option<CompiledPredicate>> = match clause {
        CompiledClause::Triggered(t) => {
            if t.timing_conditions
                .iter()
                .any(|tc| predicate_names_breeding_area(&tc.condition))
            {
                return true;
            }
            vec![&t.active_when, &t.condition, &t.trigger_if]
        }
        CompiledClause::Declarative(d) => match d {
            D::Aura {
                active_when,
                while_condition,
                ..
            } => vec![active_when, while_condition],
            D::CostReduction {
                active_when,
                condition,
                ..
            } => vec![active_when, condition],
            D::Replacement { active_when, .. }
            | D::Partition { active_when, .. }
            | D::GrantKeyword { active_when, .. }
            | D::Delay { active_when, .. }
            | D::Succession { active_when, .. }
            | D::FloodGate { active_when, .. }
            | D::AltPathRegistration { active_when, .. } => vec![active_when],
            _ => Vec::new(),
        },
    };
    gates
        .into_iter()
        .flatten()
        .any(predicate_names_breeding_area)
}

fn predicate_names_breeding_area(p: &CompiledPredicate) -> bool {
    p.in_breeding == Some(true)
        || p.source_in_breeding == Some(true)
        || p.zone
            .contains(&digimon_dsl::compiled::CompiledZone::Breeding)
        || p.all_of.iter().any(predicate_names_breeding_area)
        || p.any_of.iter().any(predicate_names_breeding_area)
}

impl CardEffect for DslCardEffect {
    fn effects(&self, card: CardHandle) -> Vec<Effect> {
        use digimon_dsl::compiled::{
            CompiledAltPathKind, CompiledClause, CompiledDeclarativeClause, CompiledScope,
        };

        let compiled = self.compiled.get();
        let mut out = Vec::new();
        if let Some(identity) = &compiled.identity {
            for source_alias in &identity.source_name_aliases {
                let level_lte = source_alias.level_lte;
                out.push(
                    Effect::declarative(card)
                        .name("Dynamic source name aliases")
                        .materializes_declarative_state()
                        .process(move |ctx| {
                            let Some(handle) = ctx.source_permanent else {
                                return;
                            };
                            ctx.add_declarative_modifier_with_payload(
                                handle,
                                ModifierType::SourceNameAliases,
                                0,
                                Expiry::Permanent,
                                ModifierPayload::SourceNameAliases { level_lte },
                            );
                        })
                        .build(),
                );
            }
        }
        for path in &compiled.alt_paths {
            // Only <Blast Digivolve> ([Hand] [Counter]) gets the counter-window
            // marker: the `marker: true` form of `burst_digivolve`, and Blast DNA.
            // A printed [Burst Digivolve] (BT13-020/060, BT25-104, BT26-050) is
            // a Main-phase digivolve. Rose Rave audit 2026-11-11: the marker let
            // Rosemon: Burst Mode be digivolved into for free during the
            // opponent's attack (13 times in 68 games).
            if (matches!(path.kind, CompiledAltPathKind::BurstDigivolve) && path.marker)
                || matches!(path.kind, CompiledAltPathKind::BlastDnaDigivolve)
            {
                out.push(
                    Effect::declarative(card)
                        .name("Blast digivolve marker")
                        .blast_digivolve()
                        .build(),
                );
            }
        }
        let option_use_requirement = option_use_requirement_for_card(compiled);
        // Assemble the full clause list. For a DUAL card this is the top-level
        // `effects:` PLUS the per-face `dual.digimon.effects` /
        // `dual.option.effects` (`G-DSL-DUAL-PER-FACE-EFFECTS`). Each entry
        // carries its own lowering identity so face routing is unambiguous:
        //
        //   * Digimon-face clauses lower as a plain Digimon (no `MainFromHand →
        //     OptionMain` rewrite, no Option use-requirement bypass) — they
        //     fire when the card is in play as a Digimon.
        //   * Option-face clauses lower with the `Dual` identity, so a
        //     `when: main` body becomes `OptionMain` and the
        //     `dual.option.use_requirement` color bypass applies — they fire
        //     only when the card is *used as an Option*.
        //
        // `clause_index` seeds the shared-OPT-group key for multi-timing
        // once-per-turn clauses; each face is offset into a disjoint band so a
        // Digimon-face WD/WA OPT can never collide with an Option-face one.
        let mut clauses: Vec<(
            usize,
            &CompiledClause,
            CompiledCardKind,
            Option<Arc<CompiledPredicate>>,
        )> = Vec::new();
        for (i, clause) in compiled.effects.iter().enumerate() {
            clauses.push((
                i,
                clause,
                compiled.kind,
                option_use_requirement.clone(),
            ));
        }
        if let Some(dual) = compiled.dual.as_ref() {
            const FACE_OFFSET: usize = 64;
            for (i, clause) in dual.digimon.effects.iter().enumerate() {
                // Digimon face: lower as a Digimon, never as an Option — no
                // use-requirement bypass and no Main→OptionMain rewrite.
                clauses.push((FACE_OFFSET + i, clause, CompiledCardKind::Digimon, None));
            }
            for (i, clause) in dual.option.effects.iter().enumerate() {
                // Option face: lower with the Dual identity so `when: main`
                // routes to OptionMain and the option color bypass applies.
                clauses.push((
                    2 * FACE_OFFSET + i,
                    clause,
                    CompiledCardKind::Dual,
                    option_use_requirement.clone(),
                ));
            }
        }
        // CR 4.3 §3-4-7-4: every effect lowered from a clause that references
        // the breeding area carries `Effect::breeding_zone`. Applied to the
        // range a clause appended once the next clause starts (or the loop
        // ends), so an arm that `continue 'clause`s is still covered.
        // `opt_group`: clauses on one face sharing a label share the per-turn
        // counter of the first such clause (Q1550 / CR 4.3 §15-14-1).
        let mut opt_group_seed: std::collections::HashMap<(usize, &str), usize> =
            std::collections::HashMap::new();
        for (clause_index, clause, _, _) in &clauses {
            if let CompiledClause::Triggered(t) = clause {
                if let Some(label) = t.opt_group.as_deref() {
                    opt_group_seed.entry((clause_index / 64, label)).or_insert(*clause_index);
                }
            }
        }
        let mut breeding_range: Option<(usize, bool)> = None;
        let mark_breeding = |out: &mut Vec<Effect>, range: Option<(usize, bool)>| {
            if let Some((start, true)) = range {
                for effect in &mut out[start..] {
                    effect.breeding_zone = true;
                }
            }
        };
        'clause: for (clause_index, clause, clause_kind, clause_use_req) in clauses.into_iter() {
            mark_breeding(&mut out, breeding_range.take());
            breeding_range = Some((out.len(), clause_references_breeding_area(clause)));
            match clause {
                CompiledClause::Triggered(clause) => {
                    out.extend(lower_triggered::lower_for_kind_with_clause_index(
                        card,
                        clause,
                        self.raw.clone(),
                        clause_use_req.clone(),
                        Some(clause_kind),
                        clause_index,
                        clause
                            .opt_group
                            .as_deref()
                            .and_then(|l| opt_group_seed.get(&(clause_index / 64, l)).copied())
                            .unwrap_or(clause_index),
                    ));
                }
                CompiledClause::Declarative(decl) => match decl {
                    CompiledDeclarativeClause::GrantKeyword {
                        keyword,
                        value,
                        scope,
                        active_when,
                        overclock_cost_filter,
                        ..
                    } => {
                        // `scope: both` installs the keyword grant from BOTH the
                        // active-top (face_up) and digivolution-source (inherited)
                        // positions — required for DCGO `isSelfEffect`-style
                        // grants whose `PermanentCondition` checks "is this the
                        // permanent `card` currently belongs to" (true whether
                        // `card` is the top card or buried under a later
                        // digivolve). Mirrors the FloodGate `Both` expansion
                        // above (BT24-062 attack-target lock precedent).
                        // BT19-069 Deltamon's inherited `<Blocker>` (DCGO
                        // `BlockerSelfStaticEffect(isInheritedEffect: true)`,
                        // `PermanentCondition: permanent == card.PermanentOfThisCard()`)
                        // is the first card requiring this for GrantKeyword.
                        let scopes: &[CompiledScope] = match scope {
                            CompiledScope::Both => {
                                &[CompiledScope::FaceUp, CompiledScope::Inherited]
                            }
                            other => std::slice::from_ref(other),
                        };
                        for sc in scopes {
                            if let Some(e) = lower_grant_keyword::lower(
                                card,
                                keyword,
                                *value,
                                *sc,
                                active_when.clone(),
                                overclock_cost_filter.clone(),
                            ) {
                                out.push(e);
                            }
                        }
                    }
                    CompiledDeclarativeClause::Aura {
                        scope,
                        active_when,
                        target,
                        target_player,
                        dp_modifier,
                        dp_modifier_fn,
                        security_attack,
                        security_attack_fn,
                        grant_keyword,
                        grant_traits,
                        modifier,
                        modifier_value,
                        modifier_name,
                        modifier_colors,
                        synth_identity,
                        while_condition,
                        applies_to_opponent_security_dp,
                        applies_to_own_security_dp,
                        effect_immunity,
                        modifier_from,
                        dna_material_identity,
                        source_card_trash_protection,
                        ..
                    } => {
                        for e in lower_aura::lower_all(
                            card,
                            *scope,
                            active_when.clone(),
                            target.clone(),
                            *target_player,
                            *dp_modifier,
                            dp_modifier_fn.clone(),
                            *security_attack,
                            security_attack_fn.clone(),
                            grant_keyword.clone(),
                            grant_traits.clone(),
                            modifier.clone(),
                            *modifier_value,
                            modifier_name.clone(),
                            modifier_colors.clone(),
                            synth_identity.clone(),
                            while_condition.clone(),
                            *applies_to_opponent_security_dp,
                            *applies_to_own_security_dp,
                            *effect_immunity,
                            *modifier_from,
                            dna_material_identity.clone(),
                            source_card_trash_protection.clone(),
                            self.raw.clone(),
                        ) {
                            out.push(e);
                        }
                    }
                    CompiledDeclarativeClause::CostReduction {
                        set_cost,
                        scope,
                        active_when,
                        reduction_timing,
                        when_playing_this,
                        when_digivolving_this,
                        when_any_ally_played,
                        when_any_ally_used,
                        when_any_ally_digivolves_into,
                        condition,
                        optional,
                        once_per_turn,
                        amount,
                        amount_fn,
                        bonus_condition,
                        bonus_amount,
                        pay_cost,
                        ..
                    } => {
                        let timing_ok =
                            matches!(reduction_timing.as_deref(), None | Some("before_pay_cost"));
                        if !timing_ok {
                            continue 'clause;
                        }
                        // Originally this short-circuit required either
                        // `when_playing_this` or `when_any_ally_played` so authors
                        // could not register an unscoped global reducer by accident.
                        // Phase 2 Track H expands the supported trigger surface to
                        // include "when this permanent is being digivolved into"
                        // via `cost_target: { ... }` + `source_is_cost_target_permanent`
                        // inside `active_when`. Authors using that pattern set
                        // neither flag, so the short-circuit must defer to
                        // `active_when` instead of dropping the clause silently.
                        // (G-BEFORE-PAY-COST-DIGIVOLVE-TARGET.)
                        if !*when_playing_this
                            && !*when_digivolving_this
                            && when_any_ally_played.is_none()
                            && when_any_ally_used.is_none()
                            && when_any_ally_digivolves_into.is_none()
                            && active_when.is_none()
                            && condition.is_none()
                        {
                            continue 'clause;
                        }
                        let amount_formula = amount_fn.clone().or_else(|| {
                            (*amount).map(digimon_dsl::compiled::CompiledFormula::Literal)
                        });
                        // A `pay_cost` whose reduction is driven ENTIRELY by an
                        // in-cost `delete_for_cost_reduction` (BT13-103: "reduce
                        // the play cost by the play cost of the deleted Digimon")
                        // has no static `amount`/`amount_fn`; the amount is
                        // credited at cost-resolution from the Game override. Lower
                        // it with a literal-0 base so the reducer still installs
                        // (previously a missing amount silently dropped the whole
                        // clause). `G-ENGINE-COST-REDUCTION-INTERACTIVE-DELETE-COST`.
                        let amount_formula = amount_formula.or_else(|| {
                            (!pay_cost.is_empty() || set_cost.is_some())
                                .then_some(digimon_dsl::compiled::CompiledFormula::Literal(0))
                        });
                        if let Some(amount_formula) = amount_formula {
                            // `scope: both` on a cost reducer must emanate from
                            // BOTH the active-top (FaceUp) and digivolution-source
                            // (Inherited) positions — a card whose reducer reads
                            // "[All Turns] … reduce … by N" applies whether it is
                            // the top card or a source beneath a later digivolution.
                            // Mirrors the FloodGate `Both → [FaceUp, Inherited]`
                            // expansion below. When the clause is once-per-turn, the
                            // two copies MUST share a single OPT accounting slot
                            // (DCGO `SetHashString`) so the card cannot reduce a cost
                            // once as a top and again the same turn as a source.
                            // G-ENGINE-SHARED-OPT-SCOPE-BOTH-REDUCER.
                            let scopes: &[CompiledScope] = match scope {
                                CompiledScope::Both => {
                                    &[CompiledScope::FaceUp, CompiledScope::Inherited]
                                }
                                other => std::slice::from_ref(other),
                            };
                            // Only the multi-copy `scope: both` case needs a shared
                            // group. Single-scope reducers keep their per-slot key
                            // (unchanged behavior). Disjoint keyspace: high bit set
                            // so it never collides with a raw effect-slot index.
                            let shared_opt_group: Option<u8> = if *once_per_turn && scopes.len() > 1
                            {
                                Some(0x80u8 | (clause_index as u8 & 0x7f))
                            } else {
                                None
                            };
                            for sc in scopes {
                                let mut effect = lower_cost_reduction::lower_with_formula(
                                    card,
                                    *sc,
                                    active_when.clone(),
                                    condition.clone(),
                                    *once_per_turn,
                                    Some(amount_formula.clone()),
                                    pay_cost.clone(),
                                    self.raw.clone(),
                                    *optional,
                                    *when_playing_this,
                                    // `when_any_ally_used` shares the
                                    // target-card predicate machinery and is
                                    // then re-scoped to Option uses.
                                    when_any_ally_played
                                        .clone()
                                        .or_else(|| when_any_ally_used.clone()),
                                    when_any_ally_digivolves_into.clone(),
                                    shared_opt_group,
                                    bonus_condition.clone(),
                                    *bonus_amount,
                                );
                                if when_any_ally_used.is_some() {
                                    effect.reducer_cost_scope =
                                        crate::effect::ReducerCostScope::OptionUseOnly;
                                }
                                effect.when_digivolving_this = *when_digivolving_this;
                                effect.cost_assignment = *set_cost;
                                if let Some(value) = set_cost {
                                    effect.name = format!("Set play cost to {value}");
                                }
                                out.push(effect);
                            }
                        }
                    }
                    CompiledDeclarativeClause::FloodGate {
                        scope,
                        active_when,
                        modifier,
                        target,
                        target_player,
                        expiry,
                        ..
                    } => {
                        // `scope: both` installs the flood gate from BOTH the
                        // active-top (face_up) and digivolution-source
                        // (inherited) positions — required for `target: self`
                        // locks that must hold whether the carrier is the top
                        // card or a source beneath a later digivolution
                        // (BT24-062 attack-target lock).
                        let scopes: &[CompiledScope] = match scope {
                            CompiledScope::Both => {
                                &[CompiledScope::FaceUp, CompiledScope::Inherited]
                            }
                            other => std::slice::from_ref(other),
                        };
                        for sc in scopes {
                            if let Some(e) = lower_flood_gate::lower(
                                card,
                                *sc,
                                active_when.clone(),
                                modifier,
                                target.clone(),
                                *target_player,
                                expiry.as_deref(),
                            ) {
                                out.push(e);
                            }
                        }
                    }
                    CompiledDeclarativeClause::Replacement {
                        scope,
                        active_when,
                        trigger,
                        optional,
                        once_per_turn,
                        process,
                        ..
                    } => {
                        if let Some(e) = lower_replacement::lower_with_raw_and_slot(
                            card,
                            *scope,
                            active_when.as_ref(),
                            trigger,
                            *optional,
                            *once_per_turn,
                            process,
                            self.raw.clone(),
                            Some(out.len() as u8),
                        ) {
                            out.push(e);
                        }
                    }
                    CompiledDeclarativeClause::Partition {
                        scope,
                        active_when,
                        sources,
                        exclude_cause,
                        process,
                        ..
                    } => {
                        out.extend(lower_partition::lower_with_raw(
                            card,
                            *scope,
                            active_when.as_ref(),
                            sources,
                            exclude_cause,
                            process,
                            self.raw.clone(),
                        ));
                    }
                    CompiledDeclarativeClause::Delay {
                        scope,
                        active_when,
                        trigger,
                        process,
                        main_places_in_battle_area,
                        ..
                    } => {
                        out.push(lower_delay::lower_with_raw(
                            card,
                            *scope,
                            active_when.as_ref(),
                            *trigger,
                            process,
                            *main_places_in_battle_area,
                            self.raw.clone(),
                        ));
                    }
                    CompiledDeclarativeClause::LinkRequirement {
                        cost,
                        filter,
                        summary,
                        ..
                    } => {
                        let filter = filter.clone();
                        // Built without the `on_play` flag: `.link` sets the timing to
                        // OptionMain, and OnPlay dispatch matches on that flag.
                        let mut builder = crate::effect::EffectBuilder::new(card, crate::enums::EffectTiming::OptionMain)
                            .link(*cost, move |ctx, host| {
                            eval_predicate(&filter, ctx, PredicateSubject::Permanent(host))
                        });
                        if let Some(summary) = summary {
                            builder = builder.name(summary);
                        }
                        out.push(builder.build());
                    }
                    CompiledDeclarativeClause::LinkCondition {
                        cost,
                        filter,
                        summary,
                        ..
                    } => {
                        // Shape-B Digimon self link-condition: static metadata at
                        // `EffectTiming::LinkCondition` carrying cost + host
                        // filter, read by `digimon_link_condition_targets`.
                        let filter = filter.clone();
                        let mut builder =
                            Effect::link_condition(card).link_host(*cost, move |ctx, host| {
                                eval_predicate(&filter, ctx, PredicateSubject::Permanent(host))
                            });
                        if let Some(summary) = summary {
                            builder = builder.name(summary);
                        }
                        out.push(builder.build());
                    }
                    CompiledDeclarativeClause::UseCostIncrease {
                        amount, summary, ..
                    } => {
                        // G-ENGINE-OPTION-SELF-USE-COST-INCREASE: read by
                        // `Game::option_use_cost` wherever the use cost is read.
                        let amount = amount.clone();
                        let mut builder =
                            Effect::declarative(card).use_cost_increase(move |rctx| {
                                let target = crate::permanent::PermanentHandle {
                                    player: rctx.player,
                                    index: 0,
                                };
                                crate::dsl_cards::formula_eval::evaluate_read(&amount, rctx, target)
                            });
                        if let Some(summary) = summary {
                            builder = builder.name(summary);
                        }
                        out.push(builder.build());
                    }
                    CompiledDeclarativeClause::Succession {
                        scope,
                        active_when,
                        filter,
                        all_matching,
                        summary,
                        ..
                    } => {
                        // `<Succession ([X])>` (G-ENGINE-SUCCESSION-KEYWORD): a
                        // static marker read by `Game::succession_source_indices`.
                        // The filter sees each digivolution card as a SOURCE
                        // subject (source-stack leaves work; card-identity
                        // leaves degrade to the card).
                        let filter = filter.clone();
                        let mut builder = Effect::declarative(card).succession(move |ctx, sref| {
                            eval_predicate(&filter, ctx, PredicateSubject::Source(sref))
                        });
                        if *all_matching {
                            builder = builder.succession_all_matching();
                        }
                        if let Some(aw) = active_when.clone() {
                            builder = builder.condition(move |rctx| {
                                let subject = rctx
                                    .source_permanent
                                    .map(PredicateSubject::Permanent)
                                    .unwrap_or(PredicateSubject::None);
                                eval_predicate(&aw, rctx, subject)
                            });
                        }
                        if matches!(scope, CompiledScope::Inherited) {
                            builder = builder.inherited();
                        }
                        if let Some(summary) = summary {
                            builder = builder.name(summary);
                        }
                        out.push(builder.build());
                    }
                    CompiledDeclarativeClause::AltPathRegistration {
                        scope,
                        active_when,
                        trigger,
                        applies_to,
                        registers,
                        ..
                    } => {
                        if let Some(e) = lower_alt_path_registration::lower(
                            card,
                            *scope,
                            active_when.clone(),
                            *trigger,
                            applies_to.clone(),
                            registers.clone(),
                        ) {
                            out.push(e);
                        }
                    }
                    CompiledDeclarativeClause::RawRust { fn_name, .. } => {
                        if let Some(f) = self.raw.declarative_fn(fn_name) {
                            out.extend(f(card));
                        }
                    }
                    _ => {
                        // Other declarative clauses lowered in Tasks 7-8+.
                    }
                },
            }
        }
        mark_breeding(&mut out, breeding_range);
        out
    }

    /// Publish this card's `<Partition (A & B)>` per-slot source specs to the
    /// synthesized `Keyword::Partition` body. See
    /// [`crate::effect::CardEffect::partition_slots`]; the YAML authors them
    /// under `kind: partition` → `sources:`, one predicate per printed
    /// parenthetical slot (general_rule.pdf §16-3).
    ///
    /// A card prints the SAME parenthetical on its face and inherited copies
    /// (BT16-025, BT16-077, BT23-102, …), so an exact-scope miss falls back to
    /// any Partition clause on the card rather than silently dropping to the
    /// slot-blind pick.
    fn partition_slots(&self, inherited: bool) -> Option<Arc<Vec<CompiledPredicate>>> {
        use digimon_dsl::compiled::{CompiledClause, CompiledDeclarativeClause, CompiledScope};

        let mut fallback: Option<Arc<Vec<CompiledPredicate>>> = None;
        let compiled = self.compiled.get();
        let clauses = compiled.effects.iter().chain(
            compiled
                .dual
                .iter()
                .flat_map(|dual| &dual.digimon.effects),
        );
        for clause in clauses {
            let CompiledClause::Declarative(CompiledDeclarativeClause::Partition {
                scope,
                sources,
                ..
            }) = clause
            else {
                continue;
            };
            if sources.is_empty() {
                continue;
            }
            let scope_matches = match scope {
                CompiledScope::Both => true,
                CompiledScope::Inherited => inherited,
                _ => !inherited,
            };
            if scope_matches {
                return Some(Arc::new(sources.clone()));
            }
            if fallback.is_none() {
                fallback = Some(Arc::new(sources.clone()));
            }
        }
        fallback
    }
}

fn option_use_requirement_for_card(card: &CompiledCard) -> Option<Arc<CompiledPredicate>> {
    match card.kind {
        CompiledCardKind::Option => card
            .use_requirement
            .as_ref()
            .map(|predicate| Arc::new(predicate.clone())),
        CompiledCardKind::Dual => card.dual.as_ref().and_then(|dual| {
            dual.option
                .use_requirement
                .as_ref()
                .map(|predicate| Arc::new((**predicate).clone()))
        }),
        _ => None,
    }
}

/// Register every card in `dsl_registry` into `effect_registry` as a
/// `DslCardEffect`. Existing entries (e.g. hand-written TEST-* cards)
/// with the same `card_id` are replaced — DSL is authoritative once a
/// card migrates (CLAUDE.md rule 21: cards migrate one direction only,
/// Python → Rust → DSL).
pub fn register_dsl_cards(
    effect_registry: &mut CardEffectRegistry,
    dsl_registry: &DslCardRegistry,
) {
    register_dsl_cards_with_raw(
        effect_registry,
        dsl_registry,
        Arc::new(EngineRawRustRegistry::new()),
    );
}

pub fn register_dsl_cards_with_raw(
    effect_registry: &mut CardEffectRegistry,
    dsl_registry: &DslCardRegistry,
    raw: Arc<EngineRawRustRegistry>,
) {
    for (card_id, slot) in dsl_registry.iter_slots() {
        effect_registry.insert_compiled_slot(card_id, Arc::clone(slot), raw.clone());
    }
}
