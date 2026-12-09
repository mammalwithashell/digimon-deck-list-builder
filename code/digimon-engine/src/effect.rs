//! Card effect representation — Effect struct and EffectBuilder.

use crate::card_source::CardHandle;
use crate::effect_context::{EffectContext, EffectReadContext};
use crate::enums::{DelayTrigger, EffectTiming, Keyword};
use crate::permanent::PermanentHandle;
use digimon_dsl::compiled::{CompiledAltPath, CompiledPredicate};
use std::sync::Arc;

/// Condition closures run during effect evaluation and during tensor-time
/// inspection (for static DP modifiers / OPT state). They receive a
/// read-only view of game state; they must not mutate.
///
/// `Arc` (not `Box`) so a condition can be SHARED between effects:
/// `Game::build_effects_for_card` clones a declarative `grant_keyword`
/// clause's `active_when` condition onto the keyword auto-effects it
/// synthesizes for the grant (task_69f10a66 Family 1 — a conditionally
/// granted `<Execute>` must fire its end-of-your-turn trigger only while the
/// grant is active). Behaviorally inert for every other caller — the closure
/// is still immutable and `Send + Sync`.
pub type ConditionFn = Arc<dyn Fn(&EffectReadContext) -> bool + Send + Sync + 'static>;

/// Replacement-effect candidate-filter closure. Evaluated in
/// `replacement::collect_candidates` after `condition` for `WhenWouldBe*`
/// timings, with cause/source/subject replacement context attached to the
/// read context. Returns `true` to keep the candidate in the dispatch list,
/// `false` to skip — used by `<Scapegoat>` to suppress the outer "may" dialog
/// when the deletion cause is `OwnEffect` (RULES_CONTEXT 16-32) and to
/// suppress the dialog when there are no substitute candidates (mirrors DCGO
/// `CanActivateScapegoat`'s `HasMatchConditionPermanent` gate).
///
/// Distinct from `condition`:
/// - `condition` is cause-agnostic and evaluated for every effect timing.
/// - `replacement_condition` is cause-aware and ONLY consulted by the
///   replacement dispatcher when collecting candidates.
///
/// If both are set on a single Effect, both must return true for the
/// candidate to be kept — `condition` runs first.
///
/// **Naming:** distinct from `replacement::ReplacementConditionFn`, which
/// lives on passive modifier registry entries and takes a different
/// signature `(&EffectReadContext, &ReplacementSubject)`. The two types
/// serve adjacent but separate roles in the candidate collection pipeline
/// — passives use the registry's `ReplacementConditionFn`; effect-side
/// candidate filtering uses this `EffectReplacementConditionFn`.
pub type EffectReplacementConditionFn = Box<
    dyn Fn(&EffectReadContext, &crate::replacement::ReplacementSubject) -> bool
        + Send
        + Sync
        + 'static,
>;

pub type ProcessFn = Box<dyn Fn(&mut EffectContext) + Send + Sync + 'static>;
pub type EffectId = u8;
pub type CostReductionFn = Box<dyn Fn(&EffectReadContext) -> i32 + Send + Sync + 'static>;
pub type PayCostFn = Box<dyn Fn(&mut EffectContext) -> bool + Send + Sync + 'static>;
/// Activation-cost closure for triggered abilities — runs in
/// `effect_queue::run_queued_effect_inner` between the condition gate and
/// the body `process`. Returning `false` collapses the body and consumes
/// the OPT slot, mirroring the printed semantics of "by suspending this
/// Tamer" / "by returning this Tamer to the bottom of the deck" gates
/// where the cost simply being unpayable silently aborts the ability
/// (no "decline" prompt). Distinct from `PayCostFn`, which is consumed
/// during `BeforePayCost` cost calculation for plays/digivolves.
pub type ActivationCostFn = Box<dyn Fn(&mut EffectContext) -> bool + Send + Sync + 'static>;

/// The *shape* of an effect's activation cost, carried as DATA alongside
/// [`ActivationCostFn`].
///
/// The closure alone can only be run by MUTATING the game, so nothing could
/// ask "could this cost be paid?" without paying it. That is exactly what the
/// action mask needs to know: a printed `[Main]` "By suspending this Tamer,
/// …" whose carrier is already suspended is an action that can only ever
/// no-op, and offering it to the policy is an RL-correctness bug as well as a
/// faithfulness one (DCGO gates the ability itself — `CanUseCondition` ->
/// `CardEffectCommons.CanActivateSuspendCostEffect`, see
/// `DCGO/Assets/Scripts/Script/CardEffectCommons/CanUseEffects/CanSuspend.cs`).
///
/// Keeping this as a plain `Copy` enum (rather than a second, read-only
/// closure) keeps `Effect` data-driven and clone-safe.
/// `G-ENGINE-MAIN-ON-FIELD-ACTIVATION-COST-UNPAID`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivationCostKind {
    /// "By suspending this Tamer/Digimon, …"
    SuspendSelf,
    /// "By returning this Tamer to the bottom of the deck, …"
    ReturnSelfToDeckBottom,
    /// "By trashing this card, …" (`<Delay>` bodies).
    TrashSelf,
    /// "By placing this Digimon as the bottom security card, …"
    /// (BT26-022 Sorcermon). G-ACTIVATION-COST-PLACE-SELF-BOTTOM-SECURITY.
    PlaceSelfAtSecurityBottom,
}

impl ActivationCostKind {
    /// Read-only "could this cost be paid right now?" probe.
    ///
    /// Mirrors the corresponding `EffectContext::*_as_cost` mutator's own
    /// refusal conditions exactly — if this returns `true` the mutator must
    /// not return `false`, or the mask and the resolution path drift apart.
    pub fn is_payable(
        &self,
        game: &crate::game::Game,
        source_permanent: Option<PermanentHandle>,
    ) -> bool {
        let Some(handle) = source_permanent else {
            return false;
        };
        let Some(perm) = game
            .players
            .get(handle.player as usize)
            .and_then(|p| p.battle_area.get(handle.index as usize))
        else {
            return false;
        };
        match self {
            // `EffectContext::suspend_self_as_cost`: refuses an already
            // suspended carrier and a `CannotSuspend` carrier (prohibition
            // precedence 15-1-3; DCGO `CanActivatePermanentSuspendCostEffect`
            // -> `!permanent.IsSuspended && permanent.CanSuspend`).
            ActivationCostKind::SuspendSelf => {
                !perm.is_suspended
                    && !game
                        .modifiers
                        .has(handle, crate::enums::ModifierType::CannotSuspend)
            }
            // `return_self_to_deck_bottom_as_cost` / `trash_self_as_cost`
            // refuse only when the source permanent is already gone, which
            // the lookup above has just ruled out.
            ActivationCostKind::ReturnSelfToDeckBottom | ActivationCostKind::TrashSelf => true,
            // `place_self_at_security` refuses under the owner's
            // player-scoped `CannotAddSecurityByEffect` (DCGO
            // `Owner.CanAddSecurity`). A would-leave / would-place
            // replacement can still intercept at payment time; that is a
            // resolution-time cost failure, not a mask-time one.
            ActivationCostKind::PlaceSelfAtSecurityBottom => !game.modifiers.player_has(
                handle.player,
                crate::enums::ModifierType::CannotAddSecurityByEffect,
            ),
        }
    }
}
pub type DynamicModifierFn =
    Box<dyn Fn(&EffectReadContext, PermanentHandle) -> Option<i32> + Send + Sync + 'static>;
/// Closure that accepts a read-only context and a candidate host handle,
/// returning `true` iff the host is a legal target for a Link Option.
/// Phase 8: consumed by Link dispatch to mask host-selection prompts.
pub type LinkFilterFn =
    Box<dyn Fn(&EffectReadContext, PermanentHandle) -> bool + Send + Sync + 'static>;
/// Predicate used by parameterized `<Overclock (...)>` to decide which own
/// battle-area permanents can be deleted as the cost.
/// A card's own use-cost INCREASE, read from the controller's state
/// (BT26-033 Jupitermon's Option face: "For each of your security cards, add 1
/// to this card's use cost"). G-ENGINE-OPTION-SELF-USE-COST-INCREASE.
pub type UseCostFn = Box<dyn Fn(&EffectReadContext) -> i32 + Send + Sync + 'static>;
/// `<Succession ([X])>` source filter: does the digivolution card at
/// `source` (a below-top card of the carrier) match the keyword's `[X]`?
pub type SuccessionFilterFn = Box<
    dyn Fn(&EffectReadContext, crate::selection::SourceSelectionRef) -> bool
        + Send
        + Sync
        + 'static,
>;
pub type OverclockCostFilterFn =
    Box<dyn Fn(&EffectReadContext, PermanentHandle) -> bool + Send + Sync + 'static>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReFireableEffect {
    pub effect_id: EffectId,
    pub source_card: CardHandle,
    pub source: PermanentHandle,
    pub source_kind: crate::enums::EffectSourceKind,
    pub attribution_source_card: Option<CardHandle>,
    pub attribution_source_kind: Option<crate::enums::EffectSourceKind>,
    pub bypass_once_per_turn: bool,
    pub controller: crate::enums::PlayerId,
    pub card_id: String,
    pub timing: EffectTiming,
    pub timing_key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimingFilter {
    OnPlay,
    WhenDigivolving,
    OnDeletion,
    OptionMain,
    Either,
}

impl TimingFilter {
    /// The timing a `refire_effect` step / `has_refireable_effect` predicate
    /// names: a single timing key or the either-of pair.
    pub fn from_refire_timing(timing: &str) -> Option<Self> {
        if timing == "on_play_or_when_digivolving" {
            Some(Self::Either)
        } else {
            Self::from_timing_key(timing)
        }
    }

    pub fn from_timing_key(key: &str) -> Option<Self> {
        match key {
            "on_play" => Some(Self::OnPlay),
            "when_digivolving" => Some(Self::WhenDigivolving),
            "on_deletion" => Some(Self::OnDeletion),
            "option_main" => Some(Self::OptionMain),
            _ => None,
        }
    }

    pub fn timing_keys(self) -> &'static [&'static str] {
        match self {
            Self::OnPlay => &["on_play"],
            Self::WhenDigivolving => &["when_digivolving"],
            Self::OnDeletion => &["on_deletion"],
            Self::OptionMain => &["option_main"],
            Self::Either => &["on_play", "when_digivolving"],
        }
    }
}

#[derive(Clone)]
pub struct AltPathRegistrationEffect {
    pub applies_to: Option<Arc<CompiledPredicate>>,
    pub registers: Arc<CompiledAltPath>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EffectObservationMetadata {
    pub categories: EffectCategoryFlags,
    pub target_profile: TargetProfileFlags,
    pub duration: EffectDurationKind,
    pub numeric_buckets: EffectNumericBuckets,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EffectCategoryFlags {
    pub delete: bool,
    pub suspend: bool,
    pub unsuspend: bool,
    pub bounce: bool,
    pub bottom_deck: bool,
    pub dp_change: bool,
    pub draw_search: bool,
    pub memory: bool,
    pub play: bool,
    pub digivolve: bool,
    pub recover: bool,
    pub trash_security: bool,
    pub grant_keyword: bool,
    pub grant_immunity: bool,
    pub protection: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TargetProfileFlags {
    pub own: bool,
    pub opponent: bool,
    pub digimon: bool,
    pub tamer: bool,
    pub option: bool,
    pub battle_area: bool,
    pub breeding_area: bool,
    pub security: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EffectDurationKind {
    #[default]
    Unknown,
    Immediate,
    UntilEndOfTurn,
    UntilOpponentEndOfTurn,
    Persistent,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EffectNumericBuckets {
    pub dp_amount: i16,
    pub memory_amount: i8,
    pub count: u8,
    pub level_threshold: u8,
    pub play_cost_threshold: u8,
}

/// A single card effect with timing and behavior.
pub struct Effect {
    pub timing: EffectTiming,
    pub name: String,
    pub source_card: CardHandle,
    pub observation_metadata: EffectObservationMetadata,
    /// Compiler-certified absence of event-card identity reads. Raw Rust and
    /// unaudited DSL shapes retain strict context handling by default.
    pub ignores_event_card_identity: bool,

    // Timing / kind flags
    pub on_play: bool,
    pub when_digivolving: bool,
    pub on_attack: bool,
    pub on_deletion: bool,
    pub inherited: bool,
    /// Queue this effect as an OPTION effect (`EffectSourceKind::Option`)
    /// instead of an effect of the carrying card's own kind. Used by a DUAL
    /// card's Digimon-face clause that "activates a [Main] effect on this
    /// card's Option side" (official Q&A Q6496/Q6498).
    pub acts_as_option: bool,
    pub security: bool,
    /// Trash-zone clause: the printed text carries an explicit `[Trash]`
    /// timing scope, so the clause is active ONLY while the card sits in its
    /// owner's trash (e.g. BT20-084 "[Trash] When any of your Digimon are
    /// played, ..."). The `EnteredField` dispatch's trash scan
    /// (`enqueue_from_player_trash`) enqueues ONLY effects with this flag;
    /// the battle-area top-card scan skips them. Set via
    /// `EffectBuilder::trash_zone()` / DSL `scope: trash`.
    pub trash_zone: bool,
    /// The clause explicitly specifies or references the breeding area
    /// (CR 4.3 §3-4-7-4): a printed `[Breeding]` scope, authored as a positive
    /// `in_breeding: true` (or `zone: [breeding]`) in the clause's own gate
    /// (`active_when` / `condition` / `trigger_if` / `while_condition`; see
    /// `dsl_cards::clause_references_breeding_area`). Effects on a card in the
    /// breeding area can't trigger or activate otherwise, so the breeding-area
    /// dispatch (`Game::enqueue_from_breeding_permanent`) and the declarative
    /// pass (`Game::materialize_declaratives_full`) consider ONLY effects with
    /// this flag. It does not restrict the effect elsewhere; the clause's own
    /// `in_breeding` gate does that. Set via `EffectBuilder::breeding_zone()`.
    /// G-ENGINE-BREEDING-AREA-INHERITED-TRIGGERS-ACTIVE /
    /// G-ENGINE-BREEDING-AREA-DECLARATIVES-ACTIVE.
    pub breeding_zone: bool,
    pub counter: bool,
    pub declarative: bool,
    /// True only for process-backed declaratives that materialize static
    /// modifier/keyword state during `Game::tick_declarative_effects`.
    pub materializes_declarative_state: bool,
    pub optional: bool,
    /// This replacement pays its carrier deletion before selecting a protected event member.
    pub paid_self_prevention: bool,
    /// Native Decoy chooses one; declarative paid event protection covers its matching group.
    pub paid_prevention_all: bool,
    /// Post-payment subject qualification, separate from source activation/liveness.
    pub paid_prevention_filter: Option<CompiledPredicate>,
    /// A replacement whose body is a DNA digivolve anchored on the leaving
    /// subject (`may_dna_digivolve_now { anchor: replacement_subject }`,
    /// Kapurimon EX12-003). When one deletion event has several members this
    /// effect applies to, the batch asks WHICH member anchors it only if the
    /// members reach different DNA pairs (see `DnaSubjectProbe`).
    pub dna_subject_probe: Option<std::sync::Arc<crate::dsl_cards::step::dna_digivolve::DnaSubjectProbe>>,
    /// Heuristic metadata for policies: this effect produces or preserves
    /// hand/resource flow, such as drawing, searching/add-to-hand, filtering
    /// hand, or Save-like deletion value. This is deliberately advisory; it
    /// never affects rules execution.
    pub resource_flow: bool,
    /// Teacher-only static metadata; not part of observation/action contracts.
    pub development_hand: crate::policies::development::HandBenefit,
    /// Marks this effect as a blast-digivolve declaration — the card can be
    /// stacked onto a battle-area Digimon during the defender's
    /// `CounterTiming` window at zero memory cost. Consumed by
    /// `combat::try_enter_counter` (RUST_PYTHON_PARITY §2.3). Mirrors
    /// Python's `effect._is_blast_digivolve` flag.
    pub blast_digivolve: bool,

    /// A `[Main]` (`MainOnField`) whose body can give its use back
    /// (`refund_opt`, DCGO `RemoveUse()`; owner ruling 2026-11-24). Its
    /// declarations are tracked by the main-declaration loop guard
    /// (`game::main_declare_guard`).
    pub main_refund_capable: bool,

    /// 0 = unlimited, 1 = once per turn, etc.
    pub max_per_turn: u8,

    /// Shared once-per-turn group key. When `Some(g)`, this effect's
    /// once-per-turn counter is keyed by `(source_card, g)` instead of
    /// `(source_card, effect_slot)`. Several effects lowered from one
    /// multi-timing DSL clause (`when: [on_play, when_attacking, ...]`)
    /// all carry the same group so the timings share a single OPT lockout
    /// per turn — DCGO's `SharedHashString`. `None` keeps the default
    /// per-slot keying. See `G-OPT-MULTI-TIMING-SHARED-LOCKOUT`.
    pub shared_opt_group: Option<u8>,

    /// Printed-clause identity for effects lowered from ONE multi-timing
    /// clause (`when: [on_play, when_digivolving]`). Every lowered effect of
    /// such a clause carries the same `Some(clause_index)`; single-timing
    /// effects carry `None`. Consumers that enumerate "effects" as printed
    /// objects (the Homeros-style `refire_effect` "activate 1 [On Play] or
    /// [When Digivolving] effect") collapse a group to ONE choice.
    /// `G-ENGINE-REFIRE-SPLITS-COMBINED-TIMING`.
    pub clause_group: Option<u32>,

    // Behavior
    /// The gate read when the effect ACTIVATES: a DSL clause's processing
    /// conditions (`condition` / `active_when`, §15-8-3-9-1 / §15-8-3-9-3),
    /// plus -- folded in by [`EffectBuilder::build`] -- its
    /// [`Self::trigger_qualifier`], re-checked as "no longer met"
    /// (§15-4-4-5). Every activation-time reader evaluates only this field.
    pub condition: Option<ConditionFn>,
    /// The trigger qualifier of a trigger-type effect (DSL `trigger_if:`):
    /// "When one of your Digimon **with 4000 DP or less** is played". Decided
    /// when the event triggers the effect -- `Game::enqueue_triggered` drops
    /// a just-queued entry whose qualifier is false
    /// (`Game::discard_entries_not_triggered`, §15-8-3-1 / §15-8-3-4), read
    /// through the entry's own trigger context (live while the event's
    /// referent is on the field, its snapshot once it has left,
    /// `Game::gate_trigger_context`, §15-8-3-8). [`EffectBuilder::build`]
    /// also ANDs it into [`Self::condition`], so the activation-time check
    /// re-reads it without a second gate (§15-4-4-5).
    /// G-ENGINE-OBSERVER-TRIGGER-QUALIFIER-NOT-CHECKED-AT-TRIGGER.
    pub trigger_qualifier: Option<ConditionFn>,
    /// Context-aware candidate filter for `WhenWouldBe*` replacement timings.
    /// Evaluated in `replacement::collect_candidates` AFTER `condition`,
    /// with replacement cause/source/subject context attached to the read
    /// context. Both must return true for the candidate to be kept. See
    /// `EffectReplacementConditionFn`.
    pub replacement_condition: Option<EffectReplacementConditionFn>,
    pub process: Option<ProcessFn>,

    // Phase 5 closure-valued cost hooks (dispatch wired in Tasks 2-4).
    /// Returns the amount by which to reduce the play/digivolve cost when this
    /// effect is active. Takes a read-only context because the reduction
    /// calculation must be pure (called during cost inspection and masking).
    pub cost_reduction_fn: Option<CostReductionFn>,
    /// Receipt-backed credit visible to play declaration but not booked until payment.
    pub(crate) known_payment_reduction: i32,
    /// Dynamic upper-bound play-cost credit for `pay_cost` steps whose reduction
    /// depends on board state at declaration time (e.g. `BT10-093` Yuu Amano's
    /// `preattach_digixros_material`, `BT13-103` Kurata's variable-cost
    /// `delete_for_cost_reduction`). Read-only affordability credit ONLY — never
    /// booked directly by `apply_cost_reduction_candidate`.
    /// `G-ENGINE-AFFORDABILITY-VARIABLE-REDUCER-CREDIT`.
    pub(crate) dynamic_play_credit_fn: Option<CostReductionFn>,
    /// Extra DigiXros material zones unlocked by `allow_digixros_material_zone`
    /// in this reducer's `pay_cost` (e.g. `EX10-064`, `EX4-062`, `BT10-087/088`),
    /// consulted by `digixros_play_reduction_for_hand_card` during action-mask
    /// affordability checks.
    pub(crate) digixros_extra_zones: Vec<crate::digixros::DigiXrosZoneAllowance>,
    /// Custom cost-payment logic — invoked in place of the default memory
    /// deduction when this effect fires. Returns `true` if the cost was
    /// successfully paid, `false` to abort the action. Takes a mutable context
    /// because paying costs may trash cards, suspend permanents, etc.
    pub pay_cost_fn: Option<PayCostFn>,
    /// Activation-cost closure for triggered abilities. Runs in
    /// `effect_queue::run_queued_effect_inner` between the `condition`
    /// gate and the body `process`. Returning `false` collapses the
    /// effect (body does not run) AND consumes the OPT slot for the
    /// same activation key. Distinct from `pay_cost_fn`, which is
    /// consumed during play/digivolve `BeforePayCost` cost calculation.
    pub activation_cost_fn: Option<ActivationCostFn>,
    /// Data twin of [`Self::activation_cost_fn`]: the cost's SHAPE, so a
    /// read-only caller (the action mask, `explain_action`) can ask whether
    /// the cost is payable without paying it. Set together with the closure
    /// by [`EffectBuilder::activation_cost_of_kind`]; `None` on the raw
    /// [`EffectBuilder::activation_cost`] escape hatch, which then simply
    /// carries no mask gate.
    /// `G-ENGINE-MAIN-ON-FIELD-ACTIVATION-COST-UNPAID`.
    pub activation_cost_kind: Option<ActivationCostKind>,

    // Declarative modifier values (set by builder for static modifiers)
    pub dp_modifier: i32,
    /// Continuous "add N to this Digimon's DP deletion effects' maximums"
    /// grant carried by a self-scoped declarative effect (face-up or
    /// inherited). Read LIVE by [`crate::game::Game::dp_delete_effect_max_bonus`]
    /// from the host's card stack, so a source that joins the stack mid-turn
    /// (e.g. Guilmon under a just-digivolved Growlmon) counts for the
    /// [When Digivolving] delete without waiting for a declarative tick.
    /// G-ENGINE-DP-DELETION-MAX-MODIFIER.
    pub dp_delete_effect_max_delta: Option<i32>,
    pub dp_modifier_fn: Option<DynamicModifierFn>,
    pub security_attack_fn: Option<DynamicModifierFn>,
    pub cost_reduction: i32,
    /// Assignment of the payable base, distinct from an arithmetic reduction.
    pub cost_assignment: Option<u16>,
    pub granted_keyword: Option<Keyword>,
    /// The keyword whose printed BEHAVIOUR this effect *is* — set only on the
    /// bodies synthesized by
    /// [`crate::cards::keyword_effects::keyword_to_auto_effect`].
    ///
    /// Deliberately NOT `granted_keyword`: that field means "this effect GRANTS
    /// this keyword to something" and is read that way by the keyword-lookup
    /// scans (`game/queries.rs`, `game/triggers.rs`, `game_phases.rs`), so
    /// reusing it here would make every keyword body claim to grant itself.
    ///
    /// Consumed by the `TriggerOrder` install site in `effect_queue.rs`, which
    /// surfaces it as `EffectChoiceEntry::keyword` — the only handle that tells
    /// the branches of a same-card simultaneous-trigger stack apart (EX12-065
    /// Kaguyamon raises three `OnDeletion` triggers whose every other field is
    /// identical).
    pub keyword_source: Option<Keyword>,
    pub overclock_cost_filter: Option<OverclockCostFilterFn>,

    /// When `true`, this effect's `dp_modifier` is applied to the opposing
    /// security Digimon's DP during the §2.5 security DP battle. Used for
    /// inherited effects like "This Digimon gains +3000 DP when attacking
    /// security". Set by `.applies_to_opponent_security_dp()`.
    pub applies_to_opponent_security_dp: bool,
    /// Defender-side security-DP adjustment for effects that modify the
    /// controller's own Security Digimon during security DP battles.
    pub applies_to_own_security_dp: bool,

    /// Replacement-effect process closure — wired for "Would*" timings in
    /// Phase 7. Receives a `ReplacementContext` so the process can mutate
    /// game state AND set the replacement outcome (cancel / redirect /
    /// substitute / handled). Dispatch lands in Task 2.
    pub replacement_process: Option<crate::replacement::ReplacementProcessFn>,

    // ── Phase 8 Option flags ─────────────────────────────────────────────
    /// True for an Option's [Main] body effect. Set by `.option_main()` /
    /// `.link()` / `.training()`. Dispatch wires in Tasks 2-6.
    pub option_main: bool,
    /// Optional condition that lets this Option satisfy its play color
    /// requirement through printed `<Use Req. (...)>` text.
    pub option_color_requirement_bypass: Option<ConditionFn>,
    /// True on an Option `[Main]` body that places the Option itself in the
    /// battle area through an EXPLICIT `place_self_as_delay_option` step
    /// (anywhere in its body, possibly behind a cost / condition — BT24-099,
    /// EX12-071 "By trashing …, <Draw 2>. Then, place this card …"). For
    /// such a card the [Main] body owns the placement: if it ends WITHOUT
    /// claiming the in-flight Option, `dispose_option` trashes it instead of
    /// seating it as a Delay permanent. A Delay Option without the step keeps
    /// the implicit dispose-time placement (LM-027.., BT8-108).
    /// Set by `.explicit_self_placement()`.
    /// G-ENGINE-DELAY-OPTION-CONDITIONAL-PLACEMENT.
    pub explicit_self_placement: bool,
    /// Delay trigger for a Delay Option's body. Set by `.delay(trigger)`.
    pub delay_trigger: Option<DelayTrigger>,
    /// Whether using this Option via `[Main]` places it in the battle area as a
    /// Delay permanent. Defaults to `true`. Set to `false` when the Option only
    /// enters the battle area via another clause (e.g. ST14-12 `[Security]`).
    pub delay_main_places_in_battle_area: bool,
    /// The Delay body pays its own trash cost before processing (DSL lowering).
    /// Native legacy Delay bodies otherwise retain lifecycle-owned cleanup.
    pub delay_cost_in_body: bool,
    /// Memory cost paid to link this card to a host Digimon. Set by
    /// `.link(cost, filter)`. `None` for non-link Options.
    pub link_cost: Option<u16>,
    /// Filter closure selecting legal host Digimon for a Link Option.
    /// Set by `.link(cost, filter)`.
    pub link_filter: Option<LinkFilterFn>,
    /// `<Succession ([X])>` (G-ENGINE-SUCCESSION-KEYWORD): set on the
    /// declarative clause of a card printing the keyword. While that card is
    /// the top card, its permanent gains every non-inherited effect of the
    /// TOPMOST digivolution card this filter matches — see
    /// `Game::succession_source_indices`.
    pub succession_filter: Option<SuccessionFilterFn>,
    /// When `true`, this succession clause adopts ALL matching below-top
    /// digivolution cards instead of stopping at the topmost match
    /// (e.g. BT10-011 Jesmon (X Antibody), RB1-030 Siriusmon).
    pub succession_all_matching: bool,
    /// Self use-cost increase (see [`UseCostFn`]); summed by
    /// `Game::option_use_cost`.
    pub use_cost_increase_fn: Option<UseCostFn>,
    pub alt_path_registration: Option<AltPathRegistrationEffect>,
    /// True for a Training card — placed into the Breeding Area with the
    /// Training state. Set by `.training()`.
    pub training: bool,
    /// Structural persistence marker; not an activatable printed Delay.
    pub ordinary_field_option: bool,
    /// True for an effect that sideways-inherits from a linked card onto its
    /// host. When a host Digimon's timing `T` fires, the host's own
    /// `timing == T` effects fire; if `linked == true`, effects on any card
    /// in `host.linked_cards` also fire at timing `T`, attributed to the
    /// host's controller. Set by `.linked()`. Phase 8 Task 4. Mirrors DCGO's
    /// "Plug-In gives the host this effect" semantics for Appmon-trait cards.
    pub linked: bool,

    /// When `true`, this `BeforePayCost` cost-reduction effect is scoped to
    /// "when THIS specific card is being played from hand."  The effect must
    /// NOT fire when the card is already on the field and another card is being
    /// played. Set by `.when_playing_this()` in the builder; enforced by
    /// `scan_before_pay_cost_reduction` (which skips field-permanent sources
    /// whose effect has this flag) and
    /// `scan_before_pay_cost_reduction_for_hand_card` (which evaluates it).
    pub when_playing_this: bool,
    /// This exact physical hand card's own digivolution-cost reducer.
    /// Excluded from field scans and from play/use cost calculation.
    pub when_digivolving_this: bool,
    /// Which cost a `BeforePayCost` reducer keyed on another card answers:
    /// a play only ("would be played", DSL `when_any_ally_played`), an Option
    /// use only ("would use", `when_any_ally_used`), or any (the default).
    /// Enforced by `Game::collect_before_pay_cost_reducers`.
    /// G-DSL-AFFORDABLE-WITH-COST-REDUCER-CREDIT (review).
    pub reducer_cost_scope: ReducerCostScope,

    /// When `true`, a lone triggered firing of this OPTIONAL effect installs
    /// an explicit outer accept/decline `PendingSelection` before its body
    /// runs (DCGO "you may" gate). Set by the DSL lowering for an
    /// `optional: true` clause whose body's first step does NOT itself expose
    /// a declinable (PASS-able) selection — without the outer prompt such a
    /// body would force a mandatory action the printed "you may" forbids.
    /// When the body's first step is already an optional selection, this
    /// stays `false` (the inner PASS is the decline path; no double prompt).
    /// `G-OUTER-OPTIONAL-NOT-INSTALLED`.
    pub needs_outer_optional_prompt: bool,

    /// Optional guard for the `needs_outer_optional_prompt` outer prompt.
    /// When set, the outer accept/decline prompt is installed ONLY if this
    /// closure returns `true` — used to suppress a useless prompt when the
    /// body's first selection step has zero candidates (DCGO does not prompt
    /// for an optional ability with no legal target). `None` means "always
    /// prompt" (used when the first step's actionability cannot be
    /// pre-evaluated). `G-OUTER-OPTIONAL-NOT-INSTALLED`.
    pub outer_optional_guard: Option<ConditionFn>,

    /// Activatability guard of a MANDATORY triggered clause whose whole body
    /// is one required target pick plus single-target actions on that pick
    /// ("delete 1 of your opponent's Digimon with 5000 DP or less"): `false`
    /// when the pick has no candidate. DCGO gates such an effect's
    /// `CanActivateCondition` on `HasMatchConditionPermanent`, so a no-target
    /// trigger never enters the `MultipleSkills` order list. The queue
    /// excludes the entry from the `TriggerOrder` bundle while this is
    /// `false` (transient, like the condition filter: a sibling that creates
    /// a target makes it fireable again). `None` means "always activatable".
    /// `G-ENGINE-TRIGGER-ORDER-NO-TARGET-ENTRY`.
    pub activation_guard: Option<ConditionFn>,

    /// This effect's FIRST decision is its "you may" activation decision
    /// even though the effect itself is not `optional`: a keyword body that
    /// DCGO activates as an `IsOptional` `ActivateClass` (an `OptionalSkill`
    /// "use this effect?" before the body) while the engine asks that may
    /// and the body's pick as one declinable decision (e.g. `<Execute>`'s
    /// attack offer). Marks that decision as the optional activation
    /// (`game::optional_activation`); changes nothing else. Set by
    /// `.optional_activation_folded()`.
    pub optional_activation_folded: bool,

    /// The payability of the effect's optional processing condition (its
    /// leading "by X" cost steps; DSL-derived by
    /// `dsl_cards::lower_triggered::leading_cost_guard`). §15-7-4 (Ver. 4.3):
    /// a condition that can't be executed can't be chosen, so an OPTIONAL
    /// effect whose guard fails installs no "you may" prompt and does not run
    /// (as if declined); §15-8-4-4-1: a `[Main]` field ability whose guard
    /// fails is not declarable (masked). Evaluated by
    /// `Game::cost_guard_holds_at`. Plain data — clone-safe.
    /// `G-ENGINE-UNPAYABLE-OPTIONAL-CONDITION-OFFERED`.
    pub optional_condition_guard: Option<Arc<crate::dsl_cards::lower_triggered::CostGuard>>,

    /// `BeforePayCost` cost reducers only: when `true`, this reducer's
    /// `pay_cost_fn` begins with a declinable (PASS-able) selection, so
    /// running it surfaces the player's own opt-in/opt-out rather than
    /// silently committing an un-opted cost. Such a reducer is auto-applied
    /// (its inner optional select IS the acceptance prompt) instead of being
    /// parked behind the redundant "Use X to reduce play cost?" confirmation
    /// gate that a mandatory-cost reducer (e.g. "by suspending this Tamer",
    /// "trash 2 cards") needs. Set by the DSL cost-reduction lowering from
    /// `body_first_step_is_declinable(pay_cost)`. The self-suspend idiom and
    /// mandatory leading steps leave this `false`. See `game_actions::cost`
    /// `continue_play_from_hand_cost_reduction_chain` and BT12-112.
    pub pay_cost_self_gated: bool,

    /// `BeforePayCost` cost reducers only: when `true`, this reducer's
    /// `pay_cost_fn` INSTALLS A SELECTION (parks on a `pending_selection`)
    /// rather than completing synchronously — e.g. the interactive
    /// `trash_bottom_face_down_source_under_tamer` Tamer pick (ST23-03 /
    /// BT25-088 / BT25-049). The play-from-hand chain handles a parking
    /// pay_cost natively (it wraps the play continuation behind the park),
    /// but the SYNCHRONOUS digivolve / Option-use cost scan
    /// (`scan_before_pay_cost_reduction_with_target`) cannot host a park, so
    /// it routes such a reducer through a dedicated pre-scan interactive
    /// prompt instead (`try_prompt_interactive_digivolve_cost_reducer` /
    /// the Option-use sibling). Set by the DSL cost-reduction lowering from
    /// `body_first_step_installs_selection(pay_cost)`; the self-suspend and
    /// synchronous trash idioms leave this `false`.
    /// `G-COST-REDUCTION-INTERACTIVE-PAY-COST`.
    pub pay_cost_interactive: bool,
}

impl std::fmt::Debug for Effect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Effect")
            .field("timing", &self.timing)
            .field("name", &self.name)
            .field("on_play", &self.on_play)
            .field("when_digivolving", &self.when_digivolving)
            .field("inherited", &self.inherited)
            .finish()
    }
}

impl Effect {
    pub fn timing_key(&self) -> &'static str {
        match self.timing {
            EffectTiming::WhenDigivolving => "when_digivolving",
            EffectTiming::OnPlay => "on_play",
            EffectTiming::WhenAttacking => "when_attacking",
            EffectTiming::OnDeletion => "on_deletion",
            EffectTiming::OptionMain => "option_main",
            _ => "",
        }
    }

    pub fn can_be_refired(&self) -> bool {
        let eligible = match self.timing {
            EffectTiming::OnPlay => self.on_play,
            EffectTiming::WhenDigivolving => self.when_digivolving,
            EffectTiming::OnDeletion => self.on_deletion,
            EffectTiming::OptionMain => self.option_main,
            _ => false,
        };
        eligible && !self.inherited
            && !self.security
            && !self.declarative
            && !self.linked
    }

    /// Builder constructor for an On Play effect.
    pub fn on_play(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnPlay).on_play_flag()
    }

    /// Builder constructor for a When Digivolving effect.
    pub fn when_digivolving(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::WhenDigivolving).when_digivolving_flag()
    }

    /// Builder constructor for an On Attack effect.
    pub fn on_attack(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnAttack).on_attack_flag()
    }

    /// Builder constructor for an On Deletion effect.
    pub fn on_deletion(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnDeletion).on_deletion_flag()
    }

    /// Builder constructor for an inherited effect.
    pub fn inherited(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::None).inherited_flag()
    }

    /// Builder constructor for a security effect (the primary per-card
    /// trigger that fires when this card is revealed from security). Sets
    /// timing = `SecuritySkill` and raises the `security` flag.
    pub fn security(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::SecuritySkill).security_flag()
    }

    /// Builder constructor for an observer that fires **once per security
    /// check** after the revealed card's own `SecuritySkill` effects resolve
    /// and before the battle against a Security Digimon (§13-1-8-2 →
    /// §13-1-8-3). Collected from both players' battle areas. Used for
    /// field effects that react to security checks globally. Mirrors
    /// Python's `EffectTiming.OnSecurityCheck`.
    pub fn on_security_check(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnSecurityCheck)
    }

    /// Builder constructor for an effect that fires when a card leaves the
    /// security stack — triggered on both trash-after-reveal and
    /// play-from-security paths. Mirrors Python's `EffectTiming.OnLoseSecurity`.
    pub fn on_lose_security(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnLoseSecurity)
    }

    /// Builder constructor for an effect that fires on this card when it is
    /// trashed from the security stack by an effect.
    pub fn on_discard_security(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnDiscardSecurity)
    }

    /// Builder constructor for a declarative (always-on) effect.
    pub fn declarative(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::Declarative).declarative_flag()
    }

    /// Builder constructor for an `End of Your Turn` effect.
    pub fn end_of_your_turn(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::EndOfYourTurn)
    }

    /// Fires at the start of the controller's turn (before draw).
    pub fn start_of_your_turn(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::StartOfYourTurn)
    }

    /// Fires at the start of the opponent's turn.
    pub fn start_of_opponents_turn(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::StartOfOpponentsTurn)
    }

    /// Fires at the start of the controller's Main phase (after Draw).
    pub fn start_of_your_main_phase(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::StartOfYourMainPhase)
    }

    /// Fires at the start of the opposing player's Main phase (after breeding).
    pub fn start_of_opponents_main_phase(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::StartOfOpponentsMainPhase)
    }

    /// Fires at the end of the opponent's turn.
    pub fn end_of_opponents_turn(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::EndOfOpponentsTurn)
    }

    /// Fires when this Digimon is attacking (before security check).
    pub fn when_attacking(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::WhenAttacking)
    }

    /// Fires when an attack sequence ends (after all battle resolution).
    pub fn end_of_attack(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::EndOfAttack)
    }

    /// The end of the battle timing (§14-2-5): after the battle's triggered
    /// effects have resolved, before `EndOfAttack`.
    pub fn end_of_battle(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::EndOfBattle)
    }

    /// Triggered by the battle itself (§14-2-4): "wins a battle", "deletes
    /// in battle", `<Piercing>`. Pends with the loser's `[On Deletion]`.
    pub fn battle_result(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::BattleResult)
    }

    /// Fires when any Digimon enters any player's battle area (global observer).
    pub fn on_enter_field_anyone(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnEnterFieldAnyone)
    }

    /// Printed "when any Digimon is played" observer alias. Uses the same
    /// single fan-out path and payload as `OnEnterFieldAnyone`.
    pub fn on_any_digimon_played(card: CardHandle) -> EffectBuilder {
        Self::on_enter_field_anyone(card)
    }

    /// Fires when a permanent is played by the controller of this observer.
    pub fn on_ally_played(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnAllyPlayed)
    }

    /// Fires when any permanent is deleted, for either player's battle area.
    pub fn on_any_deletion(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnAnyDeletion)
    }

    /// Fires when this Digimon digivolves (as the evolving card).
    pub fn on_digivolve(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnDigivolve)
    }

    /// Fires when this Digimon DNA digivolves (as the merged result card).
    /// Refines `OnDigivolve`: a card with both an `OnDigivolve` and an
    /// `OnDnaDigivolve` clause sees the broader timing fire first, then the
    /// more-specific one, on the same merged permanent.
    pub fn on_dna_digivolve(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnDnaDigivolve)
    }

    /// Fires when this permanent becomes suspended.
    pub fn on_suspend(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnSuspend)
    }

    /// Fires when this permanent becomes unsuspended.
    pub fn on_unsuspend(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnUnsuspend)
    }

    /// Fires when an attack declaration's target changes mid-combat.
    pub fn on_attack_target_change(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnAttackTargetChange)
    }

    /// Fires when a blocker is declared. Global observer timing — both
    /// players' battle areas are scanned. Spec §7 / Phase 9 Task 8.
    pub fn on_block(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnBlock)
    }

    /// Fires when a Digimon of the observer's controller attacks -- the
    /// attacker ITSELF included (DCGO's `OnAllyAttack` batch has no self
    /// exclusion; "another Digimon" is `trigger_if: { event_target_is_source:
    /// false }`). Observer timing — scans the attacker-controller's battle
    /// area. Spec §7 / Phase 9 Task 8.
    pub fn on_ally_attack(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnAllyAttack)
    }

    /// Fires when an opposing Digimon attacks. Observer timing — scans the
    /// non-attacker controller's battle area. Spec §7 / Phase 9 Task 8.
    pub fn on_opponent_attack(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnOpponentAttack)
    }

    /// Fires when a Digimon hatches from the breeding area into the battle area.
    pub fn on_hatch(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnHatch)
    }

    /// Fires when a breeding-area Digimon moves into the battle area.
    pub fn on_move(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnMove)
    }

    /// Fires when an opponent's security card is removed from their security stack.
    /// Medusamon core archetype observer.
    pub fn on_opponent_security_removed(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnOpponentSecurityRemoved)
    }

    /// Fires when one of your security cards is removed from your security stack.
    pub fn on_own_security_removed(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnOwnSecurityRemoved)
    }

    /// Fires when a card is trashed from a permanent's digivolution stack.
    /// Rocks core archetype observer.
    pub fn on_digivolution_card_trashed(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnDigivolutionCardTrashed)
    }

    /// Fires when the TOP stacked card of a Digimon is trashed: once per
    /// <De-Digivolve> instance with every card it trashed (§16-12-1 /
    /// §16-12-5), and by <Armor Purge>. Not a digivolution-card trash
    /// (§4-8-1). DCGO `EffectTiming.WhenTopCardTrashed`.
    /// G-DSL-TOP-CARD-TRASHED-TIMING.
    pub fn on_top_card_trashed(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnTopCardTrashed)
    }

    /// Fires once per host after an EFFECT places cards into that permanent's
    /// digivolution cards (BT7-056 Dorumon, EX7-005 Kapurimon, BT25-005
    /// Pagumon). Read the host via `event_host_permanent()`, the added batch
    /// via `added_source_cards()`, and the placing effect via
    /// `event_cause_effect()`. G-ENGINE-ON-ADD-DIGIVOLUTION-CARDS.
    pub fn on_add_digivolution_cards(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnAddDigivolutionCards)
    }

    /// Fires when a card is RETURNED from a permanent's digivolution stack to
    /// the bottom of a player's deck (not trashed). Galacticmon /
    /// Vemmon-LIBERATOR observer (BT21-058, BT18-065).
    /// G-ENGINE-DIGIVOLUTION-CARD-RETURNED-TO-DECK-BOTTOM.
    pub fn on_digivolution_card_returned_to_deck_bottom(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnDigivolutionCardReturnedToDeckBottom)
    }

    /// Fires after a persistent Option card is placed in the battle area.
    pub fn on_option_placed(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnOptionPlaced)
    }

    /// Fires after a card is placed into a player's security stack.
    pub fn on_place_security(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::OnPlaceSecurity)
    }

    /// Printed "added to security" alias. Shares the same single fan-out path
    /// and payload as `OnPlaceSecurity`.
    pub fn on_added_to_security(card: CardHandle) -> EffectBuilder {
        Self::on_place_security(card)
    }

    /// Builder constructor for a BeforePayCost effect — fires during cost
    /// calculation before memory is deducted. Use with `.cost_reduction_fn`
    /// for dynamic cost reduction or `.pay_cost_fn` for custom payment logic.
    /// Phase 5 dispatch wires up in Tasks 2-4.
    pub fn before_pay_cost(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::BeforePayCost)
    }

    /// Sibling of `before_pay_cost` for observer-style triggered bodies
    /// at the same dispatch point. Unlike `before_pay_cost`, this builder
    /// is NOT for cost reduction (do not attach `cost_reduction_fn` or
    /// `pay_cost_fn`); instead attach a `process` closure (typically the
    /// lowering chain from a triggered clause's `process:` steps).
    ///
    /// Dispatched alongside cost-reduction scan in `play_from_hand` /
    /// `digivolve_*` cost-calc; the observer's process fires once per
    /// candidate per dispatch, with the cost target threaded into the
    /// `EffectReadContext` (so `cost_target: { ... }` predicates and
    /// `event_digivolve_target_*` checks can fire faithfully).
    ///
    /// G-BEFORE-PAY-COST-GAIN-MEMORY (Phase 2 Track H closure).
    pub fn before_pay_cost_observe(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::BeforePayCostObserve)
    }

    // ── Phase 7 "Would*" replacement-effect constructors ─────────────────
    // Dispatch via Game::try_replace lands in Task 2. These are pure
    // builder entry points for now; attach a `.replacement_process(...)`
    // closure to install the replacement logic.

    pub fn when_would_be_deleted(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::WhenWouldBeDeleted)
    }
    pub fn when_would_leave_battle_area(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::WhenWouldLeaveBattleArea)
    }
    pub fn when_would_be_returned_to_hand(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::WhenWouldBeReturnedToHand)
    }
    pub fn when_would_be_returned_to_deck(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::WhenWouldBeReturnedToDeck)
    }
    pub fn when_would_be_trashed(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::WhenWouldBeTrashed)
    }
    pub fn when_would_be_de_digivolved(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::WhenWouldBeDeDigivolved)
    }
    pub fn when_would_lose_security(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::WhenWouldLoseSecurity)
    }
    pub fn when_would_draw(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::WhenWouldDraw)
    }
    pub fn when_would_place_in_security(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::WhenWouldPlaceInSecurity)
    }
    pub fn when_permanent_would_digivolve(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::WhenPermanentWouldDigivolve)
    }
    pub fn when_permanent_would_play(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::WhenPermanentWouldPlay)
    }
    pub fn when_would_link(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::WhenWouldLink)
    }
    /// Builder constructor for a Shape-B Digimon's static self link-condition.
    /// Pair with `.link(cost, host_filter)` to describe what this Digimon may
    /// link onto. The effect never fires; it is read as metadata by the
    /// link-activate legality path. See `EffectTiming::LinkCondition`.
    pub fn link_condition(card: CardHandle) -> EffectBuilder {
        EffectBuilder::new(card, EffectTiming::LinkCondition)
    }
}

/// Builder for constructing effects ergonomically.
pub struct EffectBuilder {
    inner: Effect,
}

impl EffectBuilder {
    /// Low-level constructor. Prefer the typed entry points on `Effect`
    /// (`Effect::on_play`, `Effect::on_attack`, `Effect::option_main`, etc.)
    /// which pre-set the relevant flags and timing — reach for
    /// `EffectBuilder::new` only when you need a timing that does not yet
    /// have a sugar constructor, or when building a test double that needs
    /// to start from `EffectTiming::None`.
    pub fn new(card: CardHandle, timing: EffectTiming) -> Self {
        Self {
            inner: Effect {
                timing,
                name: String::new(),
                source_card: card,
                observation_metadata: EffectObservationMetadata::default(),
                ignores_event_card_identity: false,
                on_play: false,
                when_digivolving: false,
                on_attack: false,
                on_deletion: false,
                inherited: false,
                acts_as_option: false,
                security: false,
                trash_zone: false,
                breeding_zone: false,
                counter: false,
                declarative: false,
                materializes_declarative_state: false,
                optional: false,
                paid_self_prevention: false,
                paid_prevention_all: false,
                paid_prevention_filter: None,
                dna_subject_probe: None,
                resource_flow: false,
                development_hand: Default::default(),
                blast_digivolve: false,
                main_refund_capable: false,
                max_per_turn: 0,
                shared_opt_group: None,
                clause_group: None,
                condition: None,
                trigger_qualifier: None,
                replacement_condition: None,
                process: None,
                cost_reduction_fn: None,
                known_payment_reduction: 0,
                dynamic_play_credit_fn: None,
                digixros_extra_zones: Vec::new(),
                pay_cost_fn: None,
                activation_cost_fn: None,
                activation_cost_kind: None,
                dp_modifier: 0,
                dp_delete_effect_max_delta: None,
                dp_modifier_fn: None,
                security_attack_fn: None,
                cost_reduction: 0,
                cost_assignment: None,
                granted_keyword: None,
                keyword_source: None,
                overclock_cost_filter: None,
                applies_to_opponent_security_dp: false,
                applies_to_own_security_dp: false,
                replacement_process: None,
                option_main: false,
                option_color_requirement_bypass: None,
                explicit_self_placement: false,
                delay_trigger: None,
                delay_main_places_in_battle_area: true,
                delay_cost_in_body: false,
                link_cost: None,
                link_filter: None,
                succession_filter: None,
                succession_all_matching: false,
                use_cost_increase_fn: None,
                alt_path_registration: None,
                training: false,
                ordinary_field_option: false,
                linked: false,
                when_playing_this: false,
                when_digivolving_this: false,
                reducer_cost_scope: ReducerCostScope::Any,
                needs_outer_optional_prompt: false,
                outer_optional_guard: None,
                activation_guard: None,
                optional_activation_folded: false,
                optional_condition_guard: None,
                pay_cost_self_gated: false,
                pay_cost_interactive: false,
            },
        }
    }

    /// Mark this `BeforePayCost` effect as "when THIS card is being played
    /// from hand." The scan in `scan_before_pay_cost_reduction` will skip
    /// this effect when the source is a field permanent; it is evaluated
    /// separately in `scan_before_pay_cost_reduction_for_hand_card`.
    pub fn when_playing_this(mut self) -> Self {
        self.inner.when_playing_this = true;
        self
    }

    /// Host a reducer on the physical incoming card in hand during evolution.
    pub fn when_digivolving_this(mut self) -> Self {
        self.inner.when_digivolving_this = true;
        self
    }

    fn on_play_flag(mut self) -> Self {
        self.inner.on_play = true;
        self
    }
    fn when_digivolving_flag(mut self) -> Self {
        self.inner.when_digivolving = true;
        self
    }
    fn on_attack_flag(mut self) -> Self {
        self.inner.on_attack = true;
        self
    }
    fn on_deletion_flag(mut self) -> Self {
        self.inner.on_deletion = true;
        self
    }
    fn inherited_flag(mut self) -> Self {
        self.inner.inherited = true;
        self
    }
    fn security_flag(mut self) -> Self {
        self.inner.security = true;
        self
    }
    pub fn security_zone(mut self) -> Self {
        self.inner.security = true;
        self
    }
    /// Mark this clause as active ONLY while the card is in its owner's
    /// trash (printed `[Trash]` timing scope — e.g. BT20-084). See
    /// `Effect::trash_zone`.
    pub fn trash_zone(mut self) -> Self {
        self.inner.trash_zone = true;
        self
    }
    /// Mark this effect as one that explicitly specifies or references the
    /// breeding area (CR 4.3 §3-4-7-4), so it may trigger / activate / apply
    /// from a card in the breeding area. See `Effect::breeding_zone`.
    pub fn breeding_zone(mut self) -> Self {
        self.inner.breeding_zone = true;
        self
    }
    fn declarative_flag(mut self) -> Self {
        self.inner.declarative = true;
        self
    }

    pub fn materializes_declarative_state(mut self) -> Self {
        self.inner.materializes_declarative_state = true;
        self
    }

    pub fn name(mut self, n: &str) -> Self {
        self.inner.name = n.to_string();
        self
    }

    /// Mark this effect as a blast-digivolve declaration. The card becomes
    /// a candidate in the defender's `CounterTiming` window. See
    /// RUST_PYTHON_PARITY §2.3 for semantics.
    pub fn blast_digivolve(mut self) -> Self {
        self.inner.blast_digivolve = true;
        self.inner.counter = true; // diagnostic consistency with Python's is_counter_effect
        self
    }

    /// Mark this effect as a Counter candidate. Used by Phase 9 Task 3 to
    /// broaden the CounterTiming window beyond blast-digivolve:
    ///
    /// - Applied to an Option card's effect (via `.counter()` +
    ///   `.timing(EffectTiming::CounterEffect)`) → the card becomes a hand
    ///   Counter Option candidate during the defender's Counter window,
    ///   routed through Phase 8's `play_option_from_hand` pipeline with
    ///   CounterEffect firing BEFORE OptionMain.
    /// - Applied to a battle-area Digimon's triggered ability (via
    ///   `.counter()` + `.timing(EffectTiming::CounterEffect)`) → the
    ///   permanent becomes a field Counter ability candidate; selection
    ///   fires the body directly at zero cost.
    ///
    /// Distinct from `.blast_digivolve()`, which sets BOTH
    /// `blast_digivolve = true` AND `counter = true`. `.counter()` alone
    /// does NOT imply blast. See spec
    /// `docs/superpowers/specs/2026-04-21-combat-interrupt-completion-design.md`
    /// §5 for the full window broadening semantics.
    pub fn counter(mut self) -> Self {
        self.inner.counter = true;
        self
    }

    pub fn optional(mut self) -> Self {
        self.inner.optional = true;
        self
    }

    pub fn observation_metadata(mut self, metadata: EffectObservationMetadata) -> Self {
        self.inner.observation_metadata = metadata;
        self
    }

    /// Mark a `[Main]` whose body may refund its use (see
    /// `Effect::main_refund_capable`).
    pub fn main_refund_capable(mut self) -> Self {
        self.inner.main_refund_capable = true;
        self
    }

    /// Mark the effect as card/resource-flow positive for policy heuristics.
    pub fn resource_flow(mut self) -> Self {
        self.inner.resource_flow = true;
        self
    }

    pub fn development_hand(mut self, hint: crate::policies::development::HandBenefit) -> Self {
        self.inner.development_hand = hint;
        self
    }

    /// Alias for effects that draw or add cards to hand.
    pub fn adds_cards_to_hand(self) -> Self {
        self.resource_flow()
    }

    pub fn once_per_turn(mut self) -> Self {
        self.inner.max_per_turn = 1;
        self
    }

    /// Bind this effect to a shared once-per-turn group. All effects that
    /// share the same `group` value (and the same `source_card`) draw on a
    /// single per-turn activation counter — used so a multi-timing DSL
    /// clause's separate lowered effects share one OPT lockout.
    /// See `Effect::shared_opt_group` and `G-OPT-MULTI-TIMING-SHARED-LOCKOUT`.
    pub fn shared_opt_group(mut self, group: u8) -> Self {
        self.inner.shared_opt_group = Some(group);
        self
    }

    /// Tag this effect as one timing of a multi-timing printed clause.
    /// See `Effect::clause_group`.
    pub fn clause_group(mut self, group: u32) -> Self {
        self.inner.clause_group = Some(group);
        self
    }

    /// Mark this OPTIONAL effect as requiring an explicit outer accept/decline
    /// prompt when it fires as a lone trigger. See
    /// `Effect::needs_outer_optional_prompt` and
    /// `G-OUTER-OPTIONAL-NOT-INSTALLED`.
    pub fn needs_outer_optional_prompt(mut self) -> Self {
        self.inner.needs_outer_optional_prompt = true;
        self
    }

    /// Mark this effect's first decision as its folded "you may"
    /// activation decision. See `Effect::optional_activation_folded`.
    pub fn optional_activation_folded(mut self) -> Self {
        self.inner.optional_activation_folded = true;
        self
    }

    /// Attach a guard for the outer optional prompt — the prompt installs
    /// only when `f` returns `true`. See `Effect::outer_optional_guard`.
    pub fn outer_optional_guard<F>(mut self, f: F) -> Self
    where
        F: Fn(&EffectReadContext) -> bool + Send + Sync + 'static,
    {
        self.inner.outer_optional_guard = Some(Arc::new(f));
        self
    }

    /// Attach the activatability guard of a mandatory single-pick clause
    /// (see `Effect::activation_guard`).
    pub fn activation_guard<F>(mut self, f: F) -> Self
    where
        F: Fn(&EffectReadContext) -> bool + Send + Sync + 'static,
    {
        self.inner.activation_guard = Some(Arc::new(f));
        self
    }

    /// Attach the payability guard of the effect's optional processing
    /// condition (§15-7-4, §15-8-4-4-1). See `Effect::optional_condition_guard`.
    pub fn optional_condition_guard(
        mut self,
        guard: crate::dsl_cards::lower_triggered::CostGuard,
    ) -> Self {
        self.inner.optional_condition_guard = Some(Arc::new(guard));
        self
    }

    /// Mark a `BeforePayCost` cost reducer whose `pay_cost_fn` begins with a
    /// declinable selection so it auto-applies (the inner optional select is
    /// the acceptance prompt) instead of being parked behind the redundant
    /// confirmation gate. See `Effect::pay_cost_self_gated`.
    pub fn pay_cost_self_gated(mut self, v: bool) -> Self {
        self.inner.pay_cost_self_gated = v;
        self
    }

    /// Mark a `BeforePayCost` cost reducer whose `pay_cost_fn` installs a
    /// selection (parks). The digivolve / Option-use synchronous cost scan
    /// routes such a reducer through a dedicated interactive prompt instead
    /// of the scan. See `Effect::pay_cost_interactive`.
    pub fn pay_cost_interactive(mut self, v: bool) -> Self {
        self.inner.pay_cost_interactive = v;
        self
    }

    pub fn timing(mut self, t: EffectTiming) -> Self {
        self.inner.timing = t;
        self
    }

    pub fn condition(
        mut self,
        f: impl Fn(&EffectReadContext) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.inner.condition = Some(Arc::new(f));
        self
    }

    /// Set the trigger qualifier (see [`Effect::trigger_qualifier`]): decided
    /// when the event triggers the effect, and folded into `condition` by
    /// [`Self::build`] so activation re-checks it (§15-4-4-5).
    pub fn trigger_qualifier(
        mut self,
        f: impl Fn(&EffectReadContext) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.inner.trigger_qualifier = Some(Arc::new(f));
        self
    }

    /// Attach a context-aware candidate filter for `WhenWouldBe*` replacements.
    /// Evaluated in `replacement::collect_candidates` after `condition`.
    /// See `EffectReplacementConditionFn` doc for the full contract; primary
    /// use is `<Scapegoat>` suppressing the outer "may" dialog on
    /// `ReplacementCause::OwnEffect` per RULES_CONTEXT 16-32, and on the
    /// no-substitute case mirroring DCGO `HasMatchConditionPermanent`.
    pub fn replacement_condition(
        mut self,
        f: impl Fn(&EffectReadContext, &crate::replacement::ReplacementSubject) -> bool
            + Send
            + Sync
            + 'static,
    ) -> Self {
        self.inner.replacement_condition = Some(Box::new(f));
        self
    }

    pub fn process(mut self, f: impl Fn(&mut EffectContext) + Send + Sync + 'static) -> Self {
        self.inner.process = Some(Box::new(f));
        self
    }

    pub fn dp_modifier(mut self, n: i32) -> Self {
        self.inner.dp_modifier = n;
        self
    }

    /// See [`Effect::dp_delete_effect_max_delta`].
    pub fn dp_delete_effect_max_delta(mut self, n: i32) -> Self {
        self.inner.dp_delete_effect_max_delta = Some(n);
        self
    }

    pub fn dp_modifier_fn<F>(mut self, f: F) -> Self
    where
        F: Fn(&EffectReadContext, PermanentHandle) -> Option<i32> + Send + Sync + 'static,
    {
        self.inner.dp_modifier_fn = Some(Box::new(f));
        self
    }

    pub fn security_attack_fn<F>(mut self, f: F) -> Self
    where
        F: Fn(&EffectReadContext, PermanentHandle) -> Option<i32> + Send + Sync + 'static,
    {
        self.inner.security_attack_fn = Some(Box::new(f));
        self
    }

    pub fn alt_path_registration(
        mut self,
        applies_to: Option<Arc<CompiledPredicate>>,
        registers: Arc<CompiledAltPath>,
    ) -> Self {
        self.inner.alt_path_registration = Some(AltPathRegistrationEffect {
            applies_to,
            registers,
        });
        self
    }

    /// Flag this effect as a DP adjustment applied to the opposing security
    /// Digimon during the security DP battle (§2.5e). Intended for inherited
    /// effects like "This Digimon gains +3000 DP when attacking security" —
    /// set on an `inherited()` effect in tandem with `.dp_modifier(n)` and
    /// the iterator walks the attacker's digivolution stack to sum the
    /// contributions.
    pub fn applies_to_opponent_security_dp(mut self) -> Self {
        self.inner.applies_to_opponent_security_dp = true;
        self
    }

    pub fn applies_to_own_security_dp(mut self) -> Self {
        self.inner.applies_to_own_security_dp = true;
        self
    }

    /// Attach a closure that computes how much to reduce the play/digivolve
    /// cost when this BeforePayCost effect is active. The closure receives a
    /// read-only context — it must not mutate game state.
    ///
    /// Dispatched in Task 2 at `EffectTiming::BeforePayCost` scan during
    /// play/digivolve cost calculation.
    pub fn cost_reduction_fn<F>(mut self, f: F) -> Self
    where
        F: Fn(&EffectReadContext) -> i32 + Send + Sync + 'static,
    {
        self.inner.cost_reduction_fn = Some(Box::new(f));
        self
    }

    pub fn cost_assignment(mut self, value: u16) -> Self {
        self.inner.cost_assignment = Some(value);
        self
    }

    pub fn cost_reduction(mut self, n: i32) -> Self {
        self.inner.cost_reduction = n;
        self
    }

    pub fn granted_keyword(mut self, keyword: Keyword) -> Self {
        self.inner.granted_keyword = Some(keyword);
        self
    }

    /// Mark this effect as being the printed behaviour OF `keyword` (see
    /// [`Effect::keyword_source`]). Set centrally by the
    /// `keyword_to_auto_effect` wrapper, not by individual keyword arms — a
    /// per-arm call is a thing a future arm can forget.
    pub fn keyword_source(mut self, keyword: Keyword) -> Self {
        self.inner.keyword_source = Some(keyword);
        self
    }

    /// Track H Phase 4k — enter the typed aura builder (returns
    /// [`crate::aura::AuraBuilder`]). Use for raw_rust card scripts
    /// that author auras programmatically; YAML-authored cards keep
    /// using the field-slot DSL (`kind: aura` body).
    ///
    /// Example:
    /// ```ignore
    /// Effect::declarative(card)
    ///     .name("All your Holy Digimon gain +1000 DP")
    ///     .aura()
    ///         .scope(AuraScope::Player(controller))
    ///         .target_filter(|rctx, h| {
    ///             // ... per-permanent filter
    ///             true
    ///         })
    ///         .grants(AuraGrant::Dp { value: 1000, base: false, origin: false })
    ///         .duration(Expiry::EndOfYourTurn)
    ///     .build()
    /// ```
    pub fn aura(self) -> crate::aura::AuraBuilder {
        crate::aura::AuraBuilder::new(self)
    }

    pub fn overclock_with_cost_filter<F>(mut self, filter: F) -> Self
    where
        F: Fn(&EffectReadContext, PermanentHandle) -> bool + Send + Sync + 'static,
    {
        self.inner.overclock_cost_filter = Some(Box::new(filter));
        self
    }

    /// Install a pay-cost closure that gates this effect's execution.
    ///
    /// Dispatch depends on the effect's timing:
    /// - For `EffectTiming::BeforePayCost`: fires during play/digivolve cost
    ///   calculation AFTER reduction accumulation, BEFORE `pay_memory`. Returning
    ///   `false` skips the reduction contribution (the play itself still
    ///   proceeds at full cost). Returning `true` means "cost paid; apply
    ///   reduction".
    /// - For any other triggered timing: fires in `run_queued_effect` AFTER
    ///   the condition passes, BEFORE `process` runs. Returning `false` aborts
    ///   the effect silently (process does not fire). Returning `true` means
    ///   "cost paid; continue to process".
    ///
    /// The closure receives `&mut EffectContext` so it can trash cards,
    /// suspend permanents, or otherwise mutate game state to pay the cost.
    ///
    /// Queued triggered effects may install a `PendingSelection` while paying
    /// the cost. In that case the effect parks before `process`, resumes only
    /// after the selection chain resolves, and can be discarded by calling
    /// `EffectContext::decline_pending_pay_cost()` from the selection
    /// callback.
    ///
    /// Phase 5 dispatch wires up in Tasks 3-4.
    pub fn pay_cost_fn<F>(mut self, f: F) -> Self
    where
        F: Fn(&mut EffectContext) -> bool + Send + Sync + 'static,
    {
        self.inner.pay_cost_fn = Some(Box::new(f));
        self
    }

    /// Alias for [`Self::pay_cost_fn`].
    pub fn pay_cost<F>(self, f: F) -> Self
    where
        F: Fn(&mut EffectContext) -> bool + Send + Sync + 'static,
    {
        self.pay_cost_fn(f)
    }

    /// Install an activation-cost closure that gates a triggered ability.
    ///
    /// Fires in `effect_queue::run_queued_effect_inner` AFTER the
    /// `condition` gate (and after the printed "may you accept" prompt
    /// installed by `.optional()`) but BEFORE the body `process`.
    /// Returning `true` continues to the body; returning `false`
    /// collapses the effect silently — the body does NOT run AND the
    /// OPT slot is consumed for the same activation key (so a card
    /// that can't pay its cost this trigger doesn't get to retry next
    /// trigger event in the same turn).
    ///
    /// Distinct from [`Self::pay_cost_fn`]:
    /// - `pay_cost_fn` is consumed during `BeforePayCost` cost
    ///   calculation for plays/digivolves; the cost is a memory deduction
    ///   or selection of cards to trash before the play resolves.
    /// - `activation_cost` is consumed during triggered-ability
    ///   resolution; the cost is intrinsic to the trigger ("by
    ///   suspending this Tamer", "by returning this Tamer to the
    ///   bottom of the deck") and failure SILENTLY aborts — no decline
    ///   prompt; the player never sees a choice they could not pay.
    ///
    /// Pairs with [`Self::optional`]: the player accepts the trigger,
    /// THEN the activation cost runs. Cost failure after an `.optional()`
    /// accept is NOT treated as a decline — it's a silent cost-impossible
    /// collapse (Working Rule 17).
    ///
    /// Use [`EffectContext::suspend_self_as_cost`] or
    /// [`EffectContext::return_self_to_deck_bottom_as_cost`] for the
    /// two printed cost shapes that occur on Tamer triggered abilities.
    pub fn activation_cost<F>(mut self, f: F) -> Self
    where
        F: Fn(&mut EffectContext) -> bool + Send + Sync + 'static,
    {
        self.inner.activation_cost_fn = Some(Box::new(f));
        self
    }

    /// Attach an activation cost by its DATA `kind`, wiring both the mutating
    /// closure and the read-only [`ActivationCostKind`] probe in one step.
    ///
    /// Preferred over [`Self::activation_cost`] for every printed cost shape
    /// the engine already models: because the two are set together they can
    /// never drift, so the action mask's "can this be paid?" gate and the
    /// resolution path's "pay it" step always agree.
    /// `G-ENGINE-MAIN-ON-FIELD-ACTIVATION-COST-UNPAID`.
    pub fn activation_cost_of_kind(mut self, kind: ActivationCostKind) -> Self {
        self.inner.activation_cost_kind = Some(kind);
        self.inner.activation_cost_fn = Some(Box::new(move |ctx| match kind {
            ActivationCostKind::SuspendSelf => ctx.suspend_self_as_cost(),
            ActivationCostKind::ReturnSelfToDeckBottom => ctx.return_self_to_deck_bottom_as_cost(),
            ActivationCostKind::TrashSelf => ctx.trash_self_as_cost(),
            ActivationCostKind::PlaceSelfAtSecurityBottom => {
                ctx.place_self_at_security(crate::enums::StackPosition::Bottom, false)
            }
        }));
        self
    }

    /// Attach a replacement-effect process for "Would*" timings.
    /// The closure receives a `ReplacementContext` and sets the outcome
    /// (cancel / redirect / substitute / handled) via its helper methods.
    /// Dispatch through `Game::try_replace` lands in Task 2.
    pub fn paid_prevention_filter(mut self, filter: CompiledPredicate) -> Self {
        self.inner.paid_prevention_filter = Some(filter); self
    }
    pub fn dna_subject_probe(
        mut self,
        probe: crate::dsl_cards::step::dna_digivolve::DnaSubjectProbe,
    ) -> Self {
        self.inner.dna_subject_probe = Some(std::sync::Arc::new(probe)); self
    }
    pub fn prevention_all_matching(mut self) -> Self {
        self.inner.paid_prevention_all = true; self
    }
    pub fn paid_self_prevention_all(mut self) -> Self {
        self.inner.paid_self_prevention = true;
        self.inner.paid_prevention_all = true; self
    }
    pub fn paid_self_prevention(mut self) -> Self {
        self.inner.paid_self_prevention = true;
        self
    }

    pub fn replacement_process<F>(mut self, f: F) -> Self
    where
        F: Fn(&mut crate::replacement::ReplacementContext<'_>) + Send + Sync + 'static,
    {
        self.inner.replacement_process = Some(Box::new(f));
        self
    }

    // ── Phase 8 Option builder methods ───────────────────────────────────

    /// Mark this effect as an Option's [Main] body. Sets timing to
    /// `OptionMain` and raises `option_main`. Dispatch lands in Task 2.
    pub fn option_main(mut self) -> Self {
        self.inner.timing = EffectTiming::OptionMain;
        self.inner.option_main = true;
        self
    }

    /// Attach an Option-use requirement predicate. When this condition is
    /// true, the option may be used even if no matching-color Digimon/Tamer is
    /// present.
    pub fn option_color_requirement_bypass_condition<F>(mut self, f: F) -> Self
    where
        F: Fn(&EffectReadContext) -> bool + Send + Sync + 'static,
    {
        self.inner.option_color_requirement_bypass = Some(Arc::new(f));
        self
    }

    /// Mark this Option `[Main]` body as owning its own battle-area
    /// placement (see [`Effect::explicit_self_placement`]).
    pub fn explicit_self_placement(mut self) -> Self {
        self.inner.explicit_self_placement = true;
        self
    }

    /// Mark this effect as a Delay Option's body. Sets timing to
    /// `DelayEffect` and records the trigger. Dispatch lands in Task 3.
    pub fn delay(mut self, trigger: DelayTrigger) -> Self {
        self.inner.timing = EffectTiming::DelayEffect;
        self.inner.delay_trigger = Some(trigger);
        self
    }

    /// Control whether a `[Main]` use of this Delay Option places it in the
    /// battle area (`true`, default) or leaves it as a standard Option whose
    /// battle-area placement comes from another clause (e.g. ST14-12).
    pub fn delay_main_places_in_battle_area(mut self, places: bool) -> Self {
        self.inner.delay_main_places_in_battle_area = places;
        self
    }

    /// Record a link cost + host filter on this effect WITHOUT changing its
    /// timing. Used by a Shape-B Digimon's `link_condition` static effect
    /// (`Effect::link_condition(card).link_host(cost, filter)`), where the
    /// link metadata must coexist with `EffectTiming::LinkCondition` rather
    /// than the Option `OptionMain` body timing.
    /// Mark this declarative effect as `<Succession ([X])>`: `filter` picks
    /// which digivolution cards qualify as `[X]` (the topmost one is adopted).
    pub fn succession<F>(mut self, filter: F) -> Self
    where
        F: Fn(&EffectReadContext, crate::selection::SourceSelectionRef) -> bool
            + Send
            + Sync
            + 'static,
    {
        self.inner.succession_filter = Some(Box::new(filter));
        self
    }

    /// Mark a succession effect as adopting ALL matching below-top sources
    /// rather than only the topmost match.
    pub fn succession_all_matching(mut self) -> Self {
        self.inner.succession_all_matching = true;
        self
    }

    /// Mark this declarative effect as a self use-cost increase.
    pub fn use_cost_increase<F>(mut self, f: F) -> Self
    where
        F: Fn(&EffectReadContext) -> i32 + Send + Sync + 'static,
    {
        self.inner.use_cost_increase_fn = Some(Box::new(f));
        self
    }

    pub fn link_host<F>(mut self, cost: u16, digimon_filter: F) -> Self
    where
        F: Fn(&EffectReadContext, PermanentHandle) -> bool + Send + Sync + 'static,
    {
        self.inner.link_cost = Some(cost);
        self.inner.link_filter = Some(Box::new(digimon_filter));
        self
    }

    /// Mark this effect as a Link Option — attaches to a host Digimon for
    /// `cost` memory. `digimon_filter` selects legal hosts at mask time.
    /// Sets timing to `OptionMain` so the effect fires as the Option's
    /// body (Shape-A Plug-In Options). For a Shape-B Digimon self
    /// link-condition use `link_host` on a `link_condition` builder instead.
    pub fn link<F>(self, cost: u16, digimon_filter: F) -> Self
    where
        F: Fn(&EffectReadContext, PermanentHandle) -> bool + Send + Sync + 'static,
    {
        let mut builder = self.link_host(cost, digimon_filter);
        builder.inner.timing = EffectTiming::OptionMain;
        builder
    }

    /// Mark this effect as a Training Option body. Sets timing to
    /// `OptionMain` and raises `training`. Dispatch lands in Task 5.
    pub fn ordinary_field_option(mut self) -> Self {
        self.inner.delay_trigger = None;
        self.inner.ordinary_field_option = true;
        self
    }

    pub fn delay_cost_in_body(mut self) -> Self {
        self.inner.delay_cost_in_body = true;
        self
    }

    pub fn training(mut self) -> Self {
        self.inner.timing = EffectTiming::OptionMain;
        self.inner.training = true;
        self
    }

    /// Mark this effect as sideways-inherited from a linked card onto its
    /// host. The effect's timing is preserved (e.g. `.start_of_your_turn()`
    /// + `.linked()` fires at the host's StartOfYourTurn, not at OnPlay).
    /// Phase 8 Task 4 — dispatched in `enqueue_from_permanent` which scans
    /// the host's `linked_cards` for `.linked` effects at every triggered
    /// timing dispatch.
    ///
    /// Mutually exclusive with `.inherited()` — linked cards grant their
    /// effect to the host, not to stack-above levels.
    pub fn linked(mut self) -> Self {
        self.inner.linked = true;
        self
    }

    /// Chainable `inherited` flag — raises the `inherited` marker without
    /// clobbering timing. Use when a non-digivolution-stack effect needs
    /// the sideways-inheritance flag (Phase 8 Task 5: Training Option
    /// sideways scan matches `effect.inherited` on the Training card).
    ///
    /// Distinct from the `Effect::inherited(card)` constructor, which
    /// forces `timing = None` for declarative digivolution-stack effects.
    pub fn inherited(mut self) -> Self {
        self.inner.inherited = true;
        self
    }

    /// See [`Effect::acts_as_option`].
    pub fn acts_as_option(mut self) -> Self {
        self.inner.acts_as_option = true;
        self
    }

    pub fn build(mut self) -> Effect {
        debug_assert!(
            !(self.inner.linked && self.inner.inherited),
            ".linked() and .inherited() are mutually exclusive — a linked card's effects apply to its host, not to stack-above levels"
        );
        // A pending effect whose trigger conditions are no longer met can't
        // activate (§15-4-4-5): the activation-time gate re-reads the
        // trigger qualifier before the processing conditions.
        if let Some(qualifier) = self.inner.trigger_qualifier.clone() {
            let processing = self.inner.condition.take();
            self.inner.condition = Some(Arc::new(move |rctx: &EffectReadContext| {
                qualifier(rctx) && processing.as_ref().is_none_or(|c| c(rctx))
            }));
        }
        self.inner
    }
}

/// Trait implemented by each card's effect script.
/// One struct per card_id; returns the card's effects parameterized by handle.
pub trait CardEffect: Send + Sync {
    fn effects(&self, card: CardHandle) -> Vec<Effect>;

    /// The per-slot `<Partition (A & B)>` source specs this card prints, in
    /// printed order — general_rule.pdf §16-3: "the 'specified cards'
    /// refers to the cards that meet the conditions shown in parentheses in
    /// the <Partition> icon text".
    ///
    /// The synthesized `Keyword::Partition` body
    /// ([`crate::cards::keyword_effects::keyword_to_auto_effect`]) consults
    /// this at fire time so it can enforce §16-29-1 (the trigger needs 1 of
    /// EACH specified card in the stack) and §16-29-4 (exactly 1 of each is
    /// played — "a player can't choose to only play one or some"). DCGO's
    /// analogue is `CardEffectFactory/KeyWordEffects/Partition.cs`'s
    /// `List<PartitionCondition>`, which filters the digivolution cards into
    /// one candidate list PER SLOT.
    ///
    /// `None` — the card does not author slot specs (a printed `<Partition>`
    /// with no registered script, or a raw_rust script that owns its own
    /// body); the keyword body then falls back to its slot-blind pick.
    fn partition_slots(&self, _inherited: bool) -> Option<Arc<Vec<CompiledPredicate>>> {
        None
    }
}

/// Foreign-card variant of [`enumerate_refireable_effects`] (BT15-102
/// Apocalymon): enumerate the refireable effects PRINTED ON `card_id` — a
/// card object that is a digivolution source of `carrier`, not a battle-area
/// top card — constructed AGAINST the carrier, so the effect bodies read the
/// carrier as "this Digimon".
///
/// DCGO parity: `selectedCard.EffectList_ForCard(timing, card)` builds the
/// selected card's effect list with `card` = the CARRIER's card source, so
/// every closure captured "this card" is the carrier; the placed card only
/// contributes its printed text. We mirror that exactly by querying
/// `game.effects_for_card(card_id, carrier_top_handle)` — the registry entry
/// for the foreign `card_id` instantiated with the carrier's top-card handle.
///
/// The returned entries carry `card_id` = the foreign card and
/// `source_card` / `source` = the carrier's top card / permanent, which is
/// precisely the pair `run_queued_effect` re-resolves at execution time
/// (liveness = "carrier top card is still live", effect list = the foreign
/// card's, "this Digimon" = the carrier).
pub fn enumerate_refireable_effects_for_card(
    game: &crate::game::Game,
    card_id: &str,
    carrier: PermanentHandle,
    timing_key: &str,
) -> Vec<ReFireableEffect> {
    let Some(perm) = game
        .players
        .get(carrier.player as usize)
        .and_then(|p| p.battle_area.get(carrier.index as usize))
    else {
        return Vec::new();
    };
    let top = perm.top_card();
    let carrier_card = top.handle();
    let source_kind = game.effect_source_kind_for_handle(carrier_card);

    let Some(effects) = game.effects_for_card(card_id, carrier_card) else {
        return Vec::new();
    };

    effects
        .iter()
        .enumerate()
        .filter(|(_, effect)| effect.timing_key() == timing_key)
        .filter(|(_, effect)| effect.can_be_refired())
        .map(|(slot, effect)| ReFireableEffect {
            effect_id: slot as EffectId,
            source_card: carrier_card,
            source: carrier,
            source_kind,
            attribution_source_card: None,
            attribution_source_kind: None,
            bypass_once_per_turn: false,
            controller: carrier.player,
            card_id: card_id.to_string(),
            timing: effect.timing,
            timing_key: timing_key.to_string(),
        })
        .collect()
}

pub fn enumerate_refireable_effects(
    game: &crate::game::Game,
    source: PermanentHandle,
    timing_key: &str,
) -> Vec<ReFireableEffect> {
    let Some(perm) = game
        .players
        .get(source.player as usize)
        .and_then(|p| p.battle_area.get(source.index as usize))
    else {
        return Vec::new();
    };
    let stack_size = perm.card_sources.len();
    let is_deletion = timing_key == "on_deletion";
    // CR 4.3 §16-47 (`<Succession>`): a permanent gains every non-inherited,
    // non-linked face effect of its topmost specified digivolution card, so
    // refires (`BT24-102` Homeros, `BT11-112`, etc.; DCGO `EffectList` +
    // `CopyDigivolutionCardEffects`) must see adopted `[On Play]` /
    // `[When Digivolving]` effects as well as `[On Deletion]`.
    let adopted = if timing_key != "option_main" {
        game.succession_source_indices(source)
    } else {
        Vec::new()
    };
    let mut candidates = Vec::new();
    let stack_sources = perm
        .card_sources
        .iter()
        .enumerate()
        .rev()
        .filter(|(index, _)| {
            is_deletion || *index + 1 == stack_size || adopted.contains(index)
        })
        .map(|(index, card)| (Some(index), card));
    let linked_sources = perm
        .linked_cards
        .iter()
        .filter(|_| is_deletion)
        .map(|card| (None, card));
    for (stack_index, card) in stack_sources.chain(linked_sources) {
        if card.face_down && stack_index.is_some_and(|idx| idx + 1 < stack_size) {
            continue;
        }
        let source_card = card.handle();
        let source_kind = game.effect_source_kind_for_handle(source_card);
        let source_kind = if timing_key == "option_main" {
            if source_kind != crate::enums::EffectSourceKind::Digimon
                || !game
                    .card_data_for_handle(source_card)
                    .is_some_and(|card| card.dual.is_some())
            {
                continue;
            }
            crate::enums::EffectSourceKind::Option
        } else {
            source_kind
        };
        let card_id = card.card_id(&game.card_data);
        let Some(effects) = game.effects_for_card(card_id, source_card) else {
            continue;
        };
        for (slot, effect) in effects.iter().enumerate() {
            if effect.timing_key() != timing_key {
                continue;
            }
            let eligible = if is_deletion {
                !effect.security
                    && !effect.declarative
                    && !effect.trash_zone
                    && match stack_index {
                        Some(index) => crate::game::Game::source_effect_is_active(
                            index, stack_size, adopted.contains(&index), effect,
                        ),
                        None => effect.linked || effect.inherited,
                    }
            } else if stack_index.is_some_and(|idx| idx + 1 < stack_size) {
                effect.can_be_refired() && crate::game::Game::is_adoptable_effect(effect)
            } else {
                effect.can_be_refired()
            };
            if eligible {
                candidates.push(ReFireableEffect {
                    effect_id: slot as EffectId,
                    source_card,
                    source,
                    source_kind,
                    attribution_source_card: None,
                    attribution_source_kind: None,
                    bypass_once_per_turn: false,
                    controller: source.player,
                    card_id: card_id.to_string(),
                    timing: effect.timing,
                    timing_key: timing_key.to_string(),
                });
            }
        }
    }
    candidates
}

/// The cost kind a `BeforePayCost` reducer keyed on another card's
/// declaration answers. CR 4.3 7-1-1 (playing a card with a play cost) and
/// 9-1-1 (using an Option) are different declarations: "When one of your [X]
/// cards would be played" never reduces an Option use, and "When you would use
/// an [X] Option" never reduces a play. DCGO keys the former on
/// `cardSource.HasPlayCost` (Kyo Sawashiro BT25_088.cs:98-103), false for any
/// Option (CEntity_Base.cs:340), and the latter on `HasUseCost`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReducerCostScope {
    /// No restriction (field reducers scoped by `active_when` / `condition`,
    /// a card's own reducer, digivolve reducers).
    #[default]
    Any,
    /// A play cost only.
    PlayOnly,
    /// An Option-use cost only.
    OptionUseOnly,
}
