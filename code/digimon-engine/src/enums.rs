use crate::card_source::CardHandle;
use serde::{Deserialize, Serialize};

/// Identifies a player in the game. 0-indexed internally.
pub type PlayerId = u8;

/// Card type classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CardKind {
    Digimon,
    Tamer,
    Option,
    DigiEgg,
    Token,
    Dual,
}

/// Rules-facing source classification for a resolving effect.
///
/// This is intentionally distinct from activation zone/timing. A Digimon
/// security effect is still a Digimon effect, and a DUAL card is an Option
/// effect while being used as an Option but a Digimon effect once it is on a
/// Digimon stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EffectSourceKind {
    Digimon,
    Tamer,
    Option,
    Rule,
    /// Q2229: native effect of a Tamer also treated as a Digimon.
    DigimonAndTamer,
    DigiEgg,
}
impl EffectSourceKind {
    /// The §15-2-1 category of an effect activated by a card of `kind` (its
    /// native effects; inherited and link effects are classified by the
    /// callers as Digimon effects, §15-3-2 / §4-3-5).
    ///
    /// A Digimon token is a Digimon with card information (§4-21-1), so its
    /// effects are Digimon effects (§15-2-1-1, "An effect activated by a
    /// Digimon card, Digimon, or Security Digimon is considered a Digimon
    /// effect"); DCGO agrees (`AutoProcessing.cs` sets `IsDigimonEffect` for a
    /// token permanent's effects). `Rule` is kept for genuinely card-less
    /// processing only. G-ENGINE-TOKEN-EFFECT-SOURCE-KIND-IS-RULE.
    ///
    /// `CardKind::Token` means a Digimon token: every registered token prints
    /// as a Digimon (`token_registry.rs`; no Tamer token exists). A future
    /// non-Digimon token needs its own kind, not this arm.
    pub fn for_card_kind(kind: CardKind) -> Self {
        match kind {
            CardKind::Digimon | CardKind::Dual | CardKind::Token => {
                Self::Digimon
            }
            CardKind::DigiEgg => Self::DigiEgg,
            CardKind::Tamer => Self::Tamer,
            CardKind::Option => Self::Option,
        }
    }

    /// Whether this activated origin belongs to a requested effect category.
    pub fn includes(self, expected: Self) -> bool {
        self == expected || (self == Self::DigimonAndTamer
            && matches!(expected, Self::Digimon | Self::Tamer))
    }
}

/// Card rarity.
///
/// Variant order mirrors Python's `Rarity` enum in
/// `digimon_gym/engine/data/enums.py` and the ingester's `RARITY_MAP`:
/// C=0, U=1, R=2, SR=3, SEC=4, P=5, NoRarity=6.
/// `u8::MAX` is reserved by deck-data deserializers as the sentinel for
/// "missing rarity"; it should be mapped to `NoRarity` before calling
/// `from_u8` so invalid numeric rarity values can fail fast.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Rarity {
    C = 0,
    U = 1,
    R = 2,
    SR = 3,
    SEC = 4,
    P = 5,
    NoRarity = 6,
}

impl Rarity {
    pub fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::C),
            1 => Some(Self::U),
            2 => Some(Self::R),
            3 => Some(Self::SR),
            4 => Some(Self::SEC),
            5 => Some(Self::P),
            6 => Some(Self::NoRarity),
            _ => None,
        }
    }

    pub const fn mask(self) -> u8 {
        1u8 << (self as u8)
    }

    pub const fn is_in_mask(self, mask: u8) -> bool {
        mask & self.mask() != 0
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::C => "C",
            Self::U => "U",
            Self::R => "R",
            Self::SR => "SR",
            Self::SEC => "SEC",
            Self::P => "P",
            Self::NoRarity => "NoRarity",
        }
    }
}

/// Card color.
///
/// Variant order mirrors Python's `CardColor` enum in
/// `digimon_gym/engine/data/enums.py` so that `CardColor as u8` yields the
/// same integer used in `cards.json::card_colors` and evo-cost entries.
/// This lets callers cross-compare an enum value against the raw JSON int
/// (see `policies/greedy.rs`). If you add, remove, or reorder variants
/// here, also update `card_data.rs::parse_card_color`,
/// `action/mask.rs::evo_color`, and `serialization.rs::color_to_python_int`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CardColor {
    Red = 0,
    Blue = 1,
    Yellow = 2,
    Green = 3,
    White = 4,
    Black = 5,
    Purple = 6,
}

/// Game phase — drives the state machine and action mask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GamePhase {
    // Standard turn phases
    Mulligan,
    Unsuspend,
    Draw,
    Breeding,
    Main,
    EndTurn,

    // Interrupt / selection phases
    SelectTarget,
    SelectMaterial,
    SelectTrash,
    SelectSource,
    SelectHand,
    SelectReveal,
    SelectSecurity,
    EffectChoice,

    // Combat sub-phases
    BlockTiming,
    CounterTiming,
    AllianceTiming,

    // Special
    EndOfTurnAction,
    GameOver,

    // Phase 4 selection kinds — richer prompt types (Tasks 2-5 wire dispatch)
    SelectUnion,
    SelectPermutation,
    SelectBudgeted,
    SelectBreedingPermanent,

    /// Best-of-three play-order pick. Entered between games of a BO3 match
    /// by `Game::request_play_order_selection`; the loser of the previous
    /// game picks first or second for the next game via actions 94 / 95.
    /// The engine itself is BO3-agnostic apart from this phase; match state
    /// lives in the Python `MatchEnv` wrapper.
    SelectPlayOrder,
}

impl GamePhase {
    /// Python-parity phase name. Use this when serializing phase into a
    /// string field that will be compared against Python's `GamePhase.name`.
    pub fn py_name(&self) -> &'static str {
        match self {
            GamePhase::Mulligan => "Mulligan",
            GamePhase::Unsuspend => "Start", // Python enum name
            GamePhase::Draw => "Draw",
            GamePhase::Breeding => "Breeding",
            GamePhase::Main => "Main",
            GamePhase::EndTurn => "End", // Python enum name
            GamePhase::SelectTarget => "SelectTarget",
            GamePhase::SelectMaterial => "SelectMaterial",
            GamePhase::SelectTrash => "SelectTrash",
            GamePhase::SelectSource => "SelectSource",
            GamePhase::SelectHand => "SelectHand",
            GamePhase::SelectReveal => "SelectReveal",
            GamePhase::SelectSecurity => "SelectSecurity",
            GamePhase::EffectChoice => "SelectEffectChoice", // Python name
            GamePhase::BlockTiming => "BlockTiming",
            GamePhase::CounterTiming => "CounterTiming",
            GamePhase::AllianceTiming => "AllianceTiming",
            GamePhase::EndOfTurnAction => "EndOfTurnAction",
            GamePhase::GameOver => "GameOver",
            // Phase 4 variants — no Python equivalent yet; use identifier as name
            GamePhase::SelectUnion => "SelectUnion",
            GamePhase::SelectPermutation => "SelectPermutation",
            GamePhase::SelectBudgeted => "SelectBudgeted",
            GamePhase::SelectBreedingPermanent => "SelectBreedingPermanent",
            GamePhase::SelectPlayOrder => "SelectPlayOrder",
        }
    }
}

/// When a card effect triggers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EffectTiming {
    // Standard effect timings
    OnPlay,
    WhenDigivolving,
    OnAttack,
    OnDeletion,
    WhenAttacking,
    OnBlock,
    /// Primary security-trigger timing — fires for each effect on the card
    /// revealed during a security check. Mirrors Python's `SecuritySkill`
    /// (`enums.py`). Effects that should run here must also set the
    /// `security` flag on the `Effect` struct (builder: `.security_flag()`).
    SecuritySkill,
    /// Observer timing fired once per security reveal **after** the revealed
    /// card's own effects resolve (§15-16-10-2) and **before** the battle
    /// against a Security Digimon (§13-1-8-2 precedes §13-1-8-3). Collected
    /// from BOTH players' battle areas, turn player first. Consumed by
    /// effects that watch for security checks (e.g. "When security is
    /// checked, gain 1 memory"; BT20-005's attacker-side "gain <Jamming>").
    /// Mirrors Python's `OnSecurityCheck`.
    OnSecurityCheck,
    /// Attacker-side observer timing fired when one of the controller's
    /// Digimon checks a card that was already face-up in security.
    OnCheckFaceUpSecurity,
    /// Fires when a card leaves the security stack — whether it's trashed
    /// after resolution or played from security by an effect. Mirrors
    /// Python's `OnLoseSecurity`.
    OnLoseSecurity,
    /// Fires on a security card that is trashed from the security stack by
    /// an effect, distinct from normal attack security checks.
    OnDiscardSecurity,
    CounterEffect,

    // Turn-based
    StartOfYourTurn,
    StartOfOpponentsTurn,
    /// Fires at the start of the controller's Main phase (after Draw).
    /// Card scripts can use this for "at the start of your main phase" effects.
    StartOfYourMainPhase,
    /// Fires at the start of the opposing player's Main phase (after breeding).
    StartOfOpponentsMainPhase,
    EndOfYourTurn,
    EndOfOpponentsTurn,
    EndOfYourNextTurn,
    EndOfOpponentsNextTurn,
    UntilNextUnsuspend,
    EndOfAttack,
    /// The end of the battle timing (§14-2-5): "[All Turns] At the end of a
    /// battle, …". Fires once a battle's triggered effects (`BattleResult`,
    /// the loser's `[On Deletion]`) have all resolved, before `EndOfAttack`,
    /// together with the pending processing due at the end of the battle
    /// (§18-1-1 / §18-1-2).
    EndOfBattle,
    /// An effect triggered BY the battle (§14-2-4): "When this Digimon wins a
    /// battle", "When your Digimon deletes an opponent's Digimon in battle"
    /// (DSL `on_ally_won_battle`) and `<Piercing>` (§16-7-2). It triggers in
    /// the battle's deletion and pends with the loser's `[On Deletion]` and
    /// the deletion observers as ONE simultaneous pool, the turn player's
    /// first (§15-4-3-2, §15-4-3-5-1, §16-7-4; official Q&A Q3931).
    /// Dispatched with `TriggerSource::BattleResolved`, like `EndOfBattle`.
    /// G-ENGINE-BATTLE-WIN-OBSERVERS-SEQUENCED-AFTER-ON-DELETION.
    BattleResult,

    // Triggered by game events
    OnAllyAttack,
    OnOpponentAttack,
    OnDrawCard,
    OnTrash,
    OnReturn,
    OnSuspend,
    OnUnsuspend,
    OnAddToHand,
    OnReveal,
    OnPlaceSecurity,
    /// Fires when a player's face-up security count increases (face-up placement
    /// or flipping a face-down security card face up). Scans both players' battle
    /// areas with `affected_player` set to the security owner (EX11-004).
    OnFaceUpSecurityIncreased,
    /// Fires when an attack declaration's target changes mid-combat (e.g.
    /// Blocker redirect). Observer timing for effects that react to the
    /// new target.
    OnAttackTargetChange,

    // Entry/exit
    OnEnterField,
    OnEnterFieldAnyone,
    /// Fires when a permanent is played by the observer's controller.
    /// Carries the played permanent/card as event context and scans only the
    /// playing player's observer zones.
    OnAllyPlayed,
    OnLeaveField,
    /// Fires when a Digimon is hatched from the breeding area into the
    /// battle area. Observer timing for the hatching player's permanents.
    OnHatch,
    /// Fires when a breeding-area Digimon moves into the battle area.
    /// Observer timing for the moving player's battle area.
    OnMove,

    // Cost/play modification
    BeforePayCost,
    /// Sibling of `BeforePayCost`, but for observer-style triggered bodies
    /// (e.g. "[Your Turn] When this Digimon would DNA digivolve into a green
    /// Digimon card, gain 1 memory."). Fires at the same dispatch point as
    /// `BeforePayCost` (before memory deduction), but runs the effect's
    /// `process` body instead of accumulating cost reduction. Keeps the
    /// hot cost-reduction path uncoupled from observer bodies.
    /// G-BEFORE-PAY-COST-GAIN-MEMORY (Phase 2 Track H closure).
    BeforePayCostObserve,
    WhenPlayedFromHand,

    // Digivolution
    OnDigivolve,
    OnDnaDigivolve,
    OnDigiXros,

    // ── Phase 7 "Would*" replacement timings ──────────────────────────────
    // Dispatched via Game::try_replace before the state change commits. See
    // replacement.rs and docs/superpowers/specs/2026-04-21-would-replacement-timings-design.md.
    WhenWouldBeDeleted,
    WhenWouldLeaveBattleArea,
    WhenWouldBeReturnedToHand,
    WhenWouldBeReturnedToDeck,
    WhenWouldBeTrashed,
    WhenWouldBeDeDigivolved,
    WhenWouldLoseSecurity,
    WhenWouldDraw,
    WhenWouldPlaceInSecurity,
    /// Fires before a permanent digivolves into another card.
    WhenPermanentWouldDigivolve,
    /// Fires before a permanent enters play.
    WhenPermanentWouldPlay,
    /// Fires before a Plug-In/Link option attaches to a carrier.
    WhenWouldLink,
    // Reserved — Phase 9 wires dispatch.
    WhenWouldAttack,
    WhenWouldBeAttackTarget,

    // Deletion observers
    /// Fires when any permanent is deleted for either player — covers
    /// battle DP-loss, effect-driven deletion, and security-check deletion.
    /// Global observer; card scripts filter by owner/opponent as needed.
    OnAnyDeletion,

    // Continuous / always active
    AlwaysActive,
    Declarative,

    // Option card timings
    OptionMain,
    OptionSecurity,

    // Phase 8 Option timings
    /// Global observer: fires when any Option card is played by any player.
    OnUseOption,

    /// Global observer: fires after a persistent Option card is placed into
    /// the battle area and has a stable permanent/card handle.
    OnOptionPlaced,

    /// Global observer: fires after a persistent Option card is trashed via
    /// the explicit Option lifecycle API.
    OnOptionTrashed,

    /// Fires when an Option's delayed body resolves. Most printed Delays
    /// fire at end of owner's next turn; see DelayTrigger for triggers.
    DelayEffect,

    /// Global observer: fires AFTER a card is linked to a host Digimon.
    /// Mirrors DCGO `WhenLinked` (ICardEffect.cs:992). Required by
    /// Appmon-trait cards — BT21-053 (Syakomon), BT21-054, BT21-059,
    /// BT21-073, AD1-005 all listen on this timing for "when this Digimon
    /// gains a linked card" effects. The `OptionMain` body of the link
    /// card fires BEFORE `OnLink`; the observer runs after attach.
    OnLink,

    /// Observer: fires when a linked card is trashed from its host.
    /// Mirrors DCGO `OnLinkCardDiscarded` (ICardEffect.cs:996).
    OnLinkedCardTrashed,

    /// Observer: fires when a linked card is cleanly unlinked (removed from
    /// its host without being trashed — e.g. an effect that returns the
    /// linked card to hand or deck). Rust-engine-specific counterpart to
    /// `OnLinkedCardTrashed`; DCGO folds both paths into
    /// `OnLinkCardDiscarded` + explicit zone checks.
    OnUnlink,

    /// Static self link-condition carried by a Shape-B Appmon Link *Digimon*
    /// (e.g. BT21-009 Gatchmon). The effect at this timing never fires as a
    /// triggered effect — it is metadata: its `link_cost` + `link_filter`
    /// describe what host this Digimon may link onto and at what cost, read
    /// by the link-activate legality / mask path. Mirrors DCGO
    /// `CardEffectFactory.AddSelfLinkConditionStaticEffect` (a `timing ==
    /// None` static effect carrying `card.linkCondition`). Distinct from the
    /// Option-scoped `link_requirement` (which lowers to `OptionMain`).
    LinkCondition,

    /// Observer: fires when a Training Option is trashed from the field.
    /// Rust-engine-specific timing — DCGO expresses the same hook via a
    /// generic on-trash predicate gated on `Training` state rather than a
    /// dedicated `EffectTiming` variant.
    OnTrainingTrash,

    // [Main] activated effects — zone-scoped variants. DCGO gates these via
    // `EffectTiming.OnDeclaration` + `CanUseCondition` zone checks; Python
    // reduces that to `_is_{hand,field,trash}_main` bool flags on the effect.
    // Rust promotes the zone distinction into the timing enum itself so
    // `effect.timing == MainFromHand` is the sole dispatch key for the mask
    // and decoder. See RUST_PYTHON_PARITY.md §4.5c.
    MainFromHand,
    MainOnField,
    MainFromTrash,

    // Archetype-specific observers
    /// Fires when an opponent's security card is removed from the stack
    /// (by security check or by effect). Medusamon core archetype observer.
    OnOpponentSecurityRemoved,
    /// Fires when one of your security cards is removed from the stack
    /// (by security check or by effect). Mirrors cards such as BT4-097
    /// Kari Kamiya that watch their controller's own security.
    OnOwnSecurityRemoved,
    /// Fires when a card is trashed from a permanent's digivolution stack
    /// (cost payment, source-displacement effects, etc.). Rocks core
    /// archetype observer.
    OnDigivolutionCardTrashed,
    /// Fires when the TOP stacked card of a Digimon is trashed -- ONCE per
    /// <De-Digivolve> instance carrying every card that instance trashed
    /// (§16-12-1 "trashed ... starting with the top card"; §16-12-5 "all of
    /// the cards are considered to be trashed at the same time"), and once by
    /// <Armor Purge> (§16-19). A top card is not a digivolution card (§4-8-1
    /// "A digivolution card refers to a card placed under a Digimon"), so these
    /// trashes do NOT fire `OnDigivolutionCardTrashed`. Mirrors DCGO
    /// `EffectTiming.WhenTopCardTrashed` (`CardController.cs` `IDegeneration`,
    /// `ArmorPurge.cs`). The `TriggerContext` carries the host
    /// (`event_host_permanent` / `event_host_card`) and the trashed cards
    /// (`moved_card_sets[0].cards`). G-DSL-TOP-CARD-TRASHED-TIMING,
    /// G-ENGINE-DEDIGIVOLVE-FIRES-DIGIVOLUTION-CARD-TRASHED.
    OnTopCardTrashed,
    /// Fires ONCE per host permanent after an EFFECT places one or more cards
    /// into that permanent's digivolution cards (the source-ADDED sibling of
    /// `OnDigivolutionCardTrashed`). Mirrors DCGO `EffectTiming.
    /// OnAddDigivolutionCards`, stacked from `Permanent.AddDigivolutionCardsTop`
    /// / `AddDigivolutionCardsBottom` (Permanent.cs:1133 / 1237) once per
    /// added list, and consumed via `CardEffectCommons.
    /// CanTriggerOnAddDigivolutionCard` — which requires a non-null placing
    /// `CardEffect`, so normal / DNA digivolution, DigiXros + Assembly material
    /// consumption and App Fusion (all `cardEffect: null` in DCGO) never fire
    /// it. Rule 15-5-2 (`general_rule.pdf` p.23): one trigger condition met
    /// several times at once triggers once — hence the per-host batch. Rule
    /// 15-5-3 (p.26, whose worked example IS this timing): the placed
    /// card's own inherited effect triggers when it is itself placed. The
    /// `TriggerContext` carries the host (`event_host_permanent` /
    /// `event_host_card`), the added cards (`moved_card_sets[0].cards` →
    /// `added_source_cards()`), and the placing effect
    /// (`event_cause_effect`) so BT7-056's "one of YOUR effects" and
    /// EX7-005's added-card trait gate can filter it. Board-wide fan-out
    /// (every battle-area + breeding permanent of both players).
    /// G-ENGINE-ON-ADD-DIGIVOLUTION-CARDS.
    OnAddDigivolutionCards,
    /// Fires when a card is RETURNED from a permanent's digivolution stack to
    /// the BOTTOM of a player's deck (a return, not a trash — distinct from
    /// `OnDigivolutionCardTrashed`). Carries the former host + returned card as
    /// event context so host-scoped observers ("from THIS Digimon's
    /// digivolution cards") gate on `event_host_permanent_is_source` and
    /// event-card observers on `event_card_name_contains`. Galacticmon /
    /// Vemmon-LIBERATOR archetype observer (BT21-058, BT18-065).
    /// G-ENGINE-DIGIVOLUTION-CARD-RETURNED-TO-DECK-BOTTOM.
    OnDigivolutionCardReturnedToDeckBottom,

    /// Fires ONCE after an EFFECT trashes one or more cards from a player's
    /// hand ("when your hand is trashed from"). Global observer — the trashing
    /// player and the causing effect's controller are carried in the
    /// `TriggerContext` (`discard_hand_player` / `discard_cause_controller`) so
    /// card scripts gate own-side ("your hand", BT25-080/084) or own-effect
    /// ("one of your effects trashes a card in your hand", ST16-14 Matt Ishida).
    /// Only effect-caused discards fire this — a draw, mulligan, or rule
    /// discard does NOT (mirrors DCGO `CanTriggerOnTrashHand`, which requires a
    /// non-null causing `CardEffect`). A multi-card discard batch fires this
    /// exactly ONCE (DCGO `DiscardHands()`). G-ENGINE-ON-DISCARD-HAND.
    OnDiscardHand,
    /// Fires ONCE after an EFFECT adds one or more cards to a player's deck
    /// (top or bottom) from outside it — a permanent / stack returned to the
    /// deck, trash / hand / security / digivolution cards returned to the
    /// deck ("When your effects add to decks", BT26-001 / BT26-015 /
    /// BT26-060). Cards revealed FROM the deck and put back (the reveal
    /// zone) do NOT fire it, nor do Digi-Eggs routed to the Digi-Egg deck
    /// (DCGO `FireOnAddLibraryAnyone` ruling). Global observer — the
    /// causing effect's controller rides in the `TriggerContext`
    /// (`event_cause_effect`) so scripts gate "your effects" with
    /// `event_caused_by_own_effect`. Mirrors DCGO
    /// `EffectTiming.OnAddLibraryAnyone`. G-ENGINE-ON-ADD-TO-DECK.
    OnAddToDeck,

    // Special
    None,
    /// This physical card was trashed from the deck by an effect.
    OnDiscardDeck,

}

/// When a Delay Option's body fires relative to the play.
///
/// `MainPhaseActivated` is the standard printed `<Delay>` (RULES_CONTEXT
/// 16-17): a player-visible `[Main]`-phase action — "By trashing this card
/// after the placing turn, activate the effect below." The body NEVER
/// auto-fires; the controller takes a `FIELD_EFFECT` action on a later main
/// phase, trashing the Option as the cost. The remaining variants are
/// genuine engine-scheduled auto-fire timings used by event-gated and
/// start/end-of-turn Delay bodies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DelayTrigger {
    /// Standard `<Delay>` — player-visible `[Main]`-phase activation action.
    MainPhaseActivated,
    EndOfYourNextTurn,
    EndOfThisTurn,
    StartOfYourNextTurn,
    /// Printed `[End of All Turns] <Delay>` (P-193): the window opens at the
    /// end of EVERY turn after the placing turn -- the controller's and the
    /// opponent's alike (CR 4.3 15-16-12-3 "[End of All Turns]"; DCGO
    /// `EffectTiming.OnEndTurn`, whose `StackSkillInfos(null, OnEndTurn)`
    /// collects every battle-area permanent whichever player's turn ends, gated
    /// by `CanDeclareOptionDelayEffect` = the enter-field turn is not the
    /// current turn). Activation is optional (16-17-2): a decline leaves the
    /// Option in the battle area and its window moves to the next turn end
    /// (`compute_delay_trash_turn` yields `turn_count + 1`, which is also the
    /// first window after the placing turn).
    EndOfAllTurns,
    /// Printed `[End of Opponent's Turn] <Delay>` (EX10-072): the window opens
    /// at the end of the opponent's turns after the placing turn, optional (16-17-2).
    EndOfOpponentsTurn,
    OnEvent(EffectTiming),
    /// The `<Delay>`'s activation window is NOT owned by the delay machinery.
    ///
    /// Reached whenever a card runs `place_self_as_delay_option` with no
    /// `kind: delay` clause. `Effect::delay_trigger` is written in exactly one
    /// place (`EffectBuilder::delay()`, effect.rs), whose sole caller is
    /// `lower_delay.rs`, so the `find_map` in
    /// `place_self_as_delay_option_permanent` returns `None` iff there is no
    /// such clause. That is SEVEN cards today, not the four an earlier draft of
    /// this comment listed:
    ///
    ///   * Window owned by a `kind: replacement` clause on the same card --
    ///     "[All Turns] When ... would leave the battle area, ＜Delay＞":
    ///     EX12-070 Sanmyojin Arrival, BT17-095, BT17-097, BT19-099,
    ///     BT20-100 The Last Guardian, ST20-14. The replacement registry sees
    ///     the window, prompts, and pays the trash-self cost itself
    ///     (`delete_permanent: { target: source }`).
    ///   * (BT24-093 used to be listed here as a card with NO owner clause; its
    ///     `<Delay>` is now authored as `trigger: on_own_security_removed`, i.e.
    ///     `OnEvent(OnOwnSecurityRemoved)`. A card whose `<Delay>` clause is ever
    ///     missing again parks inert -- the variant name promises no gate.)
    ///
    /// This variant means: **park the carrier and do nothing else.** The delay
    /// machinery must not schedule an auto-trash
    /// ([`crate::Game::compute_delay_trash_turn`] returns `u16::MAX`), must not
    /// match a turn-boundary scan (`resolve_delayed_options` /
    /// `resolve_start_delayed_options` enumerate only the three turn-scheduled
    /// variants), must not expose a `[Main]`-phase activation
    /// (`delayed_option_main_activation_available` matches only
    /// `MainPhaseActivated`), and must not be event-dispatched
    /// (`enqueue_event_gated_delayed_options` matches only `OnEvent`).
    ///
    /// Rules manual 16-17-1 (`general_rule.pdf` p.38): "＜Delay＞ is a keyword
    /// effect. While a card with this effect is in the battle area, by trashing
    /// that card, the effect specified in ＜Delay＞ will activate." Availability
    /// is bounded by presence in the battle area and by nothing else — 16-17
    /// prints no expiry. The previous fallback (`EndOfYourNextTurn`) invented
    /// one and silently trashed the carrier a turn later, taking the printed
    /// option away from the player. G-DELAY-EVENT-WINDOW-AUTOTRASHED.
    ExternallyGated,
}

/// Keywords that can be granted or checked on permanents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Keyword {
    Blocker,
    SecurityAttackPlus(i8),
    SecurityAttackMinus(i8),
    Rush,
    Jamming,
    Piercing,
    Reboot,
    DeDigivolve(u8),
    DrawX(u8),
    Blitz,
    Raid,
    Alliance,
    BlastDigivolve,
    Save,
    /// Printed `<Material Save N>` — immediate-type ("would be deleted",
    /// §16-21-2) optional source rescue that moves exactly `min(N, eligible)`
    /// recipe-eligible sources under a Tamer (§16-21-3).
    MaterialSave(u8),
    /// Printed `<Digi-Burst N>` — an active effect cost marker. The keyword
    /// parser carries the parameter; card bodies still author the "effect
    /// below" through DSL `digi_burst` or equivalent scripts.
    DigiBurst(u8),
    /// Printed `<Digisorption -N>` (§16-10). An immediate-type effect of the
    /// card in the HAND: when a digivolution into it would occur, by
    /// suspending 1 of your Digimon (optional; the base may be the one,
    /// §16-10-5) the digivolution cost is reduced by N (floored at 0).
    /// Each printed instance is offered separately (§16-10-4), so the
    /// printed-keyword parse keeps duplicates of this variant. Consumed by
    /// the digivolve reducer chain (`try_prompt_digivolve_reducer_chain_mode`).
    Digisorption(u8),
    Fortitude,
    Overclock,
    Barrier,
    /// Printed `<Decoy>` (RULES_CONTEXT 16-XX). The carrier may substitute
    /// itself for an ally Digimon's deletion. The `u8` payload encodes the
    /// printed color filter as a bitmask over `CardColor` (bit `n` set ⇒
    /// allies of color `n` are eligible). `0` means no color filter — every
    /// ally Digimon is eligible (matches the un-parameterised printing).
    /// Multi-color filters (e.g. `<Decoy (Red/Black)>`) OR the bits.
    ///
    /// **Trait filters NOT encoded here.** Printed forms such as
    /// `<Decoy ([Bagra Army] trait)>` parse to `Decoy(0)` (no color filter)
    /// and require a hand-rolled `CardEffect` override to apply the trait
    /// gate. See `RUST_ENGINE_GAPS.md` "Decoy color-filter parameterisation"
    /// for the trait-filter follow-up entry.
    Decoy(u8),
    Partition,
    Vortex,
    /// Attacker keyword — while this Digimon is attacking, every opponent
    /// Digimon is treated as having Blocker. Consumed by
    /// `combat::try_enter_block`. Mirrors Python's `_is_collision`.
    Collision,

    // Phase 7 — replacement-backed keywords. Printed parsing lands Task 6.
    Evade,
    Fragment(u8),
    Decode,
    ArmorPurge,

    /// Progress — while the attacker has Progress, the defender's
    /// `SecuritySkill` effects do not fire on reveal. Consumed by the
    /// `SecuritySkillDrain` arm of `drive_security_resolution` (§2.5c).
    Progress,

    /// DCGO `Retaliation` — when this Digimon is deleted in battle, delete
    /// the battled opponent Digimon. Mandatory trigger (RULES_CONTEXT 16-13).
    /// Wire-up Phase E §E1 — auto-installed `OnDeletion` trigger gated on
    /// `deletion_cause() == Some(Battle)` that calls
    /// `ctx.battle_opponent_of(self)` to find the winner.
    Retaliation,

    /// DCGO `Scapegoat` — when this Digimon would be deleted by anything
    /// other than its own controller's effect, optionally delete another of
    /// the controller's permanents to cancel the deletion. Wire-up Phase E
    /// §E2 — auto-installed `WhenWouldBeDeleted` substitute replacement.
    /// RULES_CONTEXT 16-32.
    Scapegoat,

    /// DCGO `Execute` — at end of your turn, this Digimon may attack
    /// (including unsuspended Digimon); when the attack ends, this
    /// Digimon is deleted. Trigger-type, Optional (RULES_CONTEXT 16-38).
    /// Wire-up Phase F §F1 — auto-installed `EndOfYourTurn` triggered
    /// effect that grants `MayAttack` + `CanAttackUnsuspended` for the
    /// upcoming attack window and queues an `EndOfAttack` self-deletion.
    Execute,

    /// `Engage` — at End of Your Turn, this Digimon may attack using normal
    /// attack legality. Unlike Vortex, it does not bypass played-this-turn
    /// restrictions or restrict targets to opponent Digimon.
    Engage,

    /// `Guard` — when another of your Digimon would leave the battle area by
    /// an opponent's effect, optionally delete this Digimon to prevent that
    /// Digimon from leaving.
    Guard,

    /// DCGO `Iceclad` — passive (RULES_CONTEXT 16-35). When this Digimon
    /// is in a Digimon-vs-Digimon battle (NOT a security-Digimon battle),
    /// compare digivolution-card count instead of DP. Higher count wins;
    /// equal count = mutual destruction. No `keyword_to_auto_effect` arm —
    /// consumed directly in `combat::resolve_battle` via `has_keyword`.
    Iceclad,

    /// DCGO `MindLink` — active skill on Tamers (RULES_CONTEXT 16-28).
    /// `[Main]` activation: place this Tamer at the bottom of an own
    /// Digimon's digivolution stack. Target Digimon must have NO Tamer
    /// digivolution sources (DCGO `cardSource.IsTamer && !cardSource.IsFlipped`
    /// — face-down Tamer sources do NOT count, hence the `face_down` field
    /// on `CardSource`). Mandatory processing; optional timing under `[Main]`.
    /// Wire-up Phase F §F3.
    MindLink,

    /// DCGO `Training` — active skill (RULES_CONTEXT 16-41). `[Main]`
    /// activation usable from battle area OR breeding area: suspend self
    /// (cost) + place top deck card under self at stack bottom, face-down.
    /// Cost requires `is_suspended == false`. Wire-up Phase F §F4.
    Training,

    /// Arts Digivolve — DUAL Option-use keyword that offers an optional
    /// digivolution of the used Option card onto a legal Digimon target.
    ArtsDigivolve,

    /// DCGO `Ascension` (`CardEffectCommons/KeyWordEffects/Ascension.cs`).
    /// Printed: "When this Digimon is deleted, you may place this card as the
    /// top security card." OnDeletion trigger (`CanTriggerOnDeletion`, no cause
    /// filter); on fire, an optional Yes/No surfaces — on Yes the carrier is
    /// rescued from trash to the TOP of the owner's security stack
    /// (`AddSecurityCard(card, toTop: true)`). BT25-034, BT25-040.
    Ascension,

    /// Arts Digivolve whose printed replacement uses a DNA recipe.
    ArtsDnaDigivolve,
}

impl Keyword {
    /// Whether `other` is the same keyword TYPE, ignoring any numerical value
    /// or specified card in the icon's brackets (Comprehensive Rules 4.3
    /// §16-2): `<Fragment (1)>` and `<Fragment (2)>`, `<Decoy>` and
    /// `<Decoy (Black)>` are the same type. Exact-value equality (`==`) stays
    /// the right compare wherever the parameter matters (replacement
    /// resolution, the observation tensor).
    pub fn same_type(&self, other: &Keyword) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

/// Zone where a card can exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Zone {
    Hand,
    Deck,
    DigitamaDeck,
    Security,
    Trash,
    BattleArea,
    BreedingArea,
    CommanderZone,
    Reveal,
}

/// Modifier types for the modifier registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ModifierType {
    // DP
    ChangeDp,
    ChangeBaseDp,
    DpFloor,
    DontHaveDp,

    // Cost
    ChangePlayCost,
    ChangeDigivolveCost,
    CannotReduceCost,

    // Destruction protection
    CannotBeDestroyed,
    CannotBeDestroyedByBattle,
    CannotBeDestroyedByEffect,
    CannotBeDestroyedOutsideBattle,
    CannotBeRemoved,

    // Movement protection (Phase 7 Task 5 — auto-install as replacements)
    CannotBeReturnedToDeck,
    CannotBeReturnedToHand,
    CannotBeTrashedByEffect,
    CannotBeDeDigivolved,

    // Attack
    CannotAttack,
    CannotAttackPlayer,
    VortexCanAttackPlayer,
    CanAttackUnsuspended,
    /// Attacker may also attack opponent's unsuspended Digimon that have
    /// strictly fewer digivolution cards than the attacker (e.g. SD02-05 Yukinamon).
    CanAttackUnsuspendedWithFewerSources,
    /// Compare digivolution-card count instead of DP in this Digimon's
    /// Digimon-vs-Digimon battles (non-keyword twin of `<Iceclad>`, e.g. SD02-05 / BD02-07).
    BattleCompareDigivolutionCards,
    CanAttackActivePlayer,
    CannotAttackTarget,
    CannotBeAttackedBySecurityAttackChanged,
    CannotBeRedirectedAsAttackTarget,
    CanNotSwitchAttackTarget,

    // Suspend
    CannotSuspend,
    CannotUnsuspend,
    /// Printed "… can't unsuspend in their next unsuspend phase" (EX13-041
    /// Groundramon). Blocks ONLY the controller's turn-start bulk unsuspend
    /// (`game_phases.rs`) — effect unsuspends and <Reboot> are unaffected,
    /// unlike `CannotUnsuspend`. Install with `end_of_opponents_next_turn`
    /// so it survives to the target's NEXT unsuspend phase whichever turn it
    /// lands on. DCGO `GainCanNotUnsuspendPlayerEffect(isOnlyActivePhase:
    /// true, EffectDuration.UntilOwnerActivePhase)`.
    /// Player-scoped form applies to that player's battle-area Digimon,
    /// including Digimon entering after installation.
    CannotUnsuspendInUnsuspendPhase,

    // Selection/targeting
    CannotBeSelectedByEffect,
    CannotBeAffected,

    // Keywords (granted via modifiers)
    GrantBlocker,
    GrantRush,
    GrantJamming,
    GrantPiercing,
    GrantReboot,
    GrantBlitz,
    GrantAlliance,
    GrantRaid,
    GrantDecoy,
    GrantVortex,
    GrantOverclock,

    // End-of-turn attack grants. MayAttack permits one optional attack
    // during the EndOfTurnAction phase. ForceAttack mandates an attack
    // during the turn: it drives a global mask replacement in Main
    // (§4.7d) and also emits attack bits in EndOfTurnAction (§4.6c).
    MayAttack,
    ForceAttack,

    // Security
    SecurityAttackChange,
    /// Defender-side DP modifier for that player's security Digimon during
    /// security DP battles. Distinct from attacker stack effects that modify
    /// the opponent's revealed security Digimon.
    ChangeOwnSecurityDigimonDp,
    SecurityDpChange,
    /// Modifier-granted form of `Keyword::Progress` — used when the
    /// immunity comes from a temporary effect rather than printed text.
    /// Checked alongside native `Keyword::Progress` by the SecuritySkill
    /// drain gate (§2.5c).
    ImmunityToOpponentEffects,
    /// Attacker skips the Digimon-vs-security DP battle entirely. Consumed
    /// by the `BattleResolved` arm of `drive_security_resolution` (§2.5d).
    DontBattleSecurityDigimon,

    // Digivolution
    CannotDigivolve,
    /// Digivolve-TARGET restriction (Q3 / `G-DIGIVOLVE-TARGET-RESTRICTION`):
    /// the carrying permanent may digivolve ONLY into a card whose name matches
    /// the allowed name carried in `ModifierPayload::Name { value }`. Multiple
    /// entries are ANDed (the digivolve target must satisfy every one). Consulted
    /// by `Game::digivolve_target_blocked_by_restriction`. DCGO parity:
    /// `CanNotDigivolveStaticSelfEffect` (e.g. EX10-020 Puppetmon "[All Turns]
    /// this Digimon can only digivolve into [Apocalymon]"). Installed as a
    /// declarative aura sourced from the battle area, so it is inactive while the
    /// source is in the breeding area.
    CanOnlyDigivolveInto,
    /// Permanent can only digivolve into a card whose name contains the payload
    /// substring (e.g. BT4-115 Lucemon: "can only digivolve into Digimon cards
    /// with [Lucemon] in their name").
    CanOnlyDigivolveIntoNameContaining,

    // Color
    ChangeColor,
    /// Additive color grant, read by `Permanent::synth_identity` AFTER the
    /// replace-style `ChangeBaseCardColor` pass (append-dedup). Payload
    /// `Colors { value }` gains the listed colors; payload `None` gains the
    /// colors of every non-flipped digivolution card beneath the top card
    /// ("treated as also having the colors of its digivolution cards" —
    /// BT8-084, DCGO `ChangeCardColorClass`). G-ENGINE-ADDITIVE-COLOR-TREATMENT.
    AddColor,

    // Level
    ChangeLevel,

    // Miscellaneous
    CannotReturnToHand,
    CannotTrash,
    CannotBlock,
    CannotCounter,
    DrawBlock,
    MemoryBlock,
    CannotPlayFromHand,
    /// Player-scoped: the affected player can't USE Option cards (rule
    /// §6-5-1-3 "use an Option card" — Standard / Delay / Training `[Main]`
    /// uses from hand, effect-driven `use_option_*` uses from any zone, and
    /// hand Counter-timing Options). Does NOT block linking a Plug-In from
    /// hand (§6-5-1-4 is a separate action) nor an Option's `[Security]`
    /// effect (official EX1-072 Q&A: a security effect is not a use).
    /// DCGO `CanNotPlayClass(cardSource.IsOption)` (EX1_072.cs, BT8_057.cs).
    /// G-ENGINE-CANNOT-USE-OPTION-CARDS.
    CannotUseOptionCards,

    // ── Phase 6 flood gates (player-scoped) ──────────────────────────────
    // Enforcement wires up in Tasks 3-4; for now these are pure data.
    CannotPlayDigimonByEffect,
    /// Prevents the affected player from playing Tamer cards via effects
    /// (regardless of zone: hand or trash). Companion to `CannotPlayDigimonByEffect`.
    /// Checked in `play_from_hand_with_cost` and `play_from_trash_with_cost` when
    /// `source == PlaySource::ByEffect && card_kind == CardKind::Tamer`.
    CannotPlayTamerByEffect,
    CannotGainMemoryByEffect,
    CannotGainMemoryExceptFromTamers,
    CannotPlayFromTrash,
    CannotReducePlayCost,
    CannotReduceDigivolveCost,
    OpponentCannotReduceDigivolveCost,
    CannotActivateOnPlayEffects,
    CannotActivateMainEffects,
    CannotActivateWhenDigivolvingEffects,
    CannotActivateWhenAttackingEffects,
    CannotActivateSecurityEffects,
    CannotDigivolveDigimonByEffect,
    CannotDrawByEffect,
    CannotAddSecurityByEffect,
    CannotTrashOpponentSecurity,
    CannotReduceOpponentSecurity,
    IgnoreColorRequirement,

    // ── Track C taxonomy completion (2026-05-06) ─────────────────────────
    // Cross-track foundation publishes these symbols early so Tracks B / D /
    // G / H / I / J can read them as they wire enforcement at their consult
    // sites. See `docs/RUST_ENGINE_API.md` §"Modifier consult-site checklist"
    // for the per-variant mutation paths.

    // Combat / attack-flow modifiers
    /// Player-scoped: this player's Digimon may attack the opposing player
    /// but not opposing Digimon. Companion to `CannotAttackPlayer`.
    /// Consult site: `combat::begin_attack` target legality (Track D).
    MayAttackPlayerOnly,
    /// Permanent-scoped: blocks the breeding-area → battle move and any
    /// effect-driven inter-zone move on this Digimon. Distinct from
    /// `CannotSuspend` (which only blocks orientation flips).
    /// Consult site: `move_from_breeding`, effect-driven move helpers.
    CannotMove,
    /// Permanent-scoped: this attacker cannot have its declared target
    /// switched mid-attack (Block / Raid / Counter retarget all skip).
    /// Consult site: `combat::redirect_attack_target` (Track D).
    CannotSwitchAttackTarget,
    /// Permanent-scoped affirmative inverse of `CannotAttackTarget` —
    /// "this Digimon CAN attack the otherwise-illegal defending permanent
    /// (e.g. an unsuspended Digimon)". Stack-overrides the negative.
    /// Consult site: `combat::is_legal_attack_target` (Track D).
    CanAttackTargetDefendingPermanent,

    // Memory / security gates
    /// Permanent-scoped: while this permanent is on the field, the
    /// controller's effects can't add memory (printed-text "your effects
    /// can't add memory" anchored to a specific Digimon). Distinct from
    /// player-scoped `CannotGainMemoryByEffect`.
    /// Consult site: `Game::adjust_memory_by_effect`.
    CannotAddMemory,
    /// Permanent-scoped: while this permanent is on the field, the
    /// controller's effects can't add security cards. Distinct from
    /// player-scoped `CannotAddSecurityByEffect`.
    /// Consult site: `Game::add_security_by_effect`.
    CannotAddSecurity,
    /// Player-scoped or permanent-scoped: replaces the end-of-turn
    /// "memory clamps to zero" rule with a different floor (e.g.
    /// "at end of turn, set memory to 1 if it would be 0"). The
    /// `value` field carries the new floor as a signed delta from
    /// the standard rule (default rule: clamp to 0).
    /// Consult site: `Game::end_turn` memory adjustment (Track D / E).
    ChangeEndTurnMinMemory,

    // Narrow protection (printed-text exact)
    /// Permanent-scoped: this Digimon's DP cannot be reduced by negative
    /// `ChangeDp` modifiers from any (or filtered) cause. Narrower than
    /// `CannotBeAffected` — only DP-minus is blocked. Honors
    /// `effect_immunity_filter` for opponent-only scope.
    /// Consult site: `Permanent::dp_modifier_apply` / DP calculation.
    ImmuneFromDPMinus,
    /// Permanent-scoped: this Digimon's digivolution-stack sources cannot
    /// be trashed (peeled) by effects. Distinct from `CannotBeDestroyed`,
    /// which protects the top card. Consult site: source-trash mutation
    /// (the inherited stack-peel path).
    ///
    /// Honors `effect_immunity_filter.controller` for the effect controller
    /// scope (no filter ⇒ every effect) via
    /// `ModifierRegistry::blocks_effect_from`. Every stacked-card trash
    /// mover consults it — top-card peel, bottom trash, selected-source
    /// trash, face-down bottom trash and <De-Digivolve> (DCGO
    /// `Permanent.ImmuneFromStackTrashing`, checked by `TrashStack`,
    /// `TrashDigivolutionCards` and `Degeneration`).
    ImmuneFromStackTrashing,
    /// Permanent-scoped: this permanent's stacked cards (its digivolution
    /// cards and its top card as a "stacked card") can't be returned to the
    /// hand or deck by effects. Distinct from `CannotBeReturnedToHand` /
    /// `CannotBeReturnedToDeck`, which protect the permanent itself — the
    /// EX13-023 official Q&A: "XX is still permitted to be performed on the
    /// Digimon itself". Honors `effect_immunity_filter.controller` via
    /// `ModifierRegistry::blocks_effect_from`. Consult sites: the source →
    /// hand / deck movers (`EffectContext::return_card_source_to_hand` /
    /// `return_card_source_to_deck`). DCGO `ImmuneStackReturnToLibraryClass`
    /// / `Permanent.ImmuneFromStackReturnToLibrary`.
    /// G-ENGINE-STACKED-CARD-RETURN-PROTECTION (EX13-023 UlforceVeedramon).
    ImmuneFromStackReturn,

    // Effect-suppression
    /// Permanent-scoped: suppresses dispatch of one specific timing's
    /// observers on this permanent. The suppressed timing parameter is
    /// not encoded in the variant (which would explode the enum); it is
    /// stored on `ModifierEntry::disable_effect_timing` instead. Use
    /// `ModifierEntry::disable_effect(...)` constructor and read the
    /// timing via the entry. Consult site: Track A's observer dispatch
    /// before firing per-permanent observers.
    DisableEffect,

    // Identity / treat-as
    /// Permanent-scoped: this Tamer permanent is treated as a Digimon
    /// for predicates that gate on "Digimon" (e.g. attack-target legality,
    /// archetype counts). Consult site: `Permanent::is_digimon_for_rules`
    /// helper used by attack legality and archetype predicates.
    TreatAsDigimon,

    // ── DP / cost / metadata scaling (Track H aura territory) ────────────
    // Variants published here so the aura system can deliver them; many
    // overlap with existing `ChangeDp` / `ChangeBaseDp` / `ChangePlayCost`
    // but have narrower printed-text semantics that auras need to express.
    /// Like `ChangeDp` but applies to the topmost card's printed DP
    /// rather than the live permanent's DP — used by "this card's DP
    /// becomes X" effects that ignore stack DP.
    ChangeCardDP,
    /// Like `ChangeBaseDp` but applies to the bottom-of-stack origin
    /// (the digi-egg) — used by hatching-DP modifiers.
    ChangeOriginDP,
    /// Modifies the printed Security Attack value (`<Security Attack +N>`
    /// keyword count adjustment from external sources).
    ChangeSAttack,
    /// Modifies the link cost when this card is the host. Track Link's
    /// territory; published here for the aura system.
    ChangeLinkCost,
    /// Modifies the maximum number of linked cards on this host.
    ChangeLinkMax,
    /// "Add N to this Digimon's DP deletion effects' maximums" (EX13-007
    /// Guilmon / EX13-010 Growlmon inherited; BT17-008 et al. memory-gated).
    /// Permanent-scoped scalar (`ModifierPayload::None`, `value` = delta):
    /// every DP-capped deletion effect whose source permanent is the host adds
    /// the summed delta to its DP maximum (DCGO `ChangeDPDeleteEffectMaxDPClass`
    /// consulted by `Player.MaxDP_DeleteEffect`, which the card scripts wrap
    /// around each deletion cap). Consult sites: the `dp_lte_deletion_cap`
    /// predicate path (`dsl_cards/predicate.rs`) and the deletion-flagged
    /// `select_opponent_dp_budget` budget. G-ENGINE-DP-DELETION-MAX-MODIFIER.
    ChangeDPDeleteEffectMaxDP,
    /// Overrides the live permanent's level for predicates and digivolution
    /// requirements. Distinct from `ChangeLevel` which adjusts level by
    /// a delta on the printed value.
    ChangePermanentLevel,
    /// Adds or removes printed traits on this permanent — printed-text
    /// "this Digimon also has the [TRAIT] trait" effects.
    ChangeTraits,
    /// Treats this permanent as if its top card had a different printed
    /// name — used by "this Digimon is also named X" effects.
    ChangeBaseCardName,
    /// Adds effective names to this permanent by deriving them from cards in
    /// its current digivolution sources.
    SourceNameAliases,
    /// Treats this permanent as if its top card had a different printed
    /// color — distinct from `AddColor` which appends rather than replaces.
    ChangeBaseCardColor,
    /// Adjusts the level used when this card is being assembled (DigiXros
    /// material-level computation). Track Xros's territory.
    ChangeCardLevelForAssembly,
    /// Adds names this card is treated as for DigiXros material matching
    /// (printed-text "treat this card as named X for DigiXros").
    ChangeCardNamesForDigiXros,
    /// DNA-material identity override scoped to ONE DNA result — printed
    /// "[All Turns] This Digimon is also treated as Lv.6 [Slayerdramon] for
    /// [Examon]'s DNA digivolution" (EX13-021 / EX13-041 / BT20-025 /
    /// BT20-042). Carries `ModifierPayload::DnaMaterialIdentity`; consulted
    /// only by the DNA / Blast-DNA material matchers, and only when the DNA
    /// result card's name matches `result_name` (DCGO `AddJogressLevelsClass`
    /// + the name half of `Names_ForDNA`). Installed by the dedicated aura
    /// payload `dna_material_identity:`; the validator rejects the bare
    /// payload-less `modifier: DnaMaterialIdentity` aura string (it would be a
    /// silent no-op). G-DNA-MATERIAL-TREATED-AS-FOR-TARGET.
    DnaMaterialIdentity,
    /// Player restriction: cannot play Digimon with printed DP at most value.
    /// Includes effect plays and Digimon tokens; appended to preserve existing IDs.
    CannotPlayDigimonWithDPAtMost,
    /// Attacker-side block immunity: "this Digimon can't be blocked (by your
    /// opponent's Digimon)". While present on the ATTACKING permanent the
    /// block timing offers no blocker (§12-1: a block redirects the attack to
    /// the blocker; the attacker forbids it), so `try_enter_block` returns
    /// early. Distinct from `CannotBlock` (defender-side: the carrier can't
    /// declare a block). DCGO `GainCanNotBeBlocked` / `CanNotBeBlockedClass`
    /// with `defenderCondition: null`. Appended to preserve existing IDs.
    /// G-ENGINE-CANNOT-BE-BLOCKED (EX2-068).
    CannotBeBlocked,
    /// Attacker can't be blocked by opponent Digimon with no digivolution
    /// cards (`card_sources.len() <= 1`, e.g. BT1-034, BT2-029, BT2-030).
    CannotBeBlockedByNoSources,
    /// Once per turn, when controller's `<Digisorption>` would suspend one of
    /// their Digimon, they may suspend an opponent's Digimon instead (BT3-056 Ceresmon).
    DigisorptionMaySuspendOpponent,
    /// Permanent-scoped: Option cards checked by this attacking Digimon do
    /// not activate their [Security] effects (BT20-015 inherited). Other
    /// attackers, non-Option Security effects, and security-removal timings
    /// are unaffected. Appended to preserve existing modifier IDs.
    DoesNotActivateOptionSecurityEffects,
    /// Permanent-scoped: cards checked by this attacking Digimon do not
    /// activate their [Security] effects (EX6-010 Durandamon).
    DoesNotActivateSecurityEffects,
    /// Player-scoped flood gate: players can't ignore digivolution
    /// requirements (BT8-059 Kokuwamon).
    CannotIgnoreDigivolutionRequirements,
    /// Permanent-scoped: cannot leave the battle area other than by controller's
    /// effects or deletion (EX6-044 BryweLudramon).
    CannotLeaveBattleAreaExceptDeletion,
    /// Supplement to `CannotDigivolve` when the restriction also names Tamers.
    CannotDigivolveAsTamer,
}

/// When a modifier expires.
///
/// Lifecycle taxonomy used by the modifier registry. The expiry decides
/// when `ModifierRegistry::expire_*` removes the entry, and (for
/// `UntilCondition`) when the continuous controller evicts it after a
/// condition transition.
///
/// Variants:
/// - `Permanent` — never expires until the source is removed.
/// - `EndOfTurn` — removed at every turn-end regardless of whose turn.
/// - `EndOfOpponentsTurn` — removed at the end of an opponent's turn
///   (i.e. `ending_player != source_player`).
/// - `EndOfYourTurn` — removed at the end of the source player's own
///   turn (i.e. `ending_player == source_player`). Mirror of
///   `EndOfOpponentsTurn`. Use this for "until the end of your next turn"
///   effects scripted from the source player's POV.
/// - `EndOfAttack` — removed at the end of the current attack flow.
/// - `EndOfBattle` — removed at the end of the current battle resolution.
/// - `UntilLeaveField` — removed when the source permanent leaves the
///   battle area (consumes the leave-field event).
/// - `UntilCondition` — re-evaluated by the continuous controller; the
///   modifier is active while a per-entry boolean predicate holds. The
///   predicate itself lives on `ModifierEntry::until_condition` /
///   `PlayerModifierEntry::until_condition` so the `Expiry` enum stays
///   `Copy + Eq + Hash`. When the predicate transitions false, the
///   installed entry is removed and is not restored if the predicate later
///   becomes true again.
/// - `OnceUsed(u32)` — the value is the limit; the entry tracks
///   `uses_consumed` and is removed once `uses_consumed >= limit`. Use
///   `ModifierRegistry::consume_use` from the consult site to advance
///   the counter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Expiry {
    Permanent,
    EndOfTurn,
    EndOfOpponentsTurn,
    EndOfYourTurn,
    /// Track H §3 — printed text "until the end of their next turn"
    /// (EX1-068 Ice Wall!, AD1-014 MetalGarurumon). The entry persists
    /// until the opponent's next turn ends. If installed during their current
    /// turn, skip that turn's end first. Tracked via `pending_skips` on
    /// `ModifierEntry` and `PlayerModifierEntry`.
    EndOfOpponentsNextTurn,
    /// Symmetric mirror — "until the end of your next turn." Used for
    /// effects on the source's own side that span across the upcoming
    /// opponent's turn AND the source's own next turn.
    EndOfYourNextTurn,
    EndOfAttack,
    EndOfBattle,
    UntilLeaveField,
    UntilCondition,
    OnceUsed(u32),
}

/// How first-turn draw skip works.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SkipDraw {
    /// Standard: the first player (turn_count == 1, turn_player == 0) skips
    /// their draw. All subsequent turns, including the second player's first
    /// turn (turn_count == 2), draw normally. Matches Python's
    /// `if self.turn_count == 1: pass` rule.
    FirstPlayerOnly,
    /// EDH: every player skips draw on their first turn (turn_count <= player_count).
    AllRound1,
    /// No skip
    None,
}

/// Format / game-mode selector. Mirrors Python `digimon_gym.engine.data.enums.GameMode`.
/// Maps to a `Rules` preset via `Rules::for_mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GameMode {
    Standard,
    Pauper,
    NoRestriction,
    Eden,
    EdenSingleton,
    EdhCommander,
    Titan,
}

/// Role-within-format for asymmetric formats. Currently only Titan uses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TitanRole {
    Boss,
    Team,
}

/// Why a card is being played — distinguishes player-driven hand plays from
/// effect-initiated plays. Threaded through play and digivolve helpers so
/// flood-gate modifiers (e.g. `CannotPlayDigimonByEffect`) can inspect the
/// source at enforcement time (Task 4).
///
/// - `ByHand` — the turn player spent memory for the printed cost.
/// - `ByEffect` — another effect triggered this play (free or effect-paid).
/// - `ByDigivolve` — digivolving onto a pre-digi (not strictly "play", but
///   relevant for some flood gates).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlaySource {
    ByHand,
    ByEffect,
    ByDigivolve,
}

/// How a play-from-zone helper should compute the memory cost deducted.
///
/// - `Free` — pay 0 memory regardless of printed cost. Used by "play without
///   paying its cost" effects.
/// - `Reduce(n)` — pay max(0, printed_cost - n). Used by "play with cost
///   reduced by n" effects. Negative reductions (cost increases) are allowed.
/// - `Fixed(n)` — pay exactly n regardless of printed cost. Used by the rare
///   "play for exactly n memory" effects. Negative values clamp to 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CostDelta {
    Free,
    Reduce(i16),
    Fixed(i16),
}

impl CostDelta {
    /// Resolve the concrete memory cost to deduct given a printed cost.
    pub fn resolve(self, printed_cost: u16) -> u16 {
        match self {
            CostDelta::Free => 0,
            CostDelta::Reduce(n) => {
                let reduced = printed_cost as i32 - n as i32;
                reduced.max(0) as u16
            }
            CostDelta::Fixed(n) => n.max(0) as u16,
        }
    }
}

/// Placement position when moving a card to the deck, security stack, or
/// digivolution source stack. `Random` shuffles the single card into a
/// random index — used by "shuffle into the deck" effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StackPosition {
    Top,
    Bottom,
    Random,
}

/// Where a card originates from for `place_as_bottom_source` and similar
/// cross-zone moves. Named `Ref` because it indexes a live zone; the
/// caller must ensure the index/handle is valid at call time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CardSourceRef {
    Hand(PlayerId, usize),
    Trash(PlayerId, usize),
    DeckTop(PlayerId),
    Security(PlayerId, usize),
    PendingSecurity,
    Material(crate::permanent::PermanentHandle, usize),
    Reveal(CardHandle),
    /// A LINK card of a battle-area permanent: `(host, index into
    /// linked_cards)` (BT26-102 Seven Code PAD materials from link cards).
    Link(crate::permanent::PermanentHandle, usize),
}

/// Facet #9 — the source zone a chosen card is lifted from when an effect
/// links it onto a host Digimon (DCGO `ILinkCard.LinkCard` roots Hand /
/// Trash / DigivolutionCards). Carries the card's owner (Hand/Trash) or the
/// donor permanent (DigivolutionSource) so `link_chosen_card_into_host` can
/// locate and remove it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LinkCardSource {
    Hand(PlayerId),
    Trash(PlayerId),
    DigivolutionSource(crate::permanent::PermanentHandle),
    /// Gap 3b — the Option currently being played (held in `Game.pending_option`)
    /// links ITSELF onto a host instead of going to trash on dispose. Used by
    /// BT25-101 Divine Arms Version Ω "you may link this card … to 1 of your
    /// Digimon". `link_chosen_card_into_host` lifts the card out of
    /// `pending_option` (so the Standard dispose has nothing left to trash) and
    /// attaches it; `pending_option` is left consumed.
    OptionInPlay(PlayerId),
}

#[cfg(test)]
mod rarity_tests {
    use super::*;

    #[test]
    fn rarity_from_u8_rejects_unknown_values() {
        assert_eq!(Rarity::from_u8(0), Some(Rarity::C));
        assert_eq!(Rarity::from_u8(1), Some(Rarity::U));
        assert_eq!(Rarity::from_u8(6), Some(Rarity::NoRarity));
        assert_eq!(Rarity::from_u8(u8::MAX), None);
        assert_eq!(Rarity::from_u8(42), None);
    }

    #[test]
    fn rarity_masks_are_distinct() {
        let pauper_mask = Rarity::C.mask() | Rarity::U.mask();
        assert!(Rarity::C.is_in_mask(pauper_mask));
        assert!(Rarity::U.is_in_mask(pauper_mask));
        assert!(!Rarity::R.is_in_mask(pauper_mask));
        assert!(!Rarity::NoRarity.is_in_mask(pauper_mask));
    }
}

#[cfg(test)]
mod cost_delta_tests {
    use super::*;

    #[test]
    fn free_is_always_zero() {
        assert_eq!(CostDelta::Free.resolve(0), 0);
        assert_eq!(CostDelta::Free.resolve(12), 0);
    }

    #[test]
    fn reduce_subtracts() {
        assert_eq!(CostDelta::Reduce(3).resolve(10), 7);
        assert_eq!(CostDelta::Reduce(0).resolve(10), 10);
    }

    #[test]
    fn reduce_clamps_at_zero() {
        assert_eq!(CostDelta::Reduce(100).resolve(10), 0);
    }

    #[test]
    fn reduce_negative_increases_cost() {
        assert_eq!(CostDelta::Reduce(-2).resolve(10), 12);
    }

    #[test]
    fn fixed_replaces_cost() {
        assert_eq!(CostDelta::Fixed(4).resolve(10), 4);
        assert_eq!(CostDelta::Fixed(0).resolve(10), 0);
    }

    #[test]
    fn fixed_clamps_at_zero() {
        assert_eq!(CostDelta::Fixed(-3).resolve(10), 0);
    }
}
