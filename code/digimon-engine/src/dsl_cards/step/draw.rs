//! Draw/trash/shuffle/hatch/trash_top_security step lowering.

use digimon_dsl::compiled::CompiledStep;

use crate::dsl_cards::bindings::Bindings;
use crate::dsl_cards::step::resolve_player;
use crate::effect_context::EffectContext;

pub fn try_run(step: &CompiledStep, ctx: &mut EffectContext<'_>, bindings: &mut Bindings) -> bool {
    match step {
        CompiledStep::Draw { of, count } => {
            let p = resolve_player(ctx, *of);
            ctx.draw(p, *count);
            true
        }
        CompiledStep::DrawFn { of, formula } => {
            // G-DSL-DRAW-FORMULA-COUNT: runtime-evaluated draw count (EX7-013
            // "draw until you have 6 in your hand" = max(6 - hand, 0)).
            // Evaluated against the effect carrier so source-relative leaves
            // read "this Digimon"; a non-positive result draws nothing.
            let p = resolve_player(ctx, *of);
            let target = ctx
                .source_permanent
                .unwrap_or(crate::permanent::PermanentHandle {
                    player: ctx.player,
                    index: 0,
                });
            let n = crate::dsl_cards::formula_eval::evaluate(formula, ctx, target).max(0) as usize;
            if n > 0 {
                ctx.draw(p, n.min(u8::MAX as usize) as u8);
            }
            true
        }
        CompiledStep::TrashFromTop {
            of,
            count,
            count_fn,
        } => {
            let p = resolve_player(ctx, *of);
            let n = match count_fn {
                None => *count as usize,
                Some(formula) => {
                    // Formula counts (BT15-102: "trash the top 2 cards …
                    // for each of this Digimon's level 6 digivolution
                    // cards") evaluate against the effect carrier so
                    // `source_stack_*` leaves read "this Digimon".
                    let target =
                        ctx.source_permanent
                            .unwrap_or(crate::permanent::PermanentHandle {
                                player: ctx.player,
                                index: 0,
                            });
                    crate::dsl_cards::formula_eval::evaluate_with_bindings(
                        formula,
                        ctx,
                        target,
                        Some(bindings),
                    )
                    .max(0) as usize
                }
            };
            ctx.trash_from_top(p, n.min(u8::MAX as usize) as u8);
            true
        }
        CompiledStep::ShuffleDeck { of } => {
            let p = resolve_player(ctx, *of);
            ctx.shuffle_deck(p);
            true
        }
        CompiledStep::ShuffleSecurity { of } => {
            let p = resolve_player(ctx, *of);
            ctx.shuffle_security(p);
            true
        }
        // G-DSL-BLIND-OPP-HAND-PLACE — blind-pick prelude (BT13-033).
        CompiledStep::ShuffleHand { of } => {
            let p = resolve_player(ctx, *of);
            ctx.shuffle_hand(p);
            true
        }
        CompiledStep::Hatch { of } => {
            let p = resolve_player(ctx, *of);
            ctx.hatch(p);
            true
        }
        CompiledStep::MoveFromBreeding { of, bind_as } => {
            let p = resolve_player(ctx, *of);
            if let Some(name) = bind_as {
                // Publish absence through parked continuation overlays; a
                // failed second move must not reuse an earlier paid result.
                bindings.clear_for_merge(name);
            }
            if let Some((captured, identity)) = ctx.move_from_breeding_with_identity(p) {
                if let Some(name) = bind_as {
                    if let Some(live) = ctx.game.resolve_digivolve_host_identity(captured.player, identity) {
                        bindings.insert_selected_permanent_with_identity(name, live, identity);
                    }
                }
            }
            true
        }
        CompiledStep::TrashTopSecurity {
            of,
            count,
            leave,
            bind_count_as,
        } => {
            let p = resolve_player(ctx, *of);
            let target = ctx
                .source_permanent
                .unwrap_or(crate::permanent::PermanentHandle {
                    player: ctx.player,
                    index: 0,
                });
            let n = if let Some(formula) = leave {
                // "so that it has N cards left" — trash from the top until
                // `leave` cards remain: `max(0, security_count - leave)`. Clamps
                // so an already-short stack trashes nothing (never underflows /
                // over-trashes). DCGO `Enemy.SecurityCards.Count - 1` with
                // `fromTop: true` (BT21-098). G-DSL-TRASH-TOP-SECURITY-LEAVE.
                let leave_n = crate::dsl_cards::formula_eval::evaluate_with_bindings(
                    formula,
                    ctx,
                    target,
                    Some(bindings),
                )
                .max(0) as usize;
                ctx.game.player(p).security.len().saturating_sub(leave_n)
            } else {
                match count {
                    None => 1,
                    Some(formula) => crate::dsl_cards::formula_eval::evaluate_with_bindings(
                        formula,
                        ctx,
                        target,
                        Some(bindings),
                    )
                    .max(0) as usize,
                }
            };
            let before = ctx.game.player(p).security.len();
            for _ in 0..n {
                if ctx.game.player(p).security.is_empty() {
                    break;
                }
                ctx.trash_top_security(p);
            }
            if let Some(name) = bind_count_as {
                // G-DSL-TRASH-TOP-SECURITY-COUNT-BINDING — cards actually
                // removed by this step (replacements may cancel some).
                let after = ctx.game.player(p).security.len();
                bindings.insert_literal(name, before.saturating_sub(after) as i64);
            }
            true
        }
        CompiledStep::TrashBottomSecurity { of } => {
            let p = resolve_player(ctx, *of);
            ctx.trash_bottom_security(p);
            true
        }
        _ => false,
    }
}
