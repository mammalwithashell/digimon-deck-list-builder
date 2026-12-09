//! Clause types — triggered (with `when:` + `process:`) vs declarative
//! (with `kind:` discriminator). Spec §3.5.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::predicate::PredicateSpec;
use crate::step::{BindingRef, StackPosition, StepSpec};

/// A clause is either triggered or declarative. Untagged serde enum —
/// presence of `when:` ⇒ triggered; presence of `kind:` ⇒ declarative.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum ClauseSpec {
    Triggered(TriggeredClause),
    Declarative(DeclarativeClause),
}

impl ClauseSpec {
    pub fn as_triggered(&self) -> Option<&TriggeredClause> {
        match self {
            ClauseSpec::Triggered(t) => Some(t),
            _ => None,
        }
    }
    pub fn as_declarative(&self) -> Option<&DeclarativeClause> {
        match self {
            ClauseSpec::Declarative(d) => Some(d),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TriggeredClause {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,

    pub when: TimingSet,

    #[serde(default, skip_serializing_if = "ClauseScope::is_face_up")]
    pub scope: ClauseScope,

    /// Optional short effect summary displayed when the clause activates.
    /// Authored in `en-US`; used as the canonical localization key when
    /// translated. See spec §7b.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,

    /// Explicit localization key override. If absent, derived positionally
    /// as `<card_id>.clause[<index>].summary`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_key: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_when: Option<PredicateSpec>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<PredicateSpec>,

    /// The clause's TRIGGER QUALIFIER: the part of a trigger-type effect's
    /// trigger condition that qualifies the event -- "When one of your
    /// Digimon **with 4000 DP or less** is played", "When any of your **[TS]
    /// trait** Digimon win a battle", "When **this Digimon** deletes your
    /// opponent's Digimon in battle". Decided when the event triggers the
    /// effect: an effect whose `trigger_if` is false then never triggers,
    /// even if a sibling effect in the same pool makes it true before it
    /// would activate (§15-8-3-1, §15-8-3-4); what it names is read in the
    /// triggered state (live while the event's referent is on the field, its
    /// last-known information once it has left, §15-8-3-8). Re-checked at
    /// activation only as "no longer met" (§15-4-4-5).
    ///
    /// `condition` / `active_when` stay PROCESSING conditions ("..., if that
    /// Digimon is level 4 or higher, ..."): an effect triggers regardless of
    /// them and they are read when it activates (§15-8-3-9-1, §15-8-3-9-3).
    /// Rule of thumb from the printed text: "When [a Digimon that is Y] does
    /// X" puts Y here; "When X happens, if Y, do Z" puts Y in `condition`.
    /// The turn scope (`your_turn` / `all_turns`) and the source's own state
    /// stay in `active_when`. Lowers to `Effect::trigger_qualifier`.
    /// G-ENGINE-OBSERVER-TRIGGER-QUALIFIER-NOT-CHECKED-AT-TRIGGER.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_if: Option<PredicateSpec>,

    /// Per-timing condition overrides (G-SHARED-OPT-HETEROGENEOUS-TIMING). For a
    /// clause whose `when:` lists MULTIPLE heterogeneous timings sharing ONE
    /// once-per-turn counter but each gated by a *different* condition, list one
    /// entry per timing here. When a clause fires from timing `T`, the
    /// matching entry's `condition` is AND-ed onto the clause-level `condition`
    /// / `active_when`; a timing with no entry uses only the clause-level gates.
    /// Mirrors DCGO's pattern of two `ActivateClass` instances sharing a
    /// `SetHashString` but each carrying its own `CanUseCondition`
    /// (ST24-11 Rosemon clause 2: OnSuspend + OnDigivolutionCardTrashed;
    /// BT25-029 MirageGaogamon clause 2: OnAddToHand + OnDigivolutionCardTrashed).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub timing_conditions: Vec<TimingCondition>,

    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,

    /// Force the explicit outer accept/decline confirm for an `optional: true`
    /// clause even when its first body step is itself declinable (where the
    /// lowering would normally let the inner PASS double as the decline).
    /// Use for DCGO's always-shown initial Yes/No (`SetIsSkippable` bool
    /// prompt) — declining the outer confirm drops the queued effect before
    /// its body runs, so a `once_per_turn` use is NOT consumed (DCGO
    /// `RemoveUse` semantics). G-OPT-REFUND-ON-DECLINE.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub outer_prompt: bool,

    /// A MANDATORY clause that is one required target pick plus actions on
    /// that pick is NOT activatable while the pick has no candidate: DCGO
    /// gates the effect's `CanActivateCondition` on
    /// `HasMatchConditionPermanent`, so with no legal target it never enters
    /// the trigger-order list (no `TriggerOrder` entry, no once-per-turn use).
    /// Whether DCGO gates this way is a per-card fact (BT25-059 Ceresmon's
    /// mandatory pick does NOT gate and still spends its OPT), so it is
    /// declared per clause, not derived from the body shape.
    /// BT20-014 SaviorHuckmon. G-ENGINE-TRIGGER-ORDER-NO-TARGET-ENTRY.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub requires_target_to_activate: bool,

    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub once_per_turn: bool,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_per_turn: Option<u8>,

    /// The clause's effects are OPTION effects rather than effects of the card
    /// carrying the clause. Printed "Activate 1 [Main] effect on this card's
    /// Option side" (BT25-104, LM-068): official Q&A Q6496/Q6498 - an effect
    /// activated from a DUAL card's Option side "is treated as an Option card
    /// effect ... Because it isn't a Digimon effect", so a Digimon that isn't
    /// affected by Digimon effects (EX10-010) still takes it. DCGO
    /// `ActivateMainOfOptionSide` (`SetIsDigimonEffect(false)`). The clause is
    /// queued with `EffectSourceKind::Option`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub as_option_effect: bool,
    /// Share one [Once Per Turn] / [N Per Turn] counter with every other
    /// clause on the same card face carrying the same label. For ONE printed
    /// effect whose triggers the DSL has to split into separate clauses
    /// (different `trigger_if` per trigger): official Q1550 / CR 4.3 §15-14-1,
    /// "no matter which timing the effect is triggered at, it is still the
    /// same effect". BT21-029 Medusamon: deletion arm + security arm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opt_group: Option<String>,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub process: Vec<StepSpec>,
}

/// One entry of `timing_conditions:` (G-SHARED-OPT-HETEROGENEOUS-TIMING): a
/// condition predicate that gates ONLY the named timing of a shared-OPT
/// multi-timing clause.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TimingCondition {
    pub when: Timing,
    pub condition: PredicateSpec,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum TimingSet {
    Single(Timing),
    Multi(Vec<Timing>),
}

/// Every value allowed in `when:`. Maps 1:1 to a variant of
/// `crate::enums::EffectTiming` at lowering time (Phase 2). Spec §3.6.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Timing {
    OnPlay,
    WhenDigivolving,
    WhenAttacking,
    EndOfAttack,
    /// "[All Turns] At the end of a battle, …" -- the end of the battle timing
    /// (§14-2-5): after every effect triggered by the battle (the loser's
    /// [On Deletion], `on_ally_won_battle`) has resolved. Lowers to
    /// `EffectTiming::EndOfBattle`.
    EndOfBattle,
    OnAttack,
    OnBlock,
    OnAllyAttack,
    OnOpponentAttack,
    OnDeletion,
    OnAnyDeletion,
    /// Board-wide battle-winner observer: "[All Turns] When any of your [X]
    /// Digimon win a battle, …" (`when: on_ally_won_battle`, BT25-020 Marsmon;
    /// G-DSL-BATTLE-WINNER-BOARDWIDE). Triggered by the battle (§14-2-4): rides
    /// the `BattleResult` dispatch, pending with the loser's [On Deletion] in
    /// one pool, turn player first (§15-4-3-5-1). NO
    /// forced self-filter (unlike the carrier-scoped
    /// `source_deleted_battle_opponent` idiom on `on_any_deletion`). Gate scope
    /// via `trigger_if:` — `event_winner_owner: you` (the winner's controller)
    /// and `event_winner_trait_has: <trait>` (the winner's trait). Never fires
    /// on a tie (mutual destruction — no winner) or a direct player attack.
    /// The battle qualifier ("any of your [TS] trait Digimon", "this
    /// Digimon", "deletes ... in battle": `event_winner_*`,
    /// `event_battle_deleter`, `event_battle_surviving_deleter`) is the
    /// trigger qualifier: author it in `trigger_if:`, decided when the battle
    /// triggers the effect (§15-8-3-1, §15-8-3-4; `dsl-lint` warns when a
    /// `condition` / `active_when` reads it). `condition` / `active_when`
    /// are processing conditions, read at activation.
    OnAllyWonBattle,
    /// Hand-discard observer: "[All Turns] When your hand is trashed from, …"
    /// (`when: on_discard_hand`, BT25-080/084; ST16-14; G-ENGINE-ON-DISCARD-HAND).
    /// Fires ONCE after an EFFECT trashes ≥1 card from a player's hand (a draw,
    /// mulligan, or rule discard never fires it). Gate with
    /// `event_discard_player: you` ("your hand", BT25-080/084) and, for
    /// own-effect-only ("one of YOUR effects", ST16-14 Matt Ishida),
    /// `event_caused_by_own_effect: true`.
    OnDiscardHand,
    /// Deck-add observer: "[Your Turn] When your effects add to decks, …"
    /// (`when: on_add_to_deck`, BT26-001 Yokomon / BT26-015 Butenmon /
    /// BT26-060 Chronomon: Destroy Mode). Fires ONCE after an EFFECT adds ≥1
    /// card to either player's deck (top or bottom) from outside it — a
    /// permanent / stack, trash, hand, security or digivolution card. Cards
    /// revealed from the deck and put back, and Digi-Eggs routed to the
    /// Digi-Egg deck, never fire it. Gate "your effects" with
    /// `event_caused_by_own_effect: true` in `trigger_if:`. Mirrors DCGO
    /// `OnAddLibraryAnyone` + `CanTriggerOnAddLibrary`. G-ENGINE-ON-ADD-TO-DECK.
    OnAddToDeck,
    OnEnterFieldAnyone,
    OnAnyDigimonPlayed,
    OnAllyPlayed,
    OnLeaveField,
    OnSuspend,
    OnUnsuspend,
    /// `[All Turns]`-style observer: an EFFECT added one or more cards to a
    /// player's hand (return-to-hand, security/trash/deck/reveal-to-hand, …).
    /// Gate the gaining player with `event_add_to_hand_player:` and effect-vs-draw
    /// with `event_is_effect_initiated:` inside `trigger_if:`. See
    /// G-ON-ADD-TO-HAND-OBSERVER.
    OnAddToHand,
    OnHatch,
    OnMove,
    OnDigivolve,
    OnDnaDigivolve,
    #[serde(rename = "on_digixros")]
    OnDigixros,
    OnOpponentSecurityRemoved,
    OnOwnSecurityRemoved,
    OnDigivolutionCardTrashed,
    /// `[All Turns]`-style observer: the TOP stacked card of a Digimon was
    /// trashed -- "When the top stacked card of any of your [Armor Form] trait
    /// Digimon is trashed" (BT21-094). Fired ONCE per <De-Digivolve> instance
    /// with every card it trashed (§16-12-1 / §16-12-5: the cards are trashed
    /// starting with the top card, all at the same time) and by <Armor Purge>
    /// (§16-19) -- DCGO `EffectTiming.WhenTopCardTrashed`. Distinct from
    /// `on_digivolution_card_trashed`: a top card is not a digivolution card
    /// (§4-8-1), so those observers do NOT see these trashes. The host rides
    /// on the trigger context (`event_host_*` leaves, e.g.
    /// `event_host_is_own_digimon`). Lowers to `EffectTiming::OnTopCardTrashed`.
    /// G-DSL-TOP-CARD-TRASHED-TIMING.
    OnTopCardTrashed,
    /// Source-ADDED observer: an EFFECT placed one or more cards into a
    /// permanent's digivolution cards — "[Your Turn] [Once Per Turn] When
    /// your effect places a digivolution card under this Digimon, gain 1
    /// memory" (BT7-056 Dorumon; EX7-005 Kapurimon; BT25-005 Pagumon;
    /// `when: on_add_digivolution_cards`). Lowers to
    /// `EffectTiming::OnAddDigivolutionCards`. Fires ONCE per host per
    /// placing-effect batch (rule 15-5-2; DCGO `AddDigivolutionCardsBottom` /
    /// `AddDigivolutionCardsTop` fire once per added list) and ONLY for
    /// effect-driven placement — normal / DNA digivolution, DigiXros and
    /// Assembly material consumption, and App Fusion never fire it (DCGO
    /// passes a `null` `cardEffect` on those paths and
    /// `CanTriggerOnAddDigivolutionCard` requires a non-null one). Placing a
    /// card whose own inherited effect carries this timing DOES trigger it
    /// (rule 15-5-3). Board-wide fan-out with NO forced host filter — gate
    /// scope in `trigger_if:` with `event_host_permanent_is_source: true`
    /// ("under THIS Digimon"), `event_caused_by_own_effect: true` ("one of
    /// YOUR effects"), and `event_added_card_any: { <card predicate> }` (the
    /// batch's card gate, DCGO `cardCondition` — ANY added card must match).
    /// The single-card `event_card_*` leaves are NOT populated on this timing
    /// because the event is a batch; use `event_added_card_any`.
    OnAddDigivolutionCards,
    /// `[All Turns]`-style observer: a digivolution source was RETURNED to the
    /// bottom of a player's deck (not trashed) — "when any [Vemmon] return to
    /// the bottom of the deck from this Digimon's digivolution cards" (BT21-058,
    /// BT18-065). Gate host-scope with `trigger_if:
    /// { event_host_permanent_is_source: true }` and the returned card's name
    /// with `event_card_name_contains:`. Distinct from
    /// `on_digivolution_card_trashed`. G-ENGINE-DIGIVOLUTION-CARD-RETURNED-TO-DECK-BOTTOM.
    OnSourceReturnedToDeckBottom,
    OnSecurityCheck,
    OnCheckFaceUpSecurity,
    OnLoseSecurity,
    OnDiscardSecurity,
    OnSecurity,
    OnOptionPlaced,
    OnOptionTrashed,
    /// `when: on_use_option` — board-wide observer that fires when ANY player
    /// uses an Option card (engine `EffectTiming::OnUseOption`, dispatched to
    /// every battle-area permanent of BOTH players after the use cost is paid
    /// and AFTER the Option's own [Main] body has fully resolved — DCGO
    /// `UseOptionClass.UseOption` STACKS the `OnUseOption` skill infos and
    /// runs `OptionSkill` inline, and the official BT3-096 Q&A reads "It can
    /// be activated after activating the used Option card's [Main] effect").
    /// The engine defers the observers via `Game::on_use_option_armed` /
    /// `fire_on_use_option_observers` (`OptionResolutionPhase::OnUseOptionDrain`)
    /// so a body that parks a selection or claims `pending_option` still
    /// fires them exactly once. Printed
    /// shapes: "[All Turns] When a player uses an Option card, …" (BT3-096
    /// Mimi Tachikawa) and "[Your Turn] When you use [TS] trait Option cards,
    /// …" (BT25-091 Monica Simmons). Scope the actor with `active_when:`
    /// (`your_turn` / `all_turns`). G-DSL-ON-USE-OPTION-TIMING.
    OnUseOption,
    OnPlaceSecurity,
    OnAddedToSecurity,
    OnFaceUpSecurityIncreased,
    Main,
    StartOfYourTurn,
    StartOfOpponentsTurn,
    StartOfYourMainPhase,
    /// Start of the opposing player's Main phase (after breeding).
    StartOfOpponentsMainPhase,
    EndOfYourTurn,
    EndOfOpponentsTurn,
    /// Printed "[End of All Turns]" -- the end of EITHER player's turn. As a
    /// `kind: delay` `trigger:` it is the optional every-turn-end `<Delay>` window
    /// after the placing turn (P-193). As a triggered clause's `when:` it expands
    /// to `end_of_your_turn` + `end_of_opponents_turn`.
    EndOfAllTurns,
    EndOfYourNextTurn,
    EndOfOpponentsNextTurn,
    UntilNextUnsuspend,
    OnAttackTargetChange,
    MainFromHand,
    MainOnField,
    MainFromTrash,
    Counter,
    BeforePayCost,
    /// Sibling of `before_pay_cost` for observer-style triggered bodies
    /// (e.g. "[Your Turn] When this Digimon would DNA digivolve into a
    /// green Digimon card, gain 1 memory."). Fires at the same dispatch
    /// point as `before_pay_cost` but runs the clause's `process:` body
    /// instead of accumulating cost reduction. Pair with
    /// `cost_target: { ... }` predicates inside `active_when:` to gate on
    /// the digivolve-target card's traits/colors/level/name.
    /// G-BEFORE-PAY-COST-GAIN-MEMORY (Phase 2 Track H closure).
    BeforePayCostObserve,
    Delayed,
    /// DigiLink Shape-B: "when this Digimon gets linked" (`when: when_linked`).
    /// Use on a `scope: linked` effect; lowers to `OnLink` + a self-filter.
    WhenLinked,
    /// DigiLink host-side: "[When Linked] when a card gets linked **to this
    /// Digimon**" (`when: when_card_linked_to_this`). The effect lives on the
    /// HOST (a face-up `scope`), not on the linked card. Lowers to `OnLink`
    /// + a host self-filter (`event_permanent == source_permanent`) so it
    /// fires once for the host the card actually attached to and not for a
    /// sibling host. Mirrors DCGO `CardEffectCommons.CanTriggerWhenLinked`.
    WhenCardLinkedToThis,
    /// DigiLink host-side pre-link **replacement**: "when a card **would** link
    /// **to this Digimon**" (`when: when_would_link_to_this`). The effect lives
    /// on the HOST (a face-up `scope`). Lowers to a `WhenWouldLink` REPLACEMENT
    /// effect (not a triggered observer) + a host self-filter
    /// (`pending_link_host() == source_permanent`) so it fires only while the
    /// linking card is attaching to THIS permanent. Pair with an `optional`
    /// clause + a `reduce_link_cost` step to express "you may reduce the cost"
    /// (Gap 5 — BT25-004 Tapmon / BT25-045 Onmon). Filter the would-link card's
    /// traits via `active_when: { would_link_card_trait_any_of: [...] }`.
    WhenWouldLinkToThis,
    /// DigiLink board-wide observer: "[Your Turn] When your Digimon get
    /// linked, …" (`when: on_any_link`). Fires for EVERY link event the
    /// engine dispatches — no forced self/host filter (unlike `when_linked` /
    /// `when_card_linked_to_this`). Gate the scope with `trigger_if:`
    /// predicates: `event_target_owner: you` (the link HOST's controller),
    /// `event_card_trait_has:` (the just-linked card's traits), and the turn
    /// with `active_when: { your_turn: true }`. Mirrors DCGO `CanTriggerWhenLinked` with a
    /// board-wide `PermanentCondition` (BT21-084 / BT21-101 / P-217 / P-241).
    /// G-DSL-WHEN-ANY-OWN-DIGIMON-LINKED.
    OnAnyLink,
    /// Board-wide observer: "When effects trash any of your Digimon's link
    /// cards" (`when:` / delay `trigger: on_link_card_trashed`). Rides
    /// `EffectTiming::OnLinkedCardTrashed` (DCGO `OnLinkCardDiscarded`). The
    /// effect-initiated trash path carries the host (`event_host_card` /
    /// `event_host_permanent`), the trashed card (`event_card`) and the cause;
    /// gate with `event_host_is_own_digimon` / `event_is_effect_initiated`,
    /// and restrict a follow-up link to "those Digimon" with `link_cards`
    /// `host_filter: { is_event_host: true }` (EX10-070).
    /// G-DSL-ON-LINK-CARD-TRASHED-DELAY.
    OnLinkCardTrashed,
    /// This physical card was trashed from the deck by an effect.
    OnDiscardDeck,

}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ClauseScope {
    #[default]
    FaceUp,
    Inherited,
    Both,
    Linked,
    Security,
    /// Printed `[Trash]` timing scope: the clause is active ONLY while the
    /// card sits in its owner's trash (e.g. BT20-084 "[Trash] When any of
    /// your Digimon are played, ..."). Lowered to `Effect::trash_zone`; the
    /// engine's `EnteredField` trash scan enqueues ONLY trash-scoped
    /// clauses, and the battle-area top-card scan skips them.
    Trash,
}

impl ClauseScope {
    pub(crate) fn is_face_up(&self) -> bool {
        matches!(self, ClauseScope::FaceUp)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
// NOTE: DeclarativeClause deliberately omits `deny_unknown_fields` because the
// free-form `body` IndexMap (via `#[serde(flatten)]`) absorbs per-kind fields
// whose schema is enforced by Task 9's `typed_body()`. Serde does not allow
// `deny_unknown_fields` together with `flatten` on the same struct.
pub struct DeclarativeClause {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,

    pub kind: DeclarativeKind,

    #[serde(default, skip_serializing_if = "ClauseScope::is_face_up")]
    pub scope: ClauseScope,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_when: Option<PredicateSpec>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_key: Option<String>,

    /// Free-form body keyed by clause-kind — validated in Task 9 via `typed_body()`.
    /// Storing as `IndexMap<String, serde_yml::Value>` preserves key order
    /// for the pretty-printer.
    #[serde(flatten)]
    #[schemars(skip)]
    pub body: IndexMap<String, serde_yml::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeclarativeKind {
    Aura,
    #[serde(alias = "cost_assignment")]
    CostReduction,
    Replacement,
    Partition,
    AceOverflow,
    GrantKeyword,
    Delay,
    LinkRequirement,
    LinkCondition,
    FloodGate,
    AltPathRegistration,
    RawRust,
    // `<Succession ([X])>` — G-ENGINE-SUCCESSION-KEYWORD. (A plain comment: a
    // doc comment here turns the schema's string enum into a oneOf.)
    Succession,
    // G-ENGINE-OPTION-SELF-USE-COST-INCREASE.
    UseCostIncrease,
}

// ---------------------------------------------------------------------------
// Task 9 — typed per-kind declarative-clause bodies
// ---------------------------------------------------------------------------

/// The typed body variant for a [`DeclarativeClause`], obtained via
/// [`DeclarativeClause::typed_body`]. One enum arm per [`DeclarativeKind`].
#[derive(Debug, Clone, PartialEq)]
pub enum TypedDeclarativeBody {
    Aura(AuraBody),
    CostReduction(CostReductionBody),
    Replacement(ReplacementBody),
    Partition(PartitionBody),
    AceOverflow(AceOverflowBody),
    GrantKeyword(GrantKeywordBody),
    Delay(DelayBody),
    LinkRequirement(LinkRequirementBody),
    LinkCondition(LinkRequirementBody),
    FloodGate(FloodGateBody),
    AltPathRegistration(AltPathRegistrationBody),
    RawRust(RawRustClauseBody),
    Succession(SuccessionBody),
    UseCostIncrease(UseCostIncreaseBody),
}

impl DeclarativeClause {
    /// Deserialize the free-form `body` map into the typed variant matching
    /// `self.kind`. Returns `Err` if the body does not match the kind's schema.
    pub fn typed_body(&self) -> Result<TypedDeclarativeBody, serde_yml::Error> {
        use serde_yml::Value;

        let value = Value::Mapping(
            self.body
                .iter()
                .map(|(k, v)| (Value::String(k.clone()), v.clone()))
                .collect(),
        );

        Ok(match self.kind {
            DeclarativeKind::Aura => TypedDeclarativeBody::Aura(serde_yml::from_value(value)?),
            DeclarativeKind::CostReduction => {
                TypedDeclarativeBody::CostReduction(serde_yml::from_value(value)?)
            }
            DeclarativeKind::Replacement => {
                TypedDeclarativeBody::Replacement(serde_yml::from_value(value)?)
            }
            DeclarativeKind::Partition => {
                TypedDeclarativeBody::Partition(serde_yml::from_value(value)?)
            }
            DeclarativeKind::AceOverflow => {
                TypedDeclarativeBody::AceOverflow(serde_yml::from_value(value)?)
            }
            DeclarativeKind::GrantKeyword => {
                TypedDeclarativeBody::GrantKeyword(serde_yml::from_value(value)?)
            }
            DeclarativeKind::Delay => TypedDeclarativeBody::Delay(serde_yml::from_value(value)?),
            DeclarativeKind::LinkRequirement => {
                TypedDeclarativeBody::LinkRequirement(serde_yml::from_value(value)?)
            }
            DeclarativeKind::LinkCondition => {
                TypedDeclarativeBody::LinkCondition(serde_yml::from_value(value)?)
            }
            DeclarativeKind::FloodGate => {
                TypedDeclarativeBody::FloodGate(serde_yml::from_value(value)?)
            }
            DeclarativeKind::AltPathRegistration => {
                TypedDeclarativeBody::AltPathRegistration(serde_yml::from_value(value)?)
            }
            DeclarativeKind::RawRust => {
                TypedDeclarativeBody::RawRust(serde_yml::from_value(value)?)
            }
            DeclarativeKind::Succession => {
                TypedDeclarativeBody::Succession(serde_yml::from_value(value)?)
            }
            DeclarativeKind::UseCostIncrease => {
                TypedDeclarativeBody::UseCostIncrease(serde_yml::from_value(value)?)
            }
        })
    }
}

// ---------------------------------------------------------------------------
// Per-kind body structs
// ---------------------------------------------------------------------------

/// Body for `kind: aura` — static continuous effect applied to matching
/// permanents while the source is on field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AuraBody {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<PredicateSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_player: Option<crate::common::PlayerRef>,
    /// DP grant added to each matching target. A `FormulaSpec`
    /// (unify-dsl-scalar-and-comparators): a bare int `dp_modifier: 3000` is a
    /// literal, a map is a runtime formula over board state. The retired
    /// `dp_modifier_fn` key survives as a deserialize alias. At compile time a
    /// literal routes to the compiled `dp_modifier` integer and any other
    /// formula to `dp_modifier_fn`, byte-identical to the pre-unification form.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "dp_modifier_fn"
    )]
    pub dp_modifier: Option<crate::formula::FormulaSpec>,
    /// Flat `Security A. ±N` grant. Track H §1 — `AuraGrant::SecurityAttack(i32)`.
    /// Installs `ModifierType::SecurityAttackChange` carrying the delta on each
    /// matching target. A `FormulaSpec`: a bare int is a literal grant
    /// ("your Olympos XII Digimon get Security Attack +1"); a map is computed
    /// dynamically over board state. The retired `security_attack_fn` key
    /// survives as a deserialize alias.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "security_attack_fn"
    )]
    pub security_attack: Option<crate::formula::FormulaSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_keyword: Option<GrantKeywordValue>,
    /// G-DSL-AURA-GRANT-TRAITS (EX7-010 Deputymon "[Your Turn] This Digimon
    /// gains the [Three Musketeers] trait"). Each listed trait is ADDED to the
    /// matched permanent's rules identity while the aura is active — lowers
    /// to `ModifierType::ChangeTraits` with `ModifierPayload::Traits { add,
    /// replace: false }` (DCGO `ChangeTraitsClass` appending to `CardTraits`).
    /// Printed traits are never removed; `trait_has` / alt-path `trait_has`
    /// gates read the overlay through `Permanent::synth_identity`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grant_traits: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modifier: Option<String>,
    /// Scalar value for the named `modifier` grant (the modifier's `value`
    /// field). Required for scalar modifiers like `ChangeLinkMax` ("Link +N")
    /// and `ChangeLinkCost`; defaults to `0` when omitted (boolean / flag
    /// modifiers ignore it). Fixes G-ENGINE-AURA-GRANT-LINK-MAX — the aura
    /// path previously installed every named modifier with a hardcoded `0`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modifier_value: Option<i32>,
    /// Name payload for the named `modifier` grant — installs the modifier
    /// with `ModifierPayload::Name { value, base: false }`. Required by
    /// name-carrying modifiers like `CanOnlyDigivolveInto` (EX10-020
    /// "[All Turns] This Digimon can only digivolve into [Apocalymon]" —
    /// judge-quiz Q3 / G-DIGIVOLVE-TARGET-RESTRICTION DSL install). Ignored
    /// by scalar/flag modifiers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modifier_name: Option<String>,
    /// Optional color list payload for `modifier: AddColor` / `ChangeColor`
    /// auras (e.g. BT3-014 Silphymon "is also treated as yellow", BT3-040
    /// Shakkoumon "is also treated as blue").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modifier_colors: Option<Vec<crate::spec::ColorSpec>>,
    /// Structured `synth_identity` payload for a `modifier: TreatAsDigimon`
    /// aura — "all of your [Marcus Damon]s are also treated as a 12000 DP
    /// Digimon" (BT25-104). Lowers to `ModifierPayload::SynthIdentity` on each
    /// matching target. G-DSL-AURA-TREAT-AS-DIGIMON-SYNTH.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synth_identity: Option<crate::step::SynthIdentitySpec>,
    /// Track H §4 — install-once continuous gate. When set, the aura's
    /// modifier installs with `Expiry::UntilCondition` carrying this
    /// predicate. The UntilCondition controller (PR #458) evicts the
    /// modifier as soon as the predicate flips false; per the
    /// printed-semantics rule, `false → true` does NOT re-install.
    /// Distinct from `active_when`, which gates per-tick re-installation
    /// and is symmetric. Use `while_condition` for printed text like
    /// "while opponent has no unsuspended Digimon, this Digimon gains X"
    /// where the eviction is final once it fires. Currently lowers for
    /// self-auras with `dp_modifier`, `security_attack`, or named
    /// `modifier` grants (keyword grants TBD — `KeywordEntry` lacks an
    /// `until_condition` field; tracked separately).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub while_condition: Option<PredicateSpec>,

    /// PUPPETS-G008 / G-OPPONENT-SECURITY-DP-AURA: when `true`, this aura's
    /// `dp_modifier` is contributed to the attacker's `security_dp_adjustment`
    /// during a security battle (the printed text "all of your opponent's
    /// security Digimon get -3000 DP" on cards like ST19-03 / EX7-024).
    /// Lowers to `EffectBuilder::applies_to_opponent_security_dp()`. The
    /// aura must be inherited so the flag rides under the attacker's
    /// digivolution stack and surfaces during the security check. Use with
    /// `scope: inherited` + `active_when: { your_turn: true }` to match the
    /// printed turn gate. Distinct from a battle-area DP aura — only the
    /// security battle context consults this flag (`combat.rs:260`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applies_to_opponent_security_dp: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applies_to_own_security_dp: Option<bool>,

    /// Continuous effect-immunity grant — printed text like "[All Turns]
    /// While you have 0 or less memory, this Digimon isn't affected by the
    /// effects of your opponent's Digimon" (EX8-073) or "[Your Turn] While
    /// you have 0 or less memory, this Digimon isn't affected by your
    /// opponent's effects" (BT17-016). Installs a filtered
    /// `CannotBeAffected` modifier on each declarative tick while
    /// `active_when` holds. Omit `source_kind` for immunity to ALL source
    /// kinds (Digimon, Tamer, Option, rules effects); set it to narrow the
    /// immunity ("effects of your opponent's Digimon" ⇒ `digimon`).
    /// Self-aura only (leave `target` / `target_player` unset).
    /// G-DSL-AURA-EFFECT-IMMUNITY.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect_immunity: Option<AuraEffectImmunity>,

    /// Effect-controller scope for the named `modifier` grant — installs it
    /// with an `effect_immunity_filter { controller }` so protection-style
    /// modifiers apply only against effects of that controller. Printed
    /// "Your opponent's effects can't reduce this unsuspended Digimon's DP,
    /// return its stacked cards to the hand or deck, or trash them"
    /// (EX13-023) ⇒ three self-auras `modifier: ImmuneFromDPMinus` /
    /// `ImmuneFromStackReturn` / `ImmuneFromStackTrashing`, each
    /// `modifier_from: opponent`, gated by `active_when:
    /// { source_is_unsuspended: true }`. Consulted by the modifiers that
    /// read the filter (`ImmuneFromDPMinus` in `effective_dp`, the stacked-
    /// card protections via `ModifierRegistry::blocks_effect_from`).
    /// Omitted ⇒ unscoped (every effect). Requires `modifier`.
    /// G-ENGINE-STACKED-CARD-RETURN-PROTECTION.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modifier_from: Option<crate::step::EffectControllerSpec>,
    /// Result-scoped DNA-material identity — printed "[All Turns] This
    /// Digimon is also treated as Lv.6 [Slayerdramon] for [Examon]'s DNA
    /// digivolution" (EX13-021 / EX13-041). While the aura is active the
    /// carrier is ALSO treated as `level` and/or named `name`, but only when
    /// a DNA / Blast-DNA material requirement is evaluated for a result card
    /// named `for_result`. Self-aura only (`target: {}`); lowers to
    /// `ModifierType::DnaMaterialIdentity`. DCGO `AddJogressLevelsClass` +
    /// `Names_ForDNA`. G-DNA-MATERIAL-TREATED-AS-FOR-TARGET.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dna_material_identity: Option<DnaMaterialIdentitySpec>,
    /// Protect matching individual digivolution cards from effect trash, including costs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_card_trash_protection: Option<PredicateSpec>,
}

/// Inline result-scoped DNA-material identity used inside [`AuraBody`].
/// G-DNA-MATERIAL-TREATED-AS-FOR-TARGET.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DnaMaterialIdentitySpec {
    /// Exact name of the DNA result card the treatment applies to
    /// ("for [Examon]'s DNA digivolution" ⇒ `Examon`).
    pub for_result: String,
    /// Restrict the actual DNA result instance's current location. Omitted
    /// means unrestricted; `own_hand` means the material controller's hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_scope: Option<DnaMaterialResultScope>,
    /// Extra level the carrier is treated as ("Lv.6" ⇒ `6`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<u8>,
    /// Extra name the carrier is treated as ("[Slayerdramon]").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DnaMaterialResultScope {
    OwnHand,
}

/// Inline continuous effect-immunity grant used inside [`AuraBody`].
/// Mirrors the `grant_effect_immunity` step's source filters, minus
/// `target`/`expiry` (the aura's tick lifecycle owns both).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AuraEffectImmunity {
    /// `None` ⇒ immune to effects from ANY source kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_kind: Option<crate::step::EffectSourceKindSpec>,
    /// Defaults to `opponent` (the overwhelmingly common printed shape).
    #[serde(default)]
    pub source_controller: crate::step::EffectControllerSpec,
}

/// Inline keyword grant used inside [`AuraBody`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GrantKeywordValue {
    pub keyword: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<i32>,
}

/// Body for `kind: cost_reduction`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CostReductionBody {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_cost: Option<u16>,
    /// Cost-timing discriminator (e.g., `before_pay_cost`). NOT the
    /// clause's zone scope — that lives on `DeclarativeClause.scope`.
    /// Optional because most cards don't need it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reduction_timing: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub when_playing_this: bool,
    /// Target-card reducer hosted by this physical card in hand while it
    /// becomes a digivolution. Never a play reducer or a field observer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub when_digivolving_this: bool,
    /// "When one of your [X] cards would be PLAYED": fires for a play cost
    /// (Digimon / Tamer, CR 4.3 7-1-1) of the controller's card matching this
    /// predicate -- never for a digivolve cost or an Option use (using is not
    /// playing, CR 4.3 9-1-1; DCGO `HasPlayCost` is false for every Option,
    /// CEntity_Base.cs:340). Kyo Sawashiro (BT25-088).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when_any_ally_played: Option<PredicateSpec>,
    /// "When you would USE a [X] Option card": fires only for an Option-use
    /// cost (CR 4.3 9-1-1, a DUAL used as an Option included) of the
    /// controller's card matching this predicate. Armalizamon (BT25-049),
    /// Tomoro Tenma (BT25-090). Mutually exclusive with `when_any_ally_played`.
    /// G-DSL-AFFORDABLE-WITH-COST-REDUCER-CREDIT (review).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when_any_ally_used: Option<PredicateSpec>,
    /// Digivolution-target-keyed cost-reduction trigger. When set, the
    /// reduction fires only for a DIGIVOLVE cost (not a play) whose target
    /// card — the card being digivolved INTO — matches this predicate. The
    /// predicate is evaluated against the digivolve target as a `Card`
    /// subject, so the full card-shape vocabulary (`name_contains`,
    /// `trait_has`, `any_of`, ...) applies. Models card text of the form
    /// "When one of your Digimon would digivolve into a [Name] card, ...".
    /// Used by BT5-092 (Nokia Shiramine). `G-COST-REDUCTION-DIGIVOLVE-INTO`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when_any_ally_digivolves_into: Option<PredicateSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<PredicateSpec>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub once_per_turn: bool,
    /// Cost-reduction magnitude. A `FormulaSpec`
    /// (unify-dsl-scalar-and-comparators): a bare int `amount: 2` is a literal,
    /// a map (e.g. `{ base: 4, per: material_count, delta: 1 }`) is a runtime
    /// formula. The retired `amount_fn` key survives as a deserialize alias.
    /// At compile time a literal routes to the compiled `amount` integer and
    /// any other formula to `amount_fn`, byte-identical to the prior form.
    #[serde(default, skip_serializing_if = "Option::is_none", alias = "amount_fn")]
    pub amount: Option<crate::formula::FormulaSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bonus_condition: Option<PredicateSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bonus_amount: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pay_cost: Option<Vec<StepSpec>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(skip)]
    pub unlocks: Vec<IndexMap<String, serde_yml::Value>>,
}

/// Body for `kind: replacement`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReplacementBody {
    /// Printed plural prevention: one paid carrier deletion protects all matching
    /// subjects of the same simultaneous event. Requires delete_self + prevent.
    /// Omit for singular text, which offers a post-payment subject choice.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prevent_all_matching: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub once_per_turn: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<ReplacementCostBody>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choose: Option<ReplacementChooseBody>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<ReplacementOutcome>,
    #[serde(default, skip_serializing_if = "Vec::is_empty", rename = "then")]
    pub then_steps: Vec<ReplacementThenStep>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub process: Vec<StepSpec>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReplacementCostBody {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delay_self: bool,

    /// Gap 3a — pay the replacement by trashing 1 of the LEAVING permanent's
    /// own link cards ("by trashing 1 of its link cards, it doesn't leave",
    /// BT25-066 / BT25-073 inherited / BT25-101). Only valid on a
    /// `when_would_leave_battle_area` replacement. The player chooses WHICH
    /// link card to trash (exposed to the RL action space); the chosen card
    /// goes to its owner's trash, fires `OnLinkedCardTrashed`, and the leave is
    /// cancelled. The clause must be `optional: true` (the "by trashing … it
    /// doesn't leave" is a may-pay). Gated so it is not offered with 0 link
    /// cards. Lowers to a single `TrashOwnLinkCardAndCancelLeave` step (it owns
    /// both the cost and the `outcome: prevent`, so no separate
    /// `cancel_replacement` is emitted).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trash_own_link_card: bool,

    /// BT26 `<Detach ([X] trait)>` — restrict `trash_own_link_card` to link
    /// cards matching this card predicate ("by trashing 1 of its specified
    /// link cards"). Empty ⇒ any link card (the BT25 shape). Only valid with
    /// `trash_own_link_card: true`. DCGO `DetachSelfEffect.cardCondition`.
    #[serde(default, skip_serializing_if = "PredicateSpec::is_empty")]
    pub link_card_filter: PredicateSpec,

    /// EX11-027 Maquinamon — pay the leave by placing 1 of the LEAVING
    /// permanent's own link cards as its BOTTOM digivolution card ("by placing
    /// 1 of its link cards as its bottom digivolution card, it doesn't leave").
    /// Identical gating to `trash_own_link_card` (only on
    /// `when_would_leave_battle_area`, clause `optional: true`, requires ≥1 link
    /// card, owns `outcome: prevent`) — but the chosen link card is MOVED under
    /// the carrier (DCGO `Permanent.AddDigivolutionCardsBottom`) instead of
    /// trashed, so it is NOT a trash and fires no `OnLinkedCardTrashed`. Lowers
    /// to a single `PlaceLinkCardAsBottomSourceAndCancelLeave` step.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub place_link_card_as_bottom_digivolution: bool,

    /// Gap 2 (BT21-062 Galacticmon) — pay a `when_would_leave_battle_area`
    /// replacement by RETURNING `count` of the LEAVING permanent's OWN
    /// digivolution sources matching `filter` to `position` of its owner's deck
    /// ("by returning 4 [Vemmon] from its digivolution cards to the bottom of
    /// the deck, it doesn't leave"). The declarative-cost sibling of
    /// `select_own_sources` + `return_selected_sources_to_deck` +
    /// `cancel_replacement` (BT13-075's hand-lowered shape). Only valid on a
    /// `when_would_leave_battle_area` replacement; the clause must be
    /// `optional: true`; owns `outcome: prevent`. Pay-in-full: the picker
    /// requires exactly `count` sources (`min == max == count`), so it is
    /// NOT offered unless ≥ `count` matching sources are under the leaving
    /// Digimon. The chosen sources go to deck `position` — firing
    /// `OnDigivolutionCardReturnedToDeckBottom` per source (Gap 1) for a
    /// Snatchmon underneath — then the leave is cancelled. Lowers to
    /// `SelectOwnSources{min:count,max:count} + ReturnSelectedSourcesToDeck +
    /// CancelReplacement`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_own_sources_to_deck: Option<ReturnOwnSourcesToDeckCost>,

    /// BT25-039 Sirenmon (clause 3) — pay a `when_would_leave_battle_area`
    /// replacement by DELETING the CARRIER ("by deleting this Digimon, they
    /// don't leave"). The board-wide protect-OTHERS shape: the leaving subject
    /// is a FILTERED OTHER own permanent (see the clause `active_when`), and the
    /// cost is the carrier's own deletion. Lowers to `DeletePermanent { target:
    /// source }`; the trailing `outcome: prevent` appends `CancelReplacement`,
    /// which prevents the SUBJECT's leave (the framework applies the outcome to
    /// the replacement subject, not the carrier). Only valid on a
    /// `when_would_leave_battle_area` replacement; the clause must be `optional:
    /// true` ("by deleting … they don't leave" is a may-pay). No unpayability
    /// gate is needed — the carrier is always deletable while it is on the field
    /// (the replacement's own `source_permanent_is_still_active` guard ensures
    /// the carrier exists). `G-DSL-PROTECT-OTHER-BY-SELF-DELETE`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delete_self: bool,

    /// EX7-048 Gundramon (clause 2) — pay a `when_would_leave_battle_area`
    /// replacement by TRASHING 1 Option card from the CARRIER's digivolution
    /// cards ("by trashing 1 Option card from this Digimon's digivolution cards,
    /// they don't leave"). The single-carrier variant of
    /// `trash_option_from_own_stacks`, scoped to the effect's own
    /// `source_permanent`. The player chooses WHICH Option (exposed to the RL
    /// action space); the chosen card goes to trash (firing
    /// `OnDigivolutionCardTrashed`) and the leave is cancelled. Only valid on a
    /// `when_would_leave_battle_area` replacement; the clause must be `optional:
    /// true`. Gated so it is not offered when the carrier has 0 Option
    /// digivolution sources. Lowers to a single
    /// `TrashOptionFromOwnDigivolutionCardsAndCancelLeave` step (it owns both the
    /// cost and the `outcome: prevent`, so no separate `CancelReplacement`
    /// follows). `G-DSL-PROTECT-OTHER-BY-TRASH-OPTION`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trash_option_from_own_digivolution_cards: bool,
}

/// Body for `cost: { return_own_sources_to_deck: { filter, count, position } }`
/// (Gap 2 — BT21-062). See [`ReplacementCostBody::return_own_sources_to_deck`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReturnOwnSourcesToDeckCost {
    /// Which of the leaving Digimon's own digivolution sources qualify (e.g.
    /// `{ name_contains: "Vemmon" }`). Empty ⇒ any source below the top.
    #[serde(default, skip_serializing_if = "PredicateSpec::is_empty")]
    pub filter: PredicateSpec,
    /// Exactly this many sources must be returned to pay the cost.
    pub count: u8,
    /// Deck destination (top or bottom). Defaults to bottom — the only printed
    /// shape (BT21-062 "to the bottom of the deck").
    #[serde(default = "default_deck_bottom")]
    pub position: StackPosition,
}

fn default_deck_bottom() -> StackPosition {
    StackPosition::Bottom
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReplacementChooseBody {
    #[serde(rename = "from")]
    pub from_zone: ReplacementChooseFrom,
    pub card_filter: PredicateSpec,
    pub min: u8,
    pub max: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReplacementChooseFrom {
    Hand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReplacementOutcome {
    Prevent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReplacementThenStep {
    pub digivolve_without_cost: ReplacementDigivolveWithoutCostBody,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReplacementDigivolveWithoutCostBody {
    pub target: BindingRef,
    pub card: BindingRef,
}

/// Body for `kind: partition` — declares which digivolution-source cards form
/// this permanent's digivolution stack partition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PartitionBody {
    pub sources: Vec<PredicateSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_cause: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub process: Vec<StepSpec>,
}

/// Body for `kind: ace_overflow`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AceOverflowBody {
    pub value: i32,
}

/// Body for `kind: grant_keyword` — statically grants a keyword to this card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GrantKeywordBody {
    pub keyword: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overclock_cost_filter: Option<PredicateSpec>,
}

/// Body for `kind: delay`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DelayBody {
    pub trigger: Timing,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_when: Option<PredicateSpec>,
    pub process: Vec<StepSpec>,
    /// When `false` (ST14-12 Rivals' Barrage), using this Option's `[Main]`
    /// effect disposes it to trash instead of parking it in the battle area;
    /// `<Delay>` only applies when placed in the battle area by an effect.
    #[serde(default = "default_delay_main_places")]
    pub main_places_in_battle_area: bool,
}

fn default_delay_main_places() -> bool {
    true
}

/// Body for `kind: link_requirement` on Link Options.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LinkRequirementBody {
    pub cost: u16,
    pub filter: PredicateSpec,
}

/// Body for `kind: flood_gate` — applies a blanket modifier to matching
/// permanents (e.g. `CannotDigivolve`, `CannotAttack`) or to referenced
/// players (e.g. `CannotPlayDigimonByEffect`, `CannotReducePlayCost`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FloodGateBody {
    pub modifier: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<PredicateSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_player: Option<crate::common::PlayerRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expiry: Option<String>,
}

/// Body for `kind: succession` — `<Succession ([X])>`: "This Digimon gains all
/// effects other than <Succession> on its topmost specified digivolution
/// card." `filter` is the `[X]` card predicate, evaluated against each
/// digivolution card (a source subject, so source-stack leaves work too);
/// the TOPMOST match is adopted while this card is the top card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SuccessionBody {
    pub filter: PredicateSpec,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all_matching: bool,
}

/// Body for `kind: use_cost_increase` — "add N to this card's use cost"
/// (BT26-033 Jupitermon's Option face: "For each of your security cards, add 1
/// to this card's use cost"). `amount` is evaluated for the card's owner
/// whenever the use cost is read (affordability, payment, cost filters).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UseCostIncreaseBody {
    pub amount: crate::formula::FormulaSpec,
}

/// Body for `kind: alt_path_registration`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AltPathRegistrationBody {
    pub trigger: Timing,
    #[schemars(skip)]
    pub registers: IndexMap<String, serde_yml::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applies_to: Option<PredicateSpec>,
}

/// Body for `kind: raw_rust` — escape hatch pointing at a hand-written Rust
/// function for effects that cannot be expressed declaratively yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawRustClauseBody {
    #[serde(rename = "fn")]
    pub fn_name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub triggers: Vec<Timing>,
}
