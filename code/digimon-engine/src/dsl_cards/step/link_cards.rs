//! Lowering for the `link_cards` DSL step (Gap 2).
//!
//! The authoring verb over the shipped `Game::link_chosen_card_into_host`
//! primitive. Drives BT25-060 Rebootmon / BT25-075 Vulcanusmon / BT25-089
//! Kazuki & Itsuki: "link 1..N [Appmon] cards from your hand / trash /
//! digivolution sources to a Digimon without paying the cost".
//!
//! ## Selection flow (faithful to DCGO `ST22_12`)
//!
//! Per pick (looping up to `count`):
//!   1. Determine which `from` zones currently hold ≥1 filter-matching card.
//!   2. If ≥2 zones qualify → install a zone-choice (`select_effect_choice`)
//!      first, exposing the choice to the RL action space; if exactly 1 → use
//!      it directly; if 0 → stop (the first mandatory `Exactly` pick with no
//!      candidate is a no-op).
//!   3. Install a single-zone card select over that zone's filtered cards
//!      (`UpTo` ⇒ declinable/PASS-able; `Exactly` ⇒ mandatory).
//!   4. For `to: own_digimon` → install an own-Digimon host select; for
//!      `to: self` → the host is the effect's own permanent.
//!   5. Attach via `ctx.link_chosen_card_into_host(host, card, source)` and
//!      loop for the next pick.
//!
//! Cost: `cost` is the per-card memory the controller pays; the cards this step
//! serves all pay 0 (free / reduced-to-0), so the cost is paid up-front before
//! the attach. The primitive itself never pays.

use std::sync::Arc;

use digimon_dsl::compiled::{
    CompiledLinkCount, CompiledLinkSourceZone, CompiledLinkTo, CompiledPredicate, CompiledStep,
};

use crate::card_source::CardHandle;
use crate::dsl_cards::bindings::Bindings;
use crate::dsl_cards::predicate::{eval_predicate_with_bindings, PredicateSubject};
use crate::dsl_cards::step::{run_steps_with_runtime, StepRuntime};
use crate::effect_context::EffectContext;
use crate::enums::LinkCardSource;
use crate::permanent::{OptionState, PermanentHandle};
use crate::selection::SourceSelectionRef;

/// Try to lower a `CompiledStep::LinkCards`. Returns `true` if it handled the
/// step (installing a selection or completing synchronously), `false` if the
/// step is not a `LinkCards`.
pub fn try_install(
    step: &CompiledStep,
    tail: &[CompiledStep],
    ctx: &mut EffectContext<'_>,
    mut bindings: Bindings,
    runtime: &StepRuntime,
) -> bool {
    let CompiledStep::LinkCards {
        from,
        filter,
        to,
        count,
        cost,
        prompt,
        bind_as,
        host_filter,
        exclude_source,
        cost_reduce,
    } = step
    else {
        return false;
    };

    let carrier_key = link_source_carrier_key(ctx.source_card);
    if bindings.selected_identity_pin(&carrier_key).is_none() {
        if let Some(host) = ctx.source_permanent {
            if let Some(identity) = ctx.game.capture_source_play_host_identity(host) {
                bindings.pin_private_link_identity(&carrier_key, host.player, identity);
            }
        }
    }

    let spec = Arc::new(LinkCardsSpec {
        from: from.clone(),
        filter: filter.clone(),
        to: *to,
        count: *count,
        cost: *cost,
        prompt: prompt.clone(),
        bind_as: bind_as.clone(),
        host_filter: host_filter.clone(),
        exclude_source: *exclude_source,
        cost_reduce: *cost_reduce,
    });

    install_pick(
        ctx,
        spec,
        0,
        Arc::new(tail.to_vec()),
        bindings,
        runtime.clone(),
    );
    true
}

fn link_source_carrier_key(card: CardHandle) -> String { crate::dsl_cards::binding_ref::link_source_carrier_pin_key(card) }
fn link_material_carrier_key(card: CardHandle) -> String { format!("\0link_material_carrier:{}", card.0) }

fn resolve_link_material(game: &crate::game::Game, bindings: &Bindings, card: CardHandle, source: LinkCardSource) -> Option<LinkCardSource> {
    let LinkCardSource::DigivolutionSource(host) = source else { return Some(source); };
    let key=link_material_carrier_key(card);
    let live=if let Some((player,identity))=bindings.selected_identity_pin(&key) {
        if player != host.player { return None; }
        game.resolve_source_play_host_identity(host,identity)?
    } else { host };
    let carrier=crate::effect_context::material_carrier_permanent(game,live)?;
    carrier.card_sources.iter().take(carrier.card_sources.len().saturating_sub(1))
        .any(|source|source.handle()==card).then_some(LinkCardSource::DigivolutionSource(live))
}

/// Immutable per-step configuration, shared across the recursive pick loop.
#[derive(Debug)]
pub(crate) struct LinkCardsSpec {
    from: Vec<CompiledLinkSourceZone>,
    filter: CompiledPredicate,
    to: CompiledLinkTo,
    count: CompiledLinkCount,
    cost: u8,
    prompt: Option<String>,
    /// Optional binding capturing the linked card(s); appended to on each real
    /// link in `attach_and_continue` (created lazily, so it stays absent after a
    /// full decline). `None` ⇒ no capture.
    bind_as: Option<String>,
    /// Optional host predicate (`to: own_digimon`) — the link card's link
    /// requirement, applied in `install_host_select` on top of the base
    /// Digimon/Standard gate. `None` ⇒ any standing own Digimon.
    host_filter: Option<CompiledPredicate>,
    /// Exclude the effect's source permanent from host candidates ("other
    /// Digimon", EX11-027).
    exclude_source: bool,
    /// `cost: { reduce: N }` — pay each card's printed link cost (after
    /// `ChangeLinkCost` deltas) minus N; unaffordable cards are not offered
    /// (DCGO `CanLink(payCost: true)` under a `GrantedReduceLinkCostClass`).
    /// `None` ⇒ pay the flat `cost`.
    cost_reduce: Option<u8>,
}

/// The memory a `cost: { reduce: N }` link of `card` pays: its printed link
/// cost (0 when it carries no link condition) after the controller's
/// `ChangeLinkCost` delta, minus N, floored at 0. BT26-007 Swipemon.
fn reduced_link_cost(
    game: &crate::game::Game,
    player: crate::enums::PlayerId,
    card: CardHandle,
    reduce: u8,
) -> u16 {
    let base = game
        .card_data_for_handle(card)
        .and_then(|d| game.effects_for_card(&d.card_id, card))
        .and_then(|effects| {
            effects.iter().find_map(|e| {
                (e.timing == crate::enums::EffectTiming::LinkCondition)
                    .then_some(e.link_cost)
                    .flatten()
            })
        })
        .unwrap_or(0);
    game.effective_link_cost(player, base)
        .saturating_sub(reduce as u16)
}

/// Per-card link gates beyond the author's `filter` (BT26 Appmon slice):
/// - `cost_reduce`: the controller must be able to pay the reduced link cost
///   (DCGO `CanLink(payCost: true)`).
/// - the card's link requirement (Q4533: an effect can't link a card without
///   `[Link]`; DCGO `CanLinkToTargetPermanent(host, ...)`), the same test the
///   §17-1-3-2-6 / -7 rule check applies (`Game::link_card_qualifies_for`):
///   for `to: self` against the effect's own permanent (`self_host`); for
///   `to: own_digimon` against at least one standing own Digimon
///   (`own_hosts`, minus the source when `exclude_source`). A host at its
///   link limit qualifies; the link replaces (§4-9-5).
#[derive(Debug, Clone, Copy)]
struct LinkGate {
    cost_reduce: Option<u8>,
    self_host: Option<PermanentHandle>,
    /// `to: own_digimon` (the controller's Digimon): the excluded source
    /// permanent, if `exclude_source`.
    own_hosts: Option<Option<PermanentHandle>>,
}

impl LinkGate {
    fn for_spec(spec: &LinkCardsSpec, source_permanent: Option<PermanentHandle>) -> Self {
        LinkGate {
            cost_reduce: spec.cost_reduce,
            self_host: matches!(spec.to, CompiledLinkTo::SelfPermanent)
                .then_some(source_permanent)
                .flatten(),
            own_hosts: matches!(spec.to, CompiledLinkTo::OwnDigimon)
                .then(|| source_permanent.filter(|_| spec.exclude_source)),
        }
    }

    fn ok(
        self,
        game: &crate::game::Game,
        player: crate::enums::PlayerId,
        card: CardHandle,
    ) -> bool {
        if let Some(n) = self.cost_reduce {
            let cost = reduced_link_cost(game, player, card, n);
            if (game.memory as i32 - cost as i32) < game.rules.memory_range.0 as i32 {
                return false;
            }
        }
        if let Some(host) = self.self_host {
            if !game.link_card_qualifies_for(host, card) {
                return false;
            }
        }
        if let Some(excluded) = self.own_hosts {
            let owner = player;
            let any = (0..game.player(owner).battle_area.len()).any(|i| {
                let host = PermanentHandle {
                    player: owner,
                    index: i as u8,
                };
                Some(host) != excluded
                    && game.player(owner).battle_area[i].option_state == OptionState::Standard
                    && game.link_card_qualifies_for(host, card)
            });
            if !any {
                return false;
            }
        }
        true
    }
}

impl LinkCardsSpec {
    /// The maximum number of picks (`Exactly(n)` and `UpTo(n)` both cap at n).
    fn max_picks(&self) -> u8 {
        match self.count {
            CompiledLinkCount::Exactly(n) | CompiledLinkCount::UpTo(n) => n,
        }
    }

    /// Whether each pick is declinable (PASS exposed). `UpTo` ⇒ yes.
    fn pick_is_optional(&self) -> bool {
        matches!(self.count, CompiledLinkCount::UpTo(_))
    }
}

// ── make-engine-cloneable: resumable-VM frame for the recursive link loop ─────
//
// One `LinkPickState` frame represents the loop paused at a single pick stage.
// Each stage's `install_*` helper installs the legacy closure select (for the
// action space + coexistence) AND parks this frame via `park_link_frame`; in a
// clone-driven (resume) resolution the closure is bypassed and
// `run_link_pick_step` decodes the resolving action for the stage and advances
// the loop, mirroring the closure callbacks exactly. The post-attach
// `install_pick(K+1)` runs inline (the closure path does the same with no
// park-guard), so a clone is faithful AT a pick prompt; a clone at a nested
// `OnLink`-observer park is closure-based non-DSL state (out of scope).

/// Frame state for the recursive link loop. All fields are `Clone`/`Debug` data
/// (the spec lives behind an `Arc`; no closures).
#[derive(Debug, Clone)]
pub(crate) struct LinkPickState {
    pub prov: crate::resume::ResumeProvenance,
    pub spec: Arc<LinkCardsSpec>,
    pub pick_index: u8,
    pub stage: LinkStage,
    pub tail: Arc<Vec<CompiledStep>>,
    pub bindings: Bindings,
    pub runtime: StepRuntime,
    pub outer_conts: Vec<crate::resume::OuterContinuation>,
    /// The trigger context active when the step parked, restored for every
    /// resumed stage so event-reading predicates (`host_filter: {
    /// is_event_host: true }` — EX10-070 "1 of those Digimon") still see the
    /// triggering event. G-DSL-ON-LINK-CARD-TRASHED-DELAY.
    pub trigger_context: Option<crate::trigger_context::TriggerContext>,
}

/// Which pick stage a `LinkPickState` is paused at (data — no closures).
#[derive(Debug, Clone)]
pub(crate) enum LinkStage {
    /// `select_effect_choice` over the eligible source zones (≥2 had a
    /// candidate). Decode: `action_id - HAND_EFFECT_START` → `eligible[idx]`.
    ZoneChoice {
        eligible: Vec<CompiledLinkSourceZone>,
    },
    /// `select_hand` / `select_trash` over the zone's filtered cards. Decode by
    /// index; optional (UpTo) ⇒ PASS runs the captured tail.
    CardSelectHandTrash { zone: CompiledLinkSourceZone },
    /// `select_own_sources(min,1)` over the digivolution-source zones. Consume
    /// the owned physical source; PASS (min=0) runs the captured tail. `restrict_to`
    /// is `Some` for `SelfSources` (the effect's own permanent).
    CardSelectSources {
        restrict_to: Option<PermanentHandle>,
    },
    /// `select_own_permanent` host pick (`to: own_digimon`), carrying the
    /// already-chosen card + its source. Decode FieldPermanent; mandatory.
    HostSelect {
        card: CardHandle,
        source: LinkCardSource,
    },
}

/// Park a `LinkPickState` frame alongside the just-installed closure selection
/// (coexistence). No-op if the install left no `pending_selection` (the stage
/// completed inline / ran the captured tail).
fn park_link_frame(
    ctx: &mut EffectContext<'_>,
    spec: Arc<LinkCardsSpec>,
    pick_index: u8,
    stage: LinkStage,
    tail: Arc<Vec<CompiledStep>>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    if ctx.game.pending_selection.is_none() {
        return;
    }
    let prov = crate::resume::ResumeProvenance {
        source_card: ctx.source_card,
        source_permanent: ctx.source_permanent,
        source_kind: ctx.source_kind,
        controller: ctx.player,
        override_pin: ctx.override_selecting_player(),
    };
    ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
        frames: vec![crate::resume::ResumeFrame::LinkPickStep(LinkPickState {
            prov,
            spec,
            pick_index,
            stage,
            tail,
            bindings,
            runtime,
            outer_conts: Vec::new(),
            trigger_context: ctx.game.current_trigger_context.clone(),
        })],
    });
}

/// Re-derive + validate the card at `idx` in the hand/trash zone (mirrors
/// `install_card_select_zone_indexed`'s `candidate_at`). `None` ⇒ stale index.
fn link_card_at_index(
    game: &crate::game::Game,
    prov: &crate::resume::ResumeProvenance,
    filter: &CompiledPredicate,
    bindings: &Bindings,
    is_trash: bool,
    idx: usize,
) -> Option<CardHandle> {
    let player = prov.controller;
    let card = if is_trash {
        game.player(player).trash.get(idx)
    } else {
        game.player(player).hand.get(idx)
    }
    .map(|c| c.handle())?;
    let read = crate::effect_context::EffectReadContext::new_with_source_kind(
        game,
        prov.source_card,
        prov.source_permanent,
        prov.source_kind,
        player,
    );
    eval_predicate_with_bindings(filter, &read, PredicateSubject::Card(card), Some(bindings))
        .then_some(card)
}

/// Revalidate the physical source resolved by the owned menu, without decoding
/// its page action as an old positional source action.
fn link_source_at(
    game: &crate::game::Game,
    prov: &crate::resume::ResumeProvenance,
    filter: &CompiledPredicate,
    bindings: &Bindings,
    restrict_to: Option<PermanentHandle>,
    source: SourceSelectionRef,
) -> Option<SourceSelectionRef> {
    if source.permanent.player != prov.controller || restrict_to.is_some_and(|only| only != source.permanent) { return None; }
    let carrier=crate::effect_context::material_carrier_permanent(game,source.permanent)?;
    if source.source_index >= carrier.card_sources.len().saturating_sub(1)
        || carrier.card_sources.get(source.source_index)?.handle() != source.card { return None; }
    let read = crate::effect_context::EffectReadContext::new_with_source_kind(
        game,prov.source_card,prov.source_permanent,prov.source_kind,prov.controller);
    eval_predicate_with_bindings(filter,&read,PredicateSubject::Card(source.card),Some(bindings)).then_some(source)
}

/// Drive one resolution of a parked `LinkPickState` (resumable VM). Decodes the
/// action for the frame's stage and advances the loop, mirroring the closure
/// callbacks; then runs any composed outer continuations.
pub(crate) fn run_link_pick_step(
    game: &mut crate::game::Game,
    state: LinkPickState,
    action_id: u16,
    is_pass: bool,
) {
    use crate::action::space::{
        ATTACK_START, HAND_EFFECT_START, PLAY_HAND_START, TARGETS_PER_ATTACKER, TRASH_EFFECT_START,
    };

    let LinkPickState {
        mut prov,
        spec,
        pick_index,
        stage,
        tail,
        bindings,
        runtime,
        outer_conts,
        trigger_context,
    } = state;
    let carrier_key=link_source_carrier_key(prov.source_card);
    if bindings.selected_identity_pin(&carrier_key).is_some() {
        prov.source_permanent=bindings.resolve_selected_identity(game,&carrier_key);
    }
    let previous_trigger_context =
        std::mem::replace(&mut game.current_trigger_context, trigger_context);

    // What the resolved action advances the loop to. Computed with immutable
    // reads first so the mutable EffectContext can be built afterward.
    enum Advance {
        ZoneTo(CompiledLinkSourceZone),
        CardChosen(CardHandle, LinkCardSource),
        Host(PermanentHandle, CardHandle, LinkCardSource),
        RunTail,
        /// Stale/invalid action — mirror the closure callbacks' early return.
        Nothing,
    }

    let advance = match &stage {
        LinkStage::ZoneChoice { eligible } => {
            let choice = action_id.saturating_sub(HAND_EFFECT_START) as usize;
            match eligible.get(choice).copied() {
                Some(zone) => Advance::ZoneTo(zone),
                None => Advance::Nothing,
            }
        }
        LinkStage::CardSelectHandTrash { zone } => {
            if is_pass {
                Advance::RunTail
            } else {
                let is_trash = matches!(zone, CompiledLinkSourceZone::Trash);
                let idx = if is_trash {
                    action_id.saturating_sub(TRASH_EFFECT_START) as usize
                } else {
                    action_id.saturating_sub(PLAY_HAND_START) as usize
                };
                match link_card_at_index(game, &prov, &spec.filter, &bindings, is_trash, idx)
                    .filter(|c| {
                        LinkGate::for_spec(&spec, prov.source_permanent).ok(
                            game,
                            prov.controller,
                            *c,
                        )
                    }) {
                    Some(card) => {
                        let source = if is_trash {
                            LinkCardSource::Trash(prov.controller)
                        } else {
                            LinkCardSource::Hand(prov.controller)
                        };
                        Advance::CardChosen(card, source)
                    }
                    None => Advance::Nothing,
                }
            }
        }
        LinkStage::CardSelectSources { restrict_to } => {
            if is_pass {
                Advance::RunTail
            } else {
                let selected = game.resolved_card_choice.take().and_then(|choice|choice.source_ref());
                // SelfSources candidates were pinned under the original carrier.
                // Its resolved identity is authoritative after board compaction.
                let live_restriction = if restrict_to.is_some() {
                    prov.source_permanent
                } else { None };
                match selected.and_then(|source|link_source_at(
                    game,
                    &prov,
                    &spec.filter,
                    &bindings,
                    live_restriction,
                    source,
                ))
                .filter(|s| {
                    LinkGate::for_spec(&spec, prov.source_permanent).ok(
                        game,
                        prov.controller,
                        s.card,
                    )
                }) {
                    Some(sref) => Advance::CardChosen(
                        sref.card,
                        LinkCardSource::DigivolutionSource(sref.permanent),
                    ),
                    None => Advance::Nothing,
                }
            }
        }
        LinkStage::HostSelect { card, source } => {
            let offset = action_id.saturating_sub(ATTACK_START);
            let index = (offset % TARGETS_PER_ATTACKER) as u8;
            Advance::Host(
                PermanentHandle {
                    player: prov.controller,
                    index,
                },
                *card,
                *source,
            )
        }
    };

    {
        let mut ctx = EffectContext::new_with_source_kind_and_override(
            game,
            prov.source_card,
            prov.source_permanent,
            prov.source_kind,
            prov.controller,
            prov.override_pin,
        );
        match advance {
            Advance::ZoneTo(zone) => {
                install_card_select(&mut ctx, spec, pick_index, zone, tail, bindings, runtime);
            }
            Advance::CardChosen(card, source) => {
                after_card_chosen(
                    &mut ctx, spec, pick_index, card, source, tail, bindings, runtime,
                );
            }
            Advance::Host(host, card, source) => {
                attach_and_continue(
                    &mut ctx, spec, pick_index, host, card, source, tail, bindings, runtime,
                );
            }
            Advance::RunTail => run_captured_tail(&mut ctx, &tail, bindings, &runtime),
            Advance::Nothing => {}
        }
    }
    game.current_trigger_context = previous_trigger_context;

    crate::dsl_cards::step::selections::run_outer_conts(game, outer_conts);
}

/// Whether a single source zone currently holds ≥1 filter-matching card.
/// Drives the per-pick eligibility / zone-choice decision; the actual card
/// identity is re-derived inside the card-select install.
fn zone_has_candidate(
    ctx: &EffectContext<'_>,
    zone: CompiledLinkSourceZone,
    filter: &CompiledPredicate,
    bindings: &Bindings,
    gate: LinkGate,
) -> bool {
    let player = ctx.player;
    let read = ctx.as_read();
    let matches = |card: CardHandle| {
        eval_predicate_with_bindings(filter, &read, PredicateSubject::Card(card), Some(bindings))
            && gate.ok(ctx.game, player, card)
    };
    match zone {
        CompiledLinkSourceZone::Hand => ctx
            .game
            .player(player)
            .hand
            .iter()
            .any(|c| matches(c.handle())),
        CompiledLinkSourceZone::Trash => ctx
            .game
            .player(player)
            .trash
            .iter()
            .any(|c| matches(c.handle())),
        CompiledLinkSourceZone::SelfSources => ctx
            .source_permanent
            .is_some_and(|host| permanent_has_source_candidate(ctx, host, filter, bindings, gate)),
        CompiledLinkSourceZone::OwnDigimonSources => (0..ctx.game.player(player).battle_area.len())
            .any(|index| {
                permanent_has_source_candidate(
                    ctx,
                    PermanentHandle {
                        player,
                        index: index as u8,
                    },
                    filter,
                    bindings,
                    gate,
                )
            }),
        // Gap 3b — the in-play Option is a candidate iff it is currently held in
        // `pending_option` and owned by the controller. The filter is ignored:
        // "link this card" names the Option itself, not a filtered pool.
        CompiledLinkSourceZone::SelfOption => ctx
            .game
            .pending_option
            .as_ref()
            .is_some_and(|p| p.owner == player),
    }
}

/// Whether `perm` has a filter-matching under-source (any card BELOW the top).
fn permanent_has_source_candidate(
    ctx: &EffectContext<'_>,
    perm: PermanentHandle,
    filter: &CompiledPredicate,
    bindings: &Bindings,
    gate: LinkGate,
) -> bool {
    let read = ctx.as_read();
    let Some(p) = ctx
        .game
        .player(perm.player)
        .battle_area
        .get(perm.index as usize)
    else {
        return false;
    };
    let top = p.card_sources.len().saturating_sub(1);
    p.card_sources.iter().take(top).any(|c| {
        eval_predicate_with_bindings(
            filter,
            &read,
            PredicateSubject::Card(c.handle()),
            Some(bindings),
        ) && gate.ok(ctx.game, ctx.player, c.handle())
    })
}

/// Install one pick of the link loop (`pick_index` is 0-based). Determines the
/// eligible zones, branches on zone-count, and chains forward.
fn install_pick(
    ctx: &mut EffectContext<'_>,
    spec: Arc<LinkCardsSpec>,
    pick_index: u8,
    tail: Arc<Vec<CompiledStep>>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    // Loop bound reached → run the captured tail and stop.
    if pick_index >= spec.max_picks() {
        run_captured_tail(ctx, &tail, bindings, &runtime);
        return;
    }

    // Which `from` zones currently hold a candidate?
    let eligible: Vec<CompiledLinkSourceZone> = spec
        .from
        .iter()
        .copied()
        .filter(|z| {
            zone_has_candidate(
                ctx,
                *z,
                &spec.filter,
                &bindings,
                LinkGate::for_spec(&spec, ctx.source_permanent),
            )
        })
        .collect();

    if eligible.is_empty() {
        // No candidate in any zone. For the very first mandatory pick this
        // means the clause does nothing; for a later pick it ends the loop.
        // Either way, the captured tail runs (it follows the whole step).
        run_captured_tail(ctx, &tail, bindings, &runtime);
        return;
    }

    if eligible.len() == 1 {
        install_card_select(ctx, spec, pick_index, eligible[0], tail, bindings, runtime);
        return;
    }

    // ≥2 zones with candidates → zone-choice prompt first (DCGO ST22_12).
    install_zone_choice(ctx, spec, pick_index, eligible, tail, bindings, runtime);
}

/// Install the zone-choice prompt, then chain into the card select for the
/// chosen zone. Faithful to DCGO's `SetBoolSelection` "From hand / From
/// digivolution cards" prompt; generalised to ≥2 zones via `select_effect_choice`.
fn install_zone_choice(
    ctx: &mut EffectContext<'_>,
    spec: Arc<LinkCardsSpec>,
    pick_index: u8,
    eligible: Vec<CompiledLinkSourceZone>,
    tail: Arc<Vec<CompiledStep>>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let labels: Vec<String> = eligible.iter().map(|z| zone_label(*z)).collect();
    let prompt = "From which area do you select a card to link?".to_string();
    // Resumable-VM copies captured before the closure moves them.
    let frame_spec = Arc::clone(&spec);
    let frame_eligible = eligible.clone();
    let frame_tail = Arc::clone(&tail);
    let frame_bindings = bindings.clone();
    let frame_runtime = runtime.clone();
    ctx.select_effect_choice(&prompt, labels, move |cb_ctx, choice_index| {
        let Some(zone) = eligible.get(choice_index).copied() else {
            return;
        };
        install_card_select(cb_ctx, spec, pick_index, zone, tail, bindings, runtime);
    });
    park_link_frame(
        ctx,
        frame_spec,
        pick_index,
        LinkStage::ZoneChoice {
            eligible: frame_eligible,
        },
        frame_tail,
        frame_bindings,
        frame_runtime,
    );
}

fn zone_label(zone: CompiledLinkSourceZone) -> String {
    match zone {
        CompiledLinkSourceZone::Hand => "From hand".to_string(),
        CompiledLinkSourceZone::Trash => "From trash".to_string(),
        CompiledLinkSourceZone::SelfSources => "From this Digimon's digivolution cards".to_string(),
        CompiledLinkSourceZone::OwnDigimonSources => {
            "From your Digimon's digivolution cards".to_string()
        }
        CompiledLinkSourceZone::SelfOption => "This card".to_string(),
    }
}

/// Install a single-zone card select over `zone`'s filtered candidates. The
/// chosen card is carried forward to the host select / attach.
fn install_card_select(
    ctx: &mut EffectContext<'_>,
    spec: Arc<LinkCardsSpec>,
    pick_index: u8,
    zone: CompiledLinkSourceZone,
    tail: Arc<Vec<CompiledStep>>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let optional = spec.pick_is_optional();
    let prompt = spec
        .prompt
        .clone()
        .unwrap_or_else(|| "Choose a card to link".to_string());

    match zone {
        CompiledLinkSourceZone::Hand | CompiledLinkSourceZone::Trash => {
            install_card_select_zone_indexed(
                ctx, spec, pick_index, zone, optional, prompt, tail, bindings, runtime,
            );
        }
        CompiledLinkSourceZone::SelfSources | CompiledLinkSourceZone::OwnDigimonSources => {
            install_card_select_sources(
                ctx, spec, pick_index, zone, optional, prompt, tail, bindings, runtime,
            );
        }
        CompiledLinkSourceZone::SelfOption => {
            // Gap 3b — "link THIS card": the card is fixed (the in-play Option),
            // so there is no card-pick to surface. Resolve to the option card
            // and proceed directly to host selection.
            let card = ctx.game.pending_option.as_ref().map(|p| p.card.handle());
            let player = ctx.player;
            match card {
                Some(card) => after_card_chosen(
                    ctx,
                    spec,
                    pick_index,
                    card,
                    LinkCardSource::OptionInPlay(player),
                    tail,
                    bindings,
                    runtime,
                ),
                None => run_captured_tail(ctx, &tail, bindings, &runtime),
            }
        }
    }
}

/// Card select for the hand / trash zones (index-addressed). On pick, the
/// chosen card handle is captured and the flow proceeds to host selection.
#[allow(clippy::too_many_arguments)]
fn install_card_select_zone_indexed(
    ctx: &mut EffectContext<'_>,
    spec: Arc<LinkCardsSpec>,
    pick_index: u8,
    zone: CompiledLinkSourceZone,
    optional: bool,
    prompt: String,
    tail: Arc<Vec<CompiledStep>>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let player = ctx.player;
    let filter = spec.filter.clone();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let filter_bindings = bindings.clone();
    let is_trash = matches!(zone, CompiledLinkSourceZone::Trash);
    let gate = LinkGate::for_spec(&spec, ctx.source_permanent);

    let candidate_at = move |game: &crate::game::Game, idx: usize| -> Option<CardHandle> {
        let card = if is_trash {
            game.player(player).trash.get(idx)
        } else {
            game.player(player).hand.get(idx)
        }
        .map(|c| c.handle())?;
        let read = crate::effect_context::EffectReadContext::new_with_source_kind(
            game,
            source_card,
            source_permanent,
            source_kind,
            player,
        );
        (eval_predicate_with_bindings(
            &filter,
            &read,
            PredicateSubject::Card(card),
            Some(&filter_bindings),
        ) && gate.ok(game, player, card))
        .then_some(card)
    };

    // Clone the captured state for the decline path before `on_pick` moves it.
    let decline_state = optional.then(|| {
        (
            Arc::clone(&spec),
            Arc::clone(&tail),
            bindings.clone(),
            runtime.clone(),
        )
    });

    // Resumable-VM copies captured before the closures move them.
    let frame_spec = Arc::clone(&spec);
    let frame_tail = Arc::clone(&tail);
    let frame_bindings = bindings.clone();
    let frame_runtime = runtime.clone();

    let on_pick = {
        let candidate_at = candidate_at.clone();
        move |cb_ctx: &mut EffectContext<'_>, idx: usize| {
            let Some(card) = candidate_at(cb_ctx.game, idx) else {
                // Stale index: do not run the tail here — declining/empty paths
                // are handled by the decline callback / next-pick chain.
                return;
            };
            let source = if is_trash {
                LinkCardSource::Trash(player)
            } else {
                LinkCardSource::Hand(player)
            };
            after_card_chosen(
                cb_ctx, spec, pick_index, card, source, tail, bindings, runtime,
            );
        }
    };

    let filter_fn = move |game: &crate::game::Game, idx: usize| candidate_at(game, idx).is_some();

    if is_trash {
        ctx.select_trash(player, &prompt, optional, filter_fn, on_pick);
    } else {
        ctx.select_hand(player, &prompt, optional, filter_fn, on_pick);
    }
    if let Some((spec, tail, bindings, runtime)) = decline_state {
        install_optional_decline(ctx, spec, pick_index, tail, bindings, runtime);
    }
    park_link_frame(
        ctx,
        frame_spec,
        pick_index,
        LinkStage::CardSelectHandTrash { zone },
        frame_tail,
        frame_bindings,
        frame_runtime,
    );
}

/// Card select for the digivolution-source zones. Uses `select_own_sources`
/// with min/max = 0/1 (the loop owns the multi-pick count, so each source pick
/// links exactly one card). For `SelfSources` the picker is restricted to the
/// effect's own permanent; for `OwnDigimonSources` any own permanent's sources
/// are eligible.
#[allow(clippy::too_many_arguments)]
fn install_card_select_sources(
    ctx: &mut EffectContext<'_>,
    spec: Arc<LinkCardsSpec>,
    pick_index: u8,
    zone: CompiledLinkSourceZone,
    optional: bool,
    prompt: String,
    tail: Arc<Vec<CompiledStep>>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let player = ctx.player;
    let filter = spec.filter.clone();
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let restrict_to: Option<PermanentHandle> = match zone {
        CompiledLinkSourceZone::SelfSources => ctx.source_permanent,
        _ => None,
    };
    let filter_bindings = bindings.clone();
    let source_identity = source_permanent.and_then(|host| ctx.game.capture_source_play_host_identity(host));
    let filter_spec = Arc::clone(&spec);

    // `select_own_sources` exposes PASS once min is met; min=0 for UpTo,
    // min=1 for Exactly (the pick is mandatory). max=1: exactly one card.
    let min = if optional { 0 } else { 1 };

    let matches_source: Arc<dyn Fn(&crate::game::Game, SourceSelectionRef) -> bool + Send + Sync> = Arc::new(move |game: &crate::game::Game, sref: SourceSelectionRef| -> bool {
        if sref.permanent.player != player {
            return false;
        }
        let live_source = source_permanent.zip(source_identity)
            .and_then(|(host, identity)| game.resolve_source_play_host_identity(host, identity));
        if restrict_to.is_some() && live_source != Some(sref.permanent) { return false; }
        if matches!(filter_spec.to, CompiledLinkTo::SelfPermanent) && live_source.is_none() { return false; }
        let gate = LinkGate::for_spec(&filter_spec, live_source);
        let read = crate::effect_context::EffectReadContext::new_with_source_kind(
            game,
            source_card,
            live_source,
            source_kind,
            player,
        );
        eval_predicate_with_bindings(
            &filter,
            &read,
            PredicateSubject::Card(sref.card),
            Some(&filter_bindings),
        ) && gate.ok(game, player, sref.card)
    });
    let mask_filter=Arc::clone(&matches_source);

    // Resumable-VM copies captured before the callback moves them.
    let frame_spec = Arc::clone(&spec);
    let frame_tail = Arc::clone(&tail);
    let frame_bindings = bindings.clone();
    let frame_runtime = runtime.clone();

    ctx.select_own_sources(
        &prompt,
        min,
        1,
        move |game, source| matches_source(game,source),
        move |cb_ctx, picked: Vec<SourceSelectionRef>| {
            let Some(sref) = picked.first().copied() else {
                // PASS / no pick (only reachable when min == 0): end the loop.
                run_captured_tail(cb_ctx, &tail, bindings, &runtime);
                return;
            };
            cb_ctx.source_permanent = source_permanent.zip(source_identity)
                .and_then(|(host, identity)| cb_ctx.game.resolve_source_play_host_identity(host, identity));
            let source = LinkCardSource::DigivolutionSource(sref.permanent);
            after_card_chosen(
                cb_ctx, spec, pick_index, sref.card, source, tail, bindings, runtime,
            );
        },
    );
    if let Some(owner)=ctx.game.pending_selection.as_mut().and_then(|pending|pending.card_choice.as_mut()) {
        owner.set_source_completion_filter(move |game,candidate| match candidate {
            None => true,
            Some(crate::owned_card_choice::CardChoicePin::Source(pin)) => pin.resolve_ref(game).is_some_and(|source|mask_filter(game,source)),
            _ => false,
        });
    }
    park_link_frame(
        ctx,
        frame_spec,
        pick_index,
        LinkStage::CardSelectSources { restrict_to },
        frame_tail,
        frame_bindings,
        frame_runtime,
    );
}

/// Attach the optional-decline callback to a just-installed hand/trash select:
/// declining (PASS) ends the loop and runs the captured tail.
fn install_optional_decline(
    ctx: &mut EffectContext<'_>,
    _spec: Arc<LinkCardsSpec>,
    _pick_index: u8,
    tail: Arc<Vec<CompiledStep>>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let player = ctx.player;
    if let Some(pending) = ctx.game.pending_selection.as_mut() {
        pending.on_decline = Some(Box::new(move |game: &mut crate::game::Game| {
            let mut decline_ctx = EffectContext::new_with_source_kind(
                game,
                source_card,
                source_permanent,
                source_kind,
                player,
            );
            run_captured_tail(&mut decline_ctx, &tail, bindings, &runtime);
        }));
    }
}

/// After a card has been chosen, resolve the host (self or a selected own
/// Digimon), pay the per-card cost, attach, then loop for the next pick.
#[allow(clippy::too_many_arguments)]
fn after_card_chosen(
    ctx: &mut EffectContext<'_>,
    spec: Arc<LinkCardsSpec>,
    pick_index: u8,
    card: CardHandle,
    source: LinkCardSource,
    tail: Arc<Vec<CompiledStep>>,
    mut bindings: Bindings,
    runtime: StepRuntime,
) {
    if let LinkCardSource::DigivolutionSource(host) = source {
        if let Some(identity)=ctx.game.capture_source_play_host_identity(host) {
            bindings.pin_private_link_identity(&link_material_carrier_key(card),host.player,identity);
        }
    }
    match spec.to {
        CompiledLinkTo::SelfPermanent => {
            let Some(host) = ctx.source_permanent else {
                // No own permanent to attach to (e.g. source already gone):
                // skip the attach but keep the loop honest by ending it.
                run_captured_tail(ctx, &tail, bindings, &runtime);
                return;
            };
            attach_and_continue(
                ctx, spec, pick_index, host, card, source, tail, bindings, runtime,
            );
        }
        CompiledLinkTo::OwnDigimon => {
            install_host_select(ctx, spec, pick_index, card, source, tail, bindings, runtime);
        }
    }
}

/// Install the own-Digimon host select for `to: own_digimon`. The host is any
/// standing own Digimon. The pick is mandatory (the card was already chosen).
#[allow(clippy::too_many_arguments)]
fn install_host_select(
    ctx: &mut EffectContext<'_>,
    spec: Arc<LinkCardsSpec>,
    pick_index: u8,
    card: CardHandle,
    source: LinkCardSource,
    tail: Arc<Vec<CompiledStep>>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let player = ctx.player;
    // §4.5.2 — the optional author host predicate (the link card's link
    // requirement, e.g. EX11-027 "host has [Maquinamon] in text"). Evaluated
    // against each candidate host on top of the base Digimon/Standard gate, so
    // the select never offers an illegal host. `None` ⇒ any standing Digimon.
    let auth_host_filter = spec.host_filter.clone();
    let exclude_source = spec.exclude_source;
    let source_card = ctx.source_card;
    let source_permanent = ctx.source_permanent;
    let source_kind = ctx.source_kind;
    let filter_bindings = bindings.clone();
    let host_filter = move |game: &crate::game::Game, handle: PermanentHandle| -> bool {
        // "1 of your OTHER Digimon" — drop the effect's own source permanent.
        if exclude_source && source_permanent == Some(handle) {
            return false;
        }
        let base_ok = game
            .player(handle.player)
            .battle_area
            .get(handle.index as usize)
            .map(|p| {
                game.permanent_is_digimon_for_rules(handle)
                    && matches!(p.option_state, OptionState::Standard)
            })
            .unwrap_or(false);
        // The chosen card's own link requirement (Q4533; DCGO
        // `CanLinkToTargetPermanent`), as the rule check reads it.
        if !base_ok || !game.link_card_qualifies_for(handle, card) {
            return false;
        }
        match &auth_host_filter {
            None => true,
            Some(pred) => {
                let read = crate::effect_context::EffectReadContext::new_with_source_kind(
                    game,
                    source_card,
                    source_permanent,
                    source_kind,
                    player,
                );
                eval_predicate_with_bindings(
                    pred,
                    &read,
                    PredicateSubject::Permanent(handle),
                    Some(&filter_bindings),
                )
            }
        }
    };

    // No eligible host → cannot attach this pick; end the loop. (The card was
    // chosen but there is nowhere to put it — degrade gracefully without a
    // silent auto-pick, matching "1 of your Digimon" with none present.)
    let any_host = (0..ctx.game.player(player).battle_area.len()).any(|i| {
        host_filter(
            ctx.game,
            PermanentHandle {
                player,
                index: i as u8,
            },
        )
    });
    if !any_host {
        run_captured_tail(ctx, &tail, bindings, &runtime);
        return;
    }

    // Resumable-VM copies captured before the closure moves them (card + source
    // are Copy). The host decode is the FieldPermanent arm; the stage carries the
    // already-chosen card/source for the attach.
    let frame_spec = Arc::clone(&spec);
    let frame_tail = Arc::clone(&tail);
    let frame_bindings = bindings.clone();
    let frame_runtime = runtime.clone();
    ctx.select_own_permanent(
        "Choose a Digimon to link the card to",
        false,
        host_filter,
        move |cb_ctx, host: PermanentHandle| {
            attach_and_continue(
                cb_ctx, spec, pick_index, host, card, source, tail, bindings, runtime,
            );
        },
    );
    park_link_frame(
        ctx,
        frame_spec,
        pick_index,
        LinkStage::HostSelect { card, source },
        frame_tail,
        frame_bindings,
        frame_runtime,
    );
}

/// Pay the per-card cost, attach the card to the host via the primitive, then
/// install the next pick. At the host's link limit with a choice (2+ existing
/// link cards), the linking player first picks the replaced ones (§4-9-5,
/// §10-1-3-1): the shared `LinkCardTrashChoice` frame parks with this pick's
/// continuation (`LinkTrashPurpose::EffectLink`), and the attach and the rest
/// of the loop run from [`resume_effect_link`] after the picks.
#[allow(clippy::too_many_arguments)]
fn attach_and_continue(
    ctx: &mut EffectContext<'_>,
    spec: Arc<LinkCardsSpec>,
    pick_index: u8,
    host: PermanentHandle,
    card: CardHandle,
    source: LinkCardSource,
    tail: Arc<Vec<CompiledStep>>,
    bindings: Bindings,
    runtime: StepRuntime,
) {
    let Some(source)=resolve_link_material(ctx.game,&bindings,card,source) else {
        run_captured_tail(ctx,&tail,bindings,&runtime);return;
    };
    if !ctx.game.link_card_qualifies_for(host,card) {
        run_captured_tail(ctx,&tail,bindings,&runtime);return;
    }
    let pay = match spec.cost_reduce {
        Some(n) => reduced_link_cost(ctx.game, ctx.player, card, n),
        None => spec.cost as u16,
    };

    // Effect-driven paid links (`cost: { reduce: N }` or flat `cost > 0`) open
    // the same `WhenWouldLink` replacement window as player-declared links
    // (`begin_digimon_link`), so host-side reducers like BT25-004 / BT25-045
    // ("When a [Social]/[Tool]/[Game] trait card would link to this Digimon,
    // you may reduce the cost by 1") fire before paying memory (DCGO
    // `ILinkCard.LinkCard(payCost: true)`).
    let is_paid_link = spec.cost_reduce.is_some() || spec.cost > 0;
    if is_paid_link {
        use crate::enums::{EffectTiming, Zone};
        use crate::replacement::{ReplacementCause, ReplacementSubject};

        let subject_zone = match source {
            LinkCardSource::Hand(_) => Zone::Hand,
            LinkCardSource::Trash(_) => Zone::Trash,
            LinkCardSource::DigivolutionSource(_) => Zone::BattleArea,
            _ => Zone::Reveal,
        };
        let resume = EffectLinkResume {
            prov: crate::resume::ResumeProvenance {
                source_card: ctx.source_card,
                source_permanent: ctx.source_permanent,
                source_kind: ctx.source_kind,
                controller: ctx.player,
                override_pin: ctx.override_selecting_player(),
            },
            spec: Arc::clone(&spec),
            pick_index,
            host,
            card,
            source,
            tail: Arc::clone(&tail),
            bindings: bindings.clone(),
            runtime: runtime.clone(),
            trigger_context: ctx.game.current_trigger_context.clone(),
        };
        ctx.game.pending_effect_link_would = Some(PendingEffectLinkWould { resume, cost: pay });
        ctx.game.pending_link_host = Some(host);
        let outcome = ctx.game.try_replace(
            EffectTiming::WhenWouldLink,
            ReplacementSubject::Card(card, subject_zone),
            ReplacementCause::OwnEffect,
            Some(Zone::BattleArea),
        );
        if ctx.game.pending_selection.is_some() {
            return;
        }
        commit_effect_link_would(ctx.game, outcome);
        return;
    }

    if pay > 0 {
        let _ = ctx.game.pay_memory(pay);
    }

    if ctx.game.link_replacement_is_a_choice(host) {
        let resume = EffectLinkResume {
            prov: crate::resume::ResumeProvenance {
                source_card: ctx.source_card,
                source_permanent: ctx.source_permanent,
                source_kind: ctx.source_kind,
                controller: ctx.player,
                override_pin: ctx.override_selecting_player(),
            },
            spec: Arc::clone(&spec),
            pick_index,
            host,
            card,
            source,
            tail: Arc::clone(&tail),
            bindings: bindings.clone(),
            runtime: runtime.clone(),
            trigger_context: ctx.game.current_trigger_context.clone(),
        };
        let purpose = crate::game_actions::LinkTrashPurpose::EffectLink(Box::new(resume));
        if ctx
            .game
            .park_link_replacement_choice(ctx.player, host, purpose)
        {
            return;
        }
    }

    link_and_continue(ctx, spec, pick_index, host, card, source, tail, bindings, runtime);
}

/// Fire-site state for an effect-driven paid `link_cards` pick paused in its
/// `WhenWouldLink` replacement window (plain cloneable data, rule 28).
#[derive(Debug, Clone)]
pub(crate) struct PendingEffectLinkWould {
    pub(crate) resume: EffectLinkResume,
    pub(crate) cost: u16,
}

/// Commit (or abort) a paid effect-driven `link_cards` pick after its
/// `WhenWouldLink` replacement window closes.
pub(crate) fn commit_effect_link_would(
    game: &mut crate::game::Game,
    outcome: crate::replacement::ReplacementOutcome,
) {
    use crate::replacement::ReplacementOutcome;

    let Some(pending) = game.pending_effect_link_would.take() else {
        return;
    };
    game.pending_link_host = None;
    let PendingEffectLinkWould { resume, cost } = pending;
    if !matches!(outcome, ReplacementOutcome::None) {
        // Replacement prevented/substituted the link: finish the outer tail cleanly.
        let previous_trigger_context =
            std::mem::replace(&mut game.current_trigger_context, resume.trigger_context);
        {
            let mut ctx = EffectContext::new_with_source_kind_and_override(
                game,
                resume.prov.source_card,
                resume.prov.source_permanent,
                resume.prov.source_kind,
                resume.prov.controller,
                resume.prov.override_pin,
            );
            run_captured_tail(&mut ctx, &resume.tail, resume.bindings, &resume.runtime);
        }
        game.current_trigger_context = previous_trigger_context;
        return;
    }

    if cost > 0 {
        let _ = game.pay_memory(cost);
    }

    let host = resume.host;
    let controller = resume.prov.controller;
    if game.link_replacement_is_a_choice(host) {
        let purpose = crate::game_actions::LinkTrashPurpose::EffectLink(Box::new(resume));
        if game.park_link_replacement_choice(controller, host, purpose) {
            return;
        }
        // If `park_link_replacement_choice` returned false (no choice needed),
        // fall through cannot use moved `resume` — unreachable since
        // `link_replacement_is_a_choice` already verified >= 2 choices.
        return;
    }

    resume_effect_link(game, resume);
}

/// The attach half of [`attach_and_continue`] (the cost is paid and any
/// replaced link cards are trashed): link the card, bind it, install the next
/// pick.
#[allow(clippy::too_many_arguments)]
fn link_and_continue(
    ctx: &mut EffectContext<'_>,
    spec: Arc<LinkCardsSpec>,
    pick_index: u8,
    host: PermanentHandle,
    card: CardHandle,
    source: LinkCardSource,
    tail: Arc<Vec<CompiledStep>>,
    mut bindings: Bindings,
    runtime: StepRuntime,
) {
    let Some(source)=resolve_link_material(ctx.game,&bindings,card,source) else {
        run_captured_tail(ctx,&tail,bindings,&runtime);return;
    };
    if !ctx.link_chosen_card_into_host(host, card, source) {
        run_captured_tail(ctx,&tail,bindings,&runtime);return;
    }

    // Capture the just-linked card into the optional `bind_as` CardList. The
    // slot is created only here (on a real link), so it stays absent after a
    // full decline — a downstream `if { binding_present }` then runs the
    // follow-up exclusively when ≥1 card was linked (BT25-060's `if (linked)`).
    if let Some(name) = &spec.bind_as {
        let mut list = bindings.get_card_list(name).unwrap_or_default();
        list.push(card);
        bindings.insert_card_list(name, list);
    }

    install_pick(ctx, spec, pick_index + 1, tail, bindings, runtime);
}

/// A `link_cards` pick paused at its §4-9-5 replacement choice (plain data,
/// rule 28): the cost is paid and the card, host and source are chosen; the
/// attach and the rest of the pick loop resume from here.
#[derive(Debug, Clone)]
pub(crate) struct EffectLinkResume {
    prov: crate::resume::ResumeProvenance,
    spec: Arc<LinkCardsSpec>,
    pick_index: u8,
    host: PermanentHandle,
    pub(crate) card: CardHandle,
    source: LinkCardSource,
    tail: Arc<Vec<CompiledStep>>,
    bindings: Bindings,
    runtime: StepRuntime,
    trigger_context: Option<crate::trigger_context::TriggerContext>,
}

/// Resume a `link_cards` pick after its replacement choice's picks were
/// trashed: link the card and continue the loop, under the trigger context
/// the step parked with.
pub(crate) fn resume_effect_link(game: &mut crate::game::Game, resume: EffectLinkResume) {
    let EffectLinkResume {
        prov,
        spec,
        pick_index,
        host,
        card,
        source,
        tail,
        bindings,
        runtime,
        trigger_context,
    } = resume;
    let previous_trigger_context =
        std::mem::replace(&mut game.current_trigger_context, trigger_context);
    {
        let mut ctx = EffectContext::new_with_source_kind_and_override(
            game,
            prov.source_card,
            prov.source_permanent,
            prov.source_kind,
            prov.controller,
            prov.override_pin,
        );
        link_and_continue(
            &mut ctx, spec, pick_index, host, card, source, tail, bindings, runtime,
        );
    }
    game.current_trigger_context = previous_trigger_context;
}

/// Run the steps that followed the whole `link_cards` step, preserving the
/// active trigger context.
fn run_captured_tail(
    ctx: &mut EffectContext<'_>,
    tail: &[CompiledStep],
    mut bindings: Bindings,
    runtime: &StepRuntime,
) {
    if tail.is_empty() {
        return;
    }
    let previous = ctx.game.current_trigger_context.clone();
    run_steps_with_runtime(tail, ctx, &mut bindings, runtime);
    crate::dsl_cards::step::drain_dsl_outer_tail(ctx);
    ctx.game.current_trigger_context = previous;
}

/// G-DSL-LINK-RELINK-STANDING-PERMANENT (§4.5.1) — move the effect's own
/// standing permanent to become a link card on a chosen OTHER own Digimon
/// (EX11-027 Maquinamon "link this Digimon to 1 of your other Digimon").
///
/// Installs a host select (always excluding self, applying the optional
/// `host_filter` link requirement on top of the base Digimon/Standard gate);
/// the pick calls `Game::absorb_standing_digimon_as_link` (DCGO
/// `IPlacePermanentToLinkCards`): the source's digivolution sources are trashed,
/// its top card becomes a single link card on the host, and `OnLink` fires.
///
/// Returns `true` when `step` is a `RelinkSelfToOwnDigimon` (handled here). A
/// no-op (no selection installed) when the source isn't a live standing Digimon
/// or no eligible OTHER host exists — the dispatcher then advances to the tail.
pub fn try_run_relink(
    step: &CompiledStep,
    ctx: &mut EffectContext<'_>,
    bindings: &Bindings,
) -> bool {
    let CompiledStep::RelinkSelfToOwnDigimon {
        host_filter,
        prompt,
    } = step
    else {
        return false;
    };
    let Some(source) = ctx.source_permanent else {
        return true;
    };
    // The source must be a live standing Digimon to be relinked.
    let source_standing = ctx
        .game
        .player(source.player)
        .battle_area
        .get(source.index as usize)
        .map(|p| {
            ctx.game.permanent_is_digimon_for_rules(source)
                && matches!(p.option_state, OptionState::Standard)
        })
        .unwrap_or(false);
    if !source_standing {
        return true;
    }

    let player = ctx.player;
    let auth = host_filter.clone();
    let source_card = ctx.source_card;
    let source_kind = ctx.source_kind;
    let fbinds = bindings.clone();
    // The relinked top card's own link requirement (Q4533; DCGO
    // `CanLinkToTargetPermanent`), as the rule check reads it.
    let source_top = ctx.game.player(source.player).battle_area[source.index as usize]
        .top_card()
        .handle();
    let host_filter_fn = move |game: &crate::game::Game, handle: PermanentHandle| -> bool {
        // "1 of your OTHER Digimon" — never the source itself.
        if handle == source || !game.link_card_qualifies_for(handle, source_top) {
            return false;
        }
        let base_ok = game
            .player(handle.player)
            .battle_area
            .get(handle.index as usize)
            .map(|p| {
                game.permanent_is_digimon_for_rules(handle)
                    && matches!(p.option_state, OptionState::Standard)
            })
            .unwrap_or(false);
        if !base_ok {
            return false;
        }
        match &auth {
            None => true,
            Some(pred) => {
                let read = crate::effect_context::EffectReadContext::new_with_source_kind(
                    game,
                    source_card,
                    Some(source),
                    source_kind,
                    player,
                );
                eval_predicate_with_bindings(
                    pred,
                    &read,
                    PredicateSubject::Permanent(handle),
                    Some(&fbinds),
                )
            }
        }
    };

    // No eligible OTHER host → no-op (the heterogeneous-choice gate normally
    // prevents offering this branch with no valid host, but be defensive).
    let any_host = (0..ctx.game.player(player).battle_area.len()).any(|i| {
        host_filter_fn(
            ctx.game,
            PermanentHandle {
                player,
                index: i as u8,
            },
        )
    });
    if !any_host {
        return true;
    }

    let prompt_str = prompt
        .clone()
        .unwrap_or_else(|| "Choose 1 of your Digimon to link this Digimon to".to_string());
    // Capture provenance for the resume frame BEFORE the closure borrows ctx.
    let source_permanent = ctx.source_permanent;
    let override_pin = ctx.override_selecting_player();
    let trigger_context = ctx.game.current_trigger_context.clone();
    ctx.select_own_permanent(&prompt_str, false, host_filter_fn, move |cb_ctx, host| {
        let chooser = cb_ctx.player;
        cb_ctx
            .game
            .link_standing_digimon_by_effect(chooser, source, host);
    });
    // make-engine-cloneable: park a data frame alongside the closure (coexistence).
    // `select_own_permanent` installs a FieldPermanent(OwnField) select over the
    // controller's battle area, so the host decode is the existing FieldPermanent
    // arm; the absorb is encoded as `AbsorbStandingAsLink { source }`. The host
    // pick is mandatory (is_optional=false) → decline None. The dispatcher tail
    // after this step is wrapped onto the frame's `outer_conts` by the step loop.
    if ctx.game.pending_selection.is_some() {
        ctx.game.pending_selection_resume = Some(crate::resume::ResumeStack {
            frames: vec![crate::resume::ResumeFrame::RunTail {
                prov: crate::resume::ResumeProvenance {
                    source_card,
                    source_permanent,
                    source_kind,
                    controller: player,
                    override_pin,
                },
                select_kind: crate::resume::ResumeSelectKind::FieldPermanent {
                    of_player: player,
                    post: Some(
                        crate::resume::FieldPermanentPostAction::AbsorbStandingAsLink { source },
                    ),
                },
                bind_as: None,
                inner_tail: Arc::new(Vec::new()),
                outer_conts: Vec::new(),
                bindings: bindings.clone(),
                runtime: StepRuntime::default(),
                trigger_context,
                decline: crate::resume::ResumeDecline::None,
            }],
        });
    }
    true
}
