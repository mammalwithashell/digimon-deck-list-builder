//! Phase 2f2 Task 2 — runtime evaluator for `CompiledFormula`.
//!
//! Pure read-only against `EffectContext` + the target permanent handle.
//! Per-selectors that reference the target's stack (`stack_size`,
//! `material_count`, `digivolution_color_count`) resolve against `target`.
//! Aggregate selectors operate on the controller's battle area
//! (`ctx.player.battle_area`).
//!
//! Defensive convention: degenerate inputs (mis-arity FloorDiv, divide
//! by zero, missing target permanent, unregistered RawRust fn) return 0
//! rather than panicking. The validator (Phase 2 schema check) shouldn't
//! produce these but the engine must not crash on a malformed pack.
//!
//! The two card-author-bug branches (mis-arity FloorDiv, unknown
//! RawRust) emit `#[cfg(debug_assertions)] eprintln!` warnings so a
//! malformed pack surfaces in dev/test logs instead of producing
//! subtly wrong DP values silently. Logging is observability only —
//! the return value contract (always 0) is unchanged. The remaining
//! defensive branches (divide-by-zero, missing target permanent,
//! empty aggregate set) are validator/engine guarantees and stay
//! silent to keep hot loops quiet.
//!
//! ## Per-selector semantics
//!
//! - `StackSize` — total number of `CardSource`s in the target's
//!   digivolution stack (top + materials).
//! - `MaterialCount` — `stack_size - 1` (materials are the cards beneath
//!   the top).
//! - `AllyCount` — number of *other* permanents under the target's
//!   controller (excludes the target itself).
//! - `DigivolutionColorCount` — distinct colors across all `CardSource`s
//!   in the target's stack.
//! - `SourceColorCount` — distinct colors across source cards beneath the
//!   source permanent's top card.
//! - `SameLevelPairsInSources` — counts source cards below the target's top
//!   card by level and sums `count / 2` for each level bucket.
//! - `CardCountInZoneScoped` — number of cards in the selected zone for
//!   the selected player scope. The legacy payload-less variant returns
//!   0 for compatibility with older malformed compiled packs.
//!
//! ## Aggregate selector semantics
//!
//! - `LowestDp` / `HighestDp` — min / max effective DP across the selected
//!   players' battle areas.
//! - `LowestLevel` / `HighestLevel` — min / max top-card level across the
//!   selected players' battle areas (permanents whose top card has no level
//!   — e.g. a Tamer or Option permanent — are skipped). The legacy
//!   payload-less aggregate variant scans the controller for compatibility.

use std::collections::HashSet;
use std::sync::OnceLock;

use digimon_dsl::compiled::{
    CompiledAggregateSelector, CompiledFormula, CompiledPerSelector, CompiledPlayerRef,
    CompiledPredicate, CompiledZone,
};

use crate::card_source::CardHandle;
use crate::dsl_cards::bindings::Bindings;
use crate::dsl_cards::predicate::{eval_predicate_with_bindings, PredicateSubject};
use crate::dsl_cards::raw_rust::EngineRawRustRegistry;
use crate::dsl_cards::source_stats::same_level_pairs_in_sources;
use crate::effect_context::{EffectContext, EffectReadContext};
use crate::enums::{CardColor, PlayerId};
use crate::permanent::{Permanent, PermanentHandle};

// Compile-time guard for the `DigivolutionColorCount` u8 bitmask in
// `evaluate_per`. `1u8 << n` is undefined behavior for `n >= 8`. Today
// `CardColor` has 7 variants (Red=0..Purple=6); if a future color is
// added that pushes the discriminant >= 8, this build break forces the
// author to widen the bitmask (u16 / hash-set) instead of silently
// shifting into UB. `Purple` is the highest-disc variant in `enums.rs`.
const _: () = assert!(
    (CardColor::Purple as u8) < 8,
    "DigivolutionColorCount uses a u8 bitmask; CardColor must fit in u8"
);

/// Evaluate a `CompiledFormula` against the live game state in `ctx`,
/// using `target` as the resolution point for per-selectors that
/// reference a specific permanent (stack/material/color counts).
///
/// Scoped aggregate selectors ignore `target` and operate on the selected
/// players' battle areas.
pub fn evaluate(f: &CompiledFormula, ctx: &EffectContext<'_>, target: PermanentHandle) -> i32 {
    evaluate_with_bindings(f, ctx, target, None)
}

pub fn evaluate_with_bindings(
    f: &CompiledFormula,
    ctx: &EffectContext<'_>,
    target: PermanentHandle,
    bindings: Option<&Bindings>,
) -> i32 {
    match f {
        CompiledFormula::Literal(n) => *n,
        CompiledFormula::BasePerDelta { base, per, delta } => {
            let count = evaluate_per(per, ctx, target, bindings);
            base + count * delta
        }
        CompiledFormula::FloorDiv(args) => {
            // FloorDiv is defined as binary in the DSL surface (`floor_div(a, b)`),
            // and the compiled form ships the operands as a Vec for forward-
            // compatibility. Anything other than 2 operands is malformed; return 0.
            if args.len() != 2 {
                #[cfg(debug_assertions)]
                eprintln!(
                    "[debug] formula_eval: FloorDiv with {} operands (expected 2); \
                     returning 0. This indicates a malformed compiled pack — the \
                     DSL surface enforces binary `floor_div(a, b)`.",
                    args.len()
                );
                return 0;
            }
            let l = evaluate_with_bindings(&args[0], ctx, target, bindings);
            let r = evaluate_with_bindings(&args[1], ctx, target, bindings);
            if r == 0 {
                0
            } else {
                l.div_euclid(r)
            }
        }
        CompiledFormula::Max(args) => {
            if args.is_empty() {
                return 0;
            }
            args.iter()
                .map(|a| evaluate_with_bindings(a, ctx, target, bindings))
                .max()
                .unwrap_or(0)
        }
        CompiledFormula::Min(args) => {
            if args.is_empty() {
                return 0;
            }
            args.iter()
                .map(|a| evaluate_with_bindings(a, ctx, target, bindings))
                .min()
                .unwrap_or(0)
        }
        CompiledFormula::Subtract(args) => {
            // Left-associative: a - b - c. Empty → 0; single operand → itself.
            let mut it = args
                .iter()
                .map(|a| evaluate_with_bindings(a, ctx, target, bindings));
            match it.next() {
                None => 0,
                Some(first) => it.fold(first, |acc, x| acc - x),
            }
        }
        CompiledFormula::Multiply(args) => args
            .iter()
            .map(|a| evaluate_with_bindings(a, ctx, target, bindings))
            .fold(1i32, |acc, x| acc.saturating_mul(x)),
        CompiledFormula::Aggregate(sel) => evaluate_aggregate(*sel, CompiledPlayerRef::You, ctx),
        CompiledFormula::AggregateScoped { selector, scope } => {
            evaluate_aggregate(*selector, *scope, ctx)
        }
        CompiledFormula::BindingDp(name) => bindings
            .and_then(|b| b.get_permanent(name))
            .and_then(|handle| ctx.game.effective_dp(handle))
            .unwrap_or(0),
        CompiledFormula::BindingPlayCost(name) => binding_play_cost(ctx, name, bindings),
        CompiledFormula::BindingValue(name) => {
            // Bindings hold an exact i64 (a committed count can be as large as
            // `i64::MAX`); formulas are i32. Saturate, never wrap: a bare `as i32`
            // turns `i64::MAX` into -1.
            bindings
                .and_then(|b| b.get_literal(name))
                .unwrap_or(0)
                .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
        }
        CompiledFormula::SourceDp => ctx
            .source_permanent
            .and_then(|handle| ctx.game.effective_dp(handle))
            .unwrap_or(0),
        CompiledFormula::SourceMaterialCount => ctx
            .source_permanent
            .and_then(|handle| target_permanent(ctx, handle))
            .map(|perm| perm.card_sources.len().saturating_sub(1) as i32)
            .unwrap_or(0),
        // Level of the trigger's event card (the just-played Digimon for
        // on_any_digimon_played). 0 when no trigger context / no level —
        // comparisons against it then match nothing.
        // G-EVENT-PLAYED-LEVEL-FORMULA (EX5-060, Q28).
        CompiledFormula::EventTargetLevel => ctx
            .game
            .current_trigger_context
            .as_ref()
            .and_then(|t| t.event_card.read())
            .and_then(|h| ctx.game.card_data_for_handle(h))
            .and_then(|cd| cd.level)
            .map(|l| l as i32)
            .unwrap_or(0),
        CompiledFormula::SourceColorCount => ctx
            .source_permanent
            .and_then(|handle| target_permanent(ctx, handle))
            .map(|perm| distinct_colors_in_sources(perm, &ctx.game.card_data))
            .unwrap_or(0),
        CompiledFormula::SourceStackCount {
            target: target_name,
            filter,
        } => source_stack_count(
            target_name,
            filter.as_deref(),
            &ctx.as_read(),
            target,
            bindings,
        ),
        CompiledFormula::SourceStackDpSum {
            target: target_name,
            filter,
        } => {
            let read = ctx.as_read();
            source_stack_dp_sum(target_name, filter.as_deref(), &read, target, bindings)
        }
        CompiledFormula::LastDeletedDp => bindings
            .and_then(|b| b.result_log().deleted.last().and_then(|(_, dp)| *dp))
            .unwrap_or(0),
        CompiledFormula::RawRust(name) => {
            if let Some(value) = ctx.game.formula_extensions.evaluate(name, ctx, target) {
                return value;
            }
            #[cfg(debug_assertions)]
            eprintln!(
                "[debug] formula_eval: RawRust(\"{}\") has no engine callback; returning 0.",
                name
            );
            0
        }
    }
}

pub fn evaluate_with_raw(
    f: &CompiledFormula,
    ctx: &EffectContext<'_>,
    target: PermanentHandle,
    raw: &EngineRawRustRegistry,
) -> i32 {
    evaluate_with_raw_and_bindings(f, ctx, target, raw, None)
}

pub fn evaluate_with_raw_and_bindings(
    f: &CompiledFormula,
    ctx: &EffectContext<'_>,
    target: PermanentHandle,
    raw: &EngineRawRustRegistry,
    bindings: Option<&Bindings>,
) -> i32 {
    if let CompiledFormula::RawRust(name) = f {
        if let Some(f) = raw.formula_fn(name) {
            let read = ctx.as_read();
            return f(&read, target);
        }
        if let Some(value) = ctx.game.formula_extensions.evaluate(name, ctx, target) {
            return value;
        }
    }
    let read = ctx.as_read();
    evaluate_read_with_raw_and_bindings(f, &read, target, raw, bindings)
}

pub fn evaluate_read(
    f: &CompiledFormula,
    ctx: &EffectReadContext<'_>,
    target: PermanentHandle,
) -> i32 {
    evaluate_read_with_bindings(f, ctx, target, None)
}

pub fn evaluate_read_with_bindings(
    f: &CompiledFormula,
    ctx: &EffectReadContext<'_>,
    target: PermanentHandle,
    bindings: Option<&Bindings>,
) -> i32 {
    evaluate_read_with_raw_and_bindings(f, ctx, target, default_raw_registry(), bindings)
}

fn default_raw_registry() -> &'static EngineRawRustRegistry {
    static RAW: OnceLock<EngineRawRustRegistry> = OnceLock::new();
    RAW.get_or_init(crate::cards::raw_rust::build_registry)
}

pub fn evaluate_read_with_raw(
    f: &CompiledFormula,
    ctx: &EffectReadContext<'_>,
    target: PermanentHandle,
    raw: &EngineRawRustRegistry,
) -> i32 {
    evaluate_read_with_raw_and_bindings(f, ctx, target, raw, None)
}

fn evaluate_read_with_raw_and_bindings(
    f: &CompiledFormula,
    ctx: &EffectReadContext<'_>,
    target: PermanentHandle,
    raw: &EngineRawRustRegistry,
    bindings: Option<&Bindings>,
) -> i32 {
    match f {
        CompiledFormula::Literal(n) => *n,
        CompiledFormula::BasePerDelta { base, per, delta } => {
            let count = evaluate_per_read(per, ctx, target, bindings);
            base + count * delta
        }
        CompiledFormula::FloorDiv(args) => {
            if args.len() != 2 {
                #[cfg(debug_assertions)]
                eprintln!(
                    "[debug] formula_eval: FloorDiv with {} operands (expected 2); returning 0.",
                    args.len()
                );
                return 0;
            }
            let l = evaluate_read_with_raw_and_bindings(&args[0], ctx, target, raw, bindings);
            let r = evaluate_read_with_raw_and_bindings(&args[1], ctx, target, raw, bindings);
            if r == 0 {
                0
            } else {
                l.div_euclid(r)
            }
        }
        CompiledFormula::Max(args) => args
            .iter()
            .map(|a| evaluate_read_with_raw_and_bindings(a, ctx, target, raw, bindings))
            .max()
            .unwrap_or(0),
        CompiledFormula::Min(args) => args
            .iter()
            .map(|a| evaluate_read_with_raw_and_bindings(a, ctx, target, raw, bindings))
            .min()
            .unwrap_or(0),
        CompiledFormula::Subtract(args) => {
            let mut it = args
                .iter()
                .map(|a| evaluate_read_with_raw_and_bindings(a, ctx, target, raw, bindings));
            match it.next() {
                None => 0,
                Some(first) => it.fold(first, |acc, x| acc - x),
            }
        }
        CompiledFormula::Multiply(args) => args
            .iter()
            .map(|a| evaluate_read_with_raw_and_bindings(a, ctx, target, raw, bindings))
            .fold(1i32, |acc, x| acc.saturating_mul(x)),
        CompiledFormula::Aggregate(sel) => {
            evaluate_aggregate_read(*sel, CompiledPlayerRef::You, ctx)
        }
        CompiledFormula::AggregateScoped { selector, scope } => {
            evaluate_aggregate_read(*selector, *scope, ctx)
        }
        CompiledFormula::BindingDp(name) => bindings
            .and_then(|b| b.get_permanent(name))
            .and_then(|handle| ctx.game.effective_dp(handle))
            .unwrap_or(0),
        CompiledFormula::BindingPlayCost(name) => binding_play_cost_read(ctx, name, bindings),
        CompiledFormula::BindingValue(name) => {
            // Bindings hold an exact i64 (a committed count can be as large as
            // `i64::MAX`); formulas are i32. Saturate, never wrap: a bare `as i32`
            // turns `i64::MAX` into -1.
            bindings
                .and_then(|b| b.get_literal(name))
                .unwrap_or(0)
                .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
        }
        CompiledFormula::SourceDp => ctx
            .source_permanent
            .and_then(|handle| ctx.game.effective_dp(handle))
            .unwrap_or(0),
        CompiledFormula::SourceMaterialCount => ctx
            .source_permanent
            .and_then(|handle| target_permanent_read(ctx, handle))
            .map(|perm| perm.card_sources.len().saturating_sub(1) as i32)
            .unwrap_or(0),
        // See the mutable-ctx arm — G-EVENT-PLAYED-LEVEL-FORMULA.
        CompiledFormula::EventTargetLevel => ctx
            .game
            .current_trigger_context
            .as_ref()
            .and_then(|t| t.event_card.read())
            .and_then(|h| ctx.game.card_data_for_handle(h))
            .and_then(|cd| cd.level)
            .map(|l| l as i32)
            .unwrap_or(0),
        CompiledFormula::SourceColorCount => ctx
            .source_permanent
            .and_then(|handle| target_permanent_read(ctx, handle))
            .map(|perm| distinct_colors_in_sources(perm, ctx.card_data()))
            .unwrap_or(0),
        CompiledFormula::SourceStackCount {
            target: target_name,
            filter,
        } => source_stack_count(target_name, filter.as_deref(), ctx, target, bindings),
        CompiledFormula::SourceStackDpSum {
            target: target_name,
            filter,
        } => source_stack_dp_sum(target_name, filter.as_deref(), ctx, target, bindings),
        CompiledFormula::LastDeletedDp => bindings
            .and_then(|b| b.result_log().deleted.last().and_then(|(_, dp)| *dp))
            .unwrap_or(0),
        CompiledFormula::RawRust(name) => {
            if let Some(f) = raw.formula_fn(name) {
                return f(ctx, target);
            }
            #[cfg(debug_assertions)]
            eprintln!(
                "[debug] formula_eval: RawRust(\"{}\") not registered; returning 0.",
                name
            );
            0
        }
    }
}

fn evaluate_per(
    sel: &CompiledPerSelector,
    ctx: &EffectContext<'_>,
    target: PermanentHandle,
    bindings: Option<&Bindings>,
) -> i32 {
    match sel {
        CompiledPerSelector::StackSize => {
            let Some(perm) = target_permanent(ctx, target) else {
                return 0;
            };
            perm.card_sources.len() as i32
        }
        CompiledPerSelector::MaterialCount => {
            let Some(perm) = target_permanent(ctx, target) else {
                return 0;
            };
            // Materials are the digivolution sources beneath the top card.
            // saturating_sub guards the (impossible) zero-source permanent.
            perm.card_sources.len().saturating_sub(1) as i32
        }
        CompiledPerSelector::AllyCount => {
            // Other permanents under the same controller (exclude self).
            ctx.game
                .player(target.player)
                .battle_area
                .len()
                .saturating_sub(1) as i32
        }
        CompiledPerSelector::SuspendedCount { of, exclude_source } => {
            let source = ctx.source_permanent;
            players_for_ref(*of, ctx)
                .into_iter()
                .map(|player| {
                    ctx.game
                        .player(player)
                        .battle_area
                        .iter()
                        .enumerate()
                        .filter(|(index, perm)| {
                            perm.is_suspended
                                && perm.is_digimon(&ctx.game.card_data)
                                && !(*exclude_source
                                    && source
                                        == Some(PermanentHandle {
                                            player,
                                            index: *index as u8,
                                        }))
                        })
                        .count() as i32
                })
                .sum()
        }
        CompiledPerSelector::DigivolutionColorCount => {
            let Some(perm) = target_permanent(ctx, target) else {
                return 0;
            };
            // Distinct colors across every CardSource in the stack.
            distinct_colors_in_stack(perm, &ctx.game.card_data)
        }
        CompiledPerSelector::SourceColorCount => ctx
            .source_permanent
            .and_then(|handle| target_permanent(ctx, handle))
            .map(|perm| distinct_colors_in_sources(perm, &ctx.game.card_data))
            .unwrap_or(0),
        CompiledPerSelector::ReturnedCardColorCount => bindings
            .map(|bindings| {
                distinct_colors_in_returned_cards(ctx.game, &bindings.result_log().returned_to_deck)
            })
            .unwrap_or(0),
        CompiledPerSelector::ReturnedCardCount => bindings
            .map(|bindings| bindings.result_log().returned_to_deck.len() as i32)
            .unwrap_or(0),
        CompiledPerSelector::EffectSuspendedCount => bindings
            .map(|bindings| bindings.result_log().suspended.len() as i32)
            .unwrap_or(0),
        CompiledPerSelector::SameLevelPairsInSources => target_permanent(ctx, target)
            .map(|perm| same_level_pairs_in_sources(perm, &ctx.game.card_data))
            .unwrap_or(0),
        CompiledPerSelector::SharedTrashCount { bucket } => {
            bucket_count(shared_trash_count(ctx), *bucket)
        }
        CompiledPerSelector::CardCountInZone => {
            // Legacy compiled packs had no zone/player payload. Keep the
            // defensive no-op so old malformed packs do not crash.
            0
        }
        CompiledPerSelector::CardCountInZoneScoped { zone, of } => players_for_ref(*of, ctx)
            .into_iter()
            .map(|player| count_zone(*zone, player, ctx, None, bindings))
            .sum(),
        CompiledPerSelector::FilteredCardCountInZoneScoped { zone, of, filter } => {
            players_for_ref(*of, ctx)
                .into_iter()
                .map(|player| count_zone(*zone, player, ctx, Some(filter), bindings))
                .sum()
        }
        CompiledPerSelector::DistinctColorsCountScoped { zone, of, filter } => {
            let read = ctx.as_read();
            players_for_ref(*of, ctx)
                .into_iter()
                .flat_map(|player| {
                    distinct_colors_in_zone(*zone, player, &read, filter.as_deref(), bindings)
                })
                .collect::<HashSet<_>>()
                .len() as i32
        }
        CompiledPerSelector::DistinctNamesCountScoped { zone, of, filter } => {
            let read = ctx.as_read();
            let card_name_sets: Vec<Vec<String>> = players_for_ref(*of, ctx)
                .into_iter()
                .flat_map(|player| {
                    distinct_name_sets_in_zone(*zone, player, &read, filter.as_deref(), bindings)
                })
                .collect();
            max_distinct_name_matching(&card_name_sets) as i32
        }
        CompiledPerSelector::SourceStackCountFiltered { filter } => {
            let read = ctx.as_read();
            source_stack_count_filtered(filter.as_deref(), &read, bindings)
        }
        CompiledPerSelector::PlayerMemory { of } => player_memory_value(ctx.game, *of, ctx.player),
        CompiledPerSelector::OwnLinkCardCount { of } => players_for_ref(*of, ctx)
            .into_iter()
            .map(|player| own_link_card_count(&ctx.game.player(player).battle_area))
            .sum(),
        CompiledPerSelector::SourceLinkCardCount => ctx
            .source_permanent
            .and_then(|handle| target_permanent(ctx, handle))
            .map(|perm| perm.linked_cards.len() as i32)
            .unwrap_or(0),
        CompiledPerSelector::SourceRulesColorCount => ctx
            .source_permanent
            .and_then(|handle| {
                target_permanent(ctx, handle).map(|perm| rules_color_count(perm, ctx.game, handle))
            })
            .unwrap_or(0),
        CompiledPerSelector::EventDeletedDigimonCount => {
            event_deleted_digimon_count(ctx.game, ctx.source_card)
        }
        CompiledPerSelector::EventDeletedOpponentDigimonCount => {
            event_deleted_opponent_digimon_count(ctx.game, ctx.player)
        }
        CompiledPerSelector::FaceUpSecurityCount { of } => players_for_ref(*of, ctx)
            .into_iter()
            .map(|player| {
                let p = ctx.game.player(player);
                p.security
                    .iter()
                    .filter(|c| p.face_up_security.contains(&c.card_index))
                    .count() as i32
            })
            .sum(),
        CompiledPerSelector::EffectDeletedCount => bindings
            .map(|b| b.result_log().deleted.len() as i32)
            .unwrap_or(0),
        CompiledPerSelector::EffectTrashedHandCount => bindings
            .map(|b| b.result_log().trashed_from_hand.len() as i32)
            .unwrap_or(0),
    }
}

fn event_deleted_opponent_digimon_count(
    game: &crate::game::Game,
    controller: PlayerId,
) -> i32 {
    let Some(trigger) = game.current_trigger_context.as_ref() else {
        return 0;
    };
    if !trigger.simultaneous_play_members.is_empty() {
        trigger
            .simultaneous_play_members
            .iter()
            .filter(|m| {
                m.deleted_object.as_ref().is_some_and(|snap| {
                    matches!(
                        snap.card_kind,
                        crate::enums::CardKind::Digimon
                            | crate::enums::CardKind::Token
                            | crate::enums::CardKind::Dual
                    ) && snap.former_controller != controller
                })
            })
            .count() as i32
    } else if trigger.deleted_object.as_ref().is_some_and(|snap| {
        matches!(
            snap.card_kind,
            crate::enums::CardKind::Digimon
                | crate::enums::CardKind::Token
                | crate::enums::CardKind::Dual
        ) && snap.former_controller != controller
    }) {
        1
    } else {
        0
    }
}

fn event_deleted_digimon_count(game: &crate::game::Game, source_card: crate::card_source::CardHandle) -> i32 {
    let Some(trigger) = game.current_trigger_context.as_ref() else {
        return 0;
    };
    if !trigger.simultaneous_play_members.is_empty() {
        trigger
            .simultaneous_play_members
            .iter()
            .filter(|m| {
                m.deleted_object.as_ref().is_some_and(|snap| {
                    matches!(
                        snap.card_kind,
                        crate::enums::CardKind::Digimon
                            | crate::enums::CardKind::Token
                            | crate::enums::CardKind::Dual
                    ) && snap.top_card != source_card
                })
            })
            .count() as i32
    } else if trigger.deleted_object.as_ref().is_some_and(|snap| {
        snap.card_kind == crate::enums::CardKind::Digimon && snap.top_card != source_card
    }) {
        1
    } else {
        0
    }
}

/// Σ over a battle area's Digimon of `permanent.linked_cards.len()`. Tamers /
/// Options also carry no link cards in practice, but `linked_cards` is a flat
/// per-permanent Vec so counting every permanent is equivalent and cheaper than
/// filtering to Digimon (DCGO's `GetBattleAreaDigimons` yields Digimon only, but
/// only Digimon are ever link hosts, so the totals match). Shared by the write
/// and read evaluators.
fn own_link_card_count(battle_area: &[crate::permanent::Permanent]) -> i32 {
    battle_area
        .iter()
        .map(|perm| perm.linked_cards.len() as i32)
        .sum()
}

fn evaluate_per_read(
    sel: &CompiledPerSelector,
    ctx: &EffectReadContext<'_>,
    target: PermanentHandle,
    bindings: Option<&Bindings>,
) -> i32 {
    match sel {
        CompiledPerSelector::StackSize => target_permanent_read(ctx, target)
            .map(|perm| perm.card_sources.len() as i32)
            .unwrap_or(0),
        CompiledPerSelector::MaterialCount => target_permanent_read(ctx, target)
            .map(|perm| perm.card_sources.len().saturating_sub(1) as i32)
            .unwrap_or(0),
        CompiledPerSelector::AllyCount => ctx
            .game
            .player(target.player)
            .battle_area
            .len()
            .saturating_sub(1) as i32,
        CompiledPerSelector::SuspendedCount { of, exclude_source } => {
            let source = ctx.source_permanent;
            players_for_ref_read(*of, ctx)
                .into_iter()
                .map(|player| {
                    ctx.game
                        .player(player)
                        .battle_area
                        .iter()
                        .enumerate()
                        .filter(|(index, perm)| {
                            perm.is_suspended
                                && perm.is_digimon(ctx.card_data())
                                && !(*exclude_source
                                    && source
                                        == Some(PermanentHandle {
                                            player,
                                            index: *index as u8,
                                        }))
                        })
                        .count() as i32
                })
                .sum()
        }
        CompiledPerSelector::DigivolutionColorCount => {
            let Some(perm) = target_permanent_read(ctx, target) else {
                return 0;
            };
            distinct_colors_in_stack(perm, &ctx.game.card_data)
        }
        CompiledPerSelector::SourceColorCount => ctx
            .source_permanent
            .and_then(|handle| target_permanent_read(ctx, handle))
            .map(|perm| distinct_colors_in_sources(perm, ctx.card_data()))
            .unwrap_or(0),
        CompiledPerSelector::ReturnedCardColorCount => bindings
            .map(|bindings| {
                distinct_colors_in_returned_cards(ctx.game, &bindings.result_log().returned_to_deck)
            })
            .unwrap_or(0),
        CompiledPerSelector::ReturnedCardCount => bindings
            .map(|bindings| bindings.result_log().returned_to_deck.len() as i32)
            .unwrap_or(0),
        CompiledPerSelector::EffectSuspendedCount => bindings
            .map(|bindings| bindings.result_log().suspended.len() as i32)
            .unwrap_or(0),
        CompiledPerSelector::SameLevelPairsInSources => target_permanent_read(ctx, target)
            .map(|perm| same_level_pairs_in_sources(perm, ctx.card_data()))
            .unwrap_or(0),
        CompiledPerSelector::SharedTrashCount { bucket } => {
            bucket_count(shared_trash_count_read(ctx), *bucket)
        }
        CompiledPerSelector::CardCountInZone => 0,
        CompiledPerSelector::CardCountInZoneScoped { zone, of } => players_for_ref_read(*of, ctx)
            .into_iter()
            .map(|player| count_zone_read(*zone, player, ctx, None, bindings))
            .sum(),
        CompiledPerSelector::FilteredCardCountInZoneScoped { zone, of, filter } => {
            players_for_ref_read(*of, ctx)
                .into_iter()
                .map(|player| count_zone_read(*zone, player, ctx, Some(filter), bindings))
                .sum()
        }
        CompiledPerSelector::DistinctColorsCountScoped { zone, of, filter } => {
            players_for_ref_read(*of, ctx)
                .into_iter()
                .flat_map(|player| {
                    distinct_colors_in_zone(*zone, player, ctx, filter.as_deref(), bindings)
                })
                .collect::<HashSet<_>>()
                .len() as i32
        }
        CompiledPerSelector::DistinctNamesCountScoped { zone, of, filter } => {
            let card_name_sets: Vec<Vec<String>> = players_for_ref_read(*of, ctx)
                .into_iter()
                .flat_map(|player| {
                    distinct_name_sets_in_zone(*zone, player, ctx, filter.as_deref(), bindings)
                })
                .collect();
            max_distinct_name_matching(&card_name_sets) as i32
        }
        CompiledPerSelector::SourceStackCountFiltered { filter } => {
            source_stack_count_filtered(filter.as_deref(), ctx, bindings)
        }
        CompiledPerSelector::PlayerMemory { of } => player_memory_value(ctx.game, *of, ctx.player),
        CompiledPerSelector::OwnLinkCardCount { of } => players_for_ref_read(*of, ctx)
            .into_iter()
            .map(|player| own_link_card_count(&ctx.game.player(player).battle_area))
            .sum(),
        CompiledPerSelector::SourceLinkCardCount => ctx
            .source_permanent
            .and_then(|handle| target_permanent_read(ctx, handle))
            .map(|perm| perm.linked_cards.len() as i32)
            .unwrap_or(0),
        CompiledPerSelector::SourceRulesColorCount => ctx
            .source_permanent
            .and_then(|handle| {
                target_permanent_read(ctx, handle)
                    .map(|perm| rules_color_count(perm, ctx.game, handle))
            })
            .unwrap_or(0),
        CompiledPerSelector::EventDeletedDigimonCount => {
            event_deleted_digimon_count(ctx.game, ctx.source_card)
        }
        CompiledPerSelector::EventDeletedOpponentDigimonCount => {
            event_deleted_opponent_digimon_count(ctx.game, ctx.player)
        }
        CompiledPerSelector::FaceUpSecurityCount { of } => players_for_ref_read(*of, ctx)
            .into_iter()
            .map(|player| {
                let p = ctx.game.player(player);
                p.security
                    .iter()
                    .filter(|c| p.face_up_security.contains(&c.card_index))
                    .count() as i32
            })
            .sum(),
        CompiledPerSelector::EffectDeletedCount => bindings
            .map(|b| b.result_log().deleted.len() as i32)
            .unwrap_or(0),
        CompiledPerSelector::EffectTrashedHandCount => bindings
            .map(|b| b.result_log().trashed_from_hand.len() as i32)
            .unwrap_or(0),
    }
}

/// Distinct colors a permanent HAS for rules purposes — its synthesized
/// identity colors (printed top-card colors after `ChangeBaseCardColor` /
/// `AddColor`). DCGO `permanent.TopCard.CardColors.Count`.
/// G-DSL-SOURCE-STACK-UNION-COLOR-COUNT (BT8-084).
fn rules_color_count(perm: &Permanent, game: &crate::game::Game, handle: PermanentHandle) -> i32 {
    let mut seen: u8 = 0;
    for color in perm.colors_for_rules(&game.card_data, &game.modifiers, handle) {
        seen |= 1u8 << (color as u8);
    }
    seen.count_ones() as i32
}

/// Count the effect carrier's own digivolution sources (the cards beneath its
/// top card) that match `filter`. Mirrors the top-level `source_stack_count`
/// FormulaSpec but resolves the carrier (`ctx.source_permanent`) directly and
/// is usable as a `per` selector inside `BasePerDelta`.
fn source_stack_count_filtered(
    filter: Option<&CompiledPredicate>,
    ctx: &EffectReadContext<'_>,
    bindings: Option<&Bindings>,
) -> i32 {
    let Some(handle) = ctx.source_permanent else {
        return 0;
    };
    let Some(perm) = target_permanent_read(ctx, handle) else {
        return 0;
    };
    perm.card_sources
        .iter()
        .rev()
        .skip(1)
        .filter(|source| {
            filter.is_none_or(|filter| {
                eval_predicate_with_bindings(
                    filter,
                    ctx,
                    PredicateSubject::Card(source.handle()),
                    bindings,
                )
            })
        })
        .count() as i32
}

fn target_permanent<'a>(
    ctx: &'a EffectContext<'_>,
    target: PermanentHandle,
) -> Option<&'a crate::permanent::Permanent> {
    if target.index == crate::action::space::BREEDING_TARGET as u8 {
        return ctx.game.player(target.player).breeding_area.as_ref();
    }
    ctx.game
        .player(target.player)
        .battle_area
        .get(target.index as usize)
}

fn target_permanent_read<'a>(
    ctx: &'a EffectReadContext<'_>,
    target: PermanentHandle,
) -> Option<&'a Permanent> {
    if target.index == crate::action::space::BREEDING_TARGET as u8 {
        return ctx.game.player(target.player).breeding_area.as_ref();
    }
    ctx.game
        .player(target.player)
        .battle_area
        .get(target.index as usize)
}

fn distinct_colors_in_stack(perm: &Permanent, data: &[crate::card_data::CardData]) -> i32 {
    let mut seen: u8 = 0;
    for source in &perm.card_sources {
        for color in source.colors(data) {
            seen |= 1u8 << (*color as u8);
        }
    }
    seen.count_ones() as i32
}

fn distinct_colors_in_sources(perm: &Permanent, data: &[crate::card_data::CardData]) -> i32 {
    let mut seen: u8 = 0;
    for source in perm.card_sources.iter().rev().skip(1) {
        for color in source.colors(data) {
            seen |= 1u8 << (*color as u8);
        }
    }
    seen.count_ones() as i32
}

fn distinct_colors_in_returned_cards(game: &crate::game::Game, handles: &[CardHandle]) -> i32 {
    let mut seen: u8 = 0;
    for handle in handles {
        let Some(card) = game.card_data_for_handle(*handle) else {
            continue;
        };
        for color in &card.colors {
            seen |= 1u8 << (*color as u8);
        }
    }
    seen.count_ones() as i32
}

/// The distinct color set of a permanent's NON-FLIPPED digivolution sources —
/// the cards beneath the top card that are face-up (`!face_down`). This is the
/// single shared extraction for EX9-074 Kimeramon:
///   * `color_matches_own_source_stack` (G-DSL-COLOR-MATCHES-OWN-SOURCE-STACK)
///     tests an opponent Digimon's colors against this set;
///   * the branch gate uses its `count` (`distinct_non_flipped_source_color_count`)
///     as the `DistinctColorsCount` (<=5 = single-target, >=6 = per-color).
///
/// Mirrors DCGO `card.PermanentOfThisCard().DigivolutionCards.Filter(!IsFlipped)
/// .SelectMany(CardColors).Distinct()`. `face_down` is the engine's `IsFlipped`
/// analog (`<Training>` flips sources face-down). The top card is excluded
/// (`rev().skip(1)`) — it is not a digivolution *source*.
pub fn non_flipped_source_colors(
    perm: &Permanent,
    data: &[crate::card_data::CardData],
) -> Vec<crate::enums::CardColor> {
    let mut seen: u8 = 0;
    let mut out = Vec::new();
    for source in perm.card_sources.iter().rev().skip(1) {
        if source.face_down {
            continue;
        }
        for color in source.colors(data) {
            let bit = 1u8 << (*color as u8);
            if seen & bit == 0 {
                seen |= bit;
                out.push(*color);
            }
        }
    }
    out
}

/// The count of `non_flipped_source_colors` — the branch-gating
/// `DistinctColorsCount` for EX9-074 Kimeramon (<=5 = single-target Branch A,
/// >=6 = per-color Branch B). Shares the exact extraction above.
pub fn distinct_non_flipped_source_color_count(
    perm: &Permanent,
    data: &[crate::card_data::CardData],
) -> i32 {
    non_flipped_source_colors(perm, data).len() as i32
}

fn source_stack_count(
    target_name: &str,
    filter: Option<&CompiledPredicate>,
    ctx: &EffectReadContext<'_>,
    fallback_target: PermanentHandle,
    bindings: Option<&Bindings>,
) -> i32 {
    let Some(target) = resolve_formula_target(target_name, ctx, fallback_target, bindings) else {
        return 0;
    };
    let Some(perm) = target_permanent_read(ctx, target) else {
        return 0;
    };
    perm.card_sources
        .iter()
        .rev()
        .skip(1)
        .filter(|source| {
            filter.is_none_or(|filter| {
                eval_predicate_with_bindings(
                    filter,
                    ctx,
                    PredicateSubject::Card(source.handle()),
                    bindings,
                )
            })
        })
        .count() as i32
}

fn source_stack_dp_sum(
    target_name: &str,
    filter: Option<&CompiledPredicate>,
    ctx: &EffectReadContext<'_>,
    fallback_target: PermanentHandle,
    bindings: Option<&Bindings>,
) -> i32 {
    let Some(target) = resolve_formula_target(target_name, ctx, fallback_target, bindings) else {
        return 0;
    };
    let Some(perm) = target_permanent_read(ctx, target) else {
        return 0;
    };
    perm.card_sources
        .iter()
        .rev()
        .skip(1)
        .filter(|source| {
            filter.is_none_or(|filter| {
                eval_predicate_with_bindings(
                    filter,
                    ctx,
                    PredicateSubject::Card(source.handle()),
                    bindings,
                )
            })
        })
        .filter_map(|source| source.dp(ctx.card_data()))
        .sum()
}

fn binding_play_cost(ctx: &EffectContext<'_>, name: &str, bindings: Option<&Bindings>) -> i32 {
    let Some(bindings) = bindings else {
        return 0;
    };
    if let Some(card) = bindings.get_card(name) {
        return ctx
            .game
            .card_data_for_handle(card)
            .map(|data| i32::from(data.play_cost))
            .unwrap_or(0);
    }
    // A `select_union_zone` pick (hand / trash / material) — the card handle
    // is zone-independent, so this stays readable after the card was played
    // (EX13-035 KingEtemon: "up to 6 total play cost" across 2 union picks).
    // G-FORMULA-BINDING-PLAY-COST-UNION.
    if let Some((card, _, _)) = bindings.get_union_card(name) {
        return ctx
            .game
            .card_data_for_handle(card)
            .map(|data| i32::from(data.play_cost))
            .unwrap_or(0);
    }
    if let Some(handle) = bindings.get_permanent(name) {
        return target_permanent(ctx, handle)
            .and_then(|perm| ctx.game.card_data_for_handle(perm.top_card().handle()))
            .map(|data| i32::from(data.play_cost))
            .unwrap_or(0);
    }
    if let Some((player, index)) = bindings.get_hand_index_with_player(name) {
        let index = match bindings.resolve_pinned_hand_index(name, &ctx.game.player(player).hand) {
            Some(Some(i)) => i,
            Some(None) => return 0,
            None => index,
        };
        return ctx
            .game
            .player(player)
            .hand
            .get(index as usize)
            .and_then(|card| ctx.game.card_data_for_handle(card.handle()))
            .map(|data| i32::from(data.play_cost))
            .unwrap_or(0);
    }
    if let Some((player, index)) = bindings.get_trash_index_with_player(name) {
        let trash = &ctx.game.player(player).trash;
        let index = match bindings.resolve_pinned_trash_index(name, trash) {
            Some(Some(i)) => i,
            Some(None) => return 0,
            None => index,
        };
        return ctx
            .game
            .player(player)
            .trash
            .get(index as usize)
            .and_then(|card| ctx.game.card_data_for_handle(card.handle()))
            .map(|data| i32::from(data.play_cost))
            .unwrap_or(0);
    }
    0
}

fn binding_play_cost_read(
    ctx: &EffectReadContext<'_>,
    name: &str,
    bindings: Option<&Bindings>,
) -> i32 {
    let Some(bindings) = bindings else {
        return 0;
    };
    if let Some(card) = bindings.get_card(name) {
        return ctx
            .game
            .card_data_for_handle(card)
            .map(|data| i32::from(data.play_cost))
            .unwrap_or(0);
    }
    // A `select_union_zone` pick (hand / trash / material) — the card handle
    // is zone-independent, so this stays readable after the card was played
    // (EX13-035 KingEtemon: "up to 6 total play cost" across 2 union picks).
    // G-FORMULA-BINDING-PLAY-COST-UNION.
    if let Some((card, _, _)) = bindings.get_union_card(name) {
        return ctx
            .game
            .card_data_for_handle(card)
            .map(|data| i32::from(data.play_cost))
            .unwrap_or(0);
    }
    if let Some(handle) = bindings.get_permanent(name) {
        return target_permanent_read(ctx, handle)
            .and_then(|perm| ctx.game.card_data_for_handle(perm.top_card().handle()))
            .map(|data| i32::from(data.play_cost))
            .unwrap_or(0);
    }
    if let Some((player, index)) = bindings.get_hand_index_with_player(name) {
        let index = match bindings.resolve_pinned_hand_index(name, &ctx.game.player(player).hand) {
            Some(Some(i)) => i,
            Some(None) => return 0,
            None => index,
        };
        return ctx
            .game
            .player(player)
            .hand
            .get(index as usize)
            .and_then(|card| ctx.game.card_data_for_handle(card.handle()))
            .map(|data| i32::from(data.play_cost))
            .unwrap_or(0);
    }
    if let Some((player, index)) = bindings.get_trash_index_with_player(name) {
        let trash = &ctx.game.player(player).trash;
        let index = match bindings.resolve_pinned_trash_index(name, trash) {
            Some(Some(i)) => i,
            Some(None) => return 0,
            None => index,
        };
        return ctx
            .game
            .player(player)
            .trash
            .get(index as usize)
            .and_then(|card| ctx.game.card_data_for_handle(card.handle()))
            .map(|data| i32::from(data.play_cost))
            .unwrap_or(0);
    }
    0
}

fn resolve_formula_target(
    target_name: &str,
    ctx: &EffectReadContext<'_>,
    fallback_target: PermanentHandle,
    bindings: Option<&Bindings>,
) -> Option<PermanentHandle> {
    match target_name {
        "self" | "target" => Some(fallback_target),
        "source" => ctx.source_permanent,
        name => bindings.and_then(|b| b.get_permanent(name)),
    }
}

fn players_for_ref(of: CompiledPlayerRef, ctx: &EffectContext<'_>) -> Vec<PlayerId> {
    match of {
        CompiledPlayerRef::You => vec![ctx.player],
        CompiledPlayerRef::Opponent => vec![ctx.opponent_id()],
        CompiledPlayerRef::Active => vec![ctx.game.turn_player()],
        CompiledPlayerRef::Any => (0..ctx.game.players.len() as PlayerId).collect(),
    }
}

fn players_for_ref_read(of: CompiledPlayerRef, ctx: &EffectReadContext<'_>) -> Vec<PlayerId> {
    match of {
        CompiledPlayerRef::You => vec![ctx.player],
        CompiledPlayerRef::Opponent => vec![ctx.opponent_id()],
        CompiledPlayerRef::Active => vec![ctx.game.turn_player()],
        CompiledPlayerRef::Any => (0..ctx.game.players.len() as PlayerId).collect(),
    }
}

/// A single player's memory-gauge value as a signed scalar ("MemoryForPlayer").
/// `game.memory` is stored from the turn player's perspective, so a player's
/// signed memory is the gauge when it is their turn and the negated gauge
/// otherwise (matches the `own_memory_lte`/`_gte` predicate reading in
/// `dsl_cards::predicate`). When `of` is `Opponent`, the value is clamped at 0
/// per DCGO `Math.Max(0, Enemy.MemoryForPlayer)` (BT25-086). For `You` /
/// `Active` / `Any` the signed value is returned unclamped (a player can hold
/// negative signed memory). G-DSL-FORMULA-PLAYER-MEMORY.
fn player_memory_value(
    game: &crate::game::Game,
    of: CompiledPlayerRef,
    controller: PlayerId,
) -> i32 {
    let players = match of {
        CompiledPlayerRef::You => vec![controller],
        CompiledPlayerRef::Opponent => vec![game.next_clockwise(controller)],
        CompiledPlayerRef::Active => vec![game.turn_player()],
        CompiledPlayerRef::Any => (0..game.players.len() as PlayerId).collect(),
    };
    let clamp = matches!(of, CompiledPlayerRef::Opponent);
    players
        .into_iter()
        .map(|player| {
            let signed = if game.turn_player() == player {
                game.memory as i32
            } else {
                -(game.memory as i32)
            };
            if clamp {
                signed.max(0)
            } else {
                signed
            }
        })
        .sum()
}

fn shared_trash_count(ctx: &EffectContext<'_>) -> i32 {
    ctx.game
        .players
        .iter()
        .map(|player| player.trash.len() as i32)
        .sum()
}

fn shared_trash_count_read(ctx: &EffectReadContext<'_>) -> i32 {
    ctx.game
        .players
        .iter()
        .map(|player| player.trash.len() as i32)
        .sum()
}

fn bucket_count(count: i32, bucket: Option<u32>) -> i32 {
    match bucket {
        Some(0) => 0,
        Some(bucket) => count.div_euclid(bucket as i32),
        None => count,
    }
}

fn count_zone(
    zone: CompiledZone,
    player: PlayerId,
    ctx: &EffectContext<'_>,
    filter: Option<&CompiledPredicate>,
    bindings: Option<&Bindings>,
) -> i32 {
    if filter.is_some() {
        let read = ctx.as_read();
        return count_zone_filtered_read(zone, player, &read, filter, bindings);
    }
    let player_state = ctx.game.player(player);
    let count = match zone {
        CompiledZone::Hand => player_state.hand.len(),
        CompiledZone::Deck => player_state.deck.len(),
        CompiledZone::Trash => player_state.trash.len(),
        CompiledZone::BattleArea => player_state.battle_area.len(),
        CompiledZone::Security => player_state.security.len(),
        CompiledZone::Breeding => usize::from(player_state.breeding_area.is_some()),
        CompiledZone::DigiEggDeck => player_state.digitama_deck.len(),
        CompiledZone::Reveal => ctx
            .game
            .revealed_cards
            .iter()
            .filter(|card| card.owner == player)
            .count(),
        CompiledZone::Material => {
            let battle_materials = player_state
                .battle_area
                .iter()
                .map(|perm| perm.card_sources.len().saturating_sub(1))
                .sum::<usize>();
            let breeding_materials = player_state
                .breeding_area
                .as_ref()
                .map(|perm| perm.card_sources.len().saturating_sub(1))
                .unwrap_or(0);
            battle_materials + breeding_materials
        }
    };
    count as i32
}

fn count_zone_read(
    zone: CompiledZone,
    player: PlayerId,
    ctx: &EffectReadContext<'_>,
    filter: Option<&CompiledPredicate>,
    bindings: Option<&Bindings>,
) -> i32 {
    if filter.is_some() {
        return count_zone_filtered_read(zone, player, ctx, filter, bindings);
    }
    let player_state = ctx.game.player(player);
    let count = match zone {
        CompiledZone::Hand => player_state.hand.len(),
        CompiledZone::Deck => player_state.deck.len(),
        CompiledZone::Trash => player_state.trash.len(),
        CompiledZone::BattleArea => player_state.battle_area.len(),
        CompiledZone::Security => player_state.security.len(),
        CompiledZone::Breeding => usize::from(player_state.breeding_area.is_some()),
        CompiledZone::DigiEggDeck => player_state.digitama_deck.len(),
        CompiledZone::Reveal => ctx
            .game
            .revealed_cards
            .iter()
            .filter(|card| card.owner == player)
            .count(),
        CompiledZone::Material => {
            let battle_materials = player_state
                .battle_area
                .iter()
                .map(|perm| perm.card_sources.len().saturating_sub(1))
                .sum::<usize>();
            let breeding_materials = player_state
                .breeding_area
                .as_ref()
                .map(|perm| perm.card_sources.len().saturating_sub(1))
                .unwrap_or(0);
            battle_materials + breeding_materials
        }
    };
    count as i32
}

pub(crate) fn distinct_colors_in_zone(
    zone: CompiledZone,
    player: PlayerId,
    ctx: &EffectReadContext<'_>,
    filter: Option<&CompiledPredicate>,
    bindings: Option<&Bindings>,
) -> Vec<CardColor> {
    let player_state = ctx.game.player(player);
    match zone {
        CompiledZone::BattleArea => player_state
            .battle_area
            .iter()
            .enumerate()
            .filter_map(|(index, perm)| {
                let handle = PermanentHandle {
                    player,
                    index: index as u8,
                };
                if filter.is_some_and(|filter| {
                    !eval_predicate_with_bindings(
                        filter,
                        ctx,
                        PredicateSubject::Permanent(handle),
                        bindings,
                    )
                }) {
                    return None;
                }
                // Rules colors (synthesized identity: printed top card after
                // `ChangeBaseCardColor` / `AddColor`) — DCGO
                // `TopCard.CardColors`, which `ChangeCardColorClass` mutates.
                // "your Digimon and Tamers' colors" counts a gained color
                // (EX13-077 "gains all colors in its digivolution cards").
                Some(perm.colors_for_rules(ctx.card_data(), &ctx.game.modifiers, handle))
            })
            .flatten()
            .collect(),
        CompiledZone::Breeding => player_state
            .breeding_area
            .as_ref()
            .filter(|_| {
                filter.is_none_or(|filter| {
                    eval_predicate_with_bindings(
                        filter,
                        ctx,
                        PredicateSubject::BreedingPermanent(player),
                        bindings,
                    )
                })
            })
            .map(|perm| perm.top_card().colors(ctx.card_data()).to_vec())
            .unwrap_or_default(),
        CompiledZone::Hand => distinct_colors_from_cards(&player_state.hand, filter, ctx, bindings),
        CompiledZone::Deck => distinct_colors_from_cards(&player_state.deck, filter, ctx, bindings),
        CompiledZone::Trash => {
            distinct_colors_from_cards(&player_state.trash, filter, ctx, bindings)
        }
        CompiledZone::Security => {
            distinct_colors_from_cards(&player_state.security, filter, ctx, bindings)
        }
        CompiledZone::DigiEggDeck => {
            distinct_colors_from_cards(&player_state.digitama_deck, filter, ctx, bindings)
        }
        CompiledZone::Reveal => ctx
            .game
            .revealed_cards
            .iter()
            .filter(|card| card.owner == player)
            .filter(|card| {
                filter.is_none_or(|filter| {
                    eval_predicate_with_bindings(
                        filter,
                        ctx,
                        PredicateSubject::RevealedCard(card.handle()),
                        bindings,
                    )
                })
            })
            .flat_map(|card| card.colors(ctx.card_data()).to_vec())
            .collect(),
        CompiledZone::Material => player_state
            .battle_area
            .iter()
            .chain(player_state.breeding_area.iter())
            .flat_map(|perm| perm.card_sources.iter().rev().skip(1))
            .filter(|source| {
                filter.is_none_or(|filter| {
                    eval_predicate_with_bindings(
                        filter,
                        ctx,
                        PredicateSubject::Card(source.handle()),
                        bindings,
                    )
                })
            })
            .flat_map(|source| source.colors(ctx.card_data()).to_vec())
            .collect(),
    }
}

/// G-DSL-FORMULA-DISTINCT-NAMES-COUNT — every card name contributed by the
/// cards / permanents in `zone` for `player` that satisfy `filter` (duplicates
/// included; the caller de-duplicates). Battle-area permanents contribute
/// their synth-identity `card_names` — the same normalisation the
/// Maximum number of cards/permanents that can be assigned pairwise distinct
/// names when each item may contribute AT MOST ONE of its names (matching DCGO
/// `Combinations.GetUniqueNameCardCount` and Bandai's "cards with different
/// names" ruling: a single multi-name card such as `AD1-020` with
/// `also_treated_as` can never count as more than 1 distinct-named card).
pub(crate) fn max_distinct_name_matching(card_name_sets: &[Vec<String>]) -> usize {
    if card_name_sets.is_empty() {
        return 0;
    }
    // Map each distinct name string to a compact right-hand vertex id.
    let mut name_to_id: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    let mut adj: Vec<Vec<usize>> = Vec::with_capacity(card_name_sets.len());
    for names in card_name_sets {
        let mut row: Vec<usize> = Vec::with_capacity(names.len());
        for name in names {
            let next_id = name_to_id.len();
            let id = *name_to_id.entry(name.as_str()).or_insert(next_id);
            if !row.contains(&id) {
                row.push(id);
            }
        }
        adj.push(row);
    }
    // Kuhn's augmenting-path bipartite matching.
    fn try_match(
        u: usize,
        adj: &[Vec<usize>],
        visited: &mut [bool],
        match_right: &mut [Option<usize>],
    ) -> bool {
        for &v in &adj[u] {
            if visited[v] {
                continue;
            }
            visited[v] = true;
            if match_right[v].is_none()
                || try_match(match_right[v].unwrap(), adj, visited, match_right)
            {
                match_right[v] = Some(u);
                return true;
            }
        }
        false
    }
    let num_names = name_to_id.len();
    let mut match_right: Vec<Option<usize>> = vec![None; num_names];
    let mut matched = 0usize;
    for u in 0..adj.len() {
        if adj[u].is_empty() {
            continue;
        }
        let mut visited = vec![false; num_names];
        if try_match(u, &adj, &mut visited, &mut match_right) {
            matched += 1;
        }
    }
    matched
}

/// Per-item name lists for `zone` — each entry is one permanent/card's set of
/// names (including `also_treated_as` / `ChangeBaseCardName` overlays), fed
/// into [`max_distinct_name_matching`] so every item counts at most once.
fn distinct_name_sets_in_zone(
    zone: CompiledZone,
    player: PlayerId,
    ctx: &EffectReadContext<'_>,
    filter: Option<&CompiledPredicate>,
    bindings: Option<&Bindings>,
) -> Vec<Vec<String>> {
    let player_state = ctx.game.player(player);
    match zone {
        CompiledZone::BattleArea => player_state
            .battle_area
            .iter()
            .enumerate()
            .filter_map(|(index, perm)| {
                let handle = PermanentHandle {
                    player,
                    index: index as u8,
                };
                if filter.is_some_and(|filter| {
                    !eval_predicate_with_bindings(
                        filter,
                        ctx,
                        PredicateSubject::Permanent(handle),
                        bindings,
                    )
                }) {
                    return None;
                }
                Some(
                    perm.synth_identity(ctx.card_data(), &ctx.game.modifiers, handle)
                        .card_names,
                )
            })
            .collect(),
        CompiledZone::Breeding => player_state
            .breeding_area
            .as_ref()
            .filter(|_| {
                filter.is_none_or(|filter| {
                    eval_predicate_with_bindings(
                        filter,
                        ctx,
                        PredicateSubject::BreedingPermanent(player),
                        bindings,
                    )
                })
            })
            .map(|perm| {
                vec![perm
                    .top_card()
                    .card_names(ctx.card_data())
                    .into_iter()
                    .map(str::to_string)
                    .collect()]
            })
            .unwrap_or_default(),
        CompiledZone::Hand => {
            distinct_name_sets_from_cards(&player_state.hand, filter, ctx, bindings)
        }
        CompiledZone::Deck => {
            distinct_name_sets_from_cards(&player_state.deck, filter, ctx, bindings)
        }
        CompiledZone::Trash => {
            distinct_name_sets_from_cards(&player_state.trash, filter, ctx, bindings)
        }
        CompiledZone::Security => {
            distinct_name_sets_from_cards(&player_state.security, filter, ctx, bindings)
        }
        CompiledZone::DigiEggDeck => {
            distinct_name_sets_from_cards(&player_state.digitama_deck, filter, ctx, bindings)
        }
        CompiledZone::Reveal => ctx
            .game
            .revealed_cards
            .iter()
            .filter(|card| card.owner == player)
            .filter(|card| {
                filter.is_none_or(|filter| {
                    eval_predicate_with_bindings(
                        filter,
                        ctx,
                        PredicateSubject::RevealedCard(card.handle()),
                        bindings,
                    )
                })
            })
            .map(|card| {
                card.card_names(ctx.card_data())
                    .into_iter()
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .collect(),
        CompiledZone::Material => player_state
            .battle_area
            .iter()
            .chain(player_state.breeding_area.iter())
            .flat_map(|perm| perm.card_sources.iter().rev().skip(1))
            .filter(|source| {
                filter.is_none_or(|filter| {
                    eval_predicate_with_bindings(
                        filter,
                        ctx,
                        PredicateSubject::Card(source.handle()),
                        bindings,
                    )
                })
            })
            .map(|source| {
                source
                    .card_names(ctx.card_data())
                    .into_iter()
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .collect(),
    }
}

fn distinct_name_sets_from_cards(
    cards: &[crate::card_source::CardSource],
    filter: Option<&CompiledPredicate>,
    ctx: &EffectReadContext<'_>,
    bindings: Option<&Bindings>,
) -> Vec<Vec<String>> {
    cards
        .iter()
        .filter(|source| {
            filter.is_none_or(|filter| {
                eval_predicate_with_bindings(
                    filter,
                    ctx,
                    PredicateSubject::Card(source.handle()),
                    bindings,
                )
            })
        })
        .map(|source| {
            source
                .card_names(ctx.card_data())
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .collect()
}

fn distinct_colors_from_cards(
    cards: &[crate::card_source::CardSource],
    filter: Option<&CompiledPredicate>,
    ctx: &EffectReadContext<'_>,
    bindings: Option<&Bindings>,
) -> Vec<CardColor> {
    cards
        .iter()
        .filter(|source| {
            filter.is_none_or(|filter| {
                eval_predicate_with_bindings(
                    filter,
                    ctx,
                    PredicateSubject::Card(source.handle()),
                    bindings,
                )
            })
        })
        .flat_map(|source| source.colors(ctx.card_data()).to_vec())
        .collect()
}

fn count_zone_filtered_read(
    zone: CompiledZone,
    player: PlayerId,
    ctx: &EffectReadContext<'_>,
    filter: Option<&CompiledPredicate>,
    bindings: Option<&Bindings>,
) -> i32 {
    let Some(filter) = filter else {
        return 0;
    };
    let player_state = ctx.game.player(player);
    match zone {
        CompiledZone::BattleArea => player_state
            .battle_area
            .iter()
            .enumerate()
            .filter(|(index, _)| {
                let handle = PermanentHandle {
                    player,
                    index: *index as u8,
                };
                eval_predicate_with_bindings(
                    filter,
                    ctx,
                    PredicateSubject::Permanent(handle),
                    bindings,
                )
            })
            .count() as i32,
        CompiledZone::Breeding => player_state.breeding_area.as_ref().is_some_and(|_| {
            eval_predicate_with_bindings(
                filter,
                ctx,
                PredicateSubject::BreedingPermanent(player),
                bindings,
            )
        }) as i32,
        CompiledZone::Hand => {
            count_card_sources_filtered(&player_state.hand, filter, ctx, bindings)
        }
        CompiledZone::Deck => {
            count_card_sources_filtered(&player_state.deck, filter, ctx, bindings)
        }
        CompiledZone::Trash => {
            count_card_sources_filtered(&player_state.trash, filter, ctx, bindings)
        }
        CompiledZone::Security => {
            count_card_sources_filtered(&player_state.security, filter, ctx, bindings)
        }
        CompiledZone::DigiEggDeck => {
            count_card_sources_filtered(&player_state.digitama_deck, filter, ctx, bindings)
        }
        CompiledZone::Reveal => ctx
            .game
            .revealed_cards
            .iter()
            .filter(|card| card.owner == player)
            .filter(|card| {
                eval_predicate_with_bindings(
                    filter,
                    ctx,
                    PredicateSubject::RevealedCard(card.handle()),
                    bindings,
                )
            })
            .count() as i32,
        CompiledZone::Material => {
            let battle = player_state
                .battle_area
                .iter()
                .flat_map(|perm| perm.card_sources.iter().rev().skip(1))
                .filter(|source| card_source_matches(source.handle(), filter, ctx, bindings))
                .count();
            let breeding = player_state
                .breeding_area
                .as_ref()
                .map(|perm| {
                    perm.card_sources
                        .iter()
                        .rev()
                        .skip(1)
                        .filter(|source| {
                            card_source_matches(source.handle(), filter, ctx, bindings)
                        })
                        .count()
                })
                .unwrap_or(0);
            (battle + breeding) as i32
        }
    }
}

fn count_card_sources_filtered(
    cards: &[crate::card_source::CardSource],
    filter: &CompiledPredicate,
    ctx: &EffectReadContext<'_>,
    bindings: Option<&Bindings>,
) -> i32 {
    cards
        .iter()
        .filter(|source| card_source_matches(source.handle(), filter, ctx, bindings))
        .count() as i32
}

fn card_source_matches(
    card: CardHandle,
    filter: &CompiledPredicate,
    ctx: &EffectReadContext<'_>,
    bindings: Option<&Bindings>,
) -> bool {
    eval_card_zone_filter(filter, ctx, card, bindings)
}

fn eval_card_zone_filter(
    pred: &CompiledPredicate,
    ctx: &EffectReadContext<'_>,
    card: CardHandle,
    bindings: Option<&Bindings>,
) -> bool {
    if predicate_has_card_zone_unsupported_leaf(pred) {
        return false;
    }

    let mut leaf = pred.clone();
    leaf.all_of.clear();
    leaf.any_of.clear();
    leaf.none_of.clear();
    leaf.not = None;
    if !eval_predicate_with_bindings(&leaf, ctx, PredicateSubject::Card(card), bindings) {
        return false;
    }
    if !pred
        .all_of
        .iter()
        .all(|child| eval_card_zone_filter(child, ctx, card, bindings))
    {
        return false;
    }
    if !pred.any_of.is_empty()
        && !pred
            .any_of
            .iter()
            .any(|child| eval_card_zone_filter(child, ctx, card, bindings))
    {
        return false;
    }
    if pred
        .none_of
        .iter()
        .any(|child| eval_card_zone_filter(child, ctx, card, bindings))
    {
        return false;
    }
    if pred
        .not
        .as_deref()
        .is_some_and(|child| eval_card_zone_filter(child, ctx, card, bindings))
    {
        return false;
    }
    true
}

fn predicate_has_card_zone_unsupported_leaf(pred: &CompiledPredicate) -> bool {
    let has_permanent_only_leaf = pred.dp_eq.is_some()
        || pred.dp_lte.is_some()
        || pred.dp_gte.is_some()
        || pred.level_matches_aggregate.is_some()
        || pred.stack_size_lte.is_some()
        || pred.stack_size_gte.is_some()
        || pred.materials_count_lte.is_some()
        || pred.materials_count_gte.is_some()
        || pred.source_count.is_some()
        || pred.link_card_count.is_some()
        || pred.has_inherited.is_some()
        || pred.is_suspended.is_some()
        || pred.is_unsuspended.is_some()
        || pred.can_change_orientation.is_some()
        || pred.can_unsuspend.is_some()
        || pred.owner_can_add_security.is_some()
        || pred.can_attack.is_some()
        || pred.has_refireable_effect.is_some()
        || pred.has_face_down_source.is_some()
        || pred.owner.is_some()
        || pred.other.is_some()
        || pred.of_permanent.is_some()
        || pred.source_is_tamer.is_some()
        || pred.source_is_unsuspended.is_some()
        || pred.source_name_contains.is_some()
        || pred.source_name_is.is_some()
        || pred.source_permanent_trait_has.is_some()
        || pred.is_face_down.is_some()
        || pred.is_bottom_source.is_some()
        || pred.host_kind_is.is_some()
        || pred.in_breeding.is_some()
        || pred.on_field.is_some()
        || pred.dna_origin.is_some()
        || pred.has_alt_path.is_some()
        || pred.materials_count_matches_aggregate.is_some();
    has_permanent_only_leaf
}

fn evaluate_aggregate(
    sel: CompiledAggregateSelector,
    scope: CompiledPlayerRef,
    ctx: &EffectContext<'_>,
) -> i32 {
    use CompiledAggregateSelector as A;
    let values = players_for_ref(scope, ctx).into_iter().flat_map(|player| {
        let len = ctx.game.player(player).battle_area.len();
        (0..len).filter_map(move |index| aggregate_value(sel, player, index, ctx))
    });

    match sel {
        A::LowestDp | A::LowestLevel | A::LowestPlayCost | A::FewestMaterials => {
            values.min().unwrap_or(0)
        }
        A::HighestDp | A::HighestLevel | A::HighestPlayCost => values.max().unwrap_or(0),
    }
}

fn evaluate_aggregate_read(
    sel: CompiledAggregateSelector,
    scope: CompiledPlayerRef,
    ctx: &EffectReadContext<'_>,
) -> i32 {
    use CompiledAggregateSelector as A;
    let values = players_for_ref_read(scope, ctx)
        .into_iter()
        .flat_map(|player| {
            let len = ctx.game.player(player).battle_area.len();
            (0..len).filter_map(move |index| aggregate_value_read(sel, player, index, ctx))
        });

    match sel {
        A::LowestDp | A::LowestLevel | A::LowestPlayCost | A::FewestMaterials => {
            values.min().unwrap_or(0)
        }
        A::HighestDp | A::HighestLevel | A::HighestPlayCost => values.max().unwrap_or(0),
    }
}

/// A Token permanent that prints a play cost (`TokenDef::play_cost`, e.g. the
/// Diaboromon Token's 14; DCGO `HasPlayCost`). Costless tokens store 0 and are
/// not play-cost candidates.
fn is_costed_token(
    perm: &crate::permanent::Permanent,
    card_data: &[crate::card_data::CardData],
) -> bool {
    perm.top_card().card_kind(card_data) == crate::enums::CardKind::Token
        && perm.top_card().play_cost(card_data) > 0
}

fn aggregate_value(
    sel: CompiledAggregateSelector,
    player: PlayerId,
    index: usize,
    ctx: &EffectContext<'_>,
) -> Option<i32> {
    use CompiledAggregateSelector as A;
    let handle = PermanentHandle {
        player,
        index: index as u8,
    };
    match sel {
        A::LowestDp | A::HighestDp => ctx.game.effective_dp(handle),
        A::LowestLevel | A::HighestLevel => ctx
            .game
            .player(player)
            .battle_area
            .get(index)?
            .level(&ctx.game.card_data)
            .map(i32::from),
        A::LowestPlayCost | A::HighestPlayCost => {
            // Digimon-only — DCGO `IsMinCost(.., IsDigimonOnly: true)`. A Token
            // counts only when it prints a play cost (Diaboromon 14).
            let perm = ctx.game.player(player).battle_area.get(index)?;
            if !perm.is_digimon(&ctx.game.card_data)
                && !is_costed_token(perm, &ctx.game.card_data)
            {
                return None;
            }
            Some(i32::from(perm.top_card().play_cost(&ctx.game.card_data)))
        }
        A::FewestMaterials => {
            let perm = ctx.game.player(player).battle_area.get(index)?;
            if !perm.is_digimon(&ctx.game.card_data) {
                return None;
            }
            Some(perm.card_sources.len().saturating_sub(1) as i32)
        }
    }
}

fn aggregate_value_read(
    sel: CompiledAggregateSelector,
    player: PlayerId,
    index: usize,
    ctx: &EffectReadContext<'_>,
) -> Option<i32> {
    let handle = PermanentHandle {
        player,
        index: index as u8,
    };
    let perm = ctx.game.player(player).battle_area.get(index)?;
    match sel {
        CompiledAggregateSelector::LowestDp | CompiledAggregateSelector::HighestDp => {
            ctx.game.effective_dp(handle)
        }
        CompiledAggregateSelector::LowestLevel | CompiledAggregateSelector::HighestLevel => {
            perm.level(ctx.card_data()).map(i32::from)
        }
        CompiledAggregateSelector::LowestPlayCost | CompiledAggregateSelector::HighestPlayCost => {
            // Digimon-only — DCGO `IsMinCost(.., IsDigimonOnly: true)`. A Token
            // counts only when it prints a play cost (Diaboromon 14).
            if !perm.is_digimon(ctx.card_data()) && !is_costed_token(perm, ctx.card_data()) {
                return None;
            }
            Some(i32::from(perm.top_card().play_cost(ctx.card_data())))
        }
        CompiledAggregateSelector::FewestMaterials => {
            if !perm.is_digimon(ctx.card_data()) {
                return None;
            }
            Some(perm.card_sources.len().saturating_sub(1) as i32)
        }
    }
}
