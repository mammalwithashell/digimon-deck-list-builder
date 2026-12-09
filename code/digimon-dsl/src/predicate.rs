//! Filter / predicate tree. Spec Â§3.8.
//!
//! `PredicateSpec` is a flat struct where every leaf predicate is an
//! `Option<_>` field and compound forms (`all_of` / `any_of` / `none_of`
//! / `not`) are sibling fields. At evaluation time (Phase 2) every
//! present field contributes an AND-joined constraint.
//!
//! NOTE: this struct deliberately does NOT set `deny_unknown_fields`
//! because it is flattened into several call-sites (MaterialSpec, field
//! predicates). Unknown keys instead land in the `extra` sink, which is
//! deserialized through `deny_unknown_predicate_keys` â€” so a typo'd or
//! invented predicate key is still a hard parse error.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::common::PlayerRef;
use crate::formula::{AggregateSelector, FormulaSpec};
use crate::spec::{CardKind, ColorSpec};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct PredicateSpec {
    // Leaf â€” card/permanent identity
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<CardKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level_eq: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level_eq_binding: Option<String>,
    /// Card/permanent-subject leaf: the subject's level must be `<=` the
    /// literal value bound to `binding`. Sibling of `level_eq_binding` (which
    /// tests equality). Driver: BT8-107 â€” "delete 1 opponent Digimon with a
    /// level less than or equal to the deleted Digimon's level" (the deleted
    /// Digimon's level captured into a literal binding).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level_lte_binding: Option<String>,
    /// Card/permanent-subject leaf: the subject's level must be `>=` the
    /// literal value bound to `binding`. Sibling of `level_eq_binding` /
    /// `level_lte_binding`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level_gte_binding: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level_lte: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level_gte: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level_matches_aggregate: Option<LevelAggregatePredicate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub materials_count_matches_aggregate: Option<MaterialCountAggregatePredicate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_is: Option<ColorSpec>,
    /// Intentional colour-free gate. Authoring metadata; imposes no constraint.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub any_color: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_only: Option<Vec<ColorSpec>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_matches_any_field_digimon: Option<PlayerRefSelector>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_matches_binding: Option<String>,
    /// Name sibling of `color_matches_binding`: true when the candidate shares
    /// >=1 card name (printed name or "also treated as" alias) with the bound
    /// permanent's top card or bound card (e.g. BT1-084 Omnimon).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name_matches_binding: Option<String>,
    /// True when the candidate card shares â‰¥1 color with ANY card recorded in
    /// this effect's `returned_to_deck` result log (the cards a preceding
    /// `return_trash_list_to_deck_bottom` / `return_all_trash_to_deck_bottom`
    /// moved). The returned card never becomes a permanent, so it cannot be a
    /// permanent binding â€” this leaf reads the result log directly rather than a
    /// binding name. Candidate side is kind-aware exactly like
    /// `color_matches_binding`. G-RETURNED-CARD-COLOR-BINDING (driver EX10-068).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_matches_returned_card: Option<bool>,
    /// Name sibling of `color_matches_returned_card`: true when the candidate
    /// shares >=1 card name (printed name or "also treated as" alias; a field
    /// permanent uses its synthesized top-card names) with ANY card recorded in
    /// this effect's `returned_to_deck` result log. Models "delete all of your
    /// opponent's Digimon with the same name as that card" after a trash ->
    /// deck-bottom return (DCGO `TopCard.HasSameCardName(returnedCard)`).
    /// G-DSL-NAME-MATCHES-RETURNED-CARD (driver BT13-092).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name_matches_returned_card: Option<bool>,
    /// True when the candidate shares >=1 card name with the effect SOURCE
    /// (carrier) permanent's top card -- DCGO
    /// `permanent.TopCard.HasSameCardName(card.PermanentOfThisCard().TopCard)`.
    /// Models "[Your Turn] All of your other Digimon with the same name as this
    /// Digimon gain <Rush>" (BT5-063 Kurisarimon) and its siblings (BT2-053 /
    /// BT2-059 / EX1-044 / EX1-046 / EX1-051 / P-045). The carrier is whatever
    /// Digimon currently holds the inherited effect, so the comparison is
    /// against that permanent's own top card names (printed name + aliases),
    /// never a literal. Authored as `name_matches_source: true`; pair with
    /// `other: true` for "other Digimon".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name_matches_source: Option<bool>,
    /// True when the candidate card shares â‰¥1 color with the effect CARRIER's
    /// NON-FLIPPED digivolution-source color set (the colors printed on the
    /// carrier's face-up digivolution cards, excluding the carrier's own top
    /// card). Mirrors DCGO `EX9_074.cs`:
    /// `card.PermanentOfThisCard().DigivolutionCards.Filter(!IsFlipped)
    /// .SelectMany(CardColors).Distinct()`. Authored as
    /// `color_matches_own_source_stack: { of: self }` â€” `of: self` marks the
    /// carrier (the effect's `source_permanent`); the scope is fixed there
    /// (there is no "opponent's source stack" reading in the printed corpus).
    /// The candidate side is kind-aware exactly like `color_matches_binding`.
    /// G-DSL-COLOR-MATCHES-OWN-SOURCE-STACK. Driver: EX9-074 Kimeramon.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_matches_own_source_stack: Option<SourceStackScope>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        alias = "trait",
        alias = "subject_trait"
    )]
    pub trait_has: Option<String>,
    /// Substring sibling of `trait_has`. Matches when ANY of the subject's
    /// traits CONTAINS this token (case-insensitive substring), mirroring
    /// DCGO `CardSource.ContainsTraits`. `trait_has` is an EXACT
    /// case-insensitive match; `trait_contains` is the substring reading
    /// demanded by printed text of the form "[Dragon], [saur] or
    /// [Ceratopsian] in any of its traits" â€” where e.g. `saur` only ever
    /// appears inside `Dinosaur` / `Plesiosaur` and `Dragon` mostly inside
    /// `Dragonkin` / `Dark Dragon`. Threaded identically to `trait_has`,
    /// including synth-identity / `ChangeTraits` overlay visibility.
    /// G-DSL-TRAIT-CONTAINS-SUBSTRING. Driver: EX3-014 Dorbickmon.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trait_contains: Option<String>,
    /// The subject has this trait, named for the Form line it is printed on.
    /// A form is a trait (general_rule.pdf 2-3-2-1) and printed text names
    /// one only as "the [X] trait", so this matches exactly like `trait_has`
    /// (`ChangeTraits` overlays included).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub form_is: Option<String>,
    /// The subject has this trait, named for the Attribute line it is printed
    /// on ("[Free] trait"). Matches exactly like `trait_has` (`ChangeTraits`
    /// overlays included): an attribute is a trait (general_rule.pdf
    /// 2-3-2-1). Driver: BT16-077 / EX3-008.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attribute_is: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name_is: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name_contains: Option<String>,
    /// Case-insensitive substring scan against the candidate card's
    /// printed text â€” `effect_text`, `inherited_text`, and
    /// `security_text` concatenated. Distinct from `name_contains`,
    /// which only scans `card_name`. Used by BT22-017's bucket 1
    /// ("1 card with [Omnimon] in its text"). DCGO `source.HasText(s)`.
    /// G-DSL-PREDICATE-TEXT-CONTAINS.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect_text_contains: Option<String>,
    /// Card-scope "has <Keyword>" test against the candidate card's
    /// PRINTED face-up keyword line â€” the innate keywords parsed from its
    /// `effect_text` only (not inherited / security text, not granted
    /// modifiers). Mirrors DCGO `CardSource.HasBlocker` (`BlockerClass`,
    /// `!IsInheritedEffect && !IsSecurityEffect`). Distinct from
    /// `has_keyword`, which reads a battle-area permanent's live keywords.
    /// Drives EX13-062 Craniamon's Assembly "all black w/ï¼œBlockerï¼ž".
    /// G-DSL-PREDICATE-PRINTED-KEYWORD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printed_keyword: Option<String>,
    /// Whole-card "[X] in its text" scan â€” the broad DCGO
    /// `CardSource.HasText` surface (`CardSource.cs`). Unlike
    /// `effect_text_contains` (which scans ONLY effect / inherited /
    /// security text of the top card), this scans the card's **name**,
    /// **also-treated-as aliases**, **DigiXros aliases**, **traits (the
    /// Type line, incl. Rule-granted traits)**, and **all printed text**
    /// (effect / inherited / security, plus both dual faces). Case-
    /// insensitive substring. Required for the official ruling that "[X] in
    /// its text refers to a card that contains the text or icon in its name,
    /// traits, effects, inherited effects, (Rule), digivolution
    /// requirements, DNA digivolution, DigiXros requirements, burst
    /// digivolve, App Fusion, Link, or Assembly requirements" â€” the
    /// structured requirement strings the CardData model carries live inside
    /// the printed text, and the trait line is scanned directly. Concrete
    /// regression: the [Three Musketeers]-TRAIT cards (BT6-017 MagnaKidmon,
    /// BT6-065 Gundramon, ST14-09 BeelStarmon) carry that trait but NOT the
    /// literal string in effect text â€” `effect_text_contains` misses them;
    /// `in_text_contains` matches via the trait scan. Driver family:
    /// BT21-098 Ragnarok Cannon ("[Vemmon] in its text"), 12 store-champs
    /// cards. G-DSL-IN-TEXT-CONTAINS.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_text_contains: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name_in: Option<Vec<String>>,
    /// Card-subject leaf: true when NO battle-area Digimon belonging to the
    /// scoped player shares the candidate card's name. Models the printed
    /// "This effect can't play cards with the same names as any of your
    /// Digimon" exclusion on the Jesmon family (BT23-013) â€” applied as a
    /// filter on a `select_union_zone` (hand+trash) play candidate set so
    /// the in-play names are masked out, never auto-picked.
    /// G-UNION-HAND-TRASH-NAME-EXCLUSION (Phase 2 Track J Task S2.2).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name_not_shared_by_field_digimon: Option<PlayerRefSelector>,
    /// Card-subject leaf: true when NO battle-area Tamer belonging to the
    /// scoped player shares the candidate card's name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name_not_shared_by_field_tamer: Option<PlayerRefSelector>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card_number_is: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub play_cost_lte: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub play_cost_gte: Option<DpConstraint>,
    /// Card-subject leaf (G-PLAY-OR-USE-COST-LTE): true when the larger of the
    /// candidate's *play* cost (Digimon / Tamer) and *use* cost (Option / the
    /// Option face of a Dual) is at most this threshold. Mirrors DCGO
    /// `CardSource.GetCostItself <= N` over a "play or use 1 ... card with a
    /// play or use cost of N or less" hand filter (ST24-06 RizeGreymon). For a
    /// pure Option the play and use costs coincide; for a Dual it compares the
    /// max of both faces; for a Digimon / Tamer it is exactly `play_cost`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub play_or_use_cost_lte: Option<DpConstraint>,
    /// Card-subject leaf: the controller can afford to play (Digimon/Tamer) or
    /// use (Option) this card right now with its cost reduced by N â€” i.e.
    /// `own memory - max(0, cost - N) >= the memory floor`. Mirrors DCGO
    /// `CanPlayAsNewPermanent(payCost: true, fixedCost: cost - N)` /
    /// Option-use affordability in a "play or use 1 ... with the cost reduced
    /// by N" pick filter (BT26-084 Copipemon), so an unpayable card is never
    /// offered. A DUAL card is priced at its Option use cost (it is used,
    /// never played: CR 4.3 4-6-2, its Digimon face has no play cost).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub affordable_with_cost_reduce: Option<u8>,
    /// Card-subject leaf, the general form of `affordable_with_cost_reduce`
    /// (G-DSL-AFFORDABLE-WITH-COST): the card's owner can pay the cost the
    /// consuming play / use verb will charge, written with the SAME
    /// `CostDelta` the verb carries — `{reduce: N}`, a formula `{reduce:
    /// <formula>}` (evaluated with the effect's bindings, exactly as the verb
    /// evaluates it), a literal fixed cost, `free` or `printed`. The base cost
    /// is the play cost of a Digimon / Tamer and the effective use cost of an
    /// Option or a DUAL (a DUAL is used, never played: CR 4.3 4-6-2). True when
    /// `memory - cost` stays at or above the memory floor. Mirrors DCGO
    /// `CanPlayAsNewPermanent(card, payCost: true, ..., fixedCost: cost)`
    /// (AD1_019.cs:56) and `Owner.MaxMemoryCost >= GetCostItself - reduce`
    /// (BT26_090.cs:61) in the pick filter, so a card the verb can't pay for is
    /// never offered (CR 4.3 1-3-2: an impossible action is not carried out).
    /// The "before paying" reducers the payment would take are credited (CR
    /// 4.3 1-3-11-2/3, G-DSL-AFFORDABLE-WITH-COST-REDUCER-CREDIT): the card's
    /// own mandatory one ("when this card would be played, reduce the cost")
    /// and the optional "by X, reduce the cost" ones whose X can be paid, as
    /// DCGO's `PayingCost(checkAvailability: true)` does; none on a `free`
    /// delta or a fixed Option use. Note that a bare negative integer is a
    /// fixed cost (`cost_delta: -5` is a fixed cost of 0), not a reduction.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub affordable_with_cost: Option<crate::step::CostDelta>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_digivolve_from_source: Option<bool>,
    /// Card-subject leaf â€” the BINDING-TARGETED sibling of
    /// `can_digivolve_from_source`. True when the candidate card has at least
    /// one normal-digivolve route (printed evo circles, DSL alt-digivolve
    /// paths, `CanOnlyDigivolveInto` gate honoured; App Fusion excluded) onto
    /// the permanent bound under this name â€” e.g. the Digimon a preceding
    /// `select_own_permanent { bind_as: target }` picked. Mirrors DCGO
    /// `cardSource.CanPlayCardTargetFrame(selectedPermanent.PermanentFrame, â€¦)`
    /// so a "1 of your Digimon may digivolve into a card in the hand or trash"
    /// pick offers exactly the cards the commit would accept. False when the
    /// binding is absent or no longer a battle-area permanent.
    /// G-DSL-DIGIVOLVE-FROM-UNION-WITH-SOURCE-TRASH-COST (BT25-092).
    #[serde(skip_serializing_if = "Option::is_none")]
    /// The magic name `source` resolves to the effect's own carrier
    /// permanent ("THIS Digimon may digivolve into ..."), with no `bind_as`
    /// needed. G-DSL-CAN-DIGIVOLVE-ONTO-SOURCE (EX13-055 / EX13-057).
    /// `replacement_subject` names the permanent a replacement effect is
    /// about (the Digimon that would be deleted), inside a replacement's
    /// `choose.card_filter` ("By digivolving that Digimon into ...", BT17-097;
    /// DCGO BT17_097.cs:137 `CanPlayCardTargetFrame(permanent.PermanentFrame,
    /// ...)`). G-DSL-CAN-DIGIVOLVE-ONTO-REPLACEMENT-SUBJECT.
    pub can_digivolve_onto: Option<String>,
    /// Opt-in complete payment check for a physical result card. Unlike the
    /// route-only leaf above, searches legal reducer choices using the cost
    /// declared by the consuming effect (printed, free, fixed or reduced).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_digivolve_onto_with_cost: Option<DigivolveCostPredicate>,
    /// Route-only sibling of `can_digivolve_onto` that waives ONLY the
    /// target's level, matching a consuming `effect_initiated_digivolve
    /// { ignore_level: true }` (DCGO `CanPlayCardTargetFrame(...,
    /// IgnoreRequirement.Level)`, EX13_071.cs:357-361; ruling Q7449): a
    /// printed circle of the target's colour at any level, or an alt-path
    /// with its level leaves dropped. No payment check: prefer
    /// `can_digivolve_onto_with_cost { ..., ignore_level: true }`, and use
    /// this only where that payment probe is forbidden (inside a
    /// `cost_reduction` clause). Same target names as `can_digivolve_onto`.
    /// G-DSL-CAN-DIGIVOLVE-ONTO-IGNORE-LEVEL-ROUTE-ONLY.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_digivolve_onto_ignoring_level: Option<String>,
    /// A result, field or hand-material pick with at least one complete,
    /// payable hand-partner DNA declaration. Prior picks are physical bindings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dna_hand_candidate: Option<DnaHandCandidatePredicate>,
    /// The field + TRASH sibling of `dna_hand_candidate`, for
    /// `effect_initiated_dna_digivolve_trash_partner` ("1 of your [X] in play
    /// and 1 [Y] in the trash may DNA digivolve into [Z] in the hand", BT18-015
    /// / BT18-073). Same stages and fields: `result` (a hand card with at
    /// least one own battle-area Digimon + own trash card pair that satisfies
    /// one of its printed DNA requirements, unless `ignore_requirements`, at a
    /// payable `cost`), `field` (an own Digimon with such a trash partner for
    /// the bound `result`), `partner` (a trash card that completes the bound
    /// `result` + `field`). `field_filter` restricts the field material,
    /// `partner_filter` the trash material. `cost` must match the consuming
    /// step. Mirrors the commit's own checks (no "can't digivolve by effect"
    /// lock, recipe, memory). CR 4.3 1-3-2.
    /// G-DSL-DNA-TRASH-PARTNER-CANDIDATE.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dna_trash_candidate: Option<DnaHandCandidatePredicate>,
    /// Two-field DNA feasibility for `select_hand` + `select_dna_pair` +
    /// `effect_initiated_dna_digivolve` ("2 of your Digimon may DNA digivolve
    /// into X in the hand"). DCGO `CanPlayJogress(true)` /
    /// `CanJogressFromTargetPermanents`. G-DSL-DNA-FIELD-PAIR-CANDIDATE.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dna_field_pair: Option<DnaFieldPairPredicate>,
    /// Whether this physical candidate can be played free into its owner's
    /// battle area by the effect controller. Checks the owner's field capacity
    /// and the causing controller's effect-play prohibition independently.
    /// Zone-aware: a Digimon / Tamer / DUAL in its owner's trash fails while
    /// that player can't play Digimon or Tamers from the trash
    /// (`CannotPlayFromTrash`, BT23-014), the same refusal the trash-origin
    /// play makes, so a hand-or-trash union pick
    /// (`select_union_zone`) offers a trash card only when the play from the
    /// trash can happen. G-DSL-PLAY-CANDIDATE-ORIGIN-ZONE.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_play_from_effect_without_cost: Option<bool>,
    /// Card-subject leaf: the subject card has a [Link] requirement that
    /// this effect's own permanent meets, so the card could link to it
    /// (Q4533; CR 4.3 17-1-3-2-7, the same test as the link rule check,
    /// `Game::link_card_qualifies_for`). The link COST is ignored: DCGO
    /// `CanLinkToTargetPermanent(permanent, payCost: false)`, the offer gate
    /// of a [Main] such as Logimon (BT25-052)'s, whose body then checks the
    /// payment. False with no source permanent. Printed information: a
    /// face-down card never meets it (CR 4.3 4-7-9).
    /// G-DSL-LINK-REQUIREMENT-MET-BY-SELF.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_requirement_met_by_self: Option<bool>,
    /// Card-subject leaf for "play or use 1 ... card from your hand" picks
    /// (G-DSL-PLAY-OR-USE-CANDIDATE-LEGALITY, ST24-06 RizeGreymon). True when
    /// the effect controller could actually play or use the physical card by
    /// an effect right now: a Digimon / Tamer must pass the same check as
    /// `can_play_from_effect_without_cost` (a play cost — so never a Digi-Egg,
    /// CR 4.3 7-1-1 — a free battle-area slot, and no play prohibition); an
    /// Option (or a DUAL, which is used, never played) must be usable: no
    /// "can't use Option cards" lock, and its colour requirement / `<Use
    /// Req.>` met even though no cost is paid (CR 4.3 4-22; Q1500, Q2785).
    /// Mirrors DCGO `(IsOption &&
    /// !CanNotPlayThisOption) || (HasPlayCost && CanPlayAsNewPermanent(...))`.
    /// It does not check memory affordability: pair it with
    /// `affordable_with_cost` (or `affordable_with_cost_reduce`) for a
    /// cost-paying play. Zone-aware like `can_play_from_effect_without_cost`
    /// for the play arm only: a trash Digimon / Tamer fails under
    /// `CannotPlayFromTrash`; an Option (or DUAL) use from the trash does not,
    /// since using is not playing (CR 4.3 7-1-1 vs 9-1-1).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_play_or_use_from_effect: Option<bool>,
    /// Candidate is a physical hand Digimon/Dual whose owner's breeding is empty;
    /// checks the effect controller's play prohibition, not battle-area capacity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_play_to_breeding_from_hand: Option<bool>,
    /// Candidate is a physical trash Digimon/Dual whose owner's breeding is empty;
    /// checks the effect controller's play prohibitions (incl. the trash-play
    /// lock), not battle-area capacity. EX10-009 Creepymon.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_play_to_breeding_from_trash: Option<bool>,
    /// Existing breeding-permanent subject only. True if its owner can move
    /// it to battle by effect; false if that existing permanent cannot move.
    /// Non-breeding subjects and an empty breeding slot match neither value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_move_from_breeding_by_effect: Option<bool>,

    // Leaf â€” permanent-only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dp_eq: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dp_lte: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dp_gte: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stack_size_lte: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stack_size_gte: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub materials_count_lte: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub materials_count_gte: Option<DpConstraint>,
    /// Permanent-subject predicate. True when the candidate carries at least
    /// `at_least` digivolution SOURCE cards (the cards beneath its top card)
    /// matching the nested `filter`. Unlike `materials_count_gte` (which counts
    /// ALL sources by raw stack length), this counts only sources satisfying an
    /// arbitrary card predicate â€” the DCGO
    /// `DigivolutionCards.Count(predicate) >= N` idiom. Drives P-094 Destromon's
    /// inherited gate: "1 of your [Galacticmon]'s digivolution cards" must carry
    /// â‰¥2 [Vemmon] before the return-2-Vemmon cost is offered. The nested
    /// `filter` is evaluated against each source card (source subject), so it
    /// accepts `name_is` / `name_contains` / `trait_has` / `kind` / etc.
    /// G-DSL-SOURCE-COUNT-FILTERED.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_count: Option<SourceCountPredicate>,
    /// Permanent-subject predicate â€” the LINK-CARD sibling of `source_count`.
    /// True when the candidate carries at least `at_least` **link cards**
    /// (`Permanent.linked_cards`, the cards plugged in sideways via ï¼œLinkï¼ž)
    /// matching the nested `filter`. Drives BT25-085 BeelStarmon's activation
    /// gate "By trashing 1 Option card from any of your Digimon's digivolution
    /// cards OR LINK CARDS" (DCGO `permanent.DigivolutionOrLinkCards.Any(IsOption)`
    /// = `source_count` OR `link_card_count`). Breeding-area permanents carry
    /// no link cards, so the leaf is false there for `at_least â‰¥ 1`.
    /// G-DSL-LINK-CARD-COUNT-FILTERED.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_card_count: Option<SourceCountPredicate>,
    /// Permanent-subject predicate. True when at least one card in the listed
    /// zones (`hand` / `trash` / `reveal`) of player `of` satisfies the nested card
    /// `filter` AND can normally digivolve onto this permanent (same route
    /// enumeration as `can_digivolve_onto`). Models DCGO's per-permanent
    /// `CanDigivolveDigimon` gate â€” `HasMatchConditionOwnersHand(ValidTarget(â€¦,
    /// Root.Hand, permanent)) || HasMatchConditionOwnersCardInTrash(ValidTarget(â€¦,
    /// Root.Trash, permanent))` â€” used to restrict "1 of your Digimon may
    /// digivolve into â€¦" target picks to Digimon that actually have a legal
    /// result card. `reveal` scans only cards owned by `of` in the shared pool
    /// (BT9-104). Optional `cost` additionally checks the consuming effect's
    /// payment, including its reducers (EX5-070); omission keeps route-only
    /// semantics. G-DSL-DIGIVOLVE-FROM-UNION-WITH-SOURCE-TRASH-COST (BT25-092).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_digivolve_candidate: Option<DigivolveCandidatePredicate>,
    /// Permanent-subject leaf: THIS card (the effect's own card, wherever it
    /// is: hand for a `[Hand] [Main]`, trash for a `{Trash}` effect) can
    /// digivolve onto the subject permanent through the consuming
    /// `effect_initiated_digivolve { from_hand: self | source: self, cost,
    /// ignore_level | ignore_requirements }`: the same route set, the
    /// "can't digivolve" / "can't digivolve by effects" prohibitions, and the
    /// payment at `cost` (CR 4.3 1-3-11-1; 1-4-2-2). DCGO gates the
    /// activation and the target pick on `card.CanPlayCardTargetFrame(
    /// permanent.PermanentFrame, payCost, ..., fixedCost, ignore)`
    /// (BT22_013.cs:50-68, BT22_026.cs:43-60, P_250.cs:54-59,
    /// BT20_084.cs:76-90), which onto a Digimon checks only the route and the
    /// prohibitions (`CanEvolve`, CardSource.cs:1166); its memory check runs
    /// for an empty frame only (CardSource.cs:1150-1162), so the payment half
    /// is a KNOWN DCGO DIVERGENCE (rules over DCGO). Author it where the printed text makes the
    /// digivolve the whole effect; a "By placing ..., it digivolves" effect
    /// can be activated even when the digivolve can't happen (CR 4.3 15-7-5).
    /// G-DSL-THIS-CARD-CAN-DIGIVOLVE-ONTO.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub this_card_can_digivolve_onto: Option<ThisCardDigivolvePredicate>,
    /// Battle-area permanent can legally digivolve into the exact effect-source card.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_digivolve_into_source_card: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_inherited: Option<Box<PredicateSpec>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_suspended: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_unsuspended: Option<bool>,
    /// Permanent-subject leaf: the permanent can change orientation â€” a
    /// suspended one can unsuspend (no `CannotUnsuspend`), an unsuspended one
    /// can suspend (no `CannotSuspend`). DCGO `Permanent.CanChangeOrientation`
    /// (`IsSuspended ? CanUnsuspend : CanSuspend`). Driver EX13-023
    /// UlforceVeedramon "1 of your Digimon may change orientation".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_change_orientation: Option<bool>,
    /// Permanent-subject leaf: unsuspending is not prohibited, independently
    /// of current orientation. Already-unsuspended targets remain selectable.
    /// Unlike can_change_orientation, this never consults CannotSuspend.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_unsuspend: Option<bool>,
    /// Permanent-subject leaf: the OWNER of the permanent's top card can have
    /// security cards added by effects (no `CannotAddSecurityByEffect` on that
    /// player). Use it to filter out a cost body that can't be placed in its
    /// owner's security (§3-1-3-8): choosing it would make the optional
    /// processing condition impossible, so it can't be chosen (§15-7-4).
    /// Driver BT24-040 Venusmon.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_can_add_security: Option<bool>,
    /// Global leaf: the resolving effect's controller may add security by
    /// effect. Independent of source-card ownership and selection override.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub controller_can_add_security: Option<bool>,
    /// Permanent-subject leaf: the permanent can attack right now via an
    /// effect-granted attack â€” i.e. the engine would offer at least one legal
    /// attack target for `may_attack_now` with the same `targets` /
    /// `without_suspending` / `ignore_summoning_sickness` options (suspended /
    /// can't-suspend, summoning sickness vs <Rush>, `CannotAttack`, Raid /
    /// `CanAttackUnsuspended` / `CannotAttackTarget` target legality). DCGO
    /// `Permanent.CanAttack(cardEffect,
    /// withoutTap)` â€” the `canTargetCondition` every "1 of your Digimon may
    /// attack" pick uses (EX12_014.cs, BT24_037.cs, BT25_016.cs, â€¦), so an
    /// unable-to-attack Digimon is never offered and an all-ineligible board
    /// shows no prompt. G-DSL-CAN-ATTACK-PREDICATE.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_attack: Option<CanAttackPredicate>,
    /// Permanent-subject leaf: the Digimon's top card carries at least one
    /// effect a refire could activate right now (`refire_effect`, "activate 1
    /// [On Play] or [When Digivolving] effect of 1 of your [X] Digimon"), and
    /// that effect still has a use left this turn. The value is the refire's
    /// timing: `on_play`, `when_digivolving`, `on_play_or_when_digivolving`,
    /// or `on_deletion` (including active inherited effects).
    /// Mirrors DCGO BT24_102.cs:93-98, where the Digimon pick's
    /// `canTargetCondition` requires `permanent.EffectList(OnEnterFieldAnyone)
    /// .Any(CanBeEffectCandidate)`, so a Digimon with nothing to activate is
    /// never offered and an all-ineligible board opens no prompt. It checks the
    /// refire's own candidates only (timing + `can_be_refired` + the
    /// once-per-turn slot); a card-specific activation condition (DCGO
    /// `CanActivateCondition`) is evaluated when the effect runs.
    /// G-DSL-HAS-REFIREABLE-EFFECT.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_refireable_effect: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_keyword: Option<String>,
    /// Permanent-subject predicate. True when the candidate currently has
    /// any Security Attack delta, whether from printed/granted
    /// `<Security A. +/-N>` keywords, temporary `SecurityAttackChange`
    /// modifiers, or formula-driven security-attack auras.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_security_attack_change: Option<bool>,
    /// Phase 2 Track F (G-DSL-HAS-ON-DELETION-EFFECT) â€” true when the
    /// permanent's top card (or any card in its digivolution stack) has a
    /// triggered effect with `EffectTiming::OnDeletion` either via a
    /// compiled DSL clause or a hand-written `CardEffect` impl. Used by
    /// EX1-021 MetalGarurumon's "[When Attacking] return 1 opponent
    /// Digimon **that has an [On Deletion] effect** to the bottom of
    /// deck." DCGO `permanent.HasOnDeletionEffect`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_on_deletion_effect: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub self_color_count_gte: Option<u8>,
    /// Ceiling twin of `self_color_count_gte`: the card / permanent has AT
    /// MOST this many distinct colors. Pairs with the floor inside an
    /// `any_of` to express "not exactly N colors" â€” BT25-084 Titamon's
    /// "[Digivolve] [Titamon] w/o 3 colors" (DCGO `CardColors.Count != 3`):
    /// `any_of: [{ self_color_count_lte: 2 }, { self_color_count_gte: 4 }]`.
    /// G-DSL-SELF-COLOR-COUNT-LTE.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub self_color_count_lte: Option<u8>,
    /// Permanent-subject predicate. Matches whether the permanent's
    /// digivolution stack contains at least one face-down source.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_face_down_source: Option<bool>,
    /// True when the observer's Tamers (battle-area Tamer permanents)
    /// collectively have at least N distinct colors. A no-subject
    /// global predicate â€” does not inspect the candidate. Used by
    /// ST20-10's warp-into-WarGreymon alt-path condition ("your Tamers
    /// have 3 or more total colors"). G-DSL-DISTINCT-TAMER-COLORS.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distinct_tamer_colors_gte: Option<u8>,
    /// True when the observer's battle-area permanents matching `filter`
    /// include at least `n` DISTINCT (synth-identity-aware) card names. A
    /// no-subject global predicate â€” does not inspect the candidate. Modeled
    /// on `distinct_tamer_colors_gte`, but keyed on distinct card names among a
    /// filtered permanent set rather than distinct Tamer colors. Driver:
    /// BT21-040 â€” "you have 3 or more [Hero] trait Tamers with different
    /// names". G-DSL-DISTINCT-NAMED-PERMANENT-COUNT.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distinct_named_count_gte: Option<DistinctNamedCountPredicate>,
    /// True when the observer's battle-area permanents matching `filter`
    /// collectively carry at least `n` DISTINCT colors. A no-subject global
    /// predicate - does not inspect the candidate. Filtered generalisation of
    /// `distinct_tamer_colors_gte` (which counts every Tamer). Driver:
    /// ST20-03 / ST21-08 — "If your Tamers with the [ADVENTURE] trait have 3
    /// or more total colors" (`filter: { kind: tamer, trait_has: ADVENTURE }`).
    /// G-DSL-DISTINCT-FILTERED-COLORS.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distinct_colors_gte: Option<DistinctColorsCountPredicate>,
    /// True when the observer's battle-area Tamer permanents collectively
    /// carry at least N face-down digivolution sources. A no-subject global
    /// predicate â€” does not inspect the candidate. Gates the `[Then]` clause of
    /// BT25-035 Cougarmon ("by trashing 2 bottom face-down cards from under any
    /// of your Tamers") so the optional digivolve is only offered when the
    /// trash-2 cost is actually payable. G-TRASH-N-BOTTOM-FACE-DOWN-UNDER-TAMER.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub face_down_sources_under_tamers_gte: Option<u8>,
    /// True when this effect's carrier is currently battling an opposing
    /// Digimon with zero digivolution source cards. Used by inherited
    /// battle-only auras such as ST2-01 Tsunomon.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub battle_opponent_no_sources: Option<bool>,
    /// Source-relative threshold predicate â€” compares the number of the
    /// effect carrier's OWN digivolution source cards (those beneath its top
    /// card) that match `filter` against `value` under `op`. A no-subject
    /// global predicate: it does NOT inspect the candidate, it reads
    /// `ctx.source_permanent`. Reuses the same source-counting logic as the
    /// `source_stack_count` formula (`formula_eval`), so the two agree.
    /// Gates a conditional self-aura: BT21-006 Tsumemon inherited
    /// "[All Turns] This Digimon with 4 or more [Vemmon] digivolution cards
    /// gets +3000 DP" is `active_when: { self_source_count: { filter:
    /// { name_is: Vemmon }, op: gte, value: 4 } }`. DCGO
    /// `card.PermanentOfThisCard().DigivolutionCards.Count(cond) >= N`.
    /// G-DSL-SELF-SOURCE-COUNT-THRESHOLD (driver BT21-006).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub self_source_count: Option<SelfSourceCountPredicate>,
    /// True when the effect carrier has at least N pairs of same-level
    /// digivolution source cards below its top card. Each pair consumes two
    /// source cards from the same level bucket (`count / 2` per level), matching
    /// the existing `same_level_pairs_in_sources` formula selector. Driver:
    /// EX12-032 WereGarurumon â€” "[When Attacking] If this Digimon's stack has 2
    /// or more same-level cards...".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub self_same_level_source_pairs_gte: Option<u8>,
    /// True when the effect carrier's WHOLE stack -- its top card AND its
    /// face-up digivolution cards -- holds at least N cards of one level
    /// ("if this Digimon's stack has 2 or more same-level cards"). Unlike
    /// `self_same_level_source_pairs_gte` (source cards only, top card
    /// excluded) the top card counts: official Q&A on BT22-056 -- "a level 5
    /// Digimon has a level 5 digivolution card". DCGO
    /// `PermanentOfThisCard().StackCards.Filter(!IsFlipped).GroupBy(Level)
    /// .Any(g => g.Count() >= N)`. Face-down cards have no characteristics
    /// (CR 4.3 4-7-9) and cards without a level never form a group.
    /// G-DSL-SELF-STACK-SAME-LEVEL-COUNT (driver BT22-056).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub self_stack_same_level_count_gte: Option<u8>,
    /// True when the effect CARRIER's NON-FLIPPED digivolution-source color
    /// set has at least N distinct colors. A no-subject, carrier-scoped
    /// global predicate â€” it does NOT inspect the candidate, it reads
    /// `ctx.source_permanent` and applies the SAME shared extraction as
    /// `color_matches_own_source_stack` (`non_flipped_source_colors`: sources
    /// beneath the top card, face-down/flipped excluded, deduplicated). The
    /// YAML-reachable numeric branch discriminant for EX9-074 Kimeramon:
    /// "If this Digimon has 6 or more colors in its digivolution cards,
    /// instead delete 1 of each of your opponent's Digimon with different
    /// colors" â€” `if: { condition: { own_source_stack_color_count_gte: 6 },
    /// â€¦ }`. Mirrors DCGO `DigivolutionCards.Filter(!IsFlipped)
    /// .SelectMany(CardColors).Distinct().Count >= N`.
    /// G-DSL-OWN-SOURCE-STACK-COLOR-COUNT-THRESHOLD (driver EX9-074).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own_source_stack_color_count_gte: Option<u8>,

    // Leaf â€” zone / owner
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub zone: Vec<Zone>,
    #[serde(skip_serializing_if = "Option::is_none", alias = "of")]
    pub owner: Option<PlayerRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other: Option<bool>,
    /// `is_source: true` â€” the subject permanent must BE the effect's source
    /// permanent (the mirror of `other: true`). Use it to filter a select
    /// down to "this Digimon" â€” e.g. DCGO's standalone "Will you unsuspend
    /// this card?" prompt becomes an optional `select_own_permanent` with
    /// `is_source: true`, exposing the Yes/No to the RL action space.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_source: Option<bool>,
    /// `is_source_card: true` -- the subject CARD must BE the effect's own
    /// source card (the card-subject mirror of `is_source`, which only reads
    /// permanent subjects). A battle-area stack is addressed by its top card,
    /// so a Tamer's own card is `is_source_card` while another copy of the same
    /// Tamer in play or in the trash is not. Lets a `select_zone_cards` pick
    /// range over "this Tamer" together with other zones' cards (BT17-080
    /// Takato Matsuki: "by placing this Tamer and 1 [Growlmon] and 1
    /// [WarGrowlmon] from your trash as ... digivolution cards").
    /// G-DSL-IS-SOURCE-CARD.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_source_card: Option<bool>,
    /// Card-subject location gate: the subject CARD currently lies in one of
    /// these zones. `zone` is only enforced on permanent subjects (and the
    /// reveal overlay), so a multi-zone `select_zone_cards` could not say
    /// "[Growlmon] from your trash" without also matching a [Growlmon] on the
    /// field. A battle-area stack's TOP card is `battle_area`; the cards under
    /// it are `material`. Empty = no constraint. G-DSL-CARD-IN-ZONE.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub card_in_zone: Vec<Zone>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub of_permanent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_in_binding: Option<String>,
    /// Card subject: true when the card shares NO card name with any card in
    /// the named `CardList` binding (an absent binding â‡’ true â€” nothing chosen
    /// yet). Models "N cards with different names" across a multi-pick loop
    /// (BT26-086 Dantemon "link up to 7 [Appmon] trait cards with different
    /// names", DCGO `CanTargetCondition_ByPreSelecetedList` +
    /// `EqualsCardName`). Pair with the loop step's `bind_as`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name_not_in_binding: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding_owner: Option<BindingOwnerPredicate>,
    /// True when the card bound to `binding` has the given card category.
    /// Resolves the named card binding (e.g. from `reveal_top_deck { bind_as }`)
    /// and compares its printed kind. Used by LM-020 Quantumon to test whether
    /// the revealed opponent deck-top matches the declared category.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding_card_kind: Option<BindingCardKindPredicate>,
    /// True when the card bound to `binding` shares â‰¥1 printed color with the
    /// `color_is` set (printed-color-set intersection). Sibling of
    /// `binding_card_kind` â€” resolves a named card binding (e.g. from a
    /// `reveal`/`add_to_hand` step's `bind_as`) and tests its `CardData.colors`.
    /// Fails closed when the binding is unset or the card can't be resolved.
    /// Driver: BT1-087 â€” "add 1 revealed security card to hand; if THAT card is
    /// yellow, trigger <Recovery +1>". G-DSL-BINDING-CARD-COLOR.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding_card_color: Option<BindingCardColorPredicate>,
    /// True when the card bound to `binding` has the given name (exact,
    /// case-insensitive), effective-name aware â€” the printed `card_name` and
    /// every static `also_treated_as` identity alias are compared. Sibling of
    /// `binding_card_kind`. Fails closed when the binding is unset or
    /// unresolvable. Driver: BT21-087 â€” "play 1 [Vemmon] â€¦" gating a bound
    /// revealed card by name. G-DSL-BINDING-CARD-NAME-EQUALS.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding_card_name_is: Option<BindingCardNamePredicate>,
    /// Candidate-card play-cost comparator relative to a bound/event
    /// permanent's play cost, with an integer offset:
    /// `{ binding: replacement_subject|event_target|<name>, offset, op }`.
    /// The candidate matches when `candidate.play_cost OP (subject.play_cost +
    /// offset)`. Mirrors `level_eq_binding` resolution but for play cost and
    /// with a comparator + offset. Driver: BT19-099 â€” "play 1 [Wicked God]
    /// Digimon with a play cost 1 higher than that [leaving] Digimon".
    /// G-DSL-COST-RELATIVE-TO-EVENT-SUBJECT.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub play_cost_eq_binding: Option<PlayCostBindingPredicate>,

    // Leaf â€” source-relative
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_is_tamer: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_is_unsuspended: Option<bool>,
    /// True when the subject permanent IS the effect's source permanent (the
    /// carrier/host). Lets `kind: flood_gate` / `kind: aura` target `self` â€”
    /// install a modifier on the carrier itself instead of scanning the whole
    /// board with an aux self-identity predicate. Pair with `scope: both` so
    /// the carrier resolves to the active top (face_up) AND the host of the
    /// digivolution stack (inherited). (BT24-062 attack-target lock.)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_source_permanent: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_name_contains: Option<String>,
    /// Exact-name sibling of `source_name_contains`: true when one of "this
    /// Digimon"'s names — its TOP card's rules names in the synthesized
    /// identity (printed name, "also treated as" names, and names gained from
    /// effects such as BT17-102's "gains all the names of level 3 or lower
    /// cards in its digivolution cards") — equals the value exactly. Never a
    /// substring match; digivolution cards are not read (§4-8-2). For printed
    /// "this Digimon is [X]" / "this Digimon's name is [X]" (DCGO
    /// `TopCard.EqualsCardName`). G-DSL-CARRIER-NAME-READS-DIGIVOLUTION-CARDS.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_name_is: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_permanent_trait_has: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub self_digivolution_contains_name: Option<String>,
    /// Source-subject predicate (Tamer face-down stash). Matches `CardSource.face_down`.
    /// Only meaningful when the predicate subject is a digivolution-stack source
    /// (e.g. inside a `select_own_sources` filter).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_face_down: Option<bool>,
    /// Source-subject predicate. Matches whether the source sits at
    /// `card_sources` index 0 (the bottom of the digivolution stack).
    /// Only meaningful when the predicate subject is a digivolution-stack source
    /// (e.g. inside a `select_own_sources` filter).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_bottom_source: Option<bool>,
    /// Source-subject predicate. Matches the `CardKind` of the host
    /// permanent's top card (e.g. `tamer` for a source stashed under a Tamer).
    /// Only meaningful when the predicate subject is a digivolution-stack source
    /// (e.g. inside a `select_own_sources` filter).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_kind_is: Option<CardKind>,
    /// Like `self_digivolution_contains_name` but scans ONLY the
    /// digivolution *source* cards beneath the carrier â€” the carrier's
    /// own top card is excluded. `self_digivolution_contains_name` calls
    /// `Permanent::contains_card_name`, which scans the top card too, so
    /// a card named "Omnimon (X Antibody)" always self-matches "Omnimon"
    /// and the negative case ("no Omnimon among the digivolution cards")
    /// is inexpressible. BT20-102 needs the sources-only scan.
    /// G-SELF-DIGIVOLUTION-CONTAINS-NAME-SOURCES-ONLY.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub self_digivolution_sources_contain_name: Option<String>,
    /// Like `self_digivolution_sources_contain_name`, but matches any
    /// digivolution source card carrying the named trait. Used by Royal
    /// Knights breeding-source effects to gate carriers that actually contain
    /// playable [Royal Knight] sources.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub self_digivolution_sources_trait_has: Option<String>,
    /// True when the carrier Digimon's printed rules text (effect_text +
    /// inherited_text + security_text of the top card) contains the given
    /// substring (case-insensitive). Evaluated against the subject permanent
    /// in an inherited-aura `while_condition` context.
    ///
    /// Card driver: BT16-055 Namakemon â€” "[All Turns] While this Digimon has
    /// [Pulsemon] in its text, it gets +1000 DP." PUPPETS-G025.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rules_text_contains: Option<String>,

    // Leaf â€” global / observer
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_lte: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_gte: Option<DpConstraint>,
    /// Memory from the perspective of the predicate's CONTROLLER (the
    /// effect's owner), unlike `memory_lte`/`memory_gte` which compare the
    /// raw turn-player-perspective gauge. "While you have 0 or less memory"
    /// (EX8-073 / BT17-016 immunity) is `own_memory_lte: 0` â€” true when the
    /// controller's signed memory (the gauge when it is their turn, the
    /// negated gauge otherwise) is at or below the bound.
    /// G-DSL-OWN-MEMORY-PREDICATE.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own_memory_lte: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own_memory_gte: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub security_count_lte: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub security_count_gte: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opponent_security_count_lte: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opponent_security_count_gte: Option<DpConstraint>,
    /// True when the SUM of both players' security-stack card counts (the
    /// controller's + the opponent's) is at most / at least / equal to this
    /// threshold. Gates BT13-106 Odin's Breath's "[Then], if there're 6 or
    /// fewer total cards in both players' security stacks, â€¦" clause. DCGO
    /// `card.Owner.SecurityCards.Count + card.Owner.Enemy.SecurityCards.Count
    /// <= 6`. G-DSL-TOTAL-SECURITY-COUNT-PREDICATE (driver BT13-106).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_security_count_lte: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_security_count_gte: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_security_count_eq: Option<DpConstraint>,
    /// True when the observer's face-up security-card count is at most this
    /// threshold. Face-up state lives in `Player.face_up_security`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub face_up_security_count_lte: Option<DpConstraint>,
    /// True when the observer's face-up security-card count is at least this
    /// threshold. Face-up state lives in `Player.face_up_security`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub face_up_security_count_gte: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opponent_face_up_security_count_lte: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opponent_face_up_security_count_gte: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect_flipped_security: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub security_was_face_up: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub self_source_distinct_names_gte: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_cause_is_digimon: Option<bool>,
    /// True when the named player has NO face-up security card matching the
    /// given identity filter. Face-up state lives in
    /// `Player.face_up_security` (a `card_index` index set), which is
    /// unreachable from any other predicate leaf â€” security cards are raw
    /// `Card`s, not `Permanent`s, so `any_permanent { zone: [security] }`
    /// cannot see them and has no face-up discriminator. Models card text
    /// of the form "While you have no face-up [Name] security cards, ...".
    /// G-PRED-NO-FACE-UP-SECURITY-NAMED.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub no_face_up_security_named: Option<FaceUpSecurityNamedPredicate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub your_turn: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opponents_turn: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub all_turns: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_hatch: Option<PlayerRef>,
    /// True when the referenced player has attacked with at least one Digimon
    /// during the current turn. Supports normal `not` / `none_of` negation for
    /// printed text such as "if your opponent didn't attack with a Digimon this
    /// turn".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digimon_attacked_this_turn: Option<PlayerRef>,
    /// True when the referenced player has digivolved in the battle area at
    /// least once during the current turn (per Q870, breeding-area digivolutions
    /// do not count; per Q871, effect-initiated battle-area digivolutions do).
    /// Drives BT1-007 Tanemon.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digivolved_this_turn: Option<PlayerRef>,
    /// Game-level phase gate: true when the game's effective turn phase
    /// (unwrapping selection/combat interrupt sub-phases) matches the specified
    /// turn phase (e.g. `in_phase: main` for BT2-002/021/028/032,
    /// `in_phase: unsuspend` for BT2-004).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_phase: Option<TurnPhaseSpec>,
    /// Evaluates the nested permanent predicate against the current attack's
    /// target Digimon (`rctx.attack_target() == Some(AttackTarget::Digimon(h))`).
    /// False when attacking a player or outside an attack. Drives BT2-112
    /// BlackWarGreymon ("When you attack your opponent's Digimon with the highest DP").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attack_target_matches: Option<Box<PredicateSpec>>,
    /// Game-level "if during an attack" gate: true (`during_attack: true`)
    /// while an attack is in flight (`Game::pending_attack` is set â€” DCGO
    /// `GManager.instance.attackProcess.IsAttacking`). `false` asserts no
    /// attack is in progress. Drives EX13-057 Grademon's "If during an
    /// attack, it also ..." rider (BT20-053 precedent). G-DSL-DURING-ATTACK.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub during_attack: Option<bool>,
    /// Game-level gate: the effect's controller can gain memory from THIS
    /// effect right now (DCGO `Owner.CanAddMemory(activateClass)`) — no
    /// `CannotGainMemoryByEffect`, no `CannotGainMemoryExceptFromTamers`
    /// unless the source is a Tamer, no `CannotAddMemory` on their
    /// permanents. Use it for printed text conditioned on the memory the
    /// effect gains ("If this effect gains 2 or more memory, ..."): under a
    /// restriction the effect gains none. Driver BT10-057 BloomLordmon.
    /// G-DSL-CAN-GAIN-MEMORY.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_gain_memory: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_breeding: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_field: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dna_origin: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_kind: Option<CardKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_trait_has: Option<String>,
    /// Substring / root-trait sibling of `event_target_trait_has`. Matches when
    /// ANY of the event-target permanent's traits CONTAINS this token
    /// (case-insensitive substring) â€” the observer-side analogue of the static
    /// `trait_contains` leaf. Tolerant of pluralization / compound traits: the
    /// token `Beast` matches `Beast`, `Beasts`, `Sea Beast`, etc. Works for
    /// live event targets AND deletion-object snapshots. Driver: BT11-089 â€”
    /// "when an effect plays any of your red Digimon with [Avian], [Bird],
    /// [Beast], [Animal] or [Sovereign] â€¦ in any of their traits" (official
    /// Q&A: "regardless of other words or pluralizations").
    /// G-DSL-EVENT-TARGET-TRAIT-CONTAINS.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_trait_contains: Option<String>,
    /// Deletion-subject source-count gate. True when the event-target
    /// permanent has at least one digivolution card (a non-empty source
    /// stack below the top). For a deletion event, reads the PRE-REMOVAL
    /// source count from the rule-25 deletion snapshot
    /// (`source_count_just_before`); for a live event target, reads the
    /// permanent's current `card_sources` stack. Driver: EX1-066 â€” "When one
    /// of your level 5 or higher Digimon **with a digivolution card** is
    /// deleted, â€¦". G-DSL-EVENT-TARGET-SOURCE-COUNT.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_has_digivolution_cards: Option<bool>,
    /// Deletion-subject source-count threshold. True when the event-target
    /// permanent's digivolution-stack size (top card + sources) is at least
    /// `N`. Reads the PRE-REMOVAL count from the rule-25 deletion snapshot for
    /// a deletion event, or the live `card_sources` length otherwise. The
    /// count includes the top card, so a lone card is stack size 1.
    /// Companion of `event_target_has_digivolution_cards`.
    /// G-DSL-EVENT-TARGET-SOURCE-COUNT.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_stack_size_gte: Option<u8>,
    /// Match the event-target permanent's digivolution-card count (excluding top
    /// card) against a ceiling (`<= N` or dynamic formula such as `source_materials_count`).
    /// Reads the pre-removal count from the deletion snapshot on deletion events,
    /// or the live `card_sources.len().saturating_sub(1)` otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_materials_count_lte: Option<DpConstraint>,
    /// Match the event-target permanent's printed level. Works for live
    /// event targets (played/digivolved/moved/suspended permanents) and
    /// deleted-object snapshots. G-EVENT-TARGET-LEVEL-LTE.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_level_eq: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_level_lte: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_level_gte: Option<DpConstraint>,
    /// Match the event target's effective DP. Deletion events read the
    /// deleted-object snapshot captured immediately before removal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_dp_eq: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_dp_lte: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_dp_gte: Option<DpConstraint>,
    /// Case-insensitive substring scan against the *event target*
    /// permanent's card name â€” i.e. the digivolving / played / deleted
    /// permanent carried on the triggered-effect read context. Used by
    /// EX4-061's clause 2 ("if that Digimon has [Greymon] in its name").
    /// Sibling of `event_target_trait_has` / `event_target_kind`.
    /// G-EVENT-TARGET-NAME-CONTAINS.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_name_contains: Option<String>,
    /// Broad whole-card "[X] in its text" scan (DCGO `CardSource.HasText`)
    /// applied to the event target â€” name + aliases + traits + text. This is
    /// the event-target sibling of `in_text_contains`, used by EX12-066's
    /// Hiro-style attack observer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_in_text_contains: Option<String>,
    /// True when the event-target permanent's top card has inherited
    /// effects (non-empty printed inherited text) â€” DCGO
    /// `permanent.TopCard.HasInheritedEffect`. Event-target sibling of the
    /// `has_inherited: {}` card/permanent leaf. Driver: BT21-091 Spirit
    /// Evolution! "When any of your Tamers with inherited effects are played".
    /// G-DSL-EVENT-TARGET-HAS-INHERITED.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_has_inherited: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_owner: Option<PlayerRef>,
    /// Match when the *event target* permanent's printed color set
    /// intersects this list â€” i.e. the digivolving / played / deleted /
    /// suspended permanent on the triggered-effect read context has at
    /// least one of the listed colors. Sibling of `event_target_kind` /
    /// `event_target_trait_has`, using the same `event_target_card`
    /// resolver. Used by BT13-012's inherited clause ("when one of your
    /// red or yellow Tamers becomes suspended"). G-EVENT-TARGET-COLOR.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_color_any_of: Option<Vec<ColorSpec>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_permanent_is_source: Option<bool>,
    /// True when the current deletion event's target is this effect
    /// source's battle opponent and the source's carrier is still present.
    /// Used for inherited "deletes an opponent's Digimon in battle and
    /// survives" clauses.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_deleted_battle_opponent: Option<bool>,
    /// True when the triggering event's host permanent is this effect's
    /// source permanent. Used by OnDigivolutionCardTrashed observers that
    /// care about "this Digimon's digivolution cards" rather than any own
    /// stack.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_host_permanent_is_source: Option<bool>,
    /// `OnDigivolutionCardTrashed` observer gate: true when the trashing event's
    /// host permanent is a **Tamer owned by the observer** â€” i.e. "effects trash
    /// cards from under YOUR Tamers". Distinct from `event_host_permanent_is_source`
    /// (host == this exact permanent): this matches ANY of the controller's
    /// Tamers, which is what a Digimon-borne "trash from under your Tamers"
    /// observer needs (ST24-11 Rosemon clause 2, BT25-029 MirageGaogamon clause
    /// 2; DCGO `CanTriggerOnTrashDigivolutionCard(IsPermanentExistsOnOwnerBattleAreaTamer)`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_host_is_own_tamer: Option<bool>,
    /// Link/source-trash observer gate: true when the trashing event's host
    /// permanent (located by its top card, `TriggerContext.event_host_card`)
    /// is a **Digimon owned by the observer** still standing in the battle
    /// area â€” "your Digimon's link cards" (EX10-070; DCGO
    /// `CanTriggerOnTrashLinkedCard(IsPermanentExistsOnOwnerBattleAreaDigimon)`).
    /// G-DSL-ON-LINK-CARD-TRASHED-DELAY.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_host_is_own_digimon: Option<bool>,
    /// Subject-permanent gate: true when the evaluated permanent IS the
    /// triggering event's host (its top card equals
    /// `TriggerContext.event_host_card`; card-handle identity survives the
    /// battle-area compaction a `<Delay>` self-trash causes). Used as a
    /// `link_cards` `host_filter` for "â€¦ to 1 of THOSE Digimon" (EX10-070).
    /// G-DSL-ON-LINK-CARD-TRASHED-DELAY.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_event_host: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_is_effect_initiated: Option<bool>,
    /// For `OnAddToHand` observers: the player whose hand gained cards
    /// (`TriggerContext.affected_player`) must match this player-ref, resolved
    /// relative to the observer (`you` / `opponent`). See G-ON-ADD-TO-HAND-OBSERVER.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_add_to_hand_player: Option<PlayerRef>,
    /// For `on_ally_won_battle` observers: the battle WINNER's controller must
    /// match this player-ref, resolved relative to the observer (`you` /
    /// `opponent`). Reads `TriggerContext.battle_winner`. Never matches on a
    /// tie (no winner). G-DSL-BATTLE-WINNER-BOARDWIDE.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_winner_owner: Option<PlayerRef>,
    /// For `on_ally_won_battle` observers: the battle winner's top card must
    /// carry this trait (case-insensitive). G-DSL-BATTLE-WINNER-BOARDWIDE.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_winner_trait_has: Option<String>,
    /// For `on_ally_won_battle` observers: the battle winner is (`true`) / is
    /// not (`false`) the effect's own carrier permanent â€” the carrier-scoped
    /// "When THIS Digimon wins a battle". Unlike the `on_any_deletion` +
    /// `source_deleted_battle_opponent` idiom (which needs a live attack to
    /// resolve the battle opponent), this reads `TriggerContext.battle_winner`,
    /// so it also fires for effect-initiated battles ("this Digimon may battle
    /// 1 of your opponent's Digimon" â€” EX13-045 Examon). Never matches on a tie.
    /// G-DSL-BATTLE-WINNER-IS-SOURCE.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_winner_is_source: Option<bool>,
    /// For `on_ally_won_battle` (EndOfBattle) observers: the battle's
    /// combatant whose opponent was actually deleted must match this predicate.
    /// Uses immutable comparison-time identity even when the deleter also died.
    /// A live observing source is still required. Use event_battle_surviving_deleter
    /// when printed text additionally requires the deleter to survive.
    /// Q7339 explicitly permits a different surviving host to observe a dead ally.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_battle_deleter: Option<Box<PredicateSpec>>,
    /// Actual battle deleter that was still the same Digimon when the battle
    /// resolved after deletion replacements. Identity is captured at comparison.
    #[serde(default)]
    pub event_battle_surviving_deleter: Option<Box<PredicateSpec>>,
    /// For `on_discard_hand` observers: the player whose HAND was trashed
    /// (`TriggerContext.discard_hand_player`) must match this player-ref
    /// ("your hand is trashed from" â‡’ `you`). G-ENGINE-ON-DISCARD-HAND.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_discard_player: Option<PlayerRef>,
    /// For `on_discard_hand` observers: true when the causing effect belongs to
    /// the OBSERVER ("when one of YOUR effects trashes a card in your hand",
    /// ST16-14 Matt Ishida). Compares `discard_cause_controller` to the
    /// observer's controller. G-ENGINE-ON-DISCARD-HAND.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_caused_by_own_effect: Option<bool>,
    /// For `on_add_digivolution_cards` observers: the batch of cards an effect
    /// just placed into the host's digivolution cards must contain AT LEAST
    /// ONE card matching the inner card predicate (`trait_has`, `kind`,
    /// `name_contains`, `in_text_contains`, â€¦). Mirrors DCGO
    /// `CanTriggerOnAddDigivolutionCard`'s `cardCondition`
    /// (`CardSources.Count(cardCondition) >= 1`). Fails outside that timing
    /// (no added-card batch on the trigger context). Example â€” EX7-005
    /// Kapurimon "when effects place Option cards with the [Three Musketeers]
    /// trait in this Digimon's digivolution cards":
    /// `event_added_card_any: { kind: option, trait_has: Three Musketeers }`.
    /// G-ENGINE-ON-ADD-DIGIVOLUTION-CARDS.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_added_card_any: Option<Box<PredicateSpec>>,
    /// For `on_discard_hand` observers: the batch of cards the causing effect
    /// just trashed from the event player's hand must contain AT LEAST ONE
    /// card matching the inner card predicate. Mirrors DCGO
    /// `CanTriggerOnTrashHand(hashtable, null, cardCondition)` over
    /// `DiscardedCards`. BT24-007 Tsunomon "When level 4 or higher Digimon
    /// cards with the [Demon] or [Titan] trait are trashed from your hand":
    /// `event_discarded_card_any: { kind: digimon, level_gte: 4, â€¦ }`.
    /// Fails outside that timing. G-ENGINE-DISCARDED-HAND-CARDS.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_discarded_card_any: Option<Box<PredicateSpec>>,
    /// Card-subject predicate for `on_discard_hand` clauses: true when the
    /// candidate card is one of the cards the triggering effect just trashed
    /// from the hand ("you may play 1 of THEM" â€” BT24-007 Tsunomon; DCGO
    /// `GetDiscardedCardsFromHashtable`). Combine with a `zone: [trash]`
    /// selection. Always false outside an `on_discard_hand` firing.
    /// G-ENGINE-DISCARDED-HAND-CARDS.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_event_discarded_cards: Option<bool>,
    /// True when the permanent carrying this effect was played by an effect
    /// (`PlaySource::ByEffect`) â€” read at the OnPlay firing. Models BT25-080's
    /// "if played by an effect, â€¦" main-clause tail. G-ENGINE-ON-DISCARD-HAND.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub played_by_effect: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_is_player: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_is_source: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_was_self: Option<bool>,
    /// True when the event target permanent shares >=1 card name with the
    /// effect source (carrier) permanent's top card (e.g. BT2-053 Keramon /
    /// BT2-059 Kurisarimon: "When you play another Digimon with the same name
    /// as this Digimon").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_target_name_matches_source: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attack_target_change_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attacker_trait_has: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_card_trait_has: Option<String>,
    /// ANY card of the event's moved-card batch has this trait -- the batch
    /// sibling of `event_card_trait_has` (which reads the single `event_card`,
    /// set only for a one-card batch). A top-stack trash event carries every
    /// card one <De-Digivolve> instance trashed at the same time (CR 4.3
    /// 16-12-5), and DCGO's `CanTriggerWhenTopCardTrashed` fires when ANY of
    /// them satisfies the card condition. BT21-094 ("When the top stacked card
    /// of any of your [Armor Form] trait Digimon is trashed").
    /// G-DSL-EVENT-BATCH-CARD-TRAIT-HAS.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_batch_card_trait_has: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// The captured event card is currently FACE UP in its security stack
    /// (`true`) or face down (`false`) — the placement-event gate for "when
    /// face-up [X] trait cards are placed in your security stack" (EX11-003
    /// Puroromon). Reads the security owner's `face_up_security` set for the
    /// event card; unsatisfied outside a security-placement trigger.
    /// G-PRED-EVENT-CARD-FACE-UP-IN-SECURITY.
    pub event_card_face_up_in_security: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_card_name_contains: Option<String>,
    /// Exact printed name or rule-granted name of the captured event card.
    /// Independent of the current permanent slot/top; never a substring match.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_card_name_is: Option<String>,
    /// Kind of the captured event card, even after its permanent leaves play.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_card_kind: Option<CardKind>,
    /// Case-insensitive substring scan against the triggering event card's
    /// PRINTED text (effect / inherited / security). Sibling of
    /// `event_card_name_contains` (which matches the NAME) and the event-side
    /// analogue of the static `effect_text_contains`. Gates observers on
    /// "when you play a card with <X> in its text". G-DSL-EVENT-CARD-TEXT-CONTAINS.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_card_text_contains: Option<String>,
    /// Event-side analogue of the static `in_text_contains` â€” the BROAD
    /// whole-card "[X] in its text" scan (DCGO `CardSource.HasText`) applied to
    /// the triggering event card. Unlike `event_card_text_contains` (printed
    /// text only) this also scans the event card's NAME, aliases, and TRAITS,
    /// so an observer on "when you play a Digimon with [Knightmon]/[Lucemon]
    /// in its text" matches a trait-only card. Consumer: AD1-018 LordKnightmon.
    /// G-DSL-EVENT-CARD-IN-TEXT-CONTAINS.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_card_in_text_contains: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_card_level_eq: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_card_level_gte: Option<DpConstraint>,
    /// True when every color of the triggering event card is within the given
    /// set. Used to gate observers on "the just-played card is black/yellow
    /// only" without listing individual card names. Mirrors `color_only` but
    /// operates on the event payload rather than the predicate subject.
    /// PUPPETS-G023.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_card_color_only: Option<Vec<ColorSpec>>,
    /// True when the triggering event card has AT LEAST ONE of the listed
    /// colors (intersection / "has" semantics). Sibling of
    /// `event_card_color_only` (subset semantics â€” not a faithful
    /// substitute). Used by BT16-085's "when a blue or green Digimon
    /// digivolves" trigger gate. G-EVENT-CARD-COLOR-IS.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_card_color_has: Option<Vec<ColorSpec>>,
    /// True when the triggering event card has exactly N distinct colors.
    /// Pair with `event_card_color_only` to express "exactly 2-color
    /// black/yellow". PUPPETS-G023.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_card_color_count: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_cause: Option<EventCauseSpec>,
    /// True when the played permanent entered the battle area from its
    /// owner's trash (e.g. BT4-087 Anubismon).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_played_from_trash: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_same_level_as_previous: Option<bool>,
    /// Observer-side gate for `on_digivolve` clauses: true when the event
    /// Digimon (the permanent that just digivolved) has a FACE-UP digivolution
    /// card whose level equals the event Digimon's own current level (its new
    /// top card's level). Face-down digivolution cards are never counted -- a
    /// face-down card under another card has no characteristics (CR 4.3
    /// 4-7-9). Mirrors DCGO `permanent.DigivolutionCards.Filter(x => x.HasLevel
    /// && x.Level == permanent.Level).Count >= 1`. Driver: BT22-093 Ami Aiba
    /// ("if it has a digivolution card with the same level as the digivolved
    /// Digimon"). G-DSL-EVENT-TARGET-HAS-SAME-LEVEL-SOURCE.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_has_same_level_source: Option<bool>,
    /// Observer-side "digivolved FROM" kind gate for `on_digivolve` clauses:
    /// true when the card the event-target permanent digivolved from (the
    /// card directly under its new top card) has the given card category.
    /// Needed because a Tamer that digivolves becomes a Digimon permanent, so
    /// `event_target_kind` (the resulting top card) cannot say "one of your
    /// Tamers digivolves". Mirrors DCGO's `evoRoots.Any(IsTamer)`
    /// (`GetDigivolutionRootsFromEnterFieldHashtable`). Reads the live stack:
    /// a DNA digivolution's roots below the merged material are not
    /// distinguished. Driver: BT7-081 Bokomon.
    /// G-DSL-EVENT-TARGET-DIGIVOLVED-FROM-KIND.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_digivolved_from_kind: Option<CardKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_permanent_trait_has: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trashed_source_trait_has: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trashed_source_card_id_is: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replacement_cause: Option<ReplacementCauseSpec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replacement_source_is_opponent: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replacement_subject_is_mine: Option<bool>,
    /// True when the card about to link in the active `WhenWouldLink` window
    /// (the standing-Digimon link subject) carries AT LEAST ONE of the listed
    /// traits. Used by a host-side `when_would_link_to_this` reducer to gate on
    /// the linking card's traits â€” "when a [Social]/[Tool]/[Game] trait card
    /// would link to this Digimon" (Gap 5 â€” BT25-004 / BT25-045). `None`
    /// outside a standing-link `WhenWouldLink` window.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub would_link_card_trait_any_of: Option<Vec<String>>,

    // Binding comparisons
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<Vec<serde_json::Value>>")]
    pub equals: Option<Vec<serde_yml::Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<Vec<serde_json::Value>>")]
    pub not_equals: Option<Vec<serde_yml::Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding_exists: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", alias = "binding_is_present")]
    pub binding_present: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", alias = "binding_is_none")]
    pub binding_absent: Option<String>,
    /// True when the named list-typed binding (a `source_refs`,
    /// permanent-list or card-list binding produced by a multi-select /
    /// `select_own_sources` step) holds exactly `n` entries. Used by
    /// EX4-073 clause C's "if you trashed 3 cards" tail. A scalar / single
    /// binding counts as 1; a missing binding counts as 0.
    /// G-DSL-BINDING-COUNT-EQ.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding_count_eq: Option<BindingCountPredicate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect_suspended_any_own_digimon: Option<bool>,
    /// Opponent-side sibling of `effect_suspended_any_own_digimon`. True
    /// when the current effect's result log records a suspend of any of
    /// the controller's OPPONENT's Digimon. Used by BT16-025 Paildramon
    /// clause 2 ("If this effect didn't suspend, unsuspend this Digimon").
    /// G-DSL-EFFECT-SUSPENDED-RESULT.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect_suspended_any_opponent_digimon: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none", alias = "any_returned_card")]
    pub effect_returned_any_card: Option<bool>,
    /// Filtered variant of `effect_returned_any_card`. True when at least one
    /// card moved by a preceding return / zone-move step in the SAME effect
    /// satisfies the inner card-shape predicate. The inner predicate is
    /// evaluated as a `Card` subject against each returned card identity in
    /// the per-effect result log (`returned_to_deck`). Distinct field name
    /// from the bare-bool `any_returned_card` alias so the two never collide.
    /// Example: `returned_card_matching: { color_is: white, level_eq: 7 }`.
    /// G-ANY-RETURNED-CARD-PREDICATE â€” driver BT17-077 clause 1c.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub returned_card_matching: Option<Box<PredicateSpec>>,
    /// True when the current effect's result log records at least one card
    /// trashed FROM A HAND by a preceding `trash_from_hand_by_index` (or a
    /// hand-origin `trash_union_bound`) step in the SAME effect. Bare-bool
    /// sibling of `effect_returned_any_card`. G-DSL-EFFECT-TRASHED-HAND-CARD.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect_trashed_any_hand_card: Option<bool>,
    /// Filtered variant of `effect_trashed_any_hand_card`: true when at least
    /// one hand card trashed by THIS effect satisfies the inner card-shape
    /// predicate (evaluated as a `Card` subject against each recorded card
    /// identity â€” zone-agnostic, so it reads the card now sitting in the
    /// trash). Driver P-212 Asuna Shiroki â€” "<Draw 1> and trash 1 card in
    /// your hand. If this effect trashed a card with the [Three Musketeers]
    /// or [TS] trait, delete 1 of your opponent's level 3 Digimon."
    /// Example: `trashed_hand_card_matching: { any_of: [{ trait_has: TS }] }`.
    /// G-DSL-EFFECT-TRASHED-HAND-CARD.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trashed_hand_card_matching: Option<Box<PredicateSpec>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect_deleted_any_own_digimon: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect_deleted_any_opponent_digimon: Option<bool>,
    /// Permanent-agnostic twin of `effect_deleted_any_opponent_digimon`: true iff
    /// this effect deleted ANY opponent permanent (Digimon OR Tamer). Unlocks
    /// EX6-054, EX10-052, EX10-060, BT18-082.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect_deleted_any_opponent_permanent: Option<bool>,
    /// True iff this effect trashed >=1 digivolution source card (EX7-067).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect_trashed_any_source: Option<bool>,
    /// Event-card use/play cost `>= N` (e.g. `on_use_option`: BT19-034, BT19-040,
    /// BT19-083, BT17-031, EX2-019).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_card_use_cost_gte: Option<u16>,
    /// True iff this play/trigger used at least `N` DigiXros materials (BT10-066).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digixros_count_gte: Option<u8>,
    /// True iff the triggering digivolution originated from the trash (BT10-080).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digivolved_from_trash: Option<bool>,
    /// True iff the deleted event permanent had >=1 digivolution source matching
    /// this card predicate immediately before removal (BT7-080).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_had_source_matching: Option<Box<PredicateSpec>>,
    /// True iff the event permanent (or its pre-deletion snapshot) had the named
    /// keyword (e.g. `"Blocker"`, BT16-005).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_has_keyword: Option<String>,
    /// True iff the causing effect's source card has this exact card ID (EX2-039).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_cause_card_number_is: Option<String>,
    /// True iff the event target permanent has at least `N` synthesized rules
    /// colors (BT8-088).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_color_count_gte: Option<u8>,
    /// Observer-side twin of `self_stack_same_level_count_gte` evaluated on the
    /// event target permanent (BT22-102).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_target_stack_same_level_count_gte: Option<u8>,
    /// True iff the observed play event was caused by `<Decode>` (EX11-058).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub played_by_decode: Option<bool>,
    /// True iff the active attack was declared via `<Execute>` (EX11-068).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attacking_by_execute: Option<bool>,
    /// Card-subject predicate: true iff the card is currently face-up in any
    /// security stack (BT19-053, BT19-084, P-216).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_face_up_security: Option<bool>,
    /// True iff at least one OPPONENT Digimon deleted by THIS effect had
    /// pre-removal effective DP `>= N`. The DP-threshold sibling of
    /// `effect_deleted_any_opponent_digimon`; reads the per-deletion DP
    /// snapshot recorded in the effect-result log (the carrier is in trash by
    /// the time a rider evaluates, so the snapshot is the only faithful DP
    /// source). Driver: EX4-065 Trident Gaia
    /// ("If a Digimon with 13000 DP or more is deleted by this effect, trash
    /// the opponent's top security card"). G-HIGHEST-DP-DELETE-WITH-EFFECT-PAYLOAD.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect_deleted_opponent_digimon_dp_gte: Option<DpConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect_played_any_digimon: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect_digivolved_any_digimon: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect_added_any_card_to_hand: Option<bool>,

    // Count aggregates
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count_lte: Option<CountAggregate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count_gte: Option<CountAggregate>,
    /// Board stat aggregate: the summed level of every permanent matching
    /// `filter` (zone defaults to the battle area, owner to `you`; use
    /// `owner: any` for both players) is `>= n`. Permanents without a level
    /// (Tamers, Options) contribute 0. YAML:
    /// `level_sum_gte: { filter: { owner: any, kind: digimon }, n: 12 }`.
    /// BT25-077 Bacchusmon: "if there are 12 or more levels' total worth of
    /// Digimon". G-DSL-BOARD-LEVEL-SUM.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level_sum_gte: Option<CountAggregate>,

    // Existential
    #[serde(skip_serializing_if = "Option::is_none")]
    pub any_permanent: Option<Box<ExistentialPredicate>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub any_field_permanent: Option<Box<ExistentialPredicate>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub no_permanent: Option<Box<ExistentialPredicate>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub all_permanents: Option<Box<ExistentialPredicate>>,

    // Compound
    #[serde(skip_serializing_if = "Vec::is_empty", alias = "all")]
    pub all_of: Vec<PredicateSpec>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub any_of: Vec<PredicateSpec>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub none_of: Vec<PredicateSpec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not: Option<Box<PredicateSpec>>,

    // Misc contextual predicates
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_alt_path: Option<String>,

    /// BeforePayCost target card predicate. When present, the inner
    /// predicate is evaluated against the card whose cost is currently
    /// being computed (`cost_target_card` on the effect read context),
    /// treated as a `Card` subject. Fails when no cost target is active
    /// (i.e., outside `BeforePayCost` cost-calc dispatch). Use the full
    /// card-shape vocabulary inside: `trait_has`, `color_is`,
    /// `name_contains`, `level_eq`/`_lte`/`_gte`, `kind`, etc.
    ///
    /// Example: a cost-reduction clause that fires only when the card
    /// being digivolved into has the [Free] trait:
    ///
    /// ```yaml
    /// active_when:
    ///   your_turn: true
    ///   cost_target: { trait_has: Free }
    /// ```
    ///
    /// G-BEFORE-PAY-COST-DIGIVOLVE-TARGET (Phase 2 Track H closure).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_target: Option<Box<PredicateSpec>>,

    /// Match at least one actual permanent being digivolved during cost
    /// calculation (including a breeding-area base). False outside evolution
    /// cost dispatch. Unlike `cost_target`, this reads the existing base.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_target_permanent: Option<Box<PredicateSpec>>,

    /// True when the effect's `source_permanent` is the (or one of the)
    /// permanent(s) being digivolved by the action whose cost is being
    /// computed. Use to gate "When THIS Digimon would digivolve into â€¦"
    /// printed semantics so the observer / cost reducer only fires when
    /// its carrier permanent is actually the digivolution target. Single
    /// entry for normal digivolve; both DNA materials for DNA digivolve.
    /// Always false outside cost-calc dispatch and for effects whose
    /// `source_permanent` is `None`.
    /// G-BEFORE-PAY-COST-DIGIVOLVE-TARGET (Phase 2 Track H closure).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_is_cost_target_permanent: Option<bool>,

    /// True when the evaluated permanent subject IS one of the permanents
    /// currently being digivolved during a `BeforePayCost` reducer payment
    /// (`BT21-088` Tagiru Akashi).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_cost_target_permanent: Option<bool>,

    /// True when the effect's `source_permanent` is in the breeding area
    /// (unlike `in_breeding`, which tests the evaluated predicate subject;
    /// needed for cross-permanent `[Breeding]` replacements like `BT18-086`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_in_breeding: Option<bool>,

    /// Subject-free cost-calc leaf: true when the card whose cost is being
    /// computed comes FROM THE HAND (`EffectReadContext.cost_target_from_hand`).
    /// Gates "digivolves into â€¦ from the hand" reducers so an effect-driven
    /// digivolve from trash / sources / reveal is not reduced (DCGO
    /// `IsExistOnHand`, BT5-092). Always false outside cost-calc dispatch.
    /// G-DSL-COST-TARGET-FROM-HAND.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_target_from_hand: Option<bool>,

    /// Canonical uniform DP comparator (unify-dsl-scalar-and-comparators Â§2).
    /// `dp: { op: lte, value: 5000 }` or `dp: [{op: gte, value: 3000}, {op:
    /// lte, value: 8000}]` (a list expresses a range). Lowered at compile time
    /// into the same `dp_eq`/`dp_lte`/`dp_gte` compiled fields the legacy flat
    /// keys produce, so the compiled IR is byte-identical and engine eval is
    /// unchanged. The legacy `dp_eq`/`dp_lte`/`dp_gte` keys still parse (a
    /// predicate carrying both the canonical field and a legacy flat key is
    /// rejected by the lint, since they would silently merge).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dp: Option<MetricComparators>,

    /// Canonical uniform comparator for the trigger EVENT card's DP
    /// (unify-dsl-scalar-and-comparators Â§2 Stage A). Same single|list shape as
    /// `dp`, lowered byte-identically into `event_target_dp_eq`/`_lte`/`_gte`.
    /// Legacy `event_target_dp_{eq,lte,gte}` keys still parse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_target_dp: Option<MetricComparators>,

    /// Canonical uniform comparators for the identity metrics that the legacy
    /// flat surface left without an `_eq` operator (unify-dsl-scalar-and-comparators
    /// Â§2.4). `play_cost: { op: eq, value: 3 }`, ranges via a list, etc. Lowered
    /// byte-identically into the `<metric>_eq`/`_lte`/`_gte` compiled fields
    /// (the `_eq` compiled slots are new). Legacy `<metric>_lte`/`_gte` keys
    /// still parse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub play_cost: Option<MetricComparators>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack_size: Option<MetricComparators>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub materials_count: Option<MetricComparators>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security_count: Option<MetricComparators>,
    /// Canonical uniform comparator for level (unify-dsl-scalar-and-comparators
    /// Â§2.4) and the trigger-event card's level (Â§2.2). NOTE: `eq` is
    /// literal-only here (the compiled `_eq` is `u8`); `lte`/`gte` are
    /// formula-capable. Lowered byte-identically into `level_*` /
    /// `event_target_level_*`. Legacy flat keys still parse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<MetricComparators>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_target_level: Option<MetricComparators>,

    /// Leftover-key sink. `PredicateSpec` cannot use `deny_unknown_fields`
    /// (it is `#[serde(flatten)]`'d into `MaterialSpec` / `ExistentialPredicate`,
    /// and serde forbids combining the two), so unrecognized keys land here â€”
    /// and `deny_unknown_predicate_keys` turns any non-empty sink into a hard
    /// deserialize error. Historically this map was "checked by the validator"
    /// but nothing ever checked it, so a typo'd / invented predicate key
    /// (e.g. `source_permanent_name_contains` on ST24-06 / ST24-10 / BT25-027)
    /// silently became an always-true empty predicate. Always empty after a
    /// successful parse; kept as a field so the flatten plumbing stays intact.
    #[serde(flatten, deserialize_with = "deny_unknown_predicate_keys")]
    #[schemars(skip)]
    pub extra: IndexMap<String, serde_yml::Value>,
}

/// Reject any predicate key that is not a declared `PredicateSpec` field.
/// See the doc on `PredicateSpec::extra`.
fn deny_unknown_predicate_keys<'de, D>(
    deserializer: D,
) -> Result<IndexMap<String, serde_yml::Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let extra = IndexMap::<String, serde_yml::Value>::deserialize(deserializer)?;
    if extra.is_empty() {
        Ok(extra)
    } else {
        let keys: Vec<&str> = extra.keys().map(String::as_str).collect();
        Err(serde::de::Error::custom(format!(
            "unknown predicate key(s): {} (not a PredicateSpec field — check the spelling \
             against code/digimon-dsl/src/predicate.rs)",
            keys.join(", ")
        )))
    }
}

impl PredicateSpec {
    pub fn is_empty(&self) -> bool {
        self == &Self {
            any_color: self.any_color,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BindingOwnerPredicate {
    pub binding: String,
    pub of: PlayerRef,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BindingCardKindPredicate {
    pub binding: String,
    pub kind: CardKind,
}

/// Payload for the `binding_card_color` predicate leaf â€” the card bound to
/// `binding` must share â‰¥1 printed color with `color_is`.
/// G-DSL-BINDING-CARD-COLOR.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BindingCardColorPredicate {
    pub binding: String,
    pub color_is: ColorSpec,
}

/// Payload for the `binding_card_name_is` predicate leaf â€” the card bound to
/// `binding` must have this name (exact, case-insensitive, effective-name
/// aware). G-DSL-BINDING-CARD-NAME-EQUALS.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BindingCardNamePredicate {
    pub binding: String,
    pub name_is: String,
}

/// Payload for the `play_cost_eq_binding` predicate leaf â€” a candidate card's
/// play cost compared (via `op`) against a bound/event permanent's play cost
/// plus `offset`. G-DSL-COST-RELATIVE-TO-EVENT-SUBJECT.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlayCostBindingPredicate {
    /// The reference permanent whose play cost the candidate is compared
    /// against. A named permanent binding, or the special `replacement_subject`
    /// / `event_target` handles resolved from the trigger/replacement context.
    pub binding: String,
    /// Integer added to the reference play cost before the comparison
    /// (`candidate OP reference + offset`). Defaults to 0.
    #[serde(default)]
    pub offset: i16,
    /// Comparison operator. Defaults to `eq`.
    #[serde(default)]
    pub op: ComparatorOp,
}

/// Payload for the `distinct_named_count_gte` predicate leaf â€” at least `n`
/// distinct card names among the observer's battle-area permanents matching
/// `filter`. G-DSL-DISTINCT-NAMED-PERMANENT-COUNT.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DistinctNamedCountPredicate {
    /// Owner of the permanents to scan. Defaults to `you`.
    #[serde(default = "default_distinct_named_of")]
    pub of: PlayerRef,
    /// Filter each battle-area permanent must satisfy to be counted.
    pub filter: Box<PredicateSpec>,
    /// Minimum number of DISTINCT (synth-identity-aware) card names required.
    pub n: u8,
}

fn default_distinct_named_of() -> PlayerRef {
    PlayerRef::You
}

/// Payload for the `distinct_colors_gte` predicate leaf - at least `n`
/// distinct colors across the observer's battle-area permanents matching
/// `filter`. G-DSL-DISTINCT-FILTERED-COLORS.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DistinctColorsCountPredicate {
    /// Owner of the permanents to scan. Defaults to `you`.
    #[serde(default = "default_distinct_named_of")]
    pub of: PlayerRef,
    /// Filter each battle-area permanent must satisfy to contribute colors.
    pub filter: Box<PredicateSpec>,
    /// Minimum number of DISTINCT colors (top card's printed colors) required.
    pub n: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum DpConstraint {
    Literal(i32),
    Formula(FormulaSpec),
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, untagged)]
enum DpConstraintDeserialize {
    Literal(i32),
    WrappedFormula { formula: FormulaSpec },
    Formula(FormulaSpec),
}

impl<'de> Deserialize<'de> for DpConstraint {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let helper = DpConstraintDeserialize::deserialize(deserializer)?;
        Ok(match helper {
            DpConstraintDeserialize::Literal(n) => Self::Literal(n),
            DpConstraintDeserialize::WrappedFormula { formula }
            | DpConstraintDeserialize::Formula(formula) => Self::Formula(formula),
        })
    }
}

// ---------------------------------------------------------------------------
// Uniform numeric comparator (unify-dsl-scalar-and-comparators Â§2)
// ---------------------------------------------------------------------------

/// Comparison operator for a [`Comparator`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ComparatorOp {
    #[default]
    Eq,
    Gte,
    Lte,
}

/// One numeric comparison: `{ op: lte, value: <FormulaSpec> }`. `value` is a
/// `FormulaSpec`, so a bare int (`value: 5000`) is a literal threshold and a
/// map is a runtime formula â€” uniformly formula-capable for every metric.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Comparator {
    pub op: ComparatorOp,
    pub value: FormulaSpec,
}

/// Canonical per-metric comparator surface. The uniform replacement for the
/// per-metric `_eq`/`_lte`/`_gte` flat-key triples (which survive as legacy
/// deserialize aliases). Accepts EITHER a single comparator map or a list (a
/// list expresses a range, e.g. gte AND lte):
///
/// ```yaml
/// dp: { op: lte, value: 5000 }
/// dp: [{ op: gte, value: 3000 }, { op: lte, value: 8000 }]
/// ```
///
/// Lowered at compile time INTO the existing compiled `_eq`/`_lte`/`_gte`
/// fields, so the compiled IR (and therefore engine behavior) is byte-identical
/// to the legacy flat-key encoding. A metric carrying the canonical field AND a
/// legacy flat key is rejected by the linter (the two would silently merge).
#[derive(Debug, Clone, PartialEq)]
pub struct MetricComparators(pub Vec<Comparator>);

/// Untagged helper: a metric value is one comparator OR a list of them. A named
/// helper enum (not a field-level `deserialize_with`) is required because
/// `PredicateSpec` is itself `#[serde(flatten)]`'d â€” under flatten, serde
/// invokes a named type's `Deserialize` on buffered content, but field-level
/// `deserialize_with` is unreliable. This mirrors the `DpConstraint` helper.
#[derive(Deserialize)]
#[serde(untagged)]
enum MetricComparatorsDeserialize {
    Single(Comparator),
    Many(Vec<Comparator>),
}

impl<'de> Deserialize<'de> for MetricComparators {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Ok(
            match MetricComparatorsDeserialize::deserialize(deserializer)? {
                MetricComparatorsDeserialize::Single(c) => MetricComparators(vec![c]),
                MetricComparatorsDeserialize::Many(v) => MetricComparators(v),
            },
        )
    }
}

impl Serialize for MetricComparators {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        // Symmetric with deserialize: a single comparator serializes as a map,
        // multiple as a list, so round-trips are stable.
        if self.0.len() == 1 {
            self.0[0].serialize(serializer)
        } else {
            self.0.serialize(serializer)
        }
    }
}

impl schemars::JsonSchema for MetricComparators {
    fn schema_name() -> String {
        "MetricComparators".to_string()
    }

    fn json_schema(gen: &mut schemars::gen::SchemaGenerator) -> schemars::schema::Schema {
        // oneOf: a single Comparator, or an array of Comparators (schemars
        // can't derive over the custom single|list Deserialize above).
        let single = gen.subschema_for::<Comparator>();
        let many = gen.subschema_for::<Vec<Comparator>>();
        schemars::schema::SchemaObject {
            subschemas: Some(Box::new(schemars::schema::SubschemaValidation {
                one_of: Some(vec![single, many]),
                ..Default::default()
            })),
            ..Default::default()
        }
        .into()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReplacementCauseSpec {
    Battle,
    OwnEffect,
    OpponentEffect,
    SecurityCheck,
    Cost,
    Overclock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EventCauseSpec {
    BattleDeletion,
    EffectDeletion,
    OwnEffect,
    OpponentEffect,
    Overclock,
    Return,
    DeckBottom,
    SecurityPlacement,
    SecurityRemoval,
    Cost,
    Rule,
    DigiBurst,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, untagged)]
pub enum PlayerRefSelector {
    Player(PlayerRef),
    Scoped { of: PlayerRef },
}

/// Scope selector for `color_matches_own_source_stack`. The only reading in the
/// printed corpus (EX9-074 Kimeramon) is the effect carrier's OWN source stack,
/// so the sole variant is `SelfCarrier`, authored as `{ of: self }`. Kept as an
/// enum (rather than a bare bool) so a future "opponent's source stack" reading
/// can be added without a schema break.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SourceStackScopeOf {
    /// `of: self` â€” the effect's own carrier permanent (`source_permanent`).
    #[serde(rename = "self")]
    SelfCarrier,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, untagged)]
pub enum SourceStackScope {
    /// `{ of: self }` â€” the carrier's own non-flipped source stack.
    Scoped { of: SourceStackScopeOf },
}

impl PlayerRefSelector {
    pub fn player(self) -> PlayerRef {
        match self {
            Self::Player(player) => player,
            Self::Scoped { of } => of,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LevelAggregatePredicate {
    pub selector: AggregateSelector,
    #[serde(default = "default_level_aggregate_of")]
    pub of: PlayerRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MaterialCountAggregatePredicate {
    pub selector: AggregateSelector,
    #[serde(default = "default_level_aggregate_of")]
    pub of: PlayerRef,
}

/// Filter+threshold for the `source_count` predicate leaf â€” "carries at least
/// `at_least` digivolution SOURCE cards matching `filter`". The nested `filter`
/// is a full `PredicateSpec` evaluated per source card (source subject). Models
/// DCGO `DigivolutionCards.Count(predicate) >= at_least`.
/// G-DSL-SOURCE-COUNT-FILTERED.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SourceCountPredicate {
    /// Predicate each candidate source card must satisfy to be counted.
    pub filter: Box<PredicateSpec>,
    /// Minimum number of matching sources required for the leaf to hold.
    pub at_least: u8,
}

/// Payload for the `has_digivolve_candidate` permanent-subject leaf â€” "some
/// card in `zone` of player `of` matches `filter` and can digivolve onto this
/// permanent". `material` scans only cards beneath the effect's source permanent.
/// An omitted `cost` checks routes only; an explicit cost also checks that
/// the consuming effect's payment is possible with its existing reducers.
/// An explicit cost is forbidden inside cost_reduction/cost_assignment
/// clauses because affordability evaluation itself visits those reducers.
/// G-DSL-DIGIVOLVE-FROM-UNION-WITH-SOURCE-TRASH-COST.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DigivolveCandidatePredicate {
    /// Whose hand / trash / revealed cards or carrier materials to scan. Defaults to `you`.
    #[serde(default = "default_level_aggregate_of")]
    pub of: PlayerRef,
    /// Zones to scan: `hand`, `trash`, `reveal`, or `material`.
    pub zone: Vec<Zone>,
    /// Card-shape filter each candidate result card must satisfy (evaluated
    /// as a `Card` subject). Omit to accept any Digimon card with a route.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<Box<PredicateSpec>>,
    /// Match the consuming effect_initiated_digivolve cost when payment
    /// matters. Omit to preserve the route-only gate used by free effects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<crate::step::CostDelta>,
    /// Waive ONLY the level, matching a consuming `effect_initiated_digivolve
    /// { ignore_level: true }` ("your level 4 Digimon can digivolve into ...
    /// ignoring level", the BT12-089 shape; DCGO `IgnoreRequirement.Level`).
    /// Same route set as `can_digivolve_onto_with_cost.ignore_level`.
    /// G-DSL-HAS-DIGIVOLVE-CANDIDATE-IGNORE-LEVEL.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ignore_level: bool,
    /// Waive EVERY digivolution requirement, matching a consuming
    /// `effect_initiated_digivolve { ignore_requirements: true }` ("1 of your
    /// [Gabumon] may digivolve into [MetalGarurumon] in the hand, ignoring
    /// digivolution requirements", BT22-013; DCGO `CanPlayCardTargetFrame(...,
    /// IgnoreRequirement.All)`, BT22_013.cs:145-150). No route is needed;
    /// `CannotDigivolve` / `CannotDigivolveDigimonByEffect` still apply (BT8-059's
    /// "players can't ignore digivolution requirements" is not modelled:
    /// G-ENGINE-CANNOT-IGNORE-DIGIVOLUTION-REQUIREMENTS). With `cost` the
    /// payment is checked too. Exclusive with
    /// `ignore_level`. G-DSL-HAS-DIGIVOLVE-CANDIDATE-IGNORE-REQUIREMENTS.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ignore_requirements: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_treated_as: Option<String>,
}

/// Payload for the `this_card_can_digivolve_onto` permanent-subject leaf:
/// mirror the consuming `effect_initiated_digivolve` of THIS card exactly.
/// G-DSL-THIS-CARD-CAN-DIGIVOLVE-ONTO.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ThisCardDigivolvePredicate {
    /// The consuming step's cost (`free`, `printed`, a fixed N, `{ reduce: N }`).
    /// `free` checks the route and prohibitions only.
    pub cost: crate::step::CostDelta,
    /// The step waives only the level (`ignore_level: true`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ignore_level: bool,
    /// The step waives every digivolution requirement
    /// (`ignore_requirements: true`). Exclusive with `ignore_level`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ignore_requirements: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_treated_as: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DigivolveCostPredicate {
    /// Named permanent binding, `source` for the effect's live carrier, or
    /// `event_target` for the permanent the trigger is about (an attack
    /// trigger's attacker, a digivolving Digimon).
    pub target: String,
    /// Must match the consuming effect_initiated_digivolve step. This predicate
    /// cannot occur inside cost_reduction/cost_assignment clauses, including
    /// free or fixed-zero requests: affordability itself evaluates reducers.
    pub cost: crate::step::CostDelta,
    /// Waive ONLY the target's level requirement, matching a consuming
    /// `effect_initiated_digivolve { ignore_level: true }` ("digivolve into
    /// [X] ... ignoring level"; DCGO `CanPlayCardTargetFrame(...,
    /// IgnoreRequirement.Level)`, EX13_071.cs:357-361; ruling Q7449). A
    /// printed circle of the target's colour at any level, or an alt-path
    /// with its level leaves dropped, is a route; colour, trait and name
    /// gates, prohibitions and payment still apply.
    /// G-DSL-CAN-DIGIVOLVE-ONTO-IGNORE-LEVEL.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ignore_level: bool,
    /// Waive EVERY digivolution requirement, matching a consuming
    /// `effect_initiated_digivolve { ignore_requirements: true }` ("digivolve
    /// into [X] ... for a digivolution cost of 3, ignoring digivolution
    /// requirements", EX13-074 / P-092). The route is the requirement-free one
    /// the commit uses; prohibitions and the payment still apply (CR 4.3
    /// 1-3-11-1, 8-1-2-6). Exclusive with `ignore_level`.
    /// G-DSL-PAID-DIGIVOLVE-PICK-PAYMENT.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ignore_requirements: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_treated_as: Option<String>,
}

/// Stage of a both-on-field DNA choice (G-DSL-DNA-FIELD-PAIR-CANDIDATE).
/// `result`: a hand card with at least one pair of distinct own battle-area
/// Digimon that satisfies one of its printed DNA requirements and whose
/// printed DNA cost can be paid. `first`: an own Digimon that has such a
/// partner for the card bound under `result`. `second`: an own Digimon that
/// forms such a pair with the permanent bound under `first`.
///
/// A `result` stage may also fix one or both materials with `first` /
/// `second` when they were picked BEFORE the result ("This Digimon and 1 of
/// your other Digimon may DNA digivolve into X in the hand": BT20-036, EX3-008
/// bind `source` + `dna_partner` first). The result card then needs a printed
/// DNA requirement satisfied by exactly that pair, not just some pair.
/// G-DSL-DNA-FIELD-PAIR-FIXED-MATERIALS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DnaFieldPairRole {
    Result,
    First,
    Second,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DnaFieldPairPredicate {
    pub role: DnaFieldPairRole,
    /// Hand binding of the DNA result card (required for `first`/`second`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    /// Permanent binding of the first material (required for `second`;
    /// optional for `result`, where it fixes that material). `source` names
    /// the effect's own carrier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first: Option<String>,
    /// Permanent binding of the second material, only for `result` (fixes
    /// that material). `source` names the effect's own carrier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second: Option<String>,
    /// The cost the consuming `effect_initiated_dna_digivolve` charges
    /// (`printed`, `free`, a literal, or `{reduce: N}` off the printed DNA
    /// cost). Omitted = `printed`, the historical behaviour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<crate::step::CostDelta>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DnaHandCandidateRole {
    Result,
    Field,
    Partner,
}

/// Correlated stages of a field-plus-hand DNA choice (`dna_hand_candidate`)
/// or a field-plus-trash DNA choice (`dna_trash_candidate`, where `partner`
/// is the trash material). A field pick requires
/// the prior result binding; a partner pick requires both prior bindings.
/// Filters restrict the other materials at every stage. Cost must match the
/// consuming evolution step; affordability probes never mutate the live game.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DnaHandCandidatePredicate {
    pub role: DnaHandCandidateRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_filter: Option<Box<PredicateSpec>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partner_filter: Option<Box<PredicateSpec>>,
    pub cost: crate::step::CostDelta,
    #[serde(default)]
    pub ignore_requirements: bool,
}

/// Options for the `can_attack` permanent leaf â€” mirror the
/// `may_attack_now` step that will consume the pick.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct CanAttackPredicate {
    /// Which attack targets count (`any` / `player` / `digimon` / `digimon_fewer_sources`).
    #[serde(default)]
    pub targets: crate::step::AttackTargetSpec,
    /// The attack will be made without suspending.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub without_suspending: bool,
    /// The attack can also target the opponent's unsuspended Digimon.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_attack_unsuspended: bool,
    /// The attack ignores summoning sickness.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ignore_summoning_sickness: bool,
}

/// Identity filter for the `no_face_up_security_named` predicate leaf.
/// Exactly one of `card_number_is` / `name_is` / `color_is` is required â€”
/// the leaf counts face-up security cards of `of`'s player matching that
/// filter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FaceUpSecurityNamedPredicate {
    #[serde(default = "default_face_up_security_of")]
    pub of: PlayerRef,
    /// Match a face-up security card by exact card id (e.g. "ST20-15").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_number_is: Option<String>,
    /// Match a face-up security card by exact (case-insensitive) name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_is: Option<String>,
    /// Match a face-up security card by printed color (EX10-020 Puppetmon
    /// "[On Deletion] If you have no GREEN face-up security cards, â€¦" â€”
    /// judge-quiz Q3 authoring).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_is: Option<ColorSpec>,
}

fn default_face_up_security_of() -> PlayerRef {
    PlayerRef::You
}

/// Payload for the `binding_count_eq` predicate leaf â€” checks that a named
/// list-typed binding holds exactly `n` entries. G-DSL-BINDING-COUNT-EQ.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BindingCountPredicate {
    pub binding: String,
    pub n: u8,
}

/// Payload for the `self_source_count` predicate leaf â€” compares the count of
/// the effect carrier's OWN digivolution sources matching `filter` against
/// `value` under `op`. G-DSL-SELF-SOURCE-COUNT-THRESHOLD (driver BT21-006).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SelfSourceCountPredicate {
    /// Card-shape filter each candidate source card must satisfy to be
    /// counted. Omit to count every source. Evaluated as a `Card` subject
    /// against each source beneath the carrier's top card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<Box<PredicateSpec>>,
    /// Comparison operator applied as `count <op> value`.
    pub op: ComparatorOp,
    /// Right-hand threshold. A `FormulaSpec`, so a bare int (`value: 4`) is a
    /// literal and a map is a runtime formula (uniform with the comparator
    /// surface).
    pub value: FormulaSpec,
}

fn default_level_aggregate_of() -> PlayerRef {
    PlayerRef::You
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CountAggregate {
    pub filter: Box<PredicateSpec>,
    pub n: DpConstraint,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct ExistentialPredicate {
    pub of: PlayerRef,
    #[serde(flatten)]
    pub predicate: PredicateSpec,
}

impl Default for ExistentialPredicate {
    fn default() -> Self {
        Self {
            of: PlayerRef::You,
            predicate: PredicateSpec::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Zone {
    Hand,
    Deck,
    Trash,
    BattleArea,
    Security,
    Breeding,
    Reveal,
    #[serde(rename = "digi_egg_deck")]
    DigiEggDeck,
    Material,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TurnPhaseSpec {
    Unsuspend,
    Draw,
    Breeding,
    Main,
    EndTurn,
}
