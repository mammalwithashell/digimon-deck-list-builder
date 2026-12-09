//! Resolve `CompiledBindingRef` variants against the current effect
//! context + named bindings.

use digimon_dsl::compiled::CompiledBindingRef;

use crate::card_source::CardHandle;
use crate::dsl_cards::bindings::{BindingValue, Bindings};
use crate::effect_context::EffectContext;
use crate::enums::PlayerId;
use crate::permanent::PermanentHandle;
use crate::selection::SourceSelectionRef;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedBinding {
    Permanent(PermanentHandle),
    Card(CardHandle),
    HandIndex(PlayerId, u16),
    TrashIndex(PlayerId, u16),
    Literal(i64),
    PermanentList(Vec<PermanentHandle>),
    CardList(Vec<CardHandle>),
    SourceRefs(Vec<SourceSelectionRef>),
}

pub fn resolve_binding_ref(
    r: &CompiledBindingRef,
    ctx: &EffectContext<'_>,
    bindings: &Bindings,
) -> Option<ResolvedBinding> {
    match r {
        CompiledBindingRef::SelfRef => Some(ResolvedBinding::Card(ctx.source_card)),
        CompiledBindingRef::Source => {
            let link_key=link_source_carrier_pin_key(ctx.source_card);
            let key=if bindings.selected_identity_pin(&link_key).is_some() { link_key }
                else { source_carrier_pin_key(ctx.source_card) };
            if bindings.selected_identity_pin(&key).is_some() {
                bindings.resolve_selected_identity(ctx.game, &key).map(ResolvedBinding::Permanent)
            } else {
                resolve_source_permanent(ctx).map(ResolvedBinding::Permanent)
            }
        },
        CompiledBindingRef::TopOf(name) => {
            let ResolvedBinding::Permanent(host) =
                resolve_binding_ref(&CompiledBindingRef::Named(name.clone()), ctx, bindings)?
            else {
                return None;
            };
            let player = ctx.game.players.get(host.player as usize)?;
            let permanent = if host.index == crate::action::space::BREEDING_TARGET as u8 {
                player.breeding_area.as_ref()?
            } else {
                player.battle_area.get(host.index as usize)?
            };
            permanent.card_sources.last().map(|card| ResolvedBinding::Card(card.handle()))
        }
        CompiledBindingRef::Carrier => {
            if bindings.selected_identity_pin("carrier").is_some()
                || bindings.get_ref("carrier").is_some()
            {
                resolve_binding_ref(
                    &CompiledBindingRef::Named("carrier".to_string()),
                    ctx,
                    bindings,
                )
            } else {
                ctx.source_permanent.map(ResolvedBinding::Permanent)
            }
        }
        CompiledBindingRef::AttackTarget => {
            if bindings.selected_identity_pin("attack_target").is_some()
                || bindings.get_ref("attack_target").is_some()
            {
                resolve_binding_ref(
                    &CompiledBindingRef::Named("attack_target".to_string()),
                    ctx,
                    bindings,
                )
            } else {
                ctx.game
                    .pending_attack
                    .as_ref()
                    .and_then(|atk| match atk.effective_target {
                        crate::selection::AttackTarget::Digimon(defender) => {
                            Some(ResolvedBinding::Permanent(defender))
                        }
                        _ => None,
                    })
            }
        }
        // The permissive sibling of `Permanent(name)`: the battle-area permanent
        // that currently carries the played card, even after it was buried
        // under a digivolve (BT16-084's delayed "return it to the hand").
        CompiledBindingRef::PlayedCarrier(name) => {
            resolve_played_permanent_permissive(name, ctx, bindings)
                .map(ResolvedBinding::Permanent)
        }
        CompiledBindingRef::Named(name)
        | CompiledBindingRef::Binding(name)
        | CompiledBindingRef::Permanent(name)
        | CompiledBindingRef::OfPermanent(name) => {
            if bindings.selected_identity_pin(name).is_some() {
                // A later choice can resume after field compaction or a stack
                // change. Follow the selected permanent, and fail closed if it
                // left; another permanent in its old slot is never a substitute.
                return bindings.resolve_selected_identity(ctx.game, name)
                    .map(ResolvedBinding::Permanent);
            }
            if let Some(breeding) = bindings.get_breeding_permanent_ref(name) {
                // Compatibility for explicitly constructed unpinned bindings.
                // Runtime selectors always install a stack identity above.
                return ctx.game.player(breeding.player).breeding_area.as_ref()
                    .filter(|p| p.card_sources.iter().any(|c| c.handle() == breeding.card))
                    .map(|_| ResolvedBinding::Permanent(PermanentHandle {
                        player: breeding.player, index: crate::action::space::BREEDING_TARGET as u8,
                    }));
            }
            // PlayedPermanent bindings need engine-side identity resolution
            // (provenance token → strict top-card lookup). The strict
            // resolver `Game::resolve_token_as_battle_area_top` yields a
            // handle only when the played card is still the top of a
            // battle-area permanent; if the played card has become a
            // digivolution card, is in another zone, or has left play, the
            // resolver yields `None` and the binding silently fails to
            // resolve — matching DCGO's
            // `IsPermanentExistsOnBattleArea(selectedPermanent)` semantics.
            // See change `fix-played-binding-uses-provenance`.
            if let Some(BindingValue::PlayedPermanent { token, .. }) = bindings.get_ref(name) {
                if let Some((player, identity)) = bindings.played_identity_pin(name) {
                    let captured = ctx.game.resolve_digivolve_host_identity(player, identity)?;
                    return (ctx.game.resolve_token_as_battle_area_top(*token) == Some(captured))
                        .then_some(ResolvedBinding::Permanent(captured));
                }
                return ctx
                    .game
                    .resolve_token_as_battle_area_top(*token)
                    .map(ResolvedBinding::Permanent);
            }
            if let Some(BindingValue::HandIndex(player, _)) = bindings.get_ref(name) {
                if let Some(position) = bindings.resolve_pinned_hand_index(name, &ctx.game.player(*player).hand) {
                    return position.map(|index| ResolvedBinding::HandIndex(*player, index));
                }
            }
            // G-DSL-TRASH-INDEX-BINDING-STALE: a pinned trash pick resolves
            // by the card's identity, not the (possibly shifted) index.
            if let Some(BindingValue::TrashIndex(p, _)) = bindings.get_ref(name) {
                let p = *p;
                if let Some(pos) =
                    bindings.resolve_pinned_trash_index(name, &ctx.game.player(p).trash)
                {
                    return pos.map(|i| ResolvedBinding::TrashIndex(p, i));
                }
            }
            resolve_named(name, bindings)
        }
        CompiledBindingRef::EventTarget => {
            ctx.game.current_trigger_context.as_ref().and_then(|t| {
                if let Some(snapshot) = t.deleted_object.as_ref() {
                    return Some(ResolvedBinding::Card(snapshot.top_card));
                }
                if t.event_permanent_identity.is_some() {
                    // A departed subject is gone, even if its physical card was
                    // replayed or became part of a new DNA Digimon. Do not fall
                    // back to Card, which card-source verbs can rebind to play.
                    return t.resolve_event_permanent(ctx.game).map(ResolvedBinding::Permanent);
                }
                if let Some(handle) = t.event_permanent {
                    // Primary liveness check: top card of the event permanent
                    // must match `event_card` (the digivolving card, played card,
                    // etc.).  For `on_any_link` the trigger sets
                    // `event_permanent = host` but `event_card = linked_card`
                    // (the card that was just attached), so the host's own top
                    // card will not equal `event_card`.  Fall back to
                    // `event_host_card` (the host's top card identity) so that
                    // `target: event_target` still resolves to a `Permanent`
                    // handle rather than falling through to a bare `Card`.
                    // An absent identity is not evidence against a known stale
                    // one. Use the host when it is the only known identity,
                    // and only try the Link fallback when that identity exists.
                    // Contexts with neither identity retain the legacy live-slot
                    // behavior; they cannot override a supplied card identity.
                    if live_event_permanent(ctx, handle, t.event_card.read().or(t.event_host_card))
                        .or_else(|| {
                            t.event_host_card
                                .and_then(|card| live_event_permanent(ctx, handle, Some(card)))
                        })
                        .is_some()
                    {
                        return Some(ResolvedBinding::Permanent(handle));
                    }
                    return t.event_card.read().map(ResolvedBinding::Card);
                }

                t.target_permanent
                    .map(ResolvedBinding::Permanent)
                    .or_else(|| t.target_card.read().or(t.event_card.read()).map(ResolvedBinding::Card))
            })
        }
        CompiledBindingRef::EventCard => ctx
            .game
            .current_trigger_context
            .as_ref()
            .and_then(|t| {
                t.deleted_object
                    .as_ref()
                    .map(|snapshot| snapshot.top_card)
                    .or(t.event_card.read())
                    .or(t.target_card.read())
            })
            .map(ResolvedBinding::Card),
        // `DeckTop` is a card-source-only binding: it has no `ResolvedBinding`
        // (permanent / card-handle) form. Card-source steps resolve it
        // directly via `resolve_card_source_ref`; here it resolves to nothing.
        CompiledBindingRef::DeckTop(_) => None,
        CompiledBindingRef::SecurityTop(_) => None,
        // The controller's own breeding-area carrier (the single breeding
        // Digimon). Resolves to the `BREEDING_TARGET`-indexed sentinel handle
        // only when a breeding permanent actually exists, so `material_of`
        // scans of an empty breeding area yield no candidates (trash-only
        // union). G-UNION-TRASH-OR-BREEDING-SOURCES-PLAY.
        CompiledBindingRef::OwnBreeding => {
            ctx.game.player(ctx.player).breeding_area.as_ref().map(|_| {
                ResolvedBinding::Permanent(PermanentHandle {
                    player: ctx.player,
                    index: crate::action::space::BREEDING_TARGET as u8,
                })
            })
        }
    }
}

/// Resolve the live `PermanentHandle` carrying the effect's source card.
///
/// PUPPETS-G018 — `ctx.source_permanent` caches a `PermanentHandle { player,
/// index }`, but the index is a battle-area position that shifts whenever a
/// lower-indexed permanent leaves play (`Player::delete_permanent` does
/// `battle_area.remove(index)`). When an effect deletes one of its own
/// permanents mid-body as a cost (EX9-032 Karakurumon), the cached index can
/// point at the wrong slot — or out of range — by the time a later step
/// (`effect_initiated_digivolve { target: source }`) resolves the `Source`
/// ref.
///
/// `CardHandle` (the source card's `card_index`) is a stable identity: it is
/// allocated once at registration and never recycled. We use the cached
/// handle as a fast path when it still carries the source card, and otherwise
/// re-locate the live permanent by `card_index` via the existing
/// `ProvenanceToken` machinery (`Game::resolve_provenance_token`), which
/// scans every battle area's `card_sources` for the matching card.
fn resolve_source_permanent(ctx: &EffectContext<'_>) -> Option<PermanentHandle> {
    let cached = ctx.source_permanent?;
    if cached_handle_carries_source(ctx, cached) {
        return Some(cached);
    }
    // The cached index is stale (a mid-body delete shifted the battle area).
    // Re-locate the carrier by the source card's stable `card_index`.
    let token = crate::trigger_context::ProvenanceToken::from(ctx.source_card);
    match ctx.game.resolve_provenance_token(token) {
        Some(crate::trigger_context::EventSubject::Permanent(handle)) => Some(handle),
        // The source card is no longer in a battle-area permanent (it left
        // play entirely). Nothing live to bind — fall back to the cached
        // handle so downstream out-of-range checks reject it explicitly
        // rather than silently re-targeting some unrelated slot.
        _ => Some(cached),
    }
}

/// True when the permanent at `handle` currently contains the effect's source
/// card anywhere in its stack. Checks the whole stack (not just the top card)
/// so the identity holds even after the source carrier digivolves.
fn cached_handle_carries_source(ctx: &EffectContext<'_>, handle: PermanentHandle) -> bool {
    let player = ctx.game.player(handle.player);
    let perm = if handle.index == crate::action::space::BREEDING_TARGET as u8 {
        player.breeding_area.as_ref()
    } else {
        player.battle_area.get(handle.index as usize)
    };
    perm.is_some_and(|perm| {
        perm.card_sources
            .iter()
            .any(|source| source.handle() == ctx.source_card)
    })
}

fn live_event_permanent(
    ctx: &EffectContext<'_>,
    handle: PermanentHandle,
    expected: Option<CardHandle>,
) -> Option<PermanentHandle> {
    let card = ctx
        .game
        .player(handle.player)
        .battle_area
        .get(handle.index as usize)
        .map(|perm| perm.top_card().handle())?;
    match expected {
        Some(expected) if card != expected => None,
        _ => Some(handle),
    }
}

pub(crate) fn resolve_named(name: &str, bindings: &Bindings) -> Option<ResolvedBinding> {
    match bindings.get(name)? {
        BindingValue::Permanent(h) => Some(ResolvedBinding::Permanent(h)),
        BindingValue::Card(h) => Some(ResolvedBinding::Card(h)),
        BindingValue::HandIndex(p, i) => Some(ResolvedBinding::HandIndex(p, i)),
        BindingValue::TrashIndex(p, i) => Some(ResolvedBinding::TrashIndex(p, i)),
        BindingValue::Literal(v) => Some(ResolvedBinding::Literal(v)),
        BindingValue::PermanentList(v) => Some(ResolvedBinding::PermanentList(v)),
        BindingValue::CardList(v) => Some(ResolvedBinding::CardList(v)),
        BindingValue::SourceRefs(v) => Some(ResolvedBinding::SourceRefs(v)),
        // Surface a breeding permanent binding as a sentinel `PermanentHandle`
        // (`index = BREEDING_TARGET`). Engine APIs that accept
        // `PermanentHandle` and operate on breeding permanents already
        // recognize this sentinel (e.g. `place_as_bottom_source_observed`,
        // `effective_dp`). Consumers that mean only "battle-area permanent"
        // already filter by `h.index != BREEDING_TARGET as u8`. This unblocks
        // `place_as_bottom_source: { target: <breeding-binding> }`.
        BindingValue::BreedingPermanentRef(r) => {
            Some(ResolvedBinding::Permanent(PermanentHandle {
                player: r.player,
                index: crate::action::space::BREEDING_TARGET as u8,
            }))
        }
        // A union-zone pick surfaces to generic handle-consuming steps as a
        // plain `Card` (just the handle). `play_union_bound_free` reads the
        // binding directly via `Bindings::get_union_card` when it needs the
        // origin zone — the origin is intentionally not modeled in
        // `ResolvedBinding`, which has no zone-tagged card variant.
        BindingValue::UnionCard { card, .. } => Some(ResolvedBinding::Card(card)),
        // PlayedPermanent requires engine-side resolution via
        // `Game::resolve_token_as_battle_area_top`, which is performed
        // upstream in `resolve_binding_ref`. Reaching this arm here means a
        // caller invoked `resolve_named` directly (without an
        // `EffectContext`) — yield `None` so the binding is silently treated
        // as unresolved. Production code paths route through
        // `resolve_binding_ref`, which intercepts before this fallback.
        BindingValue::PlayedPermanent { .. } => None,
    }
}

/// Permissive resolver for a `bind_as` produced by a play verb. Maps a
/// [`BindingValue::PlayedPermanent`] to whichever battle-area permanent
/// currently *contains* the played card in its `card_sources` — top card OR
/// digivolution card. A plain [`BindingValue::Permanent`] returns the bound
/// handle unchanged. Other binding kinds yield `None`.
///
/// This is the right resolver for verbs that follow "delete the Digimon I
/// played" / "delete that token" semantics (EX11-022 Karakurumon, EX11-061
/// Mirai Kinosaki, P-165 ShoeShoemon — all via
/// `schedule_delete_played_at_turn_end`). After a digivolve buries the
/// played card under a new top, the carrier (now wrapping the played card
/// as a digivolution card) is still the rules-correct deletion target per
/// DCGO's `ScheduledProvenanceDeletion` precedent.
///
/// For verbs with the stricter "return *it*" semantics (Davis & Ken
/// BT16-085's `return_to_hand` on the played Veemon), route through
/// `resolve_binding_ref` instead — that resolver fizzles once the played
/// card is no longer a battle-area top.
pub fn resolve_played_permanent_permissive(
    binding_name: &str,
    ctx: &EffectContext<'_>,
    bindings: &Bindings,
) -> Option<PermanentHandle> {
    match bindings.get(binding_name)? {
        BindingValue::PlayedPermanent { token, .. } => {
            if let Some((player, identity)) = bindings.played_identity_pin(binding_name) {
                let captured = ctx.game.resolve_digivolve_host_identity(player, identity)?;
                return match ctx.game.resolve_provenance_token(token) {
                    Some(crate::trigger_context::EventSubject::Permanent(h)) if h == captured => Some(h),
                    _ => None,
                };
            }
            match ctx.game.resolve_provenance_token(token) {
                Some(crate::trigger_context::EventSubject::Permanent(h)) => Some(h),
                _ => None,
            }
        }
        BindingValue::Permanent(h) => Some(h),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsl_cards::bindings::Bindings;
    use crate::permanent::PermanentHandle;

    #[test]
    fn resolves_permanent_list() {
        let mut b = Bindings::new();
        let h = PermanentHandle {
            player: 0,
            index: 0,
        };
        b.insert_permanent_list("xs", vec![h]);

        let r = resolve_named("xs", &b).expect("named binding");
        match r {
            ResolvedBinding::PermanentList(v) => assert_eq!(v, vec![h]),
            other => panic!("expected PermanentList, got {other:?}"),
        }
    }

    #[test]
    fn resolves_card_list() {
        let mut b = Bindings::new();
        let c = CardHandle(7);
        b.insert_card_list("picks", vec![c]);

        let r = resolve_named("picks", &b).expect("named binding");
        match r {
            ResolvedBinding::CardList(v) => assert_eq!(v, vec![c]),
            other => panic!("expected CardList, got {other:?}"),
        }
    }
}

/// Lexical carrier pin for a source whose top card can leave during its effect.
pub(crate) fn link_source_carrier_pin_key(card: CardHandle) -> String {
    format!("\0link_source_carrier:{}",card.0)
}

pub(crate) fn source_carrier_pin_key(card: CardHandle) -> String {
    format!("\u{0}source_carrier:{}", card.0)
}
