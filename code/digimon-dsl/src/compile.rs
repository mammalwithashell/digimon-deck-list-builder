//! CardSpec → CompiledCard lowering. Pure function over authored data;
//! no engine types touched.

use crate::compiled::*;
use crate::errors::ValidationError;
use crate::spec::CardSpec;

/// Compile a parsed `CardSpec` to the bincode-compatible `CompiledCard` IR.
/// Errors accumulate into a `Vec<ValidationError>`, analogous to the
/// semantic validator — compile is strictly more demanding since it must
/// resolve every shape to a concrete type.
pub fn compile(spec: &CardSpec) -> Result<CompiledCard, Vec<ValidationError>> {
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

    let identity = spec.identity.as_ref().map(compile_identity);
    let dual = spec
        .dual
        .as_ref()
        .map(|dual| compile_dual(dual, &spec.card, &mut errors));
    let alt_paths = spec
        .alt_paths
        .iter()
        .enumerate()
        .map(|(i, ap)| compile_alt_path(ap, &format!("alt_paths[{i}]"), &spec.card, &mut errors))
        .collect();
    let effects = spec
        .effects
        .iter()
        .enumerate()
        .map(|(i, c)| compile_clause(c, &format!("effects[{i}]"), &spec.card, &mut errors))
        .collect();
    let use_requirement = spec
        .use_requirement
        .as_ref()
        .map(|p| compile_predicate(p, "use_requirement", &spec.card, &mut errors));

    if !errors.is_empty() {
        return Err(errors);
    }

    let mut card = CompiledCard {
        card: spec.card.clone(),
        deck_rule: spec.deck_rule.clone(),
        name: spec.name.clone(),
        kind: compile_card_kind(spec.kind),
        level: spec.level,
        color: spec.color.iter().map(|c| compile_color(*c)).collect(),
        cost: spec.cost,
        dp: spec.dp,
        traits: spec.traits.clone(),
        form: spec.form.clone(),
        attribute: spec
            .attribute
            .as_ref()
            .map(|attribute| attribute.names().to_vec())
            .unwrap_or_default(),
        ace_overflow: spec.ace_overflow,
        identity,
        digixros_aliases: spec.digixros_aliases.clone(),
        also_treated_as: spec.also_treated_as.clone(),
        dual,
        use_requirement,
        alt_paths,
        effects,
    };
    // G-ENGINE-DP-DELETION-MAX-MODIFIER: flag the DP caps that belong to
    // deletion effects so "add N to this Digimon's DP deletion effects'
    // maximums" can raise exactly those.
    crate::deletion_cap::mark_card(&mut card);
    // An effect digivolve's card selection offers only cards that can digivolve onto its target (DCGO
    // `CanPlayCardTargetFrame`), unless the effect ignores the requirements. A candidate leaf the card authored
    // that disagrees with the digivolve's waiver is an error.
    let errors = crate::digivolve_candidates::mark_card(&mut card);
    if !errors.is_empty() {
        return Err(errors);
    }
    // A play-from-trash pick offers only cards the play verb would accept (DCGO `CanPlayAsNewPermanent` in the
    // candidate condition): no dead pick under a "can't play by effects" / trash-play lock or a full battle area.
    crate::play_candidates::mark_card(&mut card);
    Ok(card)
}

// ── Enum mappings ───────────────────────────────────────────────────

fn compile_card_kind(k: crate::spec::CardKind) -> CompiledCardKind {
    use crate::spec::CardKind as S;
    match k {
        S::Digimon => CompiledCardKind::Digimon,
        S::Tamer => CompiledCardKind::Tamer,
        S::Option => CompiledCardKind::Option,
        S::DigiEgg => CompiledCardKind::DigiEgg,
        S::Token => CompiledCardKind::Token,
        S::Dual => CompiledCardKind::Dual,
    }
}

fn compile_field_selector(s: crate::step::FieldSelector) -> CompiledFieldSelector {
    match s {
        crate::step::FieldSelector::LowestDp => CompiledFieldSelector::LowestDp,
        crate::step::FieldSelector::HighestDp => CompiledFieldSelector::HighestDp,
        crate::step::FieldSelector::LowestPlayCost => CompiledFieldSelector::LowestPlayCost,
        crate::step::FieldSelector::HighestPlayCost => CompiledFieldSelector::HighestPlayCost,
        crate::step::FieldSelector::LowestMaterialCount => {
            CompiledFieldSelector::LowestMaterialCount
        }
        crate::step::FieldSelector::LowestMaterialCountRedirection => {
            CompiledFieldSelector::LowestMaterialCountRedirection
        }
    }
}

fn compile_dual(
    dual: &crate::spec::DualSpec,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> CompiledDual {
    let digimon_effects = dual
        .digimon
        .effects
        .iter()
        .enumerate()
        .map(|(i, c)| compile_clause(c, &format!("dual.digimon.effects[{i}]"), card_id, errors))
        .collect();
    let option_effects = dual
        .option
        .effects
        .iter()
        .enumerate()
        .map(|(i, c)| compile_clause(c, &format!("dual.option.effects[{i}]"), card_id, errors))
        .collect();
    // Fold the `arts_digivolve: true` shorthand into the option-face keyword
    // list — `pending_option_can_arts_digivolve` reads `ArtsDigivolve` from
    // `dual.option.keywords`, so the shorthand and the explicit keyword form
    // are equivalent at the engine boundary (`G-DSL-ARTS-DIGIVOLVE`).
    let mut option_keywords = dual.option.keywords.clone();
    if dual.option.arts_digivolve
        && !option_keywords.iter().any(|k| {
            matches!(
                k.as_str(),
                "ArtsDigivolve" | "Arts Digivolve" | "arts_digivolve"
            )
        })
    {
        option_keywords.push("ArtsDigivolve".to_string());
    }
    CompiledDual {
        digimon: CompiledDualDigimon {
            level: dual.digimon.level,
            dp: dual.digimon.dp,
            colors: dual
                .digimon
                .colors
                .iter()
                .map(|c| compile_color(*c))
                .collect(),
            traits: dual.digimon.traits.clone(),
            effect_text: dual.digimon.effect_text.clone(),
            inherited_text: dual.digimon.inherited_text.clone(),
            effects: digimon_effects,
        },
        option: CompiledDualOption {
            use_cost: dual.option.use_cost,
            colors: dual
                .option
                .colors
                .iter()
                .map(|c| compile_color(*c))
                .collect(),
            effect_text: dual.option.effect_text.clone(),
            security_text: dual.option.security_text.clone(),
            keywords: option_keywords,
            use_requirement: dual.option.use_requirement.as_ref().map(|p| {
                Box::new(compile_predicate(
                    p,
                    "dual.option.use_requirement",
                    card_id,
                    errors,
                ))
            }),
            effects: option_effects,
        },
    }
}

fn compile_color(c: crate::spec::ColorSpec) -> CompiledColor {
    use crate::spec::ColorSpec as S;
    match c {
        S::Red => CompiledColor::Red,
        S::Blue => CompiledColor::Blue,
        S::Yellow => CompiledColor::Yellow,
        S::Green => CompiledColor::Green,
        S::Black => CompiledColor::Black,
        S::Purple => CompiledColor::Purple,
        S::White => CompiledColor::White,
    }
}

fn compile_synth_identity(
    s: &crate::step::SynthIdentitySpec,
) -> crate::compiled::CompiledSynthIdentity {
    crate::compiled::CompiledSynthIdentity {
        kind: compile_card_kind(s.kind),
        level: s.level,
        colors: s.colors.iter().copied().map(compile_color).collect(),
        traits: s.traits.clone(),
        dp: s.dp,
    }
}

/// Lower a typed `add_modifier` payload. The validator guarantees exactly one
/// key is set; this picks it (name > colors > dp > traits) so a spec that
/// slipped past validation still compiles deterministically.
fn compile_modifier_payload(
    p: &crate::step::ModifierPayloadSpec,
) -> Option<crate::compiled::CompiledModifierPayload> {
    use crate::compiled::CompiledModifierPayload as P;
    if let Some(name) = &p.name {
        return Some(P::Name(name.clone()));
    }
    if let Some(colors) = &p.colors {
        return Some(P::Colors(
            colors.iter().copied().map(compile_color).collect(),
        ));
    }
    if let Some(dp) = p.dp {
        return Some(P::Dp(dp));
    }
    p.traits.as_ref().map(|traits| P::Traits {
        add: traits.clone(),
        replace: p.replace_traits,
    })
}

fn compile_player_ref(p: crate::common::PlayerRef) -> CompiledPlayerRef {
    use crate::common::PlayerRef as S;
    match p {
        S::You => CompiledPlayerRef::You,
        S::Opponent => CompiledPlayerRef::Opponent,
        S::Any => CompiledPlayerRef::Any,
        S::Active => CompiledPlayerRef::Active,
    }
}

fn compile_zone(z: crate::predicate::Zone) -> CompiledZone {
    use crate::predicate::Zone as S;
    match z {
        S::Hand => CompiledZone::Hand,
        S::Deck => CompiledZone::Deck,
        S::Trash => CompiledZone::Trash,
        S::BattleArea => CompiledZone::BattleArea,
        S::Security => CompiledZone::Security,
        S::Breeding => CompiledZone::Breeding,
        S::Reveal => CompiledZone::Reveal,
        S::DigiEggDeck => CompiledZone::DigiEggDeck,
        S::Material => CompiledZone::Material,
    }
}

fn compile_comparator_op(
    op: crate::predicate::ComparatorOp,
) -> crate::compiled::CompiledComparatorOp {
    use crate::compiled::CompiledComparatorOp as C;
    use crate::predicate::ComparatorOp as S;
    match op {
        S::Eq => C::Eq,
        S::Gte => C::Gte,
        S::Lte => C::Lte,
    }
}

fn validate_digixros_wildcard_zone(
    zone: Option<crate::predicate::Zone>,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> Option<CompiledZone> {
    match zone {
        Some(crate::predicate::Zone::Hand) => Some(CompiledZone::Hand),
        Some(crate::predicate::Zone::Trash) => Some(CompiledZone::Trash),
        Some(crate::predicate::Zone::Material) => Some(CompiledZone::Material),
        Some(other) => {
            errors.push(ValidationError {
                card_id: card_id.to_string(),
                path: format!("{prefix}.zone"),
                message: format!(
                    "digixros wildcard zone must be one of hand, trash, or material (got {other:?})"
                ),
            });
            Some(compile_zone(other))
        }
        None => None,
    }
}

fn compile_scope(s: crate::clause::ClauseScope) -> CompiledScope {
    use crate::clause::ClauseScope as S;
    match s {
        S::FaceUp => CompiledScope::FaceUp,
        S::Inherited => CompiledScope::Inherited,
        S::Both => CompiledScope::Both,
        S::Linked => CompiledScope::Linked,
        S::Security => CompiledScope::Security,
        S::Trash => CompiledScope::Trash,
    }
}

fn compile_timing(t: crate::clause::Timing) -> CompiledTiming {
    use crate::clause::Timing as S;
    match t {
        S::OnPlay => CompiledTiming::OnPlay,
        S::WhenDigivolving => CompiledTiming::WhenDigivolving,
        S::WhenAttacking => CompiledTiming::WhenAttacking,
        S::EndOfAttack => CompiledTiming::EndOfAttack,
        S::EndOfBattle => CompiledTiming::EndOfBattle,
        S::OnAttack => CompiledTiming::OnAttack,
        S::OnBlock => CompiledTiming::OnBlock,
        S::OnAllyAttack => CompiledTiming::OnAllyAttack,
        S::OnOpponentAttack => CompiledTiming::OnOpponentAttack,
        S::OnDeletion => CompiledTiming::OnDeletion,
        S::OnAnyDeletion => CompiledTiming::OnAnyDeletion,
        S::OnAllyWonBattle => CompiledTiming::OnAllyWonBattle,
        S::OnDiscardHand => CompiledTiming::OnDiscardHand,
        S::OnAddToDeck => CompiledTiming::OnAddToDeck,
        S::OnEnterFieldAnyone => CompiledTiming::OnEnterFieldAnyone,
        S::OnAnyDigimonPlayed => CompiledTiming::OnAnyDigimonPlayed,
        S::OnAllyPlayed => CompiledTiming::OnAllyPlayed,
        S::OnLeaveField => CompiledTiming::OnLeaveField,
        S::OnSuspend => CompiledTiming::OnSuspend,
        S::OnUnsuspend => CompiledTiming::OnUnsuspend,
        S::OnAddToHand => CompiledTiming::OnAddToHand,
        S::OnHatch => CompiledTiming::OnHatch,
        S::OnMove => CompiledTiming::OnMove,
        S::OnDigivolve => CompiledTiming::OnDigivolve,
        S::OnDnaDigivolve => CompiledTiming::OnDnaDigivolve,
        S::OnDigixros => CompiledTiming::OnDigixros,
        S::OnOpponentSecurityRemoved => CompiledTiming::OnOpponentSecurityRemoved,
        S::OnOwnSecurityRemoved => CompiledTiming::OnOwnSecurityRemoved,
        S::OnDigivolutionCardTrashed => CompiledTiming::OnDigivolutionCardTrashed,
        S::OnTopCardTrashed => CompiledTiming::OnTopCardTrashed,
        S::OnAddDigivolutionCards => CompiledTiming::OnAddDigivolutionCards,
        S::OnSourceReturnedToDeckBottom => CompiledTiming::OnDigivolutionCardReturnedToDeckBottom,
        S::OnSecurityCheck => CompiledTiming::OnSecurityCheck,
        S::OnCheckFaceUpSecurity => CompiledTiming::OnCheckFaceUpSecurity,
        S::OnLoseSecurity => CompiledTiming::OnLoseSecurity,
        S::OnDiscardSecurity => CompiledTiming::OnDiscardSecurity,
        S::OnDiscardDeck => CompiledTiming::OnDiscardDeck,
        S::OnSecurity => CompiledTiming::OnSecurity,
        S::OnOptionPlaced => CompiledTiming::OnOptionPlaced,
        S::OnOptionTrashed => CompiledTiming::OnOptionTrashed,
        S::OnUseOption => CompiledTiming::OnUseOption,
        S::OnPlaceSecurity => CompiledTiming::OnPlaceSecurity,
        S::OnAddedToSecurity => CompiledTiming::OnAddedToSecurity,
        S::OnFaceUpSecurityIncreased => CompiledTiming::OnFaceUpSecurityIncreased,
        S::Main => CompiledTiming::Main,
        S::StartOfYourTurn => CompiledTiming::StartOfYourTurn,
        S::StartOfOpponentsTurn => CompiledTiming::StartOfOpponentsTurn,
        S::StartOfYourMainPhase => CompiledTiming::StartOfYourMainPhase,
        S::StartOfOpponentsMainPhase => CompiledTiming::StartOfOpponentsMainPhase,
        S::EndOfYourTurn => CompiledTiming::EndOfYourTurn,
        S::EndOfOpponentsTurn => CompiledTiming::EndOfOpponentsTurn,
        S::EndOfAllTurns => CompiledTiming::EndOfAllTurns,
        S::EndOfYourNextTurn => CompiledTiming::EndOfYourNextTurn,
        S::EndOfOpponentsNextTurn => CompiledTiming::EndOfOpponentsNextTurn,
        S::UntilNextUnsuspend => CompiledTiming::UntilNextUnsuspend,
        S::OnAttackTargetChange => CompiledTiming::OnAttackTargetChange,
        S::MainFromHand => CompiledTiming::MainFromHand,
        S::MainOnField => CompiledTiming::MainOnField,
        S::MainFromTrash => CompiledTiming::MainFromTrash,
        S::Counter => CompiledTiming::Counter,
        S::BeforePayCost => CompiledTiming::BeforePayCost,
        S::BeforePayCostObserve => CompiledTiming::BeforePayCostObserve,
        S::Delayed => CompiledTiming::Delayed,
        S::WhenLinked => CompiledTiming::WhenLinked,
        S::WhenCardLinkedToThis => CompiledTiming::WhenCardLinkedToThis,
        S::WhenWouldLinkToThis => CompiledTiming::WhenWouldLinkToThis,
        S::OnAnyLink => CompiledTiming::OnAnyLink,
        S::OnLinkCardTrashed => CompiledTiming::OnLinkCardTrashed,
    }
}

fn compile_stack_position(p: crate::step::StackPosition) -> CompiledStackPosition {
    use crate::step::StackPosition as S;
    match p {
        S::Top => CompiledStackPosition::Top,
        S::Bottom => CompiledStackPosition::Bottom,
        S::Random => CompiledStackPosition::Random,
        S::Choice => CompiledStackPosition::Choice,
    }
}

fn compile_remainder_destination(
    d: crate::step::RemainderDestination,
) -> CompiledRemainderDestination {
    use crate::step::RemainderDestination as S;
    match d {
        S::DeckTop => CompiledRemainderDestination::DeckTop,
        S::DeckBottom => CompiledRemainderDestination::DeckBottom,
    }
}

fn compile_reveal_destination(d: &crate::step::RevealDestination) -> CompiledRevealDestination {
    use crate::step::RevealDestination as S;
    match d {
        S::Hand => CompiledRevealDestination::Hand,
        S::DeckTop => CompiledRevealDestination::DeckTop,
        S::DeckBottom => CompiledRevealDestination::DeckBottom,
        S::PlayFree => CompiledRevealDestination::PlayFree,
        S::BottomSourceOf { target } => {
            CompiledRevealDestination::BottomSourceOf(compile_binding_ref(target))
        }
    }
}

fn compile_distinct_by(d: crate::alt_path::DistinctBy) -> CompiledDistinctBy {
    use crate::alt_path::DistinctBy as S;
    match d {
        S::CardNumber => CompiledDistinctBy::CardNumber,
        S::Level => CompiledDistinctBy::Level,
        S::Name => CompiledDistinctBy::Name,
        S::Color => CompiledDistinctBy::Color,
    }
}

fn compile_attack_target_spec(t: crate::step::AttackTargetSpec) -> CompiledAttackTargetSpec {
    match t {
        crate::step::AttackTargetSpec::Any => CompiledAttackTargetSpec::Any,
        crate::step::AttackTargetSpec::Player => CompiledAttackTargetSpec::Player,
        crate::step::AttackTargetSpec::Digimon => CompiledAttackTargetSpec::Digimon,
        crate::step::AttackTargetSpec::DigimonFewerSources => {
            CompiledAttackTargetSpec::DigimonFewerSources
        }
    }
}

fn compile_per_selector(
    p: &crate::formula::PerSelector,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> CompiledPerSelector {
    use crate::formula::PerSelector as S;
    match p {
        S::MaterialCount => CompiledPerSelector::MaterialCount,
        S::StackSize => CompiledPerSelector::StackSize,
        S::AllyCount => CompiledPerSelector::AllyCount,
        S::SuspendedCount { of, exclude_source } => CompiledPerSelector::SuspendedCount {
            of: compile_player_ref(*of),
            exclude_source: *exclude_source,
        },
        S::DigivolutionColorCount => CompiledPerSelector::DigivolutionColorCount,
        S::SourceColorCount => CompiledPerSelector::SourceColorCount,
        S::ReturnedCardColorCount => CompiledPerSelector::ReturnedCardColorCount,
        S::ReturnedCardCount => CompiledPerSelector::ReturnedCardCount,
        S::EffectSuspendedCount => CompiledPerSelector::EffectSuspendedCount,
        S::SameLevelPairsInSources => CompiledPerSelector::SameLevelPairsInSources,
        S::SharedTrashCount { bucket } => CompiledPerSelector::SharedTrashCount { bucket: *bucket },
        S::CardCountInZone(spec) => {
            if let Some(filter) = &spec.filter {
                CompiledPerSelector::FilteredCardCountInZoneScoped {
                    zone: compile_zone(spec.zone),
                    of: compile_player_ref(spec.of),
                    filter: Box::new(compile_predicate(
                        filter,
                        &format!("{prefix}.filter"),
                        card_id,
                        errors,
                    )),
                }
            } else {
                CompiledPerSelector::CardCountInZoneScoped {
                    zone: compile_zone(spec.zone),
                    of: compile_player_ref(spec.of),
                }
            }
        }
        S::DistinctColorsCount(spec) => CompiledPerSelector::DistinctColorsCountScoped {
            zone: compile_zone(spec.zone),
            of: compile_player_ref(spec.of),
            filter: spec.filter.as_ref().map(|filter| {
                Box::new(compile_predicate(
                    filter,
                    &format!("{prefix}.filter"),
                    card_id,
                    errors,
                ))
            }),
        },
        S::DistinctNamesCount(spec) => CompiledPerSelector::DistinctNamesCountScoped {
            zone: compile_zone(spec.zone),
            of: compile_player_ref(spec.of),
            filter: spec.filter.as_ref().map(|filter| {
                Box::new(compile_predicate(
                    filter,
                    &format!("{prefix}.filter"),
                    card_id,
                    errors,
                ))
            }),
        },
        S::SourceStackCount(spec) => CompiledPerSelector::SourceStackCountFiltered {
            filter: spec.filter.as_ref().map(|filter| {
                Box::new(compile_predicate(
                    filter,
                    &format!("{prefix}.filter"),
                    card_id,
                    errors,
                ))
            }),
        },
        S::PlayerMemory { of } => CompiledPerSelector::PlayerMemory {
            of: compile_player_ref(*of),
        },
        S::OwnLinkCardCount { of } => CompiledPerSelector::OwnLinkCardCount {
            of: compile_player_ref(*of),
        },
        S::SourceLinkCardCount => CompiledPerSelector::SourceLinkCardCount,
        S::SourceRulesColorCount => CompiledPerSelector::SourceRulesColorCount,
        S::EventDeletedDigimonCount => CompiledPerSelector::EventDeletedDigimonCount,
        S::EventDeletedOpponentDigimonCount => {
            CompiledPerSelector::EventDeletedOpponentDigimonCount
        }
        S::FaceUpSecurityCount { of } => CompiledPerSelector::FaceUpSecurityCount {
            of: compile_player_ref(*of),
        },
        S::EffectDeletedCount => CompiledPerSelector::EffectDeletedCount,
        S::EffectTrashedHandCount => CompiledPerSelector::EffectTrashedHandCount,
    }
}

fn compile_aggregate_selector(a: crate::formula::AggregateSelector) -> CompiledAggregateSelector {
    use crate::formula::AggregateSelector as S;
    match a {
        S::LowestDp => CompiledAggregateSelector::LowestDp,
        S::HighestDp => CompiledAggregateSelector::HighestDp,
        S::LowestLevel => CompiledAggregateSelector::LowestLevel,
        S::HighestLevel => CompiledAggregateSelector::HighestLevel,
        S::FewestMaterials => CompiledAggregateSelector::FewestMaterials,
        S::LowestPlayCost => CompiledAggregateSelector::LowestPlayCost,
        S::HighestPlayCost => CompiledAggregateSelector::HighestPlayCost,
    }
}

/// Split a `FormulaSpec` magnitude into the existing literal-vs-formula
/// compiled encoding (unify-dsl-scalar-and-comparators). A pure `Literal(n)`
/// keeps the integer fast-path; any other formula compiles to a
/// `CompiledFormula`. Returns `Ok(n)` for the literal case and
/// `Err(compiled_formula)` otherwise, so callers route to whichever compiled
/// variant they own (e.g. `CompiledCostDelta::{Reduce,ReduceFn}`,
/// `CompiledStep::{GainMemory,GainMemoryFn}`). This keeps the compiled output
/// byte-identical to the pre-unification encoding for every existing card.
fn split_scalar_formula(
    f: &crate::formula::FormulaSpec,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> Result<i32, CompiledFormula> {
    match f {
        crate::formula::FormulaSpec::Literal(n) => Ok(*n),
        other => Err(compile_formula(other, prefix, card_id, errors)),
    }
}

/// `Option` form of [`split_scalar_formula`] for struct fields that carry the
/// literal in one compiled field and the formula in a sibling `_fn` field
/// (`aura.dp_modifier`/`dp_modifier_fn`, `cost_reduction.amount`/`amount_fn`,
/// …). Returns `(literal, formula)` with at most one populated.
fn split_opt_scalar_formula(
    f: &Option<crate::formula::FormulaSpec>,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> (Option<i32>, Option<CompiledFormula>) {
    match f {
        None => (None, None),
        Some(spec) => match split_scalar_formula(spec, prefix, card_id, errors) {
            Ok(n) => (Some(n), None),
            Err(formula) => (None, Some(formula)),
        },
    }
}

fn compile_cost_delta(
    c: &crate::step::CostDelta,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> CompiledCostDelta {
    use crate::step::{CostDelta, CostDeltaKeyword};
    match c {
        CostDelta::Keyword(CostDeltaKeyword::Free) => CompiledCostDelta::Free,
        CostDelta::Keyword(CostDeltaKeyword::Printed) => CompiledCostDelta::Printed,
        CostDelta::Literal(n) => CompiledCostDelta::Literal(*n),
        CostDelta::Reduce { reduce } => {
            match split_scalar_formula(
                reduce,
                &format!("{prefix}.cost_delta.reduce"),
                card_id,
                errors,
            ) {
                Ok(n) => CompiledCostDelta::Reduce(n),
                Err(formula) => CompiledCostDelta::ReduceFn(formula),
            }
        }
    }
}

/// Shared lowering of `dna_hand_candidate` / `dna_trash_candidate` (same shape;
/// the leaf name decides which zone the partner is read from).
fn compile_dna_candidate(
    spec: &crate::predicate::DnaHandCandidatePredicate,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> CompiledDnaHandCandidate {
    CompiledDnaHandCandidate {
        role: spec.role,
        result: spec.result.clone(),
        field: spec.field.clone(),
        field_filter: spec.field_filter.as_ref().map(|filter| {
            Box::new(compile_predicate(filter, &format!("{prefix}.field_filter"), card_id, errors))
        }),
        partner_filter: spec.partner_filter.as_ref().map(|filter| {
            Box::new(compile_predicate(filter, &format!("{prefix}.partner_filter"), card_id, errors))
        }),
        cost: compile_cost_delta(&spec.cost, &format!("{prefix}.cost"), card_id, errors),
        ignore_requirements: spec.ignore_requirements,
    }
}

// ── Identity ────────────────────────────────────────────────────────

fn compile_identity(id: &crate::identity::IdentitySpec) -> CompiledIdentity {
    CompiledIdentity {
        name_aliases: id.name_aliases.iter().map(compile_name_alias).collect(),
        source_name_aliases: id
            .source_name_aliases
            .iter()
            .map(compile_source_name_alias)
            .collect(),
    }
}

fn compile_name_alias(a: &crate::identity::NameAliasSpec) -> CompiledNameAlias {
    CompiledNameAlias {
        treat_as: a.treat_as.clone(),
        zone: a.when.zone.iter().map(|z| compile_zone(*z)).collect(),
        has_inherited_card_number: a
            .when
            .has_inherited
            .as_ref()
            .and_then(|i| i.card_number_is.clone()),
        has_inherited_name: a
            .when
            .has_inherited
            .as_ref()
            .and_then(|i| i.name_is.clone()),
    }
}

fn compile_source_name_alias(a: &crate::identity::SourceNameAliasSpec) -> CompiledSourceNameAlias {
    CompiledSourceNameAlias {
        level_lte: a.level_lte,
    }
}

// ── Formula ─────────────────────────────────────────────────────────

fn compile_formula(
    f: &crate::formula::FormulaSpec,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> CompiledFormula {
    use crate::formula::{CompoundFormula, FormulaSpec};
    match f {
        FormulaSpec::Literal(n) => CompiledFormula::Literal(*n),
        FormulaSpec::BasePerDelta {
            base,
            per,
            bucket,
            delta,
        } => {
            if let Some(b) = *bucket {
                if b > 1 && !matches!(per, crate::formula::PerSelector::SharedTrashCount { .. }) {
                    let count = CompiledFormula::BasePerDelta {
                        base: 0,
                        per: compile_per_selector(per, &format!("{prefix}.per"), card_id, errors),
                        delta: 1,
                    };
                    let buckets =
                        CompiledFormula::FloorDiv(vec![count, CompiledFormula::Literal(b as i32)]);
                    let term = CompiledFormula::Multiply(vec![
                        CompiledFormula::Literal(-*delta),
                        buckets,
                    ]);
                    return CompiledFormula::Subtract(vec![CompiledFormula::Literal(*base), term]);
                }
            }
            CompiledFormula::BasePerDelta {
                base: *base,
                per: compile_per_selector(
                    &per_with_bucket(per, *bucket),
                    &format!("{prefix}.per"),
                    card_id,
                    errors,
                ),
                delta: *delta,
            }
        }
        FormulaSpec::BindingDp { binding_dp } => CompiledFormula::BindingDp(binding_dp.clone()),
        FormulaSpec::BindingPlayCost { binding_play_cost } => {
            CompiledFormula::BindingPlayCost(binding_play_cost.clone())
        }
        FormulaSpec::BindingValue { binding_value } => {
            CompiledFormula::BindingValue(binding_value.clone())
        }
        FormulaSpec::SourceDp { source_dp: _ } => CompiledFormula::SourceDp,
        FormulaSpec::LastDeletedDp { last_deleted_dp: _ } => CompiledFormula::LastDeletedDp,
        FormulaSpec::SourceMaterialCount {
            source_material_count: _,
        } => CompiledFormula::SourceMaterialCount,
        FormulaSpec::EventTargetLevel {
            event_target_level: _,
        } => CompiledFormula::EventTargetLevel,
        FormulaSpec::SourceColorCount {
            source_color_count: _,
        } => CompiledFormula::SourceColorCount,
        FormulaSpec::SourceStackCount { source_stack_count } => CompiledFormula::SourceStackCount {
            target: source_stack_count.target.clone(),
            filter: source_stack_count.filter.as_ref().map(|filter| {
                Box::new(compile_predicate(
                    filter,
                    &format!("{prefix}.source_stack_count.filter"),
                    card_id,
                    errors,
                ))
            }),
        },
        FormulaSpec::SourceStackDpSum {
            source_stack_dp_sum,
        } => CompiledFormula::SourceStackDpSum {
            target: source_stack_dp_sum.target.clone(),
            filter: source_stack_dp_sum.filter.as_ref().map(|filter| {
                Box::new(compile_predicate(
                    filter,
                    &format!("{prefix}.source_stack_dp_sum.filter"),
                    card_id,
                    errors,
                ))
            }),
        },
        FormulaSpec::Compound(CompoundFormula::FloorDiv(v)) => CompiledFormula::FloorDiv(
            v.iter()
                .enumerate()
                .map(|(i, f)| {
                    compile_formula(f, &format!("{prefix}.floor_div[{i}]"), card_id, errors)
                })
                .collect(),
        ),
        FormulaSpec::Compound(CompoundFormula::Max(v)) => CompiledFormula::Max(
            v.iter()
                .enumerate()
                .map(|(i, f)| compile_formula(f, &format!("{prefix}.max[{i}]"), card_id, errors))
                .collect(),
        ),
        FormulaSpec::Compound(CompoundFormula::Min(v)) => CompiledFormula::Min(
            v.iter()
                .enumerate()
                .map(|(i, f)| compile_formula(f, &format!("{prefix}.min[{i}]"), card_id, errors))
                .collect(),
        ),
        FormulaSpec::Compound(CompoundFormula::Subtract(v)) => CompiledFormula::Subtract(
            v.iter()
                .enumerate()
                .map(|(i, f)| {
                    compile_formula(f, &format!("{prefix}.subtract[{i}]"), card_id, errors)
                })
                .collect(),
        ),
        FormulaSpec::Compound(CompoundFormula::Multiply(v)) => CompiledFormula::Multiply(
            v.iter()
                .enumerate()
                .map(|(i, f)| {
                    compile_formula(f, &format!("{prefix}.multiply[{i}]"), card_id, errors)
                })
                .collect(),
        ),
        FormulaSpec::Compound(CompoundFormula::Aggregate(a)) => CompiledFormula::AggregateScoped {
            selector: compile_aggregate_selector(*a),
            scope: CompiledPlayerRef::You,
        },
        FormulaSpec::Compound(CompoundFormula::AggregateScoped(spec)) => {
            CompiledFormula::AggregateScoped {
                selector: compile_aggregate_selector(spec.selector),
                scope: compile_player_ref(spec.scope),
            }
        }
        FormulaSpec::Compound(CompoundFormula::RawRust(s)) => CompiledFormula::RawRust(s.clone()),
    }
}

fn compile_count_bound(
    bound: &crate::step::CountBound,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> CompiledCountBound {
    match bound {
        crate::step::CountBound::Literal(n) => CompiledCountBound::Literal(*n),
        crate::step::CountBound::Formula { formula } => {
            CompiledCountBound::Formula(compile_formula(formula, prefix, card_id, errors))
        }
    }
}

// ── Predicate ───────────────────────────────────────────────────────

/// Merge a metric's legacy flat keys (`<m>_eq`/`_lte`/`_gte`) with its canonical
/// `MetricComparators` field (unify-dsl-scalar-and-comparators §2) into the
/// effective `(eq, lte, gte)` compiled constraints. Canonical comparators take
/// precedence over the matching legacy op. Each value compiles to a
/// `CompiledDpConstraint` via the same literal/formula split the legacy path
/// uses, so the compiled output is byte-identical to the legacy flat-key form.
/// A `MetricComparators` whose `value` is a formula resolves read-safely at eval
/// (no game mutation) — required for action-mask + future search contexts.
#[allow(clippy::type_complexity)]
fn resolve_metric_comparators(
    legacy_eq: &Option<crate::predicate::DpConstraint>,
    legacy_lte: &Option<crate::predicate::DpConstraint>,
    legacy_gte: &Option<crate::predicate::DpConstraint>,
    canonical: &Option<crate::predicate::MetricComparators>,
    prefix: &str,
    metric: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> (
    Option<CompiledDpConstraint>,
    Option<CompiledDpConstraint>,
    Option<CompiledDpConstraint>,
) {
    let mut compile_leg = |d: &crate::predicate::DpConstraint, op: &str| {
        compile_dp_constraint(d, &format!("{prefix}.{metric}_{op}"), card_id, errors)
    };
    let mut eq = legacy_eq.as_ref().map(|d| compile_leg(d, "eq"));
    let mut lte = legacy_lte.as_ref().map(|d| compile_leg(d, "lte"));
    let mut gte = legacy_gte.as_ref().map(|d| compile_leg(d, "gte"));
    if let Some(crate::predicate::MetricComparators(cmps)) = canonical {
        use crate::predicate::ComparatorOp;
        for c in cmps {
            let dc = match &c.value {
                crate::formula::FormulaSpec::Literal(n) => CompiledDpConstraint::Literal(*n),
                other => CompiledDpConstraint::Formula(compile_formula(
                    other,
                    &format!("{prefix}.{metric}"),
                    card_id,
                    errors,
                )),
            };
            match c.op {
                ComparatorOp::Eq => eq = Some(dc),
                ComparatorOp::Lte => lte = Some(dc),
                ComparatorOp::Gte => gte = Some(dc),
            }
        }
    }
    (eq, lte, gte)
}

/// `resolve_metric_comparators` variant for the level metrics whose `_eq`
/// compiled field is a bare `u8` (unify-dsl-scalar-and-comparators §2 — `level`,
/// `event_target_level`). The canonical `eq` is therefore literal-only; a
/// formula `eq` is rejected (printed level is always a small literal — the
/// cloneable design's documented gap). `lte`/`gte` stay formula-capable.
#[allow(clippy::type_complexity)]
fn resolve_level_comparators(
    legacy_eq: &Option<u8>,
    legacy_lte: &Option<crate::predicate::DpConstraint>,
    legacy_gte: &Option<crate::predicate::DpConstraint>,
    canonical: &Option<crate::predicate::MetricComparators>,
    prefix: &str,
    metric: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> (
    Option<u8>,
    Option<CompiledDpConstraint>,
    Option<CompiledDpConstraint>,
) {
    let mut eq = *legacy_eq;
    let mut lte = legacy_lte
        .as_ref()
        .map(|d| compile_dp_constraint(d, &format!("{prefix}.{metric}_lte"), card_id, errors));
    let mut gte = legacy_gte
        .as_ref()
        .map(|d| compile_dp_constraint(d, &format!("{prefix}.{metric}_gte"), card_id, errors));
    if let Some(crate::predicate::MetricComparators(cmps)) = canonical {
        use crate::formula::FormulaSpec;
        use crate::predicate::ComparatorOp;
        for c in cmps {
            match c.op {
                ComparatorOp::Eq => match &c.value {
                    FormulaSpec::Literal(n) => eq = Some((*n).max(0) as u8),
                    _ => errors.push(ValidationError {
                        card_id: card_id.to_string(),
                        path: format!("{prefix}.{metric}"),
                        message: format!(
                            "{metric} eq must be a literal integer ({metric}_eq has no formula compiled variant)"
                        ),
                    }),
                },
                ComparatorOp::Lte => {
                    lte = Some(match &c.value {
                        FormulaSpec::Literal(n) => CompiledDpConstraint::Literal(*n),
                        other => CompiledDpConstraint::Formula(compile_formula(
                            other,
                            &format!("{prefix}.{metric}"),
                            card_id,
                            errors,
                        )),
                    });
                }
                ComparatorOp::Gte => {
                    gte = Some(match &c.value {
                        FormulaSpec::Literal(n) => CompiledDpConstraint::Literal(*n),
                        other => CompiledDpConstraint::Formula(compile_formula(
                            other,
                            &format!("{prefix}.{metric}"),
                            card_id,
                            errors,
                        )),
                    });
                }
            }
        }
    }
    (eq, lte, gte)
}

fn compile_predicate(
    p: &crate::predicate::PredicateSpec,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> CompiledPredicate {
    // §2 — level metrics fold through the u8-eq variant.
    let (level_eq, level_lte, level_gte) = resolve_level_comparators(
        &p.level_eq,
        &p.level_lte,
        &p.level_gte,
        &p.level,
        prefix,
        "level",
        card_id,
        errors,
    );
    let (event_target_level_eq, event_target_level_lte, event_target_level_gte) =
        resolve_level_comparators(
            &p.event_target_level_eq,
            &p.event_target_level_lte,
            &p.event_target_level_gte,
            &p.event_target_level,
            prefix,
            "event_target_level",
            card_id,
            errors,
        );
    // unify-dsl-scalar-and-comparators §2 — fold the canonical `MetricComparators`
    // fields into the legacy `_eq`/`_lte`/`_gte` compiled slots (byte-identical).
    let (dp_eq, dp_lte, dp_gte) = resolve_metric_comparators(
        &p.dp_eq, &p.dp_lte, &p.dp_gte, &p.dp, prefix, "dp", card_id, errors,
    );
    let (event_target_dp_eq, event_target_dp_lte, event_target_dp_gte) = resolve_metric_comparators(
        &p.event_target_dp_eq,
        &p.event_target_dp_lte,
        &p.event_target_dp_gte,
        &p.event_target_dp,
        prefix,
        "event_target_dp",
        card_id,
        errors,
    );
    // Metrics whose legacy flat surface lacked `_eq` — the canonical comparator
    // supplies it (§2.4); there is no legacy `_eq` field, so pass `&None`.
    let (play_cost_eq, play_cost_lte, play_cost_gte) = resolve_metric_comparators(
        &None,
        &p.play_cost_lte,
        &p.play_cost_gte,
        &p.play_cost,
        prefix,
        "play_cost",
        card_id,
        errors,
    );
    let (stack_size_eq, stack_size_lte, stack_size_gte) = resolve_metric_comparators(
        &None,
        &p.stack_size_lte,
        &p.stack_size_gte,
        &p.stack_size,
        prefix,
        "stack_size",
        card_id,
        errors,
    );
    let (materials_count_eq, materials_count_lte, materials_count_gte) = resolve_metric_comparators(
        &None,
        &p.materials_count_lte,
        &p.materials_count_gte,
        &p.materials_count,
        prefix,
        "materials_count",
        card_id,
        errors,
    );
    let (security_count_eq, security_count_lte, security_count_gte) = resolve_metric_comparators(
        &None,
        &p.security_count_lte,
        &p.security_count_gte,
        &p.security_count,
        prefix,
        "security_count",
        card_id,
        errors,
    );
    // `p.extra` is always empty here: unknown predicate keys are rejected at
    // deserialize time by `predicate::deny_unknown_predicate_keys`.

    CompiledPredicate {
        kind: p.kind.map(compile_card_kind),
        level_eq,
        level_eq_binding: p.level_eq_binding.clone(),
        level_lte_binding: p.level_lte_binding.clone(),
        level_gte_binding: p.level_gte_binding.clone(),
        level_lte,
        level_gte,
        level_matches_aggregate: p.level_matches_aggregate.map(|m| {
            (
                compile_aggregate_selector(m.selector),
                compile_player_ref(m.of),
            )
        }),
        materials_count_matches_aggregate: p.materials_count_matches_aggregate.map(|m| {
            (
                compile_aggregate_selector(m.selector),
                compile_player_ref(m.of),
            )
        }),
        color_is: p.color_is.map(compile_color),
        color_only: p
            .color_only
            .as_ref()
            .map(|v| v.iter().map(|c| compile_color(*c)).collect()),
        color_matches_any_field_digimon: p
            .color_matches_any_field_digimon
            .map(|s| compile_player_ref(s.player())),
        color_matches_binding: p.color_matches_binding.clone(),
        name_matches_binding: p.name_matches_binding.clone(),
        color_matches_returned_card: p.color_matches_returned_card,
        name_matches_returned_card: p.name_matches_returned_card,
        name_matches_source: p.name_matches_source,
        color_matches_own_source_stack: p.color_matches_own_source_stack.map(|s| match s {
            crate::predicate::SourceStackScope::Scoped {
                of: crate::predicate::SourceStackScopeOf::SelfCarrier,
            } => CompiledSourceStackScope::SelfCarrier,
        }),
        trait_has: p.trait_has.clone(),
        trait_contains: p.trait_contains.clone(),
        form_is: p.form_is.clone(),
        attribute_is: p.attribute_is.clone(),
        name_is: p.name_is.clone(),
        name_contains: p.name_contains.clone(),
        effect_text_contains: p.effect_text_contains.clone(),
        printed_keyword: p.printed_keyword.clone(),
        in_text_contains: p.in_text_contains.clone(),
        name_in: p.name_in.clone(),
        name_not_shared_by_field_digimon: p
            .name_not_shared_by_field_digimon
            .map(|s| compile_player_ref(s.player())),
        name_not_shared_by_field_tamer: p
            .name_not_shared_by_field_tamer
            .map(|s| compile_player_ref(s.player())),
        card_number_is: p.card_number_is.clone(),
        play_cost_lte,
        play_cost_gte,
        play_cost_eq,
        play_or_use_cost_lte: p.play_or_use_cost_lte.as_ref().map(|d| {
            compile_dp_constraint(
                d,
                &format!("{prefix}.play_or_use_cost_lte"),
                card_id,
                errors,
            )
        }),
        affordable_with_cost_reduce: p.affordable_with_cost_reduce,
        affordable_with_cost: p.affordable_with_cost.as_ref().map(|cost| {
            compile_cost_delta(cost, &format!("{prefix}.affordable_with_cost"), card_id, errors)
        }),
        can_digivolve_from_source: p.can_digivolve_from_source,
        can_digivolve_onto: p.can_digivolve_onto.clone(),
        can_digivolve_onto_with_cost: p.can_digivolve_onto_with_cost.as_ref().map(|spec| {
            if spec.ignore_level && spec.ignore_requirements {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.can_digivolve_onto_with_cost"),
                    message: "`ignore_level` and `ignore_requirements` are exclusive: ignoring every \
                              requirement already waives the level"
                        .into(),
                });
            }
            CompiledDigivolveCostPredicate {
                target: spec.target.clone(),
                cost: compile_cost_delta(&spec.cost,
                    &format!("{prefix}.can_digivolve_onto_with_cost.cost"), card_id, errors),
                ignore_level: spec.ignore_level,
                ignore_requirements: spec.ignore_requirements,
                source_treated_as: spec.source_treated_as.clone(),
            }
        }),
        can_digivolve_onto_ignoring_level: p.can_digivolve_onto_ignoring_level.clone(),
        dna_hand_candidate: p.dna_hand_candidate.as_ref().map(|spec| {
            compile_dna_candidate(spec, &format!("{prefix}.dna_hand_candidate"), card_id, errors)
        }),
        dna_trash_candidate: p.dna_trash_candidate.as_ref().map(|spec| {
            compile_dna_candidate(spec, &format!("{prefix}.dna_trash_candidate"), card_id, errors)
        }),
        dna_field_pair: p.dna_field_pair.as_ref().map(|spec| CompiledDnaFieldPair {
            role: spec.role,
            result: spec.result.clone(),
            first: spec.first.clone(),
            second: spec.second.clone(),
            cost: spec.cost.as_ref().map(|cost| {
                compile_cost_delta(cost, &format!("{prefix}.dna_field_pair.cost"), card_id, errors)
            }),
        }),
        can_play_from_effect_without_cost: p.can_play_from_effect_without_cost,
        link_requirement_met_by_self: p.link_requirement_met_by_self,
        can_play_or_use_from_effect: p.can_play_or_use_from_effect,
        can_play_to_breeding_from_hand: p.can_play_to_breeding_from_hand,
        can_play_to_breeding_from_trash: p.can_play_to_breeding_from_trash,
        can_move_from_breeding_by_effect: p.can_move_from_breeding_by_effect,
        dp_eq,
        dp_lte,
        dp_lte_deletion_cap: false,
        dp_gte,
        stack_size_lte,
        stack_size_gte,
        stack_size_eq,
        materials_count_lte,
        materials_count_gte,
        materials_count_eq,
        source_count: p.source_count.as_ref().map(|sc| {
            (
                Box::new(compile_predicate(
                    &sc.filter,
                    &format!("{prefix}.source_count.filter"),
                    card_id,
                    errors,
                )),
                sc.at_least,
            )
        }),
        link_card_count: p.link_card_count.as_ref().map(|sc| {
            (
                Box::new(compile_predicate(
                    &sc.filter,
                    &format!("{prefix}.link_card_count.filter"),
                    card_id,
                    errors,
                )),
                sc.at_least,
            )
        }),
        can_digivolve_into_source_card: p.can_digivolve_into_source_card,
        has_digivolve_candidate: p.has_digivolve_candidate.as_ref().map(|hdc| {
            if hdc.ignore_level && hdc.ignore_requirements {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.has_digivolve_candidate"),
                    message: "`ignore_level` and `ignore_requirements` are exclusive: ignoring every \
                              requirement already waives the level"
                        .into(),
                });
            }
            crate::compiled::CompiledDigivolveCandidate {
                of: compile_player_ref(hdc.of),
                zones: hdc.zone.iter().map(|z| compile_zone(*z)).collect(),
                filter: hdc.filter.as_ref().map(|f| {
                    Box::new(compile_predicate(
                        f,
                        &format!("{prefix}.has_digivolve_candidate.filter"),
                        card_id,
                        errors,
                    ))
                }),
                cost: hdc.cost.as_ref().map(|cost| {
                    compile_cost_delta(
                        cost,
                        &format!("{prefix}.has_digivolve_candidate.cost"),
                        card_id,
                        errors,
                    )
                }),
                ignore_level: hdc.ignore_level,
                ignore_requirements: hdc.ignore_requirements,
                source_treated_as: hdc.source_treated_as.clone(),
            }
        }),
        this_card_can_digivolve_onto: p.this_card_can_digivolve_onto.as_ref().map(|spec| {
            if spec.ignore_level && spec.ignore_requirements {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.this_card_can_digivolve_onto"),
                    message: "`ignore_level` and `ignore_requirements` are exclusive: ignoring every \
                              requirement already waives the level"
                        .into(),
                });
            }
            crate::compiled::CompiledThisCardDigivolve {
                cost: compile_cost_delta(
                    &spec.cost,
                    &format!("{prefix}.this_card_can_digivolve_onto.cost"),
                    card_id,
                    errors,
                ),
                ignore_level: spec.ignore_level,
                ignore_requirements: spec.ignore_requirements,
                source_treated_as: spec.source_treated_as.clone(),
            }
        }),
        has_inherited: p.has_inherited.as_ref().map(|b| {
            Box::new(compile_predicate(
                b,
                &format!("{prefix}.has_inherited"),
                card_id,
                errors,
            ))
        }),
        is_suspended: p.is_suspended,
        is_unsuspended: p.is_unsuspended,
        can_change_orientation: p.can_change_orientation,
        can_unsuspend: p.can_unsuspend,
        owner_can_add_security: p.owner_can_add_security,
        controller_can_add_security: p.controller_can_add_security,
        can_attack: p.can_attack.map(|c| crate::compiled::CompiledCanAttack {
            targets: compile_attack_target_spec(c.targets),
            without_suspending: c.without_suspending,
            can_attack_unsuspended: c.can_attack_unsuspended,
            ignore_summoning_sickness: c.ignore_summoning_sickness,
        }),
        has_refireable_effect: p.has_refireable_effect.as_ref().and_then(|timing| {
            if matches!(
                timing.as_str(),
                "on_play" | "when_digivolving" | "on_play_or_when_digivolving" | "on_deletion"
            ) {
                Some(timing.clone())
            } else {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.has_refireable_effect"),
                    message: format!(
                        "unknown refire timing `{timing}`: expected `on_play`, `when_digivolving`, `on_deletion` or \
                         `on_play_or_when_digivolving`"
                    ),
                });
                None
            }
        }),
        has_keyword: p.has_keyword.clone(),
        has_security_attack_change: p.has_security_attack_change,
        has_on_deletion_effect: p.has_on_deletion_effect,
        self_color_count_gte: p.self_color_count_gte,
        self_color_count_lte: p.self_color_count_lte,
        has_face_down_source: p.has_face_down_source,
        distinct_tamer_colors_gte: p.distinct_tamer_colors_gte,
        distinct_named_count_gte: p.distinct_named_count_gte.as_ref().map(|d| {
            crate::compiled::CompiledDistinctNamedCount {
                of: compile_player_ref(d.of),
                filter: Box::new(compile_predicate(
                    &d.filter,
                    &format!("{prefix}.distinct_named_count_gte.filter"),
                    card_id,
                    errors,
                )),
                n: d.n,
            }
        }),
        distinct_colors_gte: p.distinct_colors_gte.as_ref().map(|d| {
            crate::compiled::CompiledDistinctColorsCount {
                of: compile_player_ref(d.of),
                filter: Box::new(compile_predicate(
                    &d.filter,
                    &format!("{prefix}.distinct_colors_gte.filter"),
                    card_id,
                    errors,
                )),
                n: d.n,
            }
        }),
        face_down_sources_under_tamers_gte: p.face_down_sources_under_tamers_gte,
        battle_opponent_no_sources: p.battle_opponent_no_sources,
        self_source_count: p.self_source_count.as_ref().map(|s| {
            crate::compiled::CompiledSelfSourceCountPredicate {
                filter: s.filter.as_ref().map(|f| {
                    Box::new(compile_predicate(
                        f,
                        &format!("{prefix}.self_source_count.filter"),
                        card_id,
                        errors,
                    ))
                }),
                op: compile_comparator_op(s.op),
                // Collapse a literal `value: N` to `Literal(N)` (matching the
                // MetricComparators lowering) so the compiled IR is clean;
                // anything else is a runtime formula.
                value: match &s.value {
                    crate::formula::FormulaSpec::Literal(n) => CompiledDpConstraint::Literal(*n),
                    other => CompiledDpConstraint::Formula(compile_formula(
                        other,
                        &format!("{prefix}.self_source_count.value"),
                        card_id,
                        errors,
                    )),
                },
            }
        }),
        self_same_level_source_pairs_gte: p.self_same_level_source_pairs_gte,
        self_stack_same_level_count_gte: p.self_stack_same_level_count_gte,
        own_source_stack_color_count_gte: p.own_source_stack_color_count_gte,
        zone: p.zone.iter().map(|z| compile_zone(*z)).collect(),
        owner: p.owner.map(compile_player_ref),
        other: p.other,
        is_source: p.is_source,
        is_source_card: p.is_source_card,
        card_in_zone: p.card_in_zone.iter().map(|z| compile_zone(*z)).collect(),
        of_permanent: p.of_permanent.clone(),
        not_in_binding: p.not_in_binding.clone(),
        name_not_in_binding: p.name_not_in_binding.clone(),
        binding_owner: p
            .binding_owner
            .as_ref()
            .map(|b| CompiledBindingOwnerPredicate {
                binding: b.binding.clone(),
                of: compile_player_ref(b.of),
            }),
        binding_card_kind: p.binding_card_kind.as_ref().map(|b| {
            crate::compiled::CompiledBindingCardKindPredicate {
                binding: b.binding.clone(),
                kind: compile_card_kind(b.kind),
            }
        }),
        binding_card_color: p.binding_card_color.as_ref().map(|b| {
            crate::compiled::CompiledBindingCardColorPredicate {
                binding: b.binding.clone(),
                color_is: compile_color(b.color_is),
            }
        }),
        binding_card_name_is: p
            .binding_card_name_is
            .as_ref()
            .map(|b| (b.binding.clone(), b.name_is.clone())),
        play_cost_eq_binding: p.play_cost_eq_binding.as_ref().map(|b| {
            crate::compiled::CompiledPlayCostBindingPredicate {
                binding: b.binding.clone(),
                offset: b.offset,
                op: compile_comparator_op(b.op),
            }
        }),
        source_is_tamer: p.source_is_tamer,
        source_is_unsuspended: p.source_is_unsuspended,
        is_source_permanent: p.is_source_permanent,
        source_name_contains: p.source_name_contains.clone(),
        source_name_is: p.source_name_is.clone(),
        source_permanent_trait_has: p.source_permanent_trait_has.clone(),
        is_face_down: p.is_face_down,
        is_bottom_source: p.is_bottom_source,
        host_kind_is: p.host_kind_is.map(compile_card_kind),
        rules_text_contains: p.rules_text_contains.clone(),
        self_digivolution_contains_name: p.self_digivolution_contains_name.clone(),
        self_digivolution_sources_contain_name: p.self_digivolution_sources_contain_name.clone(),
        self_digivolution_sources_trait_has: p.self_digivolution_sources_trait_has.clone(),
        memory_lte: p
            .memory_lte
            .as_ref()
            .map(|d| compile_dp_constraint(d, &format!("{prefix}.memory_lte"), card_id, errors)),
        memory_gte: p
            .memory_gte
            .as_ref()
            .map(|d| compile_dp_constraint(d, &format!("{prefix}.memory_gte"), card_id, errors)),
        own_memory_lte: p.own_memory_lte.as_ref().map(|d| {
            compile_dp_constraint(d, &format!("{prefix}.own_memory_lte"), card_id, errors)
        }),
        own_memory_gte: p.own_memory_gte.as_ref().map(|d| {
            compile_dp_constraint(d, &format!("{prefix}.own_memory_gte"), card_id, errors)
        }),
        security_count_lte,
        security_count_gte,
        security_count_eq,
        opponent_security_count_lte: p.opponent_security_count_lte.as_ref().map(|d| {
            compile_dp_constraint(
                d,
                &format!("{prefix}.opponent_security_count_lte"),
                card_id,
                errors,
            )
        }),
        opponent_security_count_gte: p.opponent_security_count_gte.as_ref().map(|d| {
            compile_dp_constraint(
                d,
                &format!("{prefix}.opponent_security_count_gte"),
                card_id,
                errors,
            )
        }),
        total_security_count_lte: p.total_security_count_lte.as_ref().map(|d| {
            compile_dp_constraint(
                d,
                &format!("{prefix}.total_security_count_lte"),
                card_id,
                errors,
            )
        }),
        total_security_count_gte: p.total_security_count_gte.as_ref().map(|d| {
            compile_dp_constraint(
                d,
                &format!("{prefix}.total_security_count_gte"),
                card_id,
                errors,
            )
        }),
        total_security_count_eq: p.total_security_count_eq.as_ref().map(|d| {
            compile_dp_constraint(
                d,
                &format!("{prefix}.total_security_count_eq"),
                card_id,
                errors,
            )
        }),
        face_up_security_count_lte: p.face_up_security_count_lte.as_ref().map(|d| {
            compile_dp_constraint(
                d,
                &format!("{prefix}.face_up_security_count_lte"),
                card_id,
                errors,
            )
        }),
        face_up_security_count_gte: p.face_up_security_count_gte.as_ref().map(|d| {
            compile_dp_constraint(
                d,
                &format!("{prefix}.face_up_security_count_gte"),
                card_id,
                errors,
            )
        }),
        opponent_face_up_security_count_lte: p.opponent_face_up_security_count_lte.as_ref().map(
            |d| {
                compile_dp_constraint(
                    d,
                    &format!("{prefix}.opponent_face_up_security_count_lte"),
                    card_id,
                    errors,
                )
            },
        ),
        opponent_face_up_security_count_gte: p.opponent_face_up_security_count_gte.as_ref().map(
            |d| {
                compile_dp_constraint(
                    d,
                    &format!("{prefix}.opponent_face_up_security_count_gte"),
                    card_id,
                    errors,
                )
            },
        ),
        effect_flipped_security: p.effect_flipped_security,
        security_was_face_up: p.security_was_face_up,
        self_source_distinct_names_gte: p.self_source_distinct_names_gte,
        event_cause_is_digimon: p.event_cause_is_digimon,
        no_face_up_security_named: p.no_face_up_security_named.as_ref().map(|f| {
            let set_count = [
                f.card_number_is.is_some(),
                f.name_is.is_some(),
                f.color_is.is_some(),
            ]
            .iter()
            .filter(|b| **b)
            .count();
            if set_count != 1 {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.no_face_up_security_named"),
                    message: "exactly one of `card_number_is` / `name_is` / `color_is` must be set"
                        .to_string(),
                });
            }
            CompiledFaceUpSecurityNamed {
                of: compile_player_ref(f.of),
                card_number_is: f.card_number_is.clone(),
                name_is: f.name_is.clone(),
                color_is: f.color_is.map(compile_color),
            }
        }),
        binding_count_eq: p
            .binding_count_eq
            .as_ref()
            .map(|b| (b.binding.clone(), b.n)),
        your_turn: p.your_turn,
        opponents_turn: p.opponents_turn,
        all_turns: p.all_turns,
        can_hatch: p.can_hatch.map(compile_player_ref),
        digimon_attacked_this_turn: p.digimon_attacked_this_turn.map(compile_player_ref),
        digivolved_this_turn: p.digivolved_this_turn.map(compile_player_ref),
        in_phase: p.in_phase.map(compile_turn_phase),
        attack_target_matches: p
            .attack_target_matches
            .as_deref()
            .map(|sub| {
                Box::new(compile_predicate(
                    sub,
                    &format!("{prefix}.attack_target_matches"),
                    card_id,
                    errors,
                ))
            }),
        during_attack: p.during_attack,
        can_gain_memory: p.can_gain_memory,
        in_breeding: p.in_breeding,
        on_field: p.on_field,
        dna_origin: p.dna_origin,
        event_target_kind: p.event_target_kind.map(compile_card_kind),
        event_target_trait_has: p.event_target_trait_has.clone(),
        event_target_trait_contains: p.event_target_trait_contains.clone(),
        event_target_has_digivolution_cards: p.event_target_has_digivolution_cards,
        event_target_stack_size_gte: p.event_target_stack_size_gte,
        event_target_materials_count_lte: p.event_target_materials_count_lte.as_ref().map(|c| {
            compile_dp_constraint(
                c,
                &format!("{prefix}.event_target_materials_count_lte"),
                card_id,
                errors,
            )
        }),
        event_target_level_eq,
        event_target_level_lte,
        event_target_level_gte,
        event_target_dp_eq,
        event_target_dp_lte,
        event_target_dp_gte,
        event_target_name_contains: p.event_target_name_contains.clone(),
        event_target_in_text_contains: p.event_target_in_text_contains.clone(),
        event_target_has_inherited: p.event_target_has_inherited,
        event_target_is_player: p.event_target_is_player,
        event_target_is_source: p.event_target_is_source,
        event_target_was_self: p.event_target_was_self,
        event_target_name_matches_source: p.event_target_name_matches_source,
        attack_target_change_reason: p.attack_target_change_reason.clone(),
        attacker_trait_has: p.attacker_trait_has.clone(),
        event_target_owner: p.event_target_owner.map(compile_player_ref),
        event_add_to_hand_player: p.event_add_to_hand_player.map(compile_player_ref),
        event_winner_owner: p.event_winner_owner.map(compile_player_ref),
        event_winner_trait_has: p.event_winner_trait_has.clone(),
        event_winner_is_source: p.event_winner_is_source,
        event_battle_deleter: p.event_battle_deleter.as_ref().map(|b| {
            Box::new(compile_predicate(
                b,
                &format!("{prefix}.event_battle_deleter"),
                card_id,
                errors,
            ))
        }),
        event_battle_surviving_deleter: p.event_battle_surviving_deleter.as_ref().map(|b| {
            Box::new(compile_predicate(
                b,
                &format!("{prefix}.event_battle_surviving_deleter"),
                card_id,
                errors,
            ))
        }),
        event_discard_player: p.event_discard_player.map(compile_player_ref),
        event_caused_by_own_effect: p.event_caused_by_own_effect,
        event_added_card_any: p.event_added_card_any.as_ref().map(|b| {
            Box::new(compile_predicate(
                b,
                &format!("{prefix}.event_added_card_any"),
                card_id,
                errors,
            ))
        }),
        event_discarded_card_any: p.event_discarded_card_any.as_ref().map(|b| {
            Box::new(compile_predicate(
                b,
                &format!("{prefix}.event_discarded_card_any"),
                card_id,
                errors,
            ))
        }),
        in_event_discarded_cards: p.in_event_discarded_cards,
        played_by_effect: p.played_by_effect,
        event_target_color_any_of: p
            .event_target_color_any_of
            .as_ref()
            .map(|v| v.iter().map(|c| compile_color(*c)).collect()),
        event_permanent_is_source: p.event_permanent_is_source,
        source_deleted_battle_opponent: p.source_deleted_battle_opponent,
        event_host_permanent_is_source: p.event_host_permanent_is_source,
        event_host_is_own_tamer: p.event_host_is_own_tamer,
        event_host_is_own_digimon: p.event_host_is_own_digimon,
        is_event_host: p.is_event_host,
        event_is_effect_initiated: p.event_is_effect_initiated,
        event_card_trait_has: p.event_card_trait_has.clone(),
        event_batch_card_trait_has: p.event_batch_card_trait_has.clone(),
        event_card_face_up_in_security: p.event_card_face_up_in_security,
        event_card_name_contains: p.event_card_name_contains.clone(),
        event_card_name_is: p.event_card_name_is.clone(),
        event_card_kind: p.event_card_kind.map(compile_card_kind),
        event_card_text_contains: p.event_card_text_contains.clone(),
        event_card_in_text_contains: p.event_card_in_text_contains.clone(),
        event_card_level_eq: p.event_card_level_eq,
        event_card_level_gte: p.event_card_level_gte.as_ref().map(|d| {
            compile_dp_constraint(
                d,
                &format!("{prefix}.event_card_level_gte"),
                card_id,
                errors,
            )
        }),
        event_card_color_only: p
            .event_card_color_only
            .as_ref()
            .map(|colors| colors.iter().copied().map(compile_color).collect()),
        event_card_color_has: p
            .event_card_color_has
            .as_ref()
            .map(|colors| colors.iter().copied().map(compile_color).collect()),
        event_card_color_count: p.event_card_color_count,
        event_target_same_level_as_previous: p.event_target_same_level_as_previous,
        event_target_has_same_level_source: p.event_target_has_same_level_source,
        event_target_digivolved_from_kind: p.event_target_digivolved_from_kind.map(compile_card_kind),
        event_cause: p.event_cause.map(compile_event_cause),
        event_played_from_trash: p.event_played_from_trash,
        host_permanent_trait_has: p.host_permanent_trait_has.clone(),
        trashed_source_trait_has: p.trashed_source_trait_has.clone(),
        trashed_source_card_id_is: p.trashed_source_card_id_is.clone(),
        replacement_cause: p.replacement_cause.map(compile_replacement_cause),
        replacement_source_is_opponent: p.replacement_source_is_opponent,
        replacement_subject_is_mine: p.replacement_subject_is_mine,
        would_link_card_trait_any_of: p.would_link_card_trait_any_of.clone(),
        equals: p
            .equals
            .as_ref()
            .map(|v| v.iter().map(compile_binding_compare).collect()),
        not_equals: p
            .not_equals
            .as_ref()
            .map(|v| v.iter().map(compile_binding_compare).collect()),
        binding_exists: p.binding_exists.clone(),
        binding_present: p.binding_present.clone(),
        binding_absent: p.binding_absent.clone(),
        effect_suspended_any_own_digimon: p.effect_suspended_any_own_digimon,
        effect_suspended_any_opponent_digimon: p.effect_suspended_any_opponent_digimon,
        effect_returned_any_card: p.effect_returned_any_card,
        returned_card_matching: p.returned_card_matching.as_ref().map(|b| {
            Box::new(compile_predicate(
                b,
                &format!("{prefix}.returned_card_matching"),
                card_id,
                errors,
            ))
        }),
        effect_trashed_any_hand_card: p.effect_trashed_any_hand_card,
        trashed_hand_card_matching: p.trashed_hand_card_matching.as_ref().map(|b| {
            Box::new(compile_predicate(
                b,
                &format!("{prefix}.trashed_hand_card_matching"),
                card_id,
                errors,
            ))
        }),
        effect_deleted_any_own_digimon: p.effect_deleted_any_own_digimon,
        effect_deleted_any_opponent_digimon: p.effect_deleted_any_opponent_digimon,
        effect_deleted_any_opponent_permanent: p.effect_deleted_any_opponent_permanent,
        effect_trashed_any_source: p.effect_trashed_any_source,
        event_card_use_cost_gte: p.event_card_use_cost_gte,
        digixros_count_gte: p.digixros_count_gte,
        digivolved_from_trash: p.digivolved_from_trash,
        event_target_had_source_matching: p.event_target_had_source_matching.as_ref().map(|b| {
            Box::new(compile_predicate(
                b,
                &format!("{prefix}.event_target_had_source_matching"),
                card_id,
                errors,
            ))
        }),
        event_target_has_keyword: p.event_target_has_keyword.clone(),
        event_cause_card_number_is: p.event_cause_card_number_is.clone(),
        event_target_color_count_gte: p.event_target_color_count_gte,
        event_target_stack_same_level_count_gte: p.event_target_stack_same_level_count_gte,
        played_by_decode: p.played_by_decode,
        attacking_by_execute: p.attacking_by_execute,
        is_face_up_security: p.is_face_up_security,
        effect_deleted_opponent_digimon_dp_gte: p
            .effect_deleted_opponent_digimon_dp_gte
            .as_ref()
            .map(|d| {
                compile_dp_constraint(
                    d,
                    &format!("{prefix}.effect_deleted_opponent_digimon_dp_gte"),
                    card_id,
                    errors,
                )
            }),
        effect_played_any_digimon: p.effect_played_any_digimon,
        effect_digivolved_any_digimon: p.effect_digivolved_any_digimon,
        effect_added_any_card_to_hand: p.effect_added_any_card_to_hand,
        count_lte: p.count_lte.as_ref().map(|c| CompiledCountAggregate {
            filter: Box::new(compile_predicate(
                &c.filter,
                &format!("{prefix}.count_lte.filter"),
                card_id,
                errors,
            )),
            n: compile_dp_constraint(&c.n, &format!("{prefix}.count_lte.n"), card_id, errors),
        }),
        count_gte: p.count_gte.as_ref().map(|c| CompiledCountAggregate {
            filter: Box::new(compile_predicate(
                &c.filter,
                &format!("{prefix}.count_gte.filter"),
                card_id,
                errors,
            )),
            n: compile_dp_constraint(&c.n, &format!("{prefix}.count_gte.n"), card_id, errors),
        }),
        level_sum_gte: p.level_sum_gte.as_ref().map(|c| CompiledCountAggregate {
            filter: Box::new(compile_predicate(
                &c.filter,
                &format!("{prefix}.level_sum_gte.filter"),
                card_id,
                errors,
            )),
            n: compile_dp_constraint(&c.n, &format!("{prefix}.level_sum_gte.n"), card_id, errors),
        }),
        any_permanent: p.any_permanent.as_ref().map(|e| {
            Box::new(CompiledExistential {
                of: compile_player_ref(e.of),
                predicate: compile_predicate(
                    &e.predicate,
                    &format!("{prefix}.any_permanent"),
                    card_id,
                    errors,
                ),
            })
        }),
        any_field_permanent: p.any_field_permanent.as_ref().map(|e| {
            Box::new(CompiledExistential {
                of: compile_player_ref(e.of),
                predicate: compile_predicate(
                    &e.predicate,
                    &format!("{prefix}.any_field_permanent"),
                    card_id,
                    errors,
                ),
            })
        }),
        no_permanent: p.no_permanent.as_ref().map(|e| {
            Box::new(CompiledExistential {
                of: compile_player_ref(e.of),
                predicate: compile_predicate(
                    &e.predicate,
                    &format!("{prefix}.no_permanent"),
                    card_id,
                    errors,
                ),
            })
        }),
        all_permanents: p.all_permanents.as_ref().map(|e| {
            Box::new(CompiledExistential {
                of: compile_player_ref(e.of),
                predicate: compile_predicate(
                    &e.predicate,
                    &format!("{prefix}.all_permanents"),
                    card_id,
                    errors,
                ),
            })
        }),
        all_of: p
            .all_of
            .iter()
            .enumerate()
            .map(|(i, sub)| {
                compile_predicate(sub, &format!("{prefix}.all_of[{i}]"), card_id, errors)
            })
            .collect(),
        any_of: p
            .any_of
            .iter()
            .enumerate()
            .map(|(i, sub)| {
                compile_predicate(sub, &format!("{prefix}.any_of[{i}]"), card_id, errors)
            })
            .collect(),
        none_of: p
            .none_of
            .iter()
            .enumerate()
            .map(|(i, sub)| {
                compile_predicate(sub, &format!("{prefix}.none_of[{i}]"), card_id, errors)
            })
            .collect(),
        not: p.not.as_ref().map(|b| {
            Box::new(compile_predicate(
                b,
                &format!("{prefix}.not"),
                card_id,
                errors,
            ))
        }),
        has_alt_path: p.has_alt_path.clone(),
        cost_target: p.cost_target.as_ref().map(|b| {
            Box::new(compile_predicate(
                b,
                &format!("{prefix}.cost_target"),
                card_id,
                errors,
            ))
        }),
        cost_target_permanent: p.cost_target_permanent.as_ref().map(|b| {
            Box::new(compile_predicate(b, &format!("{prefix}.cost_target_permanent"), card_id, errors))
        }),
        source_is_cost_target_permanent: p.source_is_cost_target_permanent,
        is_cost_target_permanent: p.is_cost_target_permanent,
        source_in_breeding: p.source_in_breeding,
        cost_target_from_hand: p.cost_target_from_hand,
    }
}

fn compile_replacement_cause(
    cause: crate::predicate::ReplacementCauseSpec,
) -> CompiledReplacementCause {
    match cause {
        crate::predicate::ReplacementCauseSpec::Battle => CompiledReplacementCause::Battle,
        crate::predicate::ReplacementCauseSpec::OwnEffect => CompiledReplacementCause::OwnEffect,
        crate::predicate::ReplacementCauseSpec::OpponentEffect => {
            CompiledReplacementCause::OpponentEffect
        }
        crate::predicate::ReplacementCauseSpec::SecurityCheck => {
            CompiledReplacementCause::SecurityCheck
        }
        crate::predicate::ReplacementCauseSpec::Cost => CompiledReplacementCause::Cost,
        crate::predicate::ReplacementCauseSpec::Overclock => CompiledReplacementCause::Overclock,
    }
}

fn compile_event_cause(cause: crate::predicate::EventCauseSpec) -> CompiledEventCause {
    match cause {
        crate::predicate::EventCauseSpec::BattleDeletion => CompiledEventCause::BattleDeletion,
        crate::predicate::EventCauseSpec::EffectDeletion => CompiledEventCause::EffectDeletion,
        crate::predicate::EventCauseSpec::OwnEffect => CompiledEventCause::OwnEffect,
        crate::predicate::EventCauseSpec::OpponentEffect => CompiledEventCause::OpponentEffect,
        crate::predicate::EventCauseSpec::Overclock => CompiledEventCause::Overclock,
        crate::predicate::EventCauseSpec::Return => CompiledEventCause::Return,
        crate::predicate::EventCauseSpec::DeckBottom => CompiledEventCause::DeckBottom,
        crate::predicate::EventCauseSpec::SecurityPlacement => {
            CompiledEventCause::SecurityPlacement
        }
        crate::predicate::EventCauseSpec::SecurityRemoval => CompiledEventCause::SecurityRemoval,
        crate::predicate::EventCauseSpec::Cost => CompiledEventCause::Cost,
        crate::predicate::EventCauseSpec::Rule => CompiledEventCause::Rule,
        crate::predicate::EventCauseSpec::DigiBurst => CompiledEventCause::DigiBurst,
    }
}

fn compile_dp_constraint(
    d: &crate::predicate::DpConstraint,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> CompiledDpConstraint {
    use crate::predicate::DpConstraint as S;
    match d {
        S::Literal(n) => CompiledDpConstraint::Literal(*n),
        S::Formula(f) => CompiledDpConstraint::Formula(compile_formula(f, prefix, card_id, errors)),
    }
}

fn per_with_bucket(
    per: &crate::formula::PerSelector,
    bucket: Option<u32>,
) -> crate::formula::PerSelector {
    match per {
        crate::formula::PerSelector::SharedTrashCount { bucket: inner } => {
            crate::formula::PerSelector::SharedTrashCount {
                bucket: inner.or(bucket),
            }
        }
        other => other.clone(),
    }
}

fn compile_binding_compare(v: &serde_yml::Value) -> CompiledBindingCompare {
    match v {
        serde_yml::Value::String(s) => CompiledBindingCompare::Binding(s.clone()),
        serde_yml::Value::Number(n) => CompiledBindingCompare::Literal(n.as_i64().unwrap_or(0)),
        _ => CompiledBindingCompare::Literal(0),
    }
}

// ── Alt paths ───────────────────────────────────────────────────────

fn compile_alt_path(
    ap: &crate::alt_path::AltPathSpec,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> CompiledAltPath {
    if matches!(ap.kind, crate::alt_path::AltPathKind::CastTimeAssembly) {
        validate_cast_time_assembly_shape(ap, prefix, card_id, errors);
    }
    CompiledAltPath {
        kind: compile_alt_path_kind(ap.kind),
        from: ap.from.as_ref().map(|p| {
            Box::new(compile_predicate(
                p,
                &format!("{prefix}.from"),
                card_id,
                errors,
            ))
        }),
        materials: ap
            .materials
            .iter()
            .enumerate()
            .map(|(i, m)| compile_material(m, &format!("{prefix}.materials[{i}]"), card_id, errors))
            .collect(),
        cost: ap
            .cost
            .as_ref()
            .map(|c| compile_cost(c, &format!("{prefix}.cost"), card_id, errors)),
        stacks_unsuspended: ap.stacks_unsuspended,
        ignore_requirements: ap.ignore_requirements,
        source_treated_as: ap.source_treated_as.clone(),
        extra_cost: ap
            .extra_cost
            .as_ref()
            .map(|v| {
                v.iter()
                    .enumerate()
                    .map(|(i, s)| {
                        compile_step(s, &format!("{prefix}.extra_cost[{i}]"), card_id, errors)
                    })
                    .collect()
            })
            .unwrap_or_default(),
        on_burst_turn_end: ap
            .on_burst_turn_end
            .as_ref()
            .map(|v| {
                v.iter()
                    .enumerate()
                    .map(|(i, s)| {
                        compile_step(
                            s,
                            &format!("{prefix}.on_burst_turn_end[{i}]"),
                            card_id,
                            errors,
                        )
                    })
                    .collect()
            })
            .unwrap_or_default(),
        marker: ap.marker,
        condition: ap.condition.as_ref().map(|p| {
            Box::new(compile_predicate(
                p,
                &format!("{prefix}.condition"),
                card_id,
                errors,
            ))
        }),
        direction: match ap.direction {
            crate::alt_path::AltPathDirection::From => {
                crate::compiled::CompiledAltPathDirection::From
            }
            crate::alt_path::AltPathDirection::Into => {
                crate::compiled::CompiledAltPathDirection::Into
            }
        },
        // Gap 4 (BT18-065) — conditional extra DigiXros material zones.
        extra_material_zones: ap
            .extra_material_zones
            .iter()
            .enumerate()
            .map(|(i, z)| crate::compiled::CompiledConditionalMaterialZone {
                zone: compile_zone(z.zone),
                condition: compile_predicate(
                    &z.while_condition,
                    &format!("{prefix}.extra_material_zones[{i}].while"),
                    card_id,
                    errors,
                ),
            })
            .collect(),
    }
}

/// Shape validation for `kind: cast_time_assembly` (BT15-102 Apocalymon).
/// The path rides the DigiXros transaction substrate, so the compiled shape
/// must stay inside what that substrate implements: at least one material,
/// each with explicit `zones:` drawn from the supported origin set and an
/// explicit `cost_delta:` (the DigiXros default of -1 would silently
/// mis-price the placement). Structure fields that belong to other path
/// kinds (`from`, `marker`, `stacks_unsuspended`, `ignore_requirements`,
/// `direction: into`) are rejected rather than ignored.
fn validate_cast_time_assembly_shape(
    ap: &crate::alt_path::AltPathSpec,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) {
    use crate::predicate::Zone;
    let mut push = |path: String, message: String| {
        errors.push(ValidationError {
            card_id: card_id.to_string(),
            path,
            message,
        });
    };
    if ap.materials.is_empty() {
        push(
            format!("{prefix}.materials"),
            "cast_time_assembly requires at least one material entry".to_string(),
        );
    }
    for (i, m) in ap.materials.iter().enumerate() {
        if m.zones.is_empty() {
            push(
                format!("{prefix}.materials[{i}].zones"),
                "cast_time_assembly materials need explicit zones (e.g. [battle_area, trash])"
                    .to_string(),
            );
        }
        for zone in &m.zones {
            if !matches!(
                zone,
                Zone::Hand | Zone::BattleArea | Zone::Trash | Zone::Security
            ) {
                push(
                    format!("{prefix}.materials[{i}].zones"),
                    format!(
                        "cast_time_assembly zone {zone:?} is not supported yet — the DigiXros \
                         transaction substrate implements hand / battle_area / trash / security origins"
                    ),
                );
            }
        }
        if m.cost_delta.is_none() {
            push(
                format!("{prefix}.materials[{i}].cost_delta"),
                "cast_time_assembly materials require an explicit cost_delta (e.g. -4)".to_string(),
            );
        }
        if m.stack_under {
            push(
                format!("{prefix}.materials[{i}].stack_under"),
                "cast_time_assembly always stacks materials under the played card — omit \
                 stack_under (it is an `assembly`-kind field)"
                    .to_string(),
            );
        }
    }
    if ap.from.is_some() {
        push(
            format!("{prefix}.from"),
            "cast_time_assembly does not take a `from:` filter".to_string(),
        );
    }
    if ap.marker || ap.stacks_unsuspended || ap.ignore_requirements {
        push(
            prefix.to_string(),
            "cast_time_assembly does not support marker / stacks_unsuspended / \
             ignore_requirements"
                .to_string(),
        );
    }
    if matches!(ap.direction, crate::alt_path::AltPathDirection::Into) {
        push(
            format!("{prefix}.direction"),
            "cast_time_assembly is always registered on the played card (direction: from)"
                .to_string(),
        );
    }
}

fn compile_alt_path_kind(k: crate::alt_path::AltPathKind) -> CompiledAltPathKind {
    use crate::alt_path::AltPathKind as S;
    match k {
        S::Digivolve => CompiledAltPathKind::Digivolve,
        S::DnaDigivolve => CompiledAltPathKind::DnaDigivolve,
        S::BlastDnaDigivolve => CompiledAltPathKind::BlastDnaDigivolve,
        S::DigiXros => CompiledAltPathKind::DigiXros,
        S::BurstDigivolve => CompiledAltPathKind::BurstDigivolve,
        S::AppFusion => CompiledAltPathKind::AppFusion,
        S::Assembly => CompiledAltPathKind::Assembly,
        S::ActivatedDigivolve => CompiledAltPathKind::ActivatedDigivolve,
        S::CastTimeAssembly => CompiledAltPathKind::CastTimeAssembly,
    }
}

fn compile_material(
    m: &crate::alt_path::MaterialSpec,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> CompiledMaterial {
    // MaterialSpec has dual filter/inline_filter fields. Prefer the explicit
    // `filter` wrapper if present; otherwise fall through to the inline form.
    let filter_spec = m.filter.as_ref().unwrap_or(&m.inline_filter);
    CompiledMaterial {
        filter: compile_predicate(filter_spec, &format!("{prefix}.filter"), card_id, errors),
        repeat: m.repeat.as_ref().map(compile_repeat),
        distinct_by: m.distinct_by.map(compile_distinct_by),
        zones: m.zones.iter().map(|z| compile_zone(*z)).collect(),
        cost_delta: m.cost_delta,
        stack_under: m.stack_under,
    }
}

fn compile_repeat(r: &crate::alt_path::RepeatSpec) -> CompiledRepeat {
    use crate::alt_path::{RepeatKeyword, RepeatSpec};
    match r {
        RepeatSpec::Keyword(RepeatKeyword::Unbounded) => CompiledRepeat::Unbounded,
        RepeatSpec::Range { min, max } => CompiledRepeat::Range {
            min: *min,
            max: *max,
        },
    }
}

fn compile_cost(
    c: &crate::alt_path::CostSpec,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> CompiledCost {
    use crate::alt_path::{CostSpec, FormulaCost};
    match c {
        CostSpec::Literal(n) => CompiledCost::Literal(*n),
        CostSpec::Formula(FormulaCost { formula }) => {
            CompiledCost::Formula(compile_formula(formula, prefix, card_id, errors))
        }
    }
}

// ── Clauses ─────────────────────────────────────────────────────────

fn compile_clause(
    c: &crate::clause::ClauseSpec,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> CompiledClause {
    use crate::clause::ClauseSpec as C;
    match c {
        C::Triggered(t) => CompiledClause::Triggered(compile_triggered(t, prefix, card_id, errors)),
        C::Declarative(d) => match d.typed_body() {
            Ok(body) => {
                CompiledClause::Declarative(compile_declarative(d, body, prefix, card_id, errors))
            }
            Err(e) => {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: prefix.into(),
                    message: format!("declarative body schema: {e}"),
                });
                // Placeholder — errors is non-empty so compile() will Err.
                CompiledClause::Declarative(CompiledDeclarativeClause::AceOverflow {
                    value: 0,
                    summary: None,
                    summary_key: None,
                })
            }
        },
    }
}

fn compile_triggered(
    t: &crate::clause::TriggeredClause,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> CompiledTriggeredClause {
    use crate::clause::TimingSet;
    let raw_when: Vec<crate::clause::Timing> = match &t.when {
        TimingSet::Single(x) => vec![*x],
        TimingSet::Multi(v) => v.clone(),
    };
    // "[End of All Turns]" on a triggered clause is the end of either
    // player's turn: expand it to the two engine end-of-turn timings (the
    // same shape BT20-084 spells out as `when: [end_of_your_turn,
    // end_of_opponents_turn]`). A `kind: delay` clause keeps it whole
    // (`CompiledTiming::EndOfAllTurns` -> `DelayTrigger::EndOfAllTurns`).
    let when: Vec<CompiledTiming> = raw_when
        .iter()
        .flat_map(|x| match x {
            crate::clause::Timing::EndOfAllTurns => {
                vec![CompiledTiming::EndOfYourTurn, CompiledTiming::EndOfOpponentsTurn]
            }
            other => vec![compile_timing(*other)],
        })
        .collect();
    // Phase 2 Track B — `activation_cost:` is only valid as the FIRST
    // step of a triggered clause body. The lowering on the engine side
    // lifts it onto `EffectBuilder::activation_cost(...)`; mid-body uses
    // would silently no-op at runtime, so reject at compile time.
    for (i, s) in t.process.iter().enumerate() {
        if i == 0 {
            continue;
        }
        if matches!(s, crate::step::StepSpec::ActivationCost(_)) {
            errors.push(ValidationError {
                card_id: card_id.to_string(),
                path: format!("{prefix}.process[{i}]"),
                message:
                    "activation_cost must be the first step of a triggered clause body — it is lifted onto Effect::activation_cost and cannot appear mid-body"
                        .to_string(),
            });
        }
    }
    CompiledTriggeredClause {
        when,
        scope: compile_scope(t.scope),
        active_when: t
            .active_when
            .as_ref()
            .map(|p| compile_predicate(p, &format!("{prefix}.active_when"), card_id, errors)),
        condition: t
            .condition
            .as_ref()
            .map(|p| compile_predicate(p, &format!("{prefix}.condition"), card_id, errors)),
        trigger_if: t
            .trigger_if
            .as_ref()
            .map(|p| compile_predicate(p, &format!("{prefix}.trigger_if"), card_id, errors)),
        timing_conditions: t
            .timing_conditions
            .iter()
            .enumerate()
            .map(|(i, tc)| crate::compiled::CompiledTimingCondition {
                when: compile_timing(tc.when),
                condition: compile_predicate(
                    &tc.condition,
                    &format!("{prefix}.timing_conditions[{i}].condition"),
                    card_id,
                    errors,
                ),
            })
            .collect(),
        optional: t.optional,
        outer_prompt: t.outer_prompt,
        requires_target_to_activate: t.requires_target_to_activate,
        once_per_turn: t.once_per_turn,
        max_per_turn: t.max_per_turn,
        as_option_effect: t.as_option_effect,
        opt_group: t.opt_group.clone(),
        process: t
            .process
            .iter()
            .enumerate()
            .map(|(i, s)| compile_step(s, &format!("{prefix}.process[{i}]"), card_id, errors))
            .collect(),
        summary: t.summary.clone(),
        summary_key: t.summary_key.clone(),
    }
}

fn compile_replacement_process(
    r: &crate::clause::ReplacementBody,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> Vec<CompiledStep> {
    if r.prevent_all_matching && (!r.process.is_empty()
        || !r.cost.as_ref().is_some_and(|cost| cost.delete_self)
        || !matches!(r.outcome, Some(crate::clause::ReplacementOutcome::Prevent))) {
        errors.push(ValidationError {
            card_id: card_id.into(), path: format!("{prefix}.prevent_all_matching"),
            message: "prevent_all_matching requires declarative cost: { delete_self: true } and outcome: prevent; explicit process is unsupported".into(),
        });
    }
    if !r.process.is_empty() {
        let compiled:Vec<_> = r.process.iter().enumerate()
            .map(|(i,s)| compile_step(s,&format!("{prefix}.process[{i}]"),card_id,errors)).collect();
        let value=serde_json::to_value(&compiled).expect("compiled steps serialize");
        fn filters(value:&serde_json::Value,out:&mut Vec<CompiledPredicate>){
            match value {
                serde_json::Value::Object(map)=>{
                    if let Some(body) = map
                        .get("SuspendAndCancelAllMatchingLeaves")
                        .or_else(|| map.get("CancelAllMatchingLeaves"))
                        .or_else(|| map.get("MoveBreedingSelfAndCancelAllMatchingLeaves"))
                    {
                        out.push(serde_json::from_value(body["filter"].clone()).expect("compiled filter"));
                    }
                    if let Some(filter)=map.get("TrashTopSecurityAndCancelReplacement")
                        .or_else(|| map.get("PlacePermanentBottomSecurityAndCancelReplacement"))
                        .and_then(|body|body.get("all_matching")).filter(|filter|!filter.is_null()) {
                        out.push(serde_json::from_value(filter.clone()).expect("compiled filter"));
                    }
                    for value in map.values(){filters(value,out);}
                }
                serde_json::Value::Array(values)=>for value in values {filters(value,out);},
                _=>{}
            }
        }
        let mut profiles=Vec::new();filters(&value,&mut profiles);
        if profiles.windows(2).any(|pair|pair[0]!=pair[1]) {
            errors.push(ValidationError{card_id:card_id.into(),path:format!("{prefix}.process"),message:"one replacement clause must use one plural prevention subject filter".into()});
        }
        return compiled;
    }

    let mut process = Vec::new();

    // Gap 3a — `cost: { trash_own_link_card: true }` synthesizes a single
    // self-contained step that trashes a chosen link card AND cancels the
    // leave. It owns the `outcome: prevent`, so we emit only this step (and
    // suppress the trailing `CancelReplacement` below).
    let trash_own_link_card = r.cost.as_ref().is_some_and(|cost| cost.trash_own_link_card);
    if !trash_own_link_card
        && r.cost
            .as_ref()
            .is_some_and(|cost| !cost.link_card_filter.is_empty())
    {
        errors.push(ValidationError {
            card_id: card_id.into(),
            path: format!("{prefix}.cost.link_card_filter"),
            message: "cost: { link_card_filter } requires trash_own_link_card: true".into(),
        });
    }
    if trash_own_link_card {
        if !matches!(r.outcome, Some(crate::clause::ReplacementOutcome::Prevent)) {
            errors.push(ValidationError {
                card_id: card_id.into(),
                path: format!("{prefix}.cost"),
                message: "cost: { trash_own_link_card } requires outcome: prevent".into(),
            });
        }
        let link_card_filter = r
            .cost
            .as_ref()
            .map(|cost| &cost.link_card_filter)
            .filter(|f| !f.is_empty());
        match link_card_filter {
            Some(f) => process.push(CompiledStep::TrashOwnLinkCardMatchingAndCancelLeave {
                filter: compile_predicate(
                    f,
                    &format!("{prefix}.cost.link_card_filter"),
                    card_id,
                    errors,
                ),
            }),
            None => process.push(CompiledStep::TrashOwnLinkCardAndCancelLeave),
        }
        return process;
    }

    // EX7-048 — `cost: { trash_option_from_own_digivolution_cards: true }` is the
    // carrier-scoped Option-trash sibling of `trash_own_link_card`: a single
    // self-contained step that trashes a chosen Option from the CARRIER's
    // digivolution cards AND cancels the leave (so it owns the `outcome:
    // prevent`). Board-wide protect-OTHERS shape; the leaving subject is a
    // filtered OTHER (or self) own permanent per the clause `active_when`.
    let trash_option_from_own_digivolution_cards = r
        .cost
        .as_ref()
        .is_some_and(|cost| cost.trash_option_from_own_digivolution_cards);
    if trash_option_from_own_digivolution_cards {
        if !matches!(r.outcome, Some(crate::clause::ReplacementOutcome::Prevent)) {
            errors.push(ValidationError {
                card_id: card_id.into(),
                path: format!("{prefix}.cost"),
                message:
                    "cost: { trash_option_from_own_digivolution_cards } requires outcome: prevent"
                        .into(),
            });
        }
        if !r.optional {
            errors.push(ValidationError {
                card_id: card_id.into(),
                path: format!("{prefix}.cost"),
                message: "cost: { trash_option_from_own_digivolution_cards } requires optional: true (\"by trashing … they don't leave\" is a may-pay)"
                    .into(),
            });
        }
        process.push(CompiledStep::TrashOptionFromOwnDigivolutionCardsAndCancelLeave);
        return process;
    }

    // EX11-027 — `cost: { place_link_card_as_bottom_digivolution: true }` is the
    // place-link-as-bottom-source sibling of `trash_own_link_card`: a single
    // self-contained step that places a chosen link card under the carrier AND
    // cancels the leave (so it owns the `outcome: prevent`).
    let place_link_card_as_bottom = r
        .cost
        .as_ref()
        .is_some_and(|cost| cost.place_link_card_as_bottom_digivolution);
    if place_link_card_as_bottom {
        if !matches!(r.outcome, Some(crate::clause::ReplacementOutcome::Prevent)) {
            errors.push(ValidationError {
                card_id: card_id.into(),
                path: format!("{prefix}.cost"),
                message:
                    "cost: { place_link_card_as_bottom_digivolution } requires outcome: prevent"
                        .into(),
            });
        }
        process.push(CompiledStep::PlaceLinkCardAsBottomSourceAndCancelLeave);
        return process;
    }

    // Gap 2 (BT21-062) — `cost: { return_own_sources_to_deck: { filter, count,
    // position } }` lowers to the same shape BT13-075 hand-writes: pick exactly
    // `count` of the LEAVING permanent's own digivolution sources (min == max ==
    // count → pay-in-full; the improved `SelectOwnSources` preflight in
    // lower_replacement.rs gates the accept on ≥ count matching sources so it is
    // not offered when unpayable), return them to deck `position` (firing the
    // Gap-1 `OnDigivolutionCardReturnedToDeckBottom` observer per source), then
    // the trailing `outcome: prevent` handler appends `CancelReplacement`.
    if let Some(ret) = r
        .cost
        .as_ref()
        .and_then(|cost| cost.return_own_sources_to_deck.as_ref())
    {
        if !matches!(r.outcome, Some(crate::clause::ReplacementOutcome::Prevent)) {
            errors.push(ValidationError {
                card_id: card_id.into(),
                path: format!("{prefix}.cost"),
                message: "cost: { return_own_sources_to_deck } requires outcome: prevent".into(),
            });
        }
        if !r.optional {
            errors.push(ValidationError {
                card_id: card_id.into(),
                path: format!("{prefix}.cost"),
                message: "cost: { return_own_sources_to_deck } requires optional: true (\"by returning … it doesn't leave\" is a may-pay)"
                    .into(),
            });
        }
        if ret.count == 0 {
            errors.push(ValidationError {
                card_id: card_id.into(),
                path: format!("{prefix}.cost.return_own_sources_to_deck.count"),
                message: "count must be >= 1".into(),
            });
        }
        process.push(CompiledStep::SelectOwnSources {
            // Scope the picker to the LEAVING permanent's OWN sources. For a
            // leave-field replacement the effect lives on the carrier, so
            // `Source` (= this effect's `source_permanent`) IS the leaving
            // Digimon — exactly BT13-075's hand-written `target: source`.
            target: Some(CompiledBindingRef::Source),
            filter: compile_predicate(
                &ret.filter,
                &format!("{prefix}.cost.return_own_sources_to_deck.filter"),
                card_id,
                errors,
            ),
            // Pay-in-full: exactly `count`.
            min: ret.count,
            max: ret.count,
            bind_as: Some("returned_sources".into()),
            prompt: format!("Return {} digivolution card(s) to the deck", ret.count),
            then: Vec::new(),
        });
        process.push(CompiledStep::ReturnSelectedSourcesToDeck {
            source_refs: "returned_sources".into(),
            position: compile_stack_position(ret.position),
        });
    }

    // BT25-039 — `cost: { delete_self: true }` on a protect-OTHERS leave
    // replacement: delete the CARRIER as the cost, then cancel the parked leave
    // (which prevents the SUBJECT's leave — the framework applies the outcome to
    // the replacement subject, not the carrier). Lowers to a single self-contained
    // `DeleteSelfAndCancelLeave` step (or its explicit all-matching counterpart)
    // — NOT `[DeletePermanent{source},
    // CancelReplacement]`, which the `DelaySelfCancelFlow` recognizer intercepts
    // (that path requires a Delayed-Option source and would no-op for a Digimon
    // carrier). It owns the `outcome: prevent`, so we emit only this step and
    // return (suppress the trailing `CancelReplacement`).
    let delete_self = r.cost.as_ref().is_some_and(|cost| cost.delete_self);
    if delete_self {
        if !matches!(r.outcome, Some(crate::clause::ReplacementOutcome::Prevent)) {
            errors.push(ValidationError {
                card_id: card_id.into(),
                path: format!("{prefix}.cost"),
                message: "cost: { delete_self } requires outcome: prevent".into(),
            });
        }
        if !r.optional {
            errors.push(ValidationError {
                card_id: card_id.into(),
                path: format!("{prefix}.cost"),
                message: "cost: { delete_self } requires optional: true (\"by deleting … they don't leave\" is a may-pay)"
                    .into(),
            });
        }
        process.push(if r.prevent_all_matching {
            CompiledStep::DeleteSelfAndCancelAllMatchingLeaves
        } else { CompiledStep::DeleteSelfAndCancelLeave });
        return process;
    }

    if r.cost.as_ref().is_some_and(|cost| cost.delay_self) {
        process.push(CompiledStep::DeletePermanent {
            target: CompiledBindingRef::Source,
        });
    }

    if let Some(choose) = &r.choose {
        if choose.min != 1 || choose.max != 1 {
            errors.push(ValidationError {
                card_id: card_id.into(),
                path: format!("{prefix}.choose"),
                message: "replacement choose currently supports exactly min: 1, max: 1".into(),
            });
        }

        process.push(CompiledStep::SelectHand {
            of: CompiledPlayerRef::You,
            filter: compile_predicate(
                &choose.card_filter,
                &format!("{prefix}.choose.card_filter"),
                card_id,
                errors,
            ),
            bind_as: Some("chosen".into()),
            prompt: format!("Choose a card for {card_id}"),
            prompt_key: None,
            optional: true,
            cost: false,
            then: Vec::new(),
        });
    }

    for (i, step) in r.then_steps.iter().enumerate() {
        let args = &step.digivolve_without_cost;
        process.push(CompiledStep::EffectInitiatedDigivolve {
            target: compile_binding_ref(&args.target),
            from_hand: compile_binding_ref(&args.card),
            cost: CompiledCostDelta::Free,
            ignore_requirements: true,
            ignore_level: false,
            source_treated_as: None,
        });
        if r.choose.is_none() {
            errors.push(ValidationError {
                card_id: card_id.into(),
                path: format!("{prefix}.then[{i}]"),
                message: "replacement then steps currently require a choose block".into(),
            });
        }
    }

    if matches!(r.outcome, Some(crate::clause::ReplacementOutcome::Prevent)) {
        process.push(CompiledStep::CancelReplacement);
    }

    process
}

fn compile_replacement_trigger(
    r: &crate::clause::ReplacementBody,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> String {
    let trigger = r
        .trigger
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let timing = r
        .timing
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());

    let value = match (trigger, timing) {
        (Some(_), Some(_)) | (None, None) => {
            errors.push(ValidationError {
                card_id: card_id.into(),
                path: prefix.into(),
                message: "replacement requires exactly one of timing or trigger".into(),
            });
            trigger.or(timing).unwrap_or_default()
        }
        (Some(value), None) | (None, Some(value)) => value,
    };

    if !value.is_empty() && !is_known_replacement_timing(value) {
        errors.push(ValidationError {
            card_id: card_id.into(),
            path: format!("{prefix}.timing"),
            message: format!("unknown replacement timing: {value}"),
        });
    }

    value.to_string()
}

fn is_known_replacement_timing(value: &str) -> bool {
    matches!(
        value,
        "when_would_be_deleted"
            | "when_would_leave_battle_area"
            | "when_would_be_returned_to_hand"
            | "when_would_be_returned_to_deck"
            | "when_would_be_trashed"
            | "when_would_be_de_digivolved"
            | "when_would_lose_security"
            | "when_would_draw"
            | "when_would_place_in_security"
            | "when_would_digivolve"
            | "when_would_play"
            | "when_would_link"
    )
}

fn compile_declarative(
    d: &crate::clause::DeclarativeClause,
    body: crate::clause::TypedDeclarativeBody,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> CompiledDeclarativeClause {
    use crate::clause::TypedDeclarativeBody as B;
    let scope = compile_scope(d.scope);
    let active_when = d
        .active_when
        .as_ref()
        .map(|p| compile_predicate(p, &format!("{prefix}.active_when"), card_id, errors));
    let summary = d.summary.clone();
    let summary_key = d.summary_key.clone();

    match body {
        B::Aura(a) => {
            let (dp_modifier, dp_modifier_fn) = split_opt_scalar_formula(
                &a.dp_modifier,
                &format!("{prefix}.dp_modifier"),
                card_id,
                errors,
            );
            let (security_attack, security_attack_fn) = split_opt_scalar_formula(
                &a.security_attack,
                &format!("{prefix}.security_attack"),
                card_id,
                errors,
            );
            CompiledDeclarativeClause::Aura {
                scope,
                active_when,
                target: a
                    .target
                    .as_ref()
                    .map(|target| {
                        compile_predicate(target, &format!("{prefix}.target"), card_id, errors)
                    })
                    .unwrap_or_default(),
                target_player: a.target_player.map(compile_player_ref),
                dp_modifier,
                dp_modifier_fn,
                security_attack,
                security_attack_fn,
                grant_keyword: a.grant_keyword.map(|gk| CompiledGrantKeywordValue {
                    keyword: gk.keyword,
                    value: gk.value,
                }),
                grant_traits: a.grant_traits.clone(),
                modifier: a.modifier,
                modifier_value: a.modifier_value,
                modifier_name: a.modifier_name,
                modifier_colors: a.modifier_colors.map(|cs| cs.into_iter().map(compile_color).collect()),
                source_card_trash_protection: a.source_card_trash_protection.as_ref().map(|p| {
                    compile_predicate(
                        p,
                        &format!("{prefix}.source_card_trash_protection"),
                        card_id,
                        errors,
                    )
                }),
                synth_identity: a.synth_identity.as_ref().map(compile_synth_identity),
                while_condition: a.while_condition.as_ref().map(|p| {
                    compile_predicate(p, &format!("{prefix}.while_condition"), card_id, errors)
                }),
                applies_to_opponent_security_dp: a.applies_to_opponent_security_dp.unwrap_or(false),
                applies_to_own_security_dp: a.applies_to_own_security_dp.unwrap_or(false),
                effect_immunity: a.effect_immunity.map(|imm| CompiledAuraEffectImmunity {
                    source_kind: imm.source_kind.map(compile_effect_source_kind),
                    source_controller: compile_effect_controller(imm.source_controller),
                }),
                modifier_from: a.modifier_from.map(compile_effect_controller),
                dna_material_identity: a.dna_material_identity.as_ref().map(|d| {
                    CompiledDnaMaterialIdentity {
                        for_result: d.for_result.clone(),
                        level: d.level,
                        name: d.name.clone(),
                        result_scope: d.result_scope.map(|scope| match scope {
                            crate::clause::DnaMaterialResultScope::OwnHand => {
                                CompiledDnaMaterialResultScope::OwnHand
                            }
                        }),
                    }
                }),
                summary,
                summary_key,
            }
        }
        B::CostReduction(c) => {
            // A reducer with a `condition` but no trigger flag and no
            // `active_when` lowers to an UNSCOPED field reducer: every play /
            // use by either player gets cheaper while the condition holds.
            // "When this card would be played, if X, reduce the cost by N"
            // needs `when_playing_this: true`. BT25-044 Junomon shipped this
            // way and let the opposing seat use a cost-3 Option for free
            // forever (specialist-league game 245, 2026-11-08).
            if c.condition.is_some()
                && active_when.is_none()
                && !c.when_playing_this
                && !c.when_digivolving_this
                && c.when_any_ally_played.is_none()
                && c.when_any_ally_used.is_none()
                && c.when_any_ally_digivolves_into.is_none()
            {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: prefix.into(),
                    message: "cost_reduction with only a `condition` reduces every card's cost; \
                              set `when_playing_this: true` for \"when this card would be played\", \
                              or scope it with `active_when` / a `when_any_*` trigger"
                        .into(),
                });
            }
            if c.when_any_ally_played.is_some() && c.when_any_ally_used.is_some() {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: prefix.into(),
                    message: "when_any_ally_played (a play) and when_any_ally_used (an Option use) \
                              are mutually exclusive"
                        .into(),
                });
            }
            if c.when_playing_this && c.when_digivolving_this {
                errors.push(ValidationError { card_id: card_id.into(), path: prefix.into(),
                    message: "when_playing_this and when_digivolving_this are mutually exclusive".into() });
            }
            if c.set_cost.is_some()
                && (c.amount.is_some() || c.when_any_ally_digivolves_into.is_some() || c.when_digivolving_this)
            {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: prefix.into(),
                    message: "set_cost cannot combine with an amount or digivolve trigger".into(),
                });
            }
            let (amount, amount_fn) =
                split_opt_scalar_formula(&c.amount, &format!("{prefix}.amount"), card_id, errors);
            CompiledDeclarativeClause::CostReduction {
                set_cost: c.set_cost,
                scope,
                active_when,
                reduction_timing: c.reduction_timing,
                when_playing_this: c.when_playing_this,
                when_digivolving_this: c.when_digivolving_this,
                when_any_ally_played: c.when_any_ally_played.as_ref().map(|p| {
                    compile_predicate(
                        p,
                        &format!("{prefix}.when_any_ally_played"),
                        card_id,
                        errors,
                    )
                }),
                when_any_ally_used: c.when_any_ally_used.as_ref().map(|p| {
                    compile_predicate(
                        p,
                        &format!("{prefix}.when_any_ally_used"),
                        card_id,
                        errors,
                    )
                }),
                when_any_ally_digivolves_into: c.when_any_ally_digivolves_into.as_ref().map(|p| {
                    compile_predicate(
                        p,
                        &format!("{prefix}.when_any_ally_digivolves_into"),
                        card_id,
                        errors,
                    )
                }),
                condition: c
                    .condition
                    .as_ref()
                    .map(|p| compile_predicate(p, &format!("{prefix}.condition"), card_id, errors)),
                optional: c.optional,
                once_per_turn: c.once_per_turn,
                amount,
                amount_fn,
                bonus_condition: c.bonus_condition.as_ref().map(|p| {
                    compile_predicate(p, &format!("{prefix}.bonus_condition"), card_id, errors)
                }),
                bonus_amount: c.bonus_amount.map(i32::from),
                pay_cost: c
                    .pay_cost
                    .as_ref()
                    .map(|v| {
                        v.iter()
                            .enumerate()
                            .map(|(i, s)| {
                                compile_step(s, &format!("{prefix}.pay_cost[{i}]"), card_id, errors)
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                summary,
                summary_key,
            }
        }
        B::Replacement(r) => {
            let trigger = compile_replacement_trigger(&r, prefix, card_id, errors);
            CompiledDeclarativeClause::Replacement {
                scope,
                active_when,
                trigger,
                optional: r.optional,
                once_per_turn: r.once_per_turn,
                process: compile_replacement_process(&r, prefix, card_id, errors),
                summary,
                summary_key,
            }
        }
        B::Partition(p) => CompiledDeclarativeClause::Partition {
            scope,
            active_when,
            sources: p
                .sources
                .iter()
                .enumerate()
                .map(|(i, pr)| {
                    compile_predicate(pr, &format!("{prefix}.sources[{i}]"), card_id, errors)
                })
                .collect(),
            exclude_cause: p.exclude_cause,
            process: p
                .process
                .iter()
                .enumerate()
                .map(|(i, s)| compile_step(s, &format!("{prefix}.process[{i}]"), card_id, errors))
                .collect(),
            summary,
            summary_key,
        },
        B::AceOverflow(a) => CompiledDeclarativeClause::AceOverflow {
            value: a.value,
            summary,
            summary_key,
        },
        B::GrantKeyword(gk) => CompiledDeclarativeClause::GrantKeyword {
            keyword: gk.keyword,
            value: gk.value,
            scope,
            overclock_cost_filter: gk.overclock_cost_filter.as_ref().map(|p| {
                compile_predicate(
                    p,
                    &format!("{prefix}.overclock_cost_filter"),
                    card_id,
                    errors,
                )
            }),
            active_when,
            summary,
            summary_key,
        },
        B::Delay(dl) => {
            if active_when.is_some() && dl.active_when.is_some() {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: format!("{prefix}.delay.active_when"),
                    message: "delay.active_when cannot be combined with clause active_when yet"
                        .into(),
                });
            }
            let delay_active_when = dl.active_when.as_ref().map(|p| {
                compile_predicate(p, &format!("{prefix}.delay.active_when"), card_id, errors)
            });
            CompiledDeclarativeClause::Delay {
                scope,
                active_when: delay_active_when.or(active_when),
                trigger: compile_timing(dl.trigger),
                process: dl
                    .process
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        compile_step(s, &format!("{prefix}.process[{i}]"), card_id, errors)
                    })
                    .collect(),
                main_places_in_battle_area: dl.main_places_in_battle_area,
                summary,
                summary_key,
            }
        }
        B::LinkRequirement(link) => CompiledDeclarativeClause::LinkRequirement {
            scope,
            cost: link.cost,
            filter: compile_predicate(&link.filter, &format!("{prefix}.filter"), card_id, errors),
            summary,
            summary_key,
        },
        B::LinkCondition(link) => CompiledDeclarativeClause::LinkCondition {
            scope,
            cost: link.cost,
            filter: compile_predicate(&link.filter, &format!("{prefix}.filter"), card_id, errors),
            summary,
            summary_key,
        },
        B::UseCostIncrease(u) => CompiledDeclarativeClause::UseCostIncrease {
            scope,
            amount: compile_formula(&u.amount, &format!("{prefix}.amount"), card_id, errors),
            summary,
            summary_key,
        },
        B::Succession(sc) => CompiledDeclarativeClause::Succession {
            scope,
            active_when,
            filter: compile_predicate(&sc.filter, &format!("{prefix}.filter"), card_id, errors),
            all_matching: sc.all_matching,
            summary,
            summary_key,
        },
        B::FloodGate(fg) => CompiledDeclarativeClause::FloodGate {
            scope,
            active_when,
            modifier: fg.modifier,
            target: fg.target.as_ref().map(|target| {
                compile_predicate(target, &format!("{prefix}.target"), card_id, errors)
            }),
            target_player: fg.target_player.map(compile_player_ref),
            expiry: fg.expiry,
            summary,
            summary_key,
        },
        B::AltPathRegistration(ap) => {
            // Reassemble the `registers` IndexMap into a YAML mapping and
            // deserialize as AltPathSpec, then compile it.
            let registers_value = serde_yml::Value::Mapping(
                ap.registers
                    .iter()
                    .map(|(k, v)| (serde_yml::Value::String(k.clone()), v.clone()))
                    .collect(),
            );
            let registers_spec: crate::alt_path::AltPathSpec =
                match serde_yml::from_value(registers_value) {
                    Ok(v) => v,
                    Err(e) => {
                        errors.push(ValidationError {
                            card_id: card_id.into(),
                            path: format!("{prefix}.registers"),
                            message: format!("alt-path registration parse failed: {e}"),
                        });
                        return CompiledDeclarativeClause::AceOverflow {
                            value: 0,
                            summary,
                            summary_key,
                        };
                    }
                };
            let compiled_registers = compile_alt_path(
                &registers_spec,
                &format!("{prefix}.registers"),
                card_id,
                errors,
            );
            CompiledDeclarativeClause::AltPathRegistration {
                scope,
                active_when,
                trigger: compile_timing(ap.trigger),
                applies_to: ap.applies_to.as_ref().map(|p| {
                    compile_predicate(p, &format!("{prefix}.applies_to"), card_id, errors)
                }),
                registers: compiled_registers,
                summary,
                summary_key,
            }
        }
        B::RawRust(r) => CompiledDeclarativeClause::RawRust {
            fn_name: r.fn_name,
            triggers: r.triggers.iter().map(|t| compile_timing(*t)).collect(),
            scope,
            summary,
            summary_key,
        },
    }
}

// ── Steps ───────────────────────────────────────────────────────────

fn compile_binding_ref(b: &crate::step::BindingRef) -> CompiledBindingRef {
    use crate::step::{BindingRef as B, StructuredBindingRef};
    match b {
        B::Named(n) => match n.as_str() {
            "self" => CompiledBindingRef::SelfRef,
            "this" => CompiledBindingRef::Source,
            "carrier" => CompiledBindingRef::Carrier,
            "attack_target" => CompiledBindingRef::AttackTarget,
            "source" => CompiledBindingRef::Source,
            "event_target" => CompiledBindingRef::EventTarget,
            "event_card" => CompiledBindingRef::EventCard,
            _ => CompiledBindingRef::Named(n.clone()),
        },
        B::Structured(StructuredBindingRef {
            permanent,
            binding,
            of_permanent,
            top_of,
            deck_top,
            security_top,
            own_breeding,
            played_carrier,
            ..
        }) => {
            if let Some(p) = played_carrier {
                CompiledBindingRef::PlayedCarrier(p.clone())
            } else if let Some(p) = permanent {
                CompiledBindingRef::Permanent(p.clone())
            } else if let Some(b) = binding {
                CompiledBindingRef::Binding(b.clone())
            } else if let Some(o) = of_permanent {
                CompiledBindingRef::OfPermanent(o.clone())
            } else if let Some(o) = top_of {
                CompiledBindingRef::TopOf(o.clone())
            } else if let Some(p) = deck_top {
                CompiledBindingRef::DeckTop(compile_player_ref(*p))
            } else if let Some(p) = security_top {
                CompiledBindingRef::SecurityTop(compile_player_ref(*p))
            } else if matches!(own_breeding, Some(true)) {
                CompiledBindingRef::OwnBreeding
            } else {
                CompiledBindingRef::Named(String::new())
            }
        }
    }
}

fn compile_effect_source_kind(kind: crate::step::EffectSourceKindSpec) -> CompiledEffectSourceKind {
    match kind {
        crate::step::EffectSourceKindSpec::Digimon => CompiledEffectSourceKind::Digimon,
        crate::step::EffectSourceKindSpec::Tamer => CompiledEffectSourceKind::Tamer,
        crate::step::EffectSourceKindSpec::Option => CompiledEffectSourceKind::Option,
        crate::step::EffectSourceKindSpec::Rule => CompiledEffectSourceKind::Rule,
        crate::step::EffectSourceKindSpec::DigiEgg => CompiledEffectSourceKind::DigiEgg,
    }
}

fn compile_effect_controller(
    controller: crate::step::EffectControllerSpec,
) -> CompiledEffectController {
    match controller {
        crate::step::EffectControllerSpec::Any => CompiledEffectController::Any,
        crate::step::EffectControllerSpec::Opponent => CompiledEffectController::Opponent,
        crate::step::EffectControllerSpec::Own => CompiledEffectController::Own,
    }
}

fn compile_modifier_value(
    v: &crate::formula::FormulaSpec,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> CompiledModifierValue {
    // unify-dsl-scalar-and-comparators: a `Literal` keeps the integer
    // fast-path (`CompiledModifierValue::Literal`); any other formula compiles
    // to `CompiledModifierValue::Formula` — byte-identical to the encoding the
    // retired `ModifierValueSpec::{Literal,Formula}` produced.
    match split_scalar_formula(v, prefix, card_id, errors) {
        Ok(n) => CompiledModifierValue::Literal(n),
        Err(formula) => CompiledModifierValue::Formula(formula),
    }
}

fn compile_modifier_target(
    t: &crate::step::ModifierTarget,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> CompiledModifierTarget {
    use crate::step::ModifierTarget as T;
    match t {
        T::Binding(b) => CompiledModifierTarget::Binding(compile_binding_ref(b)),
        T::Filter(p) => {
            CompiledModifierTarget::Filter(compile_predicate(p, prefix, card_id, errors))
        }
    }
}

/// Compile an `IfStep.condition` — stored as `serde_yml::Value` in the spec —
/// to a `CompiledPredicate`. If the value cannot be deserialized as a
/// `PredicateSpec`, an empty default predicate is returned and an error is
/// recorded.
fn compile_if_condition(
    v: &serde_yml::Value,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> CompiledPredicate {
    match serde_yml::from_value::<crate::predicate::PredicateSpec>(v.clone()) {
        Ok(p) => compile_predicate(&p, prefix, card_id, errors),
        Err(e) => {
            errors.push(ValidationError {
                card_id: card_id.into(),
                path: prefix.into(),
                message: format!("if condition parse failed: {e}"),
            });
            CompiledPredicate::default()
        }
    }
}

/// Lower a collapse §1 explicit `then:` action-tail (`Vec<StepSpec>` →
/// `Vec<CompiledStep>`), pathing each step as `<prefix>.then[i]`. Shared by the
/// field/zone select arms; mirrors the inline lowering of `SelectOwnSources::then`.
fn compile_then_tail(
    then: &[crate::step::StepSpec],
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> Vec<CompiledStep> {
    then.iter()
        .enumerate()
        .map(|(i, s)| compile_step(s, &format!("{prefix}.then[{i}]"), card_id, errors))
        .collect()
}

fn compile_step(
    s: &crate::step::StepSpec,
    prefix: &str,
    card_id: &str,
    errors: &mut Vec<ValidationError>,
) -> CompiledStep {
    use crate::step::StepSpec as S;
    crate::validator::validate_scoped_step_modes(s, prefix, card_id, errors);
    match s {
        S::GainMemory(f) => {
            match split_scalar_formula(f, &format!("{prefix}.gain_memory"), card_id, errors) {
                Ok(n) => CompiledStep::GainMemory(n),
                Err(formula) => CompiledStep::GainMemoryFn { formula },
            }
        }
        S::LoseMemory(f) => {
            match split_scalar_formula(f, &format!("{prefix}.lose_memory"), card_id, errors) {
                Ok(n) => CompiledStep::LoseMemory(n),
                Err(formula) => CompiledStep::LoseMemoryFn { formula },
            }
        }
        S::SetMemory(f) => {
            match split_scalar_formula(f, &format!("{prefix}.set_memory"), card_id, errors) {
                // `set_memory` has no formula compiled variant (literal-only in
                // practice); a formula value would have been rejected before
                // unification. Keep literal fast-path; a non-literal here means
                // the author wrote a formula for set_memory — fold it to the
                // literal 0 fallback only if eval is impossible. In practice
                // `SetMemory` always carried a literal, so `Err` cannot occur
                // for any existing card; route a future formula through the
                // gain/lose fn machinery would require a `SetMemoryFn` variant.
                Ok(n) => CompiledStep::SetMemory(n),
                Err(_) => {
                    errors.push(ValidationError {
                        card_id: card_id.to_string(),
                        path: format!("{prefix}.set_memory"),
                        message:
                            "set_memory accepts only a literal integer (no formula compiled variant)"
                                .to_string(),
                    });
                    CompiledStep::SetMemory(0)
                }
            }
        }

        S::Draw(a) => {
            match split_scalar_formula(&a.count, &format!("{prefix}.draw.count"), card_id, errors) {
                Ok(n) => CompiledStep::Draw {
                    of: compile_player_ref(a.of),
                    count: n.clamp(0, u8::MAX as i32) as u8,
                },
                Err(formula) => CompiledStep::DrawFn {
                    of: compile_player_ref(a.of),
                    formula,
                },
            }
        }
        S::TrashFromTop(a) => {
            let (count_lit, count_fn) = match split_scalar_formula(
                &a.count,
                &format!("{prefix}.trash_from_top.count"),
                card_id,
                errors,
            ) {
                Ok(n) => (n.clamp(0, u8::MAX as i32) as u8, None),
                Err(formula) => (0, Some(Box::new(formula))),
            };
            CompiledStep::TrashFromTop {
                of: compile_player_ref(a.of),
                count: count_lit,
                count_fn,
            }
        }
        S::AddToHandFromDeck(a) => CompiledStep::AddToHandFromDeck {
            of: compile_player_ref(a.of),
            card: compile_binding_ref(&a.card),
        },
        S::AddToHandFromTrash(a) => CompiledStep::AddToHandFromTrash {
            of: compile_player_ref(a.of),
            card: compile_binding_ref(&a.card),
        },
        S::AddToHandFromSecurity(a) => CompiledStep::AddToHandFromSecurity {
            of: compile_player_ref(a.of),
            card: compile_binding_ref(&a.card),
        },
        S::PlaySecurityCard(a) => CompiledStep::PlaySecurityCard {
            of: compile_player_ref(a.of),
            card: compile_binding_ref(&a.card),
            cost_delta: a
                .cost_delta
                .as_ref()
                .map(|c| compile_cost_delta(c, &format!("{prefix}.cost_delta"), card_id, errors)),
            bind_as: a.bind_as.clone(),
        },
        S::TrashSelectedSecurity(a) => CompiledStep::TrashSelectedSecurity {
            of: compile_player_ref(a.of),
            card: compile_binding_ref(&a.card),
        },
        S::ReturnSelectedSecurityToDeck(a) => CompiledStep::ReturnSelectedSecurityToDeck {
            of: compile_player_ref(a.of),
            card: compile_binding_ref(&a.card),
            position: compile_stack_position(a.position),
        },
        S::ReturnTopSecurityToDeck(a) => CompiledStep::ReturnTopSecurityToDeck {
            of: compile_player_ref(a.of),
            position: compile_stack_position(a.position),
        },
        S::AddTopSecurityToHand(a) => CompiledStep::AddTopSecurityToHand {
            of: compile_player_ref(a.of),
        },
        S::AddTopFaceDownSecurityToHand(a) => CompiledStep::AddTopFaceDownSecurityToHand {
            of: compile_player_ref(a.of),
        },
        S::MayAddTopSecurityToHand(a) => CompiledStep::MayAddTopSecurityToHand {
            of: compile_player_ref(a.of),
            cost: a.cost,
        },
        S::AddToHandFromReveal(a) => CompiledStep::AddToHandFromReveal {
            of: compile_player_ref(a.of),
            card: compile_binding_ref(&a.card),
        },
        S::AddThisOptionToHand(_) => CompiledStep::AddThisOptionToHand,
        S::TrashFromHandByIndex(a) => CompiledStep::TrashFromHandByIndex {
            of: compile_player_ref(a.of),
            hand_index: compile_binding_ref(&a.hand_index),
        },
        S::TrashFromReveal(a) => CompiledStep::TrashFromReveal {
            of: compile_player_ref(a.of),
            card: compile_binding_ref(&a.card),
        },
        S::ReturnToDeckFromReveal(a) => CompiledStep::ReturnToDeckFromReveal {
            of: compile_player_ref(a.of),
            card: compile_binding_ref(&a.card),
            position: compile_stack_position(a.position),
        },
        S::ShuffleDeck(a) => CompiledStep::ShuffleDeck {
            of: compile_player_ref(a.of),
        },
        S::ShuffleSecurity(a) => CompiledStep::ShuffleSecurity {
            of: compile_player_ref(a.of),
        },
        S::ShuffleHand(a) => CompiledStep::ShuffleHand {
            of: compile_player_ref(a.of),
        },
        S::ReturnHandListToDeck(a) => CompiledStep::ReturnHandListToDeck {
            of: compile_player_ref(a.of),
            cards: compile_binding_ref(&a.cards),
            to_top: matches!(a.destination, crate::step::DeckDestination::Top),
        },
        S::RevealSecurity(a) => CompiledStep::RevealSecurity { of: compile_player_ref(a.of) },
        S::RevealTopDeck(a) => CompiledStep::RevealTopDeck {
            of: compile_player_ref(a.of),
            count: a.count,
            zone: a.zone.map(compile_zone),
            bind_as: a.bind_as.clone(),
        },
        S::PlaceRemainderOnDeck(a) => CompiledStep::PlaceRemainderOnDeck {
            of: compile_player_ref(a.of),
            position: compile_stack_position(a.position),
        },
        S::RevealSearch(a) => {
            use crate::compiled::{
                CompiledRevealRemainder, CompiledRevealSearchBucket, CompiledRevealSearchDest,
            };
            use crate::step::{RevealRemainder, RevealSearchDest};
            if a.buckets.is_empty() {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.reveal_search.buckets"),
                    message: "reveal_search requires at least one bucket".to_string(),
                });
            }
            CompiledStep::RevealSearch {
                of: compile_player_ref(a.of),
                count: a.count,
                buckets: a
                    .buckets
                    .iter()
                    .enumerate()
                    .map(|(i, b)| CompiledRevealSearchBucket {
                        filter: compile_predicate(
                            &b.filter,
                            &format!("{prefix}.buckets[{i}].filter"),
                            card_id,
                            errors,
                        ),
                        to: match b.to {
                            RevealSearchDest::Hand => CompiledRevealSearchDest::Hand,
                            RevealSearchDest::Trash => CompiledRevealSearchDest::Trash,
                            RevealSearchDest::Deck => CompiledRevealSearchDest::Deck,
                        },
                        max: b.max,
                        optional: b.optional,
                        prompt: b.prompt.clone(),
                    })
                    .collect(),
                remainder: match a.remainder {
                    RevealRemainder::Top => CompiledRevealRemainder::Top,
                    RevealRemainder::Bottom => CompiledRevealRemainder::Bottom,
                    RevealRemainder::Choose => CompiledRevealRemainder::Choose,
                },
            }
        }
        S::ChooseFromReveal(a) => CompiledStep::ChooseFromReveal {
            of: compile_player_ref(a.of),
            filter: compile_predicate(
                &a.filter,
                &format!("{prefix}.choose_from_reveal.filter"),
                card_id,
                errors,
            ),
            destination: compile_reveal_destination(&a.destination),
            bind_as: a.bind_as.clone(),
            prompt: a.prompt.clone(),
            prompt_key: a.prompt_key.clone(),
            optional: a.optional,
        },
        S::OrderRemainder(a) => {
            if a.destinations.is_empty() {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.order_remainder.destinations"),
                    message: "order_remainder requires at least one destination".to_string(),
                });
            }
            if a.destinations.len() > 2 {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.order_remainder.destinations"),
                    message: format!(
                        "order_remainder supports at most 2 destinations (got {}); printed text variants beyond [deck_top, deck_bottom] are not modelled",
                        a.destinations.len()
                    ),
                });
            }
            CompiledStep::OrderRemainder {
                of: compile_player_ref(a.of),
                destinations: a
                    .destinations
                    .iter()
                    .map(|d| compile_remainder_destination(*d))
                    .collect(),
                prompt: a.prompt.clone(),
                prompt_key: a.prompt_key.clone(),
            }
        }

        S::DeletePermanent(a) => CompiledStep::DeletePermanent {
            target: compile_binding_ref(&a.target),
        },
        S::TrashFieldOption(a) => CompiledStep::TrashFieldOption {
            target: compile_binding_ref(&a.target),
        },
        S::PaySourcePrefix(a) => {
            if a.minimum == 0 || a.minimum > i64::MAX as u64 {
                errors.push(ValidationError {
                    card_id: card_id.into(),
                    path: prefix.into(),
                    message: "source-prefix minimum must be in 1..=i64::MAX".into(),
                });
            }
            CompiledStep::PaySourcePrefix {
                host_filter: compile_predicate(&a.host_filter, prefix, card_id, errors),
                minimum: a.minimum,
                optional: a.optional,
            }
        }
        S::DeleteForCostReduction(a) => CompiledStep::DeleteForCostReduction {
            target: compile_binding_ref(&a.target),
            fixed_amount: a.fixed_amount,
        },
        S::DeleteBoundPermanents(a) => CompiledStep::DeleteBoundPermanents {
            binding: a.binding.clone(),
        },
        S::DeletePermanents(a) => CompiledStep::DeletePermanents {
            targets: a.targets.iter().map(compile_binding_ref).collect(),
        },
        S::DeleteAllPermanents(a) => CompiledStep::DeleteAllPermanents {
            over: compile_predicate(&a.over, &format!("{prefix}.over"), card_id, errors),
            selector: a.selector.map(compile_field_selector),
        },
        S::DeleteOnePerOpponentColor(a) => CompiledStep::DeleteOnePerOpponentColor {
            filter: a.filter.as_ref().map(|f| {
                Box::new(compile_predicate(
                    f,
                    &format!("{prefix}.filter"),
                    card_id,
                    errors,
                ))
            }),
            prompt: a.prompt.clone(),
        },
        S::TrashBreedingPermanent(a) => CompiledStep::TrashBreedingPermanent {
            target: compile_binding_ref(&a.target),
        },
        S::PayBreedingDeletion(a) => CompiledStep::PayBreedingDeletion {
            target: compile_binding_ref(&a.target),
        },
        S::ReturnAllToHand(a) => CompiledStep::ReturnAllToHand { over: compile_predicate(&a.over, &format!("{prefix}.over"), card_id, errors), selector: a.selector.map(compile_field_selector) },
        S::ReturnAllToDeck(a) => {
            if !matches!(a.position,crate::step::StackPosition::Top|crate::step::StackPosition::Bottom) {
                errors.push(ValidationError{card_id:card_id.into(),path:format!("{prefix}.position"),message:"simultaneous deck returns require top or bottom".into()});
            }
            CompiledStep::ReturnAllToDeck { over: compile_predicate(&a.over, &format!("{prefix}.over"), card_id, errors), selector: a.selector.map(compile_field_selector), position: compile_stack_position(a.position), include_sources: a.include_sources }
        },
        S::ReturnToHand(a) => CompiledStep::ReturnToHand {
            target: compile_binding_ref(&a.target),
        },
        S::ReturnToDeck(a) => CompiledStep::ReturnToDeck {
            target: compile_binding_ref(&a.target),
            position: compile_stack_position(a.position),
            include_sources: a.include_sources,
        },
        S::Suspend(a) if a.cost => CompiledStep::SuspendAsCost {
            target: compile_binding_ref(&a.target),
        },
        S::Suspend(a) => CompiledStep::Suspend {
            target: compile_binding_ref(&a.target),
        },
        S::SuspendAndCancelAllMatchingLeaves(a) => CompiledStep::SuspendAndCancelAllMatchingLeaves {
            target: compile_binding_ref(&a.target),
            filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
        },
        S::Unsuspend(a) => CompiledStep::Unsuspend {
            target: compile_binding_ref(&a.target),
        },
        S::DeDigivolve(a) => {
            let (amount_lit, amount_fn) =
                split_opt_scalar_formula(&a.amount, &format!("{prefix}.amount"), card_id, errors);
            CompiledStep::DeDigivolve {
                target: compile_binding_ref(&a.target),
                amount: amount_lit.map(|n| n.max(0) as u8),
                amount_fn,
                stop_at_level: a.stop_at_level.or(Some(3)),
                declared: a.declared,
            }
        }
        S::PlaceOnSecurity(a) => {
            use crate::step::{
                SecurityReplacementDisposition as D, SecuritySelfMarker, SecuritySource,
                StackPosition,
            };
            let position = compile_stack_position(a.position);
            let is_permanent = matches!(a.source, SecuritySource::Permanent { .. });
            if !matches!(a.disposition, D::None) && !is_permanent {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.place_on_security.disposition"),
                    message: "a replacement disposition (cancel/handle/observed) requires source: permanent".to_string(),
                });
            }
            if a.include_sources && !matches!(a.disposition, D::Observed) {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.place_on_security.include_sources"),
                    message: "include_sources is only valid with disposition: observed".to_string(),
                });
            }
            if a.bind_placed_as.is_some() && !(is_permanent && matches!(a.disposition, D::None)) {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.place_on_security"),
                    message: "bind_placed_as requires source: permanent with no disposition"
                        .to_string(),
                });
            }
            if a.to_owner && !(is_permanent && matches!(a.disposition, D::None | D::Cancel)) {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.place_on_security"),
                    message: "to_owner requires source: permanent with disposition none or cancel"
                        .to_string(),
                });
            }
            match &a.source {
                SecuritySource::Card { card } => CompiledStep::PlaceOnSecurity {
                    of: compile_player_ref(a.of),
                    source: compile_binding_ref(card),
                    position,
                    face_up: a.face_up,
                },
                SecuritySource::Marker(SecuritySelfMarker::SelfPermanent) => {
                    CompiledStep::PlaceSelfAtSecurity {
                        position,
                        face_up: a.face_up,
                    }
                }
                SecuritySource::Marker(SecuritySelfMarker::SelfOption) => {
                    CompiledStep::PlaceSelfOptionAtSecurity {
                        position,
                        face_up: a.face_up,
                    }
                }
                SecuritySource::Permanent { permanent } => {
                    let of = compile_player_ref(a.of);
                    let target = compile_binding_ref(permanent);
                    match a.disposition {
                        D::None => CompiledStep::PlacePermanentOnSecurity {
                            of,
                            target,
                            position,
                            face_up: a.face_up,
                            to_owner: a.to_owner,
                            bind_placed_as: a.bind_placed_as.clone(),
                            result_receipt: None,
                        },
                        D::Handle => CompiledStep::PlacePermanentOnSecurityAndHandleReplacement {
                            of,
                            target,
                            position,
                            face_up: a.face_up,
                        },
                        D::Cancel => {
                            if a.position != StackPosition::Bottom {
                                errors.push(ValidationError {
                                    card_id: card_id.to_string(),
                                    path: format!("{prefix}.place_on_security.position"),
                                    message: "disposition: cancel requires position: bottom (the engine cancel-via-security tuck is bottom-only)".to_string(),
                                });
                            }
                            CompiledStep::PlacePermanentBottomSecurityAndCancelReplacement {
                                of,
                                target,
                                to_owner: a.to_owner,
                                face_up: a.face_up,
                                all_matching: a.all_matching.as_ref().map(|f| {
                                    compile_predicate(
                                        f,
                                        &format!("{prefix}.place_on_security.all_matching"),
                                        card_id,
                                        errors,
                                    )
                                }),
                            }
                        }
                        D::Observed => CompiledStep::PlacePermanentOnSecurityObserved {
                            of,
                            target,
                            position,
                            face_up: a.face_up,
                            include_sources: a.include_sources,
                        },
                    }
                }
            }
        }
        S::PlayToken(a) => CompiledStep::PlayToken {
            controller: compile_player_ref(a.controller),
            token_name: a.token_name.clone(),
            bind_as: a.bind_as.clone(),
        },
        S::PlaceAsBottomSource(a) => CompiledStep::PlaceAsBottomSource {
            source: compile_binding_ref(&a.source),
            target: compile_binding_ref(&a.target),
            face_down: a.face_down,
            bind_placed_as: a.bind_placed_as.clone(),
        },
        S::PlaceDeckTopUnder(a) => CompiledStep::PlaceDeckTopUnder {
            of: compile_player_ref(a.of),
            count: a.count,
            target: compile_binding_ref(&a.target),
            face_down: a.face_down,
        },
        S::PlaceAsTopSource(a) => CompiledStep::PlaceAsTopSource {
            source: compile_binding_ref(&a.source),
            target: compile_binding_ref(&a.target),
            face_down: a.face_down,
            bind_placed_as: a.bind_placed_as.clone(),
        },
        S::PlaceTopSourceAsBottom(a) => CompiledStep::PlaceTopSourceAsBottom {
            target: compile_binding_ref(&a.target),
        },
        S::TrashTopSource(a) => CompiledStep::TrashTopSource {
            target: compile_binding_ref(&a.target),
        },
        S::TrashBottomSources(a) => CompiledStep::TrashBottomSources {
            target: compile_binding_ref(&a.target),
            count: a.count,
            bind_trashed_as: a.bind_trashed_as.clone(),
            filter: a.filter.as_ref().map(|f| {
                compile_predicate(
                    f,
                    &format!("{prefix}.trash_bottom_sources.filter"),
                    card_id,
                    errors,
                )
            }),
        },
        S::TrashAllSources(a) => CompiledStep::TrashAllSources {
            target: compile_binding_ref(&a.target),
        },
        S::TrashBottomFaceDownSourceUnderTamer(a) => {
            CompiledStep::TrashBottomFaceDownSourceUnderTamer {
                of: compile_player_ref(a.of),
                optional: a.optional,
                continue_on_decline: a.continue_on_decline,
                bind_as: a.bind_as.clone(),
            }
        }
        S::TrashBottomFaceDownSourcesUnderTamers(a) => {
            CompiledStep::TrashBottomFaceDownSourcesUnderTamers {
                of: compile_player_ref(a.of),
                count: a.count,
            }
        }
        S::TrashLinkCardOfOwnDigimon(a) => CompiledStep::TrashLinkCardOfOwnDigimon {
            of: compile_player_ref(a.of),
            optional: a.optional,
        },
        S::TrashOptionFromOwnStacks(a) => CompiledStep::TrashOptionFromOwnStacks {
            of: compile_player_ref(a.of),
            optional: a.optional,
        },
        S::TrashSelectedSourcesAsCost(a) => CompiledStep::TrashSelectedSourcesAsCost {
            source_refs: a.source_refs.clone(),
            min_count: a.min_count,
            is_digi_burst: false,
        },
        S::TrashSelectedSources(a) => CompiledStep::TrashSelectedSources {
            source_refs: a.source_refs.clone(),
        },
        S::TrashSelectedMaterials(a) => CompiledStep::TrashSelectedMaterials {
            target: compile_binding_ref(&a.target),
            cards: compile_binding_ref(&a.cards),
        },
        S::PlaceSelectedCardUnderTamer(a) => CompiledStep::PlaceSelectedCardUnderTamer {
            card: compile_binding_ref(&a.card),
            tamer: compile_binding_ref(&a.tamer),
            face_down: a.face_down,
            bind_as: a.bind_as.clone(),
        },
        S::MoveSelfOptionUnderPermanent(a) => CompiledStep::MoveSelfOptionUnderPermanent {
            target: compile_binding_ref(&a.target),
            face_down: a.face_down,
        },
        S::PlaceSelfUnderPermanent(a) => CompiledStep::PlaceSelfUnderPermanent {
            target: compile_binding_ref(&a.target),
            face_down: a.face_down,
        },
        S::PlaceSelectedSourcesUnderTamer(a) => CompiledStep::PlaceSelectedSourcesUnderTamer {
            source_refs: a.source_refs.clone(),
            tamer: compile_binding_ref(&a.tamer),
            bind_count_as: a.bind_count_as.clone(),
        },
        S::MoveMatchingSourcesUnderTamer(a) => CompiledStep::MoveMatchingSourcesUnderTamer {
            from: compile_binding_ref(&a.from),
            tamer: compile_binding_ref(&a.tamer),
            filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
            bind_count_as: a.bind_count_as.clone(),
        },
        S::TrashTopStackedSources(a) => CompiledStep::TrashTopStackedSources {
            target: compile_binding_ref(&a.target),
            count: compile_formula(&a.count, &format!("{prefix}.count"), card_id, errors),
            include_top_card: a.include_top_card,
        },
        S::ReturnSelectedSourcesToHand(a) => CompiledStep::ReturnSelectedSourcesToHand {
            source_refs: a.source_refs.clone(),
        },
        S::ReturnSelectedSourcesToDeck(a) => CompiledStep::ReturnSelectedSourcesToDeck {
            source_refs: a.source_refs.clone(),
            position: compile_stack_position(a.position),
        },
        S::ReturnAllSourcesToDeck(a) => CompiledStep::ReturnAllSourcesToDeck {
            target: compile_binding_ref(&a.target),
            position: compile_stack_position(a.position),
        },
        S::BindPermanentProperty(a) => CompiledStep::BindPermanentProperty {
            from: compile_binding_ref(&a.from),
            property: match a.property {
                crate::step::PermanentProperty::ColorCount => crate::compiled::CompiledPermanentProperty::ColorCount,
                crate::step::PermanentProperty::Level => {
                    crate::compiled::CompiledPermanentProperty::Level
                }
            },
            bind_as: a.bind_as.clone(),
        },
        S::Hatch(a) => CompiledStep::Hatch {
            of: compile_player_ref(a.of),
        },
        S::MoveFromBreeding(a) => CompiledStep::MoveFromBreeding {
            of: compile_player_ref(a.of),
            bind_as: a.bind_as.clone(),
        },

        // PlayFromHand, PlayFromTrash, PlayFromTrashFree all use PlayFromHandArgs
        // (with hand_index field), but the compiled variants use different field
        // names for trash steps.
        //
        // PUPPETS-G030: `suppress_on_play` is honored ONLY by
        // `play_from_trash_free`. Reject it on the other play steps so an
        // author cannot silently expect a no-op flag to take effect.
        S::PlayFromHand(a) => {
            if a.suppress_on_play {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.play_from_hand.suppress_on_play"),
                    message: "suppress_on_play is only supported on play_from_trash_free"
                        .to_string(),
                });
            }
            CompiledStep::PlayFromHand {
                of: compile_player_ref(a.of),
                hand_index: compile_binding_ref(&a.hand_index),
                cost_delta: a
                    .cost_delta
                    .as_ref()
                    .map(|c| compile_cost_delta(c, prefix, card_id, errors)),
                bind_as: a.bind_as.clone(),
            }
        }
        S::PlayToBreedingFromHand(a) => CompiledStep::PlayToBreedingFromHand {
            of: compile_player_ref(a.of),
            hand_index: compile_binding_ref(&a.hand_index),
        },
        S::PlayToBreedingFromTrash(a) => CompiledStep::PlayToBreedingFromTrash {
            of: compile_player_ref(a.of),
            trash_index: compile_binding_ref(&a.trash_index),
        },
        S::PlayFromHandFree(a) => CompiledStep::PlayFromHandFree {
            of: compile_player_ref(a.of),
            hand_index: compile_binding_ref(&a.hand_index),
            bind_as: a.bind_as.clone(),
            suspended: a.suspended,
        },
        S::UseOptionFromHand(a) => CompiledStep::UseOptionFromHand {
            of: compile_player_ref(a.of),
            filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
            use_cost_lte_opponent_memory: a.use_cost_lte_opponent_memory,
            optional: a.optional,
            prompt: a.prompt.clone(),
        },
        S::UseOptionFromTrash(a) => CompiledStep::UseOptionFromTrash {
            of: compile_player_ref(a.of),
            filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
            cost_delta: a
                .cost
                .as_ref()
                .map(|c| compile_cost_delta(c, prefix, card_id, errors)),
            optional: a.optional,
            prompt: a.prompt.clone(),
        },
        S::UseOptionFromRevealed(a) => CompiledStep::UseOptionFromRevealed {
            of: compile_player_ref(a.of),
            card: compile_binding_ref(&a.card),
            cost_delta: a
                .cost
                .as_ref()
                .map(|c| compile_cost_delta(c, prefix, card_id, errors)),
        },
        S::UseOptionFromSources(a) => CompiledStep::UseOptionFromSources {
            of: compile_player_ref(a.of),
            card: compile_binding_ref(&a.card),
            cost_delta: a
                .cost
                .as_ref()
                .map(|c| compile_cost_delta(c, prefix, card_id, errors)),
        },
        S::UseOptionBound(a) => CompiledStep::UseOptionBound {
            binding: a.binding.clone(),
            cost_delta: a
                .cost
                .as_ref()
                .map(|c| compile_cost_delta(c, prefix, card_id, errors)),
        },
        S::PlayOrUseFromHand(a) => CompiledStep::PlayOrUseFromHand {
            of: compile_player_ref(a.of),
            hand_index: compile_binding_ref(&a.hand_index),
            cost_delta: a
                .cost_delta
                .as_ref()
                .map(|c| compile_cost_delta(c, prefix, card_id, errors)),
        },
        S::PlayOrUseFromSources(a) => CompiledStep::PlayOrUseFromSources {
            of: compile_player_ref(a.of),
            card: compile_binding_ref(&a.card),
            cost_delta: a
                .cost
                .as_ref()
                .map(|c| compile_cost_delta(c, prefix, card_id, errors)),
        },
        S::PlayFromRevealedFree(a) => CompiledStep::PlayFromRevealedFree {
            of: compile_player_ref(a.of),
            card: compile_binding_ref(&a.card),
            bind_as: a.bind_as.clone(),
            cost_delta: a
                .cost_delta
                .as_ref()
                .map(|c| compile_cost_delta(c, prefix, card_id, errors)),
        },
        // PlayFromTrash reuses PlayFromHandArgs but the compiled form uses `trash_index`
        S::PlayFromTrash(a) => {
            if a.suppress_on_play {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.play_from_trash.suppress_on_play"),
                    message: "suppress_on_play is only supported on play_from_trash_free"
                        .to_string(),
                });
            }
            // `bind_as` is threaded only for `play_from_hand` (and the *_free
            // play verbs that already carry it). Reject rather than silently
            // dropping the binding (suppress_on_play precedent).
            if a.bind_as.is_some() {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.play_from_trash.bind_as"),
                    message: "bind_as is not supported on play_from_trash (only play_from_hand / play_from_hand_free thread it)"
                        .to_string(),
                });
            }
            CompiledStep::PlayFromTrash {
                of: compile_player_ref(a.of),
                trash_index: compile_binding_ref(&a.hand_index),
                cost_delta: a
                    .cost_delta
                    .as_ref()
                    .map(|c| compile_cost_delta(c, prefix, card_id, errors)),
            }
        }
        S::PlayFromTrashFree(a) => {
            if a.bind_as.is_some() {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.play_from_trash_free.bind_as"),
                    message: "bind_as is not supported on play_from_trash_free (only play_from_hand / play_from_hand_free thread it)"
                        .to_string(),
                });
            }
            CompiledStep::PlayFromTrashFree {
                of: compile_player_ref(a.of),
                trash_index: compile_binding_ref(&a.hand_index),
                suppress_on_play: a.suppress_on_play,
                suspended: a.suspended,
            }
        }
        S::PlayUnionBoundFree(a) => CompiledStep::PlayUnionBoundFree {
            binding: a.binding.clone(),
            bind_as: a.bind_as.clone(),
            suppress_on_play: a.suppress_on_play,
            cost_delta: a
                .cost_delta
                .as_ref()
                .map(|c| compile_cost_delta(c, prefix, card_id, errors)),
        },
        S::TrashUnionBound(a) => CompiledStep::TrashUnionBound {
            binding: a.binding.clone(),
        },
        S::ReturnUnionBoundToDeck(a) => CompiledStep::ReturnUnionBoundToDeck {
            binding: a.binding.clone(),
            position: compile_stack_position(a.position),
        },
        S::PlayFromSecurity(a) => {
            if a.after_battle {
                CompiledStep::PlayFromSecurityAfterBattle
            } else {
                CompiledStep::PlayFromSecurity
            }
        }
        S::PlayFromMaterials(a) => CompiledStep::PlayFromMaterials {
            suspended: a.suspended,
            target: compile_binding_ref(&a.target),
            source_index: compile_binding_ref(&a.source_index),
            cost_delta: a
                .cost_delta
                .as_ref()
                .map(|c| compile_cost_delta(c, prefix, card_id, errors)),
            suppress_on_play: a.suppress_on_play,
            bind_as: a.bind_as.clone(),
        },
        S::PlaySelectedSourcesFree(a) => CompiledStep::PlaySelectedSourcesFree {
            source_refs: a.source_refs.clone(),
        },
        S::PlayUnderTamerSource(a) => CompiledStep::PlayUnderTamerSource {
            source_refs: a.source_refs.clone(),
            cost_delta: a
                .cost_delta
                .as_ref()
                .map(|c| compile_cost_delta(c, prefix, card_id, errors)),
            bind_as: a.bind_as.clone(),
        },
        S::EffectInitiatedDigivolve(a) => CompiledStep::EffectInitiatedDigivolve {
            target: compile_binding_ref(&a.target),
            from_hand: match a.source.as_ref().or(a.from_hand.as_ref()) {
                Some(source) => compile_binding_ref(source),
                None => {
                    errors.push(ValidationError {
                        card_id: card_id.to_string(),
                        path: format!("{prefix}.effect_initiated_digivolve"),
                        message: "effect_initiated_digivolve requires source or from_hand"
                            .to_string(),
                    });
                    CompiledBindingRef::SelfRef
                }
            },
            cost: compile_cost_delta(&a.cost, prefix, card_id, errors),
            ignore_requirements: a.ignore_requirements,
            ignore_level: {
                if a.ignore_level && a.ignore_requirements {
                    errors.push(ValidationError {
                        card_id: card_id.to_string(),
                        path: format!("{prefix}.effect_initiated_digivolve"),
                        message: "effect_initiated_digivolve: ignore_level and ignore_requirements are mutually exclusive (ignore_requirements already waives level)"
                            .to_string(),
                    });
                }
                a.ignore_level
            },
            source_treated_as: a.source_treated_as.clone(),
        },
        S::AppFuse(a) => CompiledStep::AppFuse {
            from_zone: match a.from {
                crate::step::AppFuseZone::Hand => crate::compiled::CompiledAppFuseZone::Hand,
                crate::step::AppFuseZone::Trash => crate::compiled::CompiledAppFuseZone::Trash,
            },
            result_filter: a.result_filter.as_ref().map(|p| {
                compile_predicate(
                    p,
                    &format!("{prefix}.app_fuse.result_filter"),
                    card_id,
                    errors,
                )
            }),
            optional: a.optional,
            bind_as: a.bind_as.clone(),
        },
        S::EffectInitiatedDnaDigivolve(a) => CompiledStep::EffectInitiatedDnaDigivolve {
            target_a: compile_binding_ref(&a.target_a),
            target_b: compile_binding_ref(&a.target_b),
            from_hand: compile_binding_ref(&a.from_hand),
            cost: compile_cost_delta(&a.cost, prefix, card_id, errors),
            ignore_requirements: a.ignore_requirements,
            bind_as: a.bind_as.clone(),
        },
        S::EffectInitiatedDnaDigivolveHandPartner(a) => {
            CompiledStep::EffectInitiatedDnaDigivolveHandPartner {
                target: compile_binding_ref(&a.target),
                hand_partner: compile_binding_ref(&a.hand_partner),
                from_hand: compile_binding_ref(&a.from_hand),
                cost: compile_cost_delta(&a.cost, prefix, card_id, errors),
                ignore_requirements: a.ignore_requirements,
            }
        }
        S::EffectInitiatedDnaDigivolveTrashPartner(a) => {
            CompiledStep::EffectInitiatedDnaDigivolveTrashPartner {
                target: compile_binding_ref(&a.target),
                trash_partner: compile_binding_ref(&a.trash_partner),
                from_hand: compile_binding_ref(&a.from_hand),
                cost: compile_cost_delta(&a.cost, prefix, card_id, errors),
                ignore_requirements: a.ignore_requirements,
            }
        }

        S::TrashTopSecurity(a) => {
            if a.count.is_some() && a.leave.is_some() {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.trash_top_security"),
                    message: "trash_top_security: `count` and `leave` are mutually exclusive \
                              (specify one or the other)"
                        .to_string(),
                });
            }
            CompiledStep::TrashTopSecurity {
                of: compile_player_ref(a.of),
                count: a
                    .count
                    .as_ref()
                    .map(|f| compile_formula(f, &format!("{prefix}.count"), card_id, errors)),
                leave: a
                    .leave
                    .as_ref()
                    .map(|f| compile_formula(f, &format!("{prefix}.leave"), card_id, errors)),
                bind_count_as: a.bind_count_as.clone(),
            }
        }
        S::TrashBottomSecurity(a) => CompiledStep::TrashBottomSecurity {
            of: compile_player_ref(a.of),
        },
        S::AddBottomSecurityToHand(a) => CompiledStep::AddBottomSecurityToHand {
            of: compile_player_ref(a.of),
        },
        S::TrashTopSecurityAndCancelReplacement(a) => {
            CompiledStep::TrashTopSecurityAndCancelReplacement {
                of: compile_player_ref(a.of),
                all_matching: a.all_matching.as_ref().map(|filter| {
                    compile_predicate(filter, &format!("{prefix}.all_matching"), card_id, errors)
                }),
            }
        }
        S::BounceSelf(_) => CompiledStep::BounceSelf,
        S::SecurityPlaceStackedCard(a) => {
            if a.source.is_none() && a.source_index_from_top.is_none() {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.security_place_stacked_card"),
                    message: "security_place_stacked_card requires source or source_index_from_top"
                        .to_string(),
                });
            }
            CompiledStep::SecurityPlaceStackedCard {
                bind_success_as: a.bind_success_as.clone(),
                to_owner: a.to_owner,
                carrier: compile_binding_ref(&a.carrier),
                source: a.source.as_ref().map(compile_binding_ref),
                source_index_from_top: a.source_index_from_top,
                of: compile_player_ref(a.of),
                position: compile_stack_position(a.position),
                face_up: a.face.is_up(),
            }
        }
        S::SecurityPlaceTopStackedCard(a) => CompiledStep::SecurityPlaceTopStackedCard {
            bind_success_as: a.bind_success_as.clone(),
            to_owner: a.to_owner,
            carrier: compile_binding_ref(&a.carrier),
            of: compile_player_ref(a.of),
            position: compile_stack_position(a.position),
            face_up: a.face.is_up(),
        },
        S::SecurityPlaceTopCard(a) => CompiledStep::SecurityPlaceTopCard {
            bind_success_as: a.bind_success_as.clone(),
            to_owner: a.to_owner,
            carrier: compile_binding_ref(&a.carrier),
            of: compile_player_ref(a.of),
            position: compile_stack_position(a.position),
            face_up: a.face.is_up(),
        },
        S::ReturnAllTrashToDeckBottom(a) => CompiledStep::ReturnAllTrashToDeckBottom {
            of: compile_player_ref(a.of),
        },
        S::ReturnTrashListToDeckBottom(a) => CompiledStep::ReturnTrashListToDeckBottom {
            of: compile_player_ref(a.of),
            cards: compile_binding_ref(&a.cards),
            to_top: matches!(a.destination, crate::step::DeckDestination::Top),
        },
        S::MoveTrashCardToDeckTop(a) => CompiledStep::MoveTrashCardToDeckTop {
            of: compile_player_ref(a.of),
            card: compile_binding_ref(&a.card),
        },
        S::TrashTopNDigivolutionCardsOfEach(a) => CompiledStep::TrashTopNDigivolutionCardsOfEach {
            of: compile_player_ref(a.of),
            n: compile_formula(&a.n, &format!("{prefix}.n"), card_id, errors),
        },
        S::TrashOpponentHandToCount(a) => CompiledStep::TrashOpponentHandToCount {
            opponent: compile_player_ref(a.opponent),
            target_count: compile_formula(
                &a.target_count,
                &format!("{prefix}.target_count"),
                card_id,
                errors,
            ),
            bind_count_as: a.bind_count_as.clone(),
        },
        S::SearchOwnSecurityStack(a) => CompiledStep::SearchOwnSecurityStack {
            filter: Box::new(compile_predicate(
                &a.filter,
                &format!("{prefix}.filter"),
                card_id,
                errors,
            )),
            prompt: a.prompt.clone(),
            bind_as: a.bind_as.clone(),
            optional: a.optional,
            on_select: a
                .on_select
                .iter()
                .enumerate()
                .map(|(i, s)| compile_step(s, &format!("{prefix}.on_select[{i}]"), card_id, errors))
                .collect(),
            on_no_match: a.on_no_match.as_ref().map(|steps| {
                steps
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        compile_step(s, &format!("{prefix}.on_no_match[{i}]"), card_id, errors)
                    })
                    .collect()
            }),
        },
        S::Recover(a) => {
            let count = match &a.count {
                crate::formula::FormulaSpec::Literal(n) => (*n).clamp(0, u8::MAX as i32) as u8,
                _ => {
                    errors.push(ValidationError {
                        card_id: card_id.to_string(),
                        path: format!("{prefix}.recover.count"),
                        message: "recover count must be a literal integer (no formula variant)"
                            .to_string(),
                    });
                    0
                }
            };
            CompiledStep::Recover {
                of: compile_player_ref(a.of),
                count,
            }
        }
        S::MarkSecurityFaceUp(a) => CompiledStep::MarkSecurityFaceUp {
            of: compile_player_ref(a.of),
            card: compile_binding_ref(&a.card),
        },
        S::FlipSecurityFaceUp(a) => CompiledStep::FlipSecurityFaceUp {
            of: compile_player_ref(a.of),
        },
        S::FlipTopFaceUpSecurityFaceDown(a) => CompiledStep::FlipTopFaceUpSecurityFaceDown {
            of: compile_player_ref(a.of),
        },
        S::FlipTopFaceUpSecurityFaceDownAndCancelReplacement(a) => {
            CompiledStep::FlipTopFaceUpSecurityFaceDownAndCancelReplacement {
                of: compile_player_ref(a.of),
            }
        }
        S::ReturnSelectedMaterialsToDeck(a) => CompiledStep::ReturnSelectedMaterialsToDeck {
            target: compile_binding_ref(&a.target),
            cards: compile_binding_ref(&a.cards),
            position: compile_stack_position(a.position),
        },
        S::PlaySelfFromHand(a) => CompiledStep::PlaySelfFromHand {
            cost_delta: a
                .cost_delta
                .as_ref()
                .map(|c| compile_cost_delta(c, &format!("{prefix}.cost_delta"), card_id, errors)),
            bind_as: a.bind_as.clone(),
        },
        S::CancelAllMatchingLeaves(a) => CompiledStep::CancelAllMatchingLeaves {
            filter: compile_predicate(
                &a.filter,
                &format!("{prefix}.cancel_all_matching_leaves.filter"),
                card_id,
                errors,
            ),
        },
        S::ReturnSelfFromTrashToDeck(a) => CompiledStep::ReturnSelfFromTrashToDeck {
            position: compile_stack_position(a.position),
        },
        S::TrashSelfFromSecurityAndCancelReplacement(_) => {
            CompiledStep::TrashSelfFromSecurityAndCancelReplacement
        }
        S::TrashBreedingSelfAndCancelReplacement(_) => {
            CompiledStep::TrashBreedingSelfAndCancelReplacement
        }
        S::MoveBreedingSelfAndCancelAllMatchingLeaves(a) => {
            CompiledStep::MoveBreedingSelfAndCancelAllMatchingLeaves {
                filter: compile_predicate(
                    &a.filter,
                    &format!("{prefix}.move_breeding_self_and_cancel_all_matching_leaves.filter"),
                    card_id,
                    errors,
                ),
            }
        }
        S::ScheduleDeleteAllPlayedAtTurnEnd(a) => CompiledStep::ScheduleDeleteAllPlayedAtTurnEnd {
            at_opponents_turn: matches!(a.at, crate::step::DeleteTurnBoundary::OpponentsTurn),
            at_controller_turn: matches!(a.at, crate::step::DeleteTurnBoundary::ControllerTurn),
        },
        S::GrantKeywordToAllPlayed(a) => CompiledStep::GrantKeywordToAllPlayed {
            keyword: a.keyword.clone(),
            value: a.value,
            expiry: a.expiry.clone(),
        },
        S::TrashHandList(a) => CompiledStep::TrashHandList {
            of: compile_player_ref(a.of),
            cards: compile_binding_ref(&a.cards),
        },

        S::AddDpModifier(a) => CompiledStep::AddDpModifier {
            target: compile_binding_ref(&a.target),
            value: compile_modifier_value(&a.value, &format!("{prefix}.value"), card_id, errors),
            expiry: a.expiry.clone(),
        },
        S::AddModifier(a) => CompiledStep::AddModifier {
            opponent_only: a.opponent_only,
            target: compile_modifier_target(
                &a.target,
                &format!("{prefix}.target"),
                card_id,
                errors,
            ),
            modifier: a.modifier.clone(),
            value: compile_modifier_value(&a.value, &format!("{prefix}.value"), card_id, errors),
            expiry: a.expiry.clone(),
            synth_identity: a.synth_identity.as_ref().map(compile_synth_identity),
            payload: a.payload.as_ref().and_then(compile_modifier_payload),
            continuous: a.continuous,
        },
        S::AddPlayerModifier(a) => CompiledStep::AddPlayerModifier {
            target_player: compile_player_ref(a.target_player),
            modifier: a.modifier.clone(),
            value: a
                .value
                .as_ref()
                .map(|v| compile_modifier_value(v, &format!("{prefix}.value"), card_id, errors))
                .unwrap_or(CompiledModifierValue::Literal(0)),
            expiry: a.expiry.clone(),
        },
        S::GrantKeyword(a) => CompiledStep::GrantKeyword {
            target: compile_binding_ref(&a.target),
            keyword: a.keyword.clone(),
            expiry: a.expiry.clone(),
            value: a.value,
        },
        S::GrantKeywordContinuous(a) => CompiledStep::GrantKeywordContinuous {
            targets: compile_predicate(
                &a.targets,
                &format!("{prefix}.grant_keyword_continuous.targets"),
                card_id,
                errors,
            ),
            keyword: a.keyword.clone(),
            expiry: a.expiry.clone(),
            value: a.value,
        },
        S::AllowDigixrosMaterialZone(a) => CompiledStep::AllowDigixrosMaterialZone {
            zone: compile_zone(a.zone),
            max_count: a.max_count,
        },
        S::AddDigixrosCostDelta(a) => CompiledStep::AddDigixrosCostDelta { delta: a.delta },
        S::PreattachDigixrosMaterial(a) => CompiledStep::PreattachDigixrosMaterial {
            card: compile_binding_ref(&a.card),
            cost_delta: a.cost_delta.unwrap_or(0),
        },
        S::RegisterDigixrosWildcardForTurn(a) => CompiledStep::RegisterDigixrosWildcardForTurn {
            card: compile_binding_ref(&a.card),
            zone: validate_digixros_wildcard_zone(
                a.zone,
                &format!("{prefix}.register_digixros_wildcard_for_turn"),
                card_id,
                errors,
            ),
        },
        S::AddDigixrosWildcardToPendingTransaction(a) => {
            CompiledStep::AddDigixrosWildcardToPendingTransaction {
                card: compile_binding_ref(&a.card),
                zone: validate_digixros_wildcard_zone(
                    a.zone,
                    &format!("{prefix}.add_digixros_wildcard_to_pending_transaction"),
                    card_id,
                    errors,
                ),
            }
        }
        S::GrantTriggeredEffect(a) => {
            if a.dynamic && a.trigger_if.is_some() {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.trigger_if"),
                    message: "trigger_if is supported on static (non-dynamic) granted effects only"
                        .to_string(),
                });
            }
            if a.dynamic
                && (!matches!(&a.target, crate::step::ModifierTarget::Filter(_))
                    || !matches!(
                        a.expiry.as_str(),
                        "end_of_turn"
                            | "end_of_your_turn"
                            | "end_of_opponents_turn"
                            | "end_of_your_next_turn"
                            | "end_of_opponents_next_turn"
                    ))
            {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.dynamic"),
                    message:
                        "dynamic granted effects require a predicate target and turn-bound expiry"
                            .to_string(),
                });
            }
            CompiledStep::GrantTriggeredEffect {
                dynamic: a.dynamic,
                target: compile_modifier_target(
                    &a.target,
                    &format!("{prefix}.target"),
                    card_id,
                    errors,
                ),
                timing: a.timing.clone(),
                expiry: a.expiry.clone(),
                body: a
                    .body
                    .iter()
                    .enumerate()
                    .map(|(i, s)| compile_step(s, &format!("{prefix}.body[{i}]"), card_id, errors))
                    .collect(),
                trigger_if: a.trigger_if.as_ref().map(|p| {
                    compile_predicate(p, &format!("{prefix}.trigger_if"), card_id, errors)
                }),
            }
        }
        S::GrantEffectImmunity(a) => {
            if a.continuous && a.exclude_self {
                errors.push(ValidationError { card_id: card_id.to_string(),
                    path: format!("{prefix}.grant_effect_immunity"),
                    message: "exclude_self requires a per-permanent immunity grant".to_string() });
            }

            // Continuous form requires `targets` and no `target`; the
            // per-permanent form requires `target` (Q28 / BT20-059).
            if a.continuous {
                if a.targets.is_none() || a.target.is_some() {
                    errors.push(ValidationError {
                        card_id: card_id.to_string(),
                        path: format!("{prefix}.grant_effect_immunity"),
                        message: "continuous: true requires `targets` and no `target`".to_string(),
                    });
                }
            } else if a.target.is_none() {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.grant_effect_immunity"),
                    message: "`target` is required unless `continuous: true`".to_string(),
                });
            }
            CompiledStep::GrantEffectImmunity {
                target: a.target.as_ref().map(compile_binding_ref),
                source_kind: compile_effect_source_kind(a.source_kind),
                source_controller: compile_effect_controller(a.source_controller),
                exclude_self: a.exclude_self,
                expiry: a.expiry.clone(),
                continuous: a.continuous,
                targets: a.targets.as_ref().map(|p| {
                    compile_predicate(
                        p,
                        &format!("{prefix}.grant_effect_immunity.targets"),
                        card_id,
                        errors,
                    )
                }),
            }
        }
        S::GrantNarrowOpponentEffectProtection(a) => {
            CompiledStep::GrantNarrowOpponentEffectProtection {
                target: compile_binding_ref(&a.target),
                expiry: a.expiry.clone(),
            }
        }
        S::GrantStackProtectionFromOpponentEffects(a) => {
            CompiledStep::GrantStackProtectionFromOpponentEffects {
                target: compile_binding_ref(&a.target),
                expiry: a.expiry.clone(),
            }
        }
        S::GrantStackTrashImmunityFromOpponentEffects(a) => {
            CompiledStep::GrantStackTrashImmunityFromOpponentEffects {
                target: compile_binding_ref(&a.target),
                expiry: a.expiry.clone(),
            }
        }

        S::SelectOwnPermanent(a) => CompiledStep::SelectOwnPermanent {
            filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
            bind_as: a.bind_as.clone(),
            selector: a.selector.map(compile_field_selector),
            prompt: a.prompt.clone(),
            prompt_key: a.prompt_key.clone(),
            optional: a.optional,
            continue_on_decline: a.continue_on_decline,
            offer_unpayable_deletion_payers: a.offer_unpayable_deletion_payers,
            then: compile_then_tail(&a.then, prefix, card_id, errors),
        },
        S::SelectOpponentPermanent(a) => CompiledStep::SelectOpponentPermanent {
            filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
            bind_as: a.bind_as.clone(),
            selector: a.selector.map(compile_field_selector),
            prompt: a.prompt.clone(),
            prompt_key: a.prompt_key.clone(),
            optional: a.optional,
            continue_on_decline: a.continue_on_decline,
            offer_unpayable_deletion_payers: a.offer_unpayable_deletion_payers,
            then: compile_then_tail(&a.then, prefix, card_id, errors),
        },
        S::SelectAnyPermanent(a) => CompiledStep::SelectAnyPermanent {
            filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
            bind_as: a.bind_as.clone(),
            selector: a.selector.map(compile_field_selector),
            prompt: a.prompt.clone(),
            prompt_key: a.prompt_key.clone(),
            optional: a.optional,
            then: compile_then_tail(&a.then, prefix, card_id, errors),
            continue_on_decline: a.continue_on_decline,
            offer_unpayable_deletion_payers: a.offer_unpayable_deletion_payers,
        },
        S::SelectDnaPair(a) => CompiledStep::SelectDnaPair {
            left_filter: compile_predicate(
                &a.left_filter,
                &format!("{prefix}.left_filter"),
                card_id,
                errors,
            ),
            right_filter: compile_predicate(
                &a.right_filter,
                &format!("{prefix}.right_filter"),
                card_id,
                errors,
            ),
            bind_left_as: a.bind_left_as.clone(),
            bind_right_as: a.bind_right_as.clone(),
            prompt: a.prompt.clone(),
            prompt_key: a.prompt_key.clone(),
            optional: a.optional,
        },
        S::SelectHand(a) => CompiledStep::SelectHand {
            of: compile_player_ref(a.of),
            filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
            bind_as: a.bind_as.clone(),
            prompt: a.prompt.clone(),
            prompt_key: a.prompt_key.clone(),
            optional: a.optional,
            cost: a.cost,
            then: compile_then_tail(&a.then, prefix, card_id, errors),
        },
        S::SelectTrash(a) => CompiledStep::SelectTrash {
            of: compile_player_ref(a.of),
            filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
            bind_as: a.bind_as.clone(),
            prompt: a.prompt.clone(),
            prompt_key: a.prompt_key.clone(),
            optional: a.optional,
            cost: a.cost,
            then: compile_then_tail(&a.then, prefix, card_id, errors),
        },
        S::SelectMaterial(a) => CompiledStep::SelectMaterial {
            of_permanent: compile_binding_ref(&a.of_permanent),
            filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
            bind_as: a.bind_as.clone(),
            prompt: a.prompt.clone(),
            prompt_key: a.prompt_key.clone(),
            optional: a.optional,
        },
        S::SelectMaterials(a) => CompiledStep::SelectMaterials {
            named_groups: a.named_groups.clone(),
            require_max: a.require_max,
            of_permanent: compile_binding_ref(&a.of_permanent),
            max: compile_count_bound(&a.max, &format!("{prefix}.max"), card_id, errors),
            filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
            uniqueness: a.uniqueness.map(compile_distinct_by),
            bind_as: a.bind_as.clone(),
            prompt: a.prompt.clone(),
            prompt_key: a.prompt_key.clone(),
            optional_zero: a.optional_zero,
            min: a.min,
            same_by: a.same_by.map(|s| match s {
                crate::step::SameBy::Level => crate::compiled::CompiledSameBy::Level,
            }),
        },
        S::SelectOwnSources(a) => CompiledStep::SelectOwnSources {
            target: a
                .target
                .as_ref()
                .or(a.from.as_ref())
                .map(compile_binding_ref),
            filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
            min: a.min,
            max: a.max,
            bind_as: a.bind_as.clone(),
            prompt: a.prompt.clone(),
            then: a
                .then
                .iter()
                .enumerate()
                .map(|(i, s)| compile_step(s, &format!("{prefix}.then[{i}]"), card_id, errors))
                .collect(),
        },
        S::SelectUnderTamerSources(a) => {
            let mut filter =
                compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors);
            match filter.host_kind_is {
                Some(crate::compiled::CompiledCardKind::Tamer) | None => {
                    filter.host_kind_is = Some(crate::compiled::CompiledCardKind::Tamer);
                }
                Some(_) => errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.select_under_tamer_sources.filter.host_kind_is"),
                    message: "select_under_tamer_sources requires host_kind_is: tamer".to_string(),
                }),
            }
            CompiledStep::SelectOwnSources {
                target: a
                    .target
                    .as_ref()
                    .or(a.from.as_ref())
                    .map(compile_binding_ref),
                filter,
                min: a.min,
                max: a.max,
                bind_as: a.bind_as.clone(),
                prompt: a.prompt.clone(),
                then: a
                    .then
                    .iter()
                    .enumerate()
                    .map(|(i, s)| compile_step(s, &format!("{prefix}.then[{i}]"), card_id, errors))
                    .collect(),
            }
        }
        S::SelectOpponentSources(a) => CompiledStep::SelectOpponentSources {
            target: a.target.as_ref().map(compile_binding_ref),
            filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
            min: compile_count_bound(&a.min, &format!("{prefix}.min"), card_id, errors),
            max: compile_count_bound(&a.max, &format!("{prefix}.max"), card_id, errors),
            clamp_to_available: a.clamp_to_available,
            include_tamers: a.include_tamers,
            bind_as: a.bind_as.clone(),
            prompt: a.prompt.clone(),
            then: a
                .then
                .iter()
                .enumerate()
                .map(|(i, s)| compile_step(s, &format!("{prefix}.then[{i}]"), card_id, errors))
                .collect(),
        },
        S::DigiBurst(a) => {
            let bind_as = a
                .bind_as
                .clone()
                .unwrap_or_else(|| "__digi_burst_sources".to_string());
            let mut then = Vec::with_capacity(a.then.len() + 1);
            then.push(CompiledStep::TrashSelectedSourcesAsCost {
                source_refs: bind_as.clone(),
                min_count: None,
                is_digi_burst: true,
            });
            then.extend(
                a.then
                    .iter()
                    .enumerate()
                    .map(|(i, s)| compile_step(s, &format!("{prefix}.then[{i}]"), card_id, errors)),
            );
            CompiledStep::SelectOwnSources {
                target: Some(CompiledBindingRef::Source),
                filter: CompiledPredicate::default(),
                min: a.count,
                max: a.count,
                bind_as: Some(bind_as),
                prompt: a.prompt.clone(),
                then,
            }
        }
        S::SelectOpponentDpBudget(a) => CompiledStep::SelectOpponentDpBudget {
            dp_budget: compile_formula(
                &a.dp_budget,
                &format!("{prefix}.dp_budget"),
                card_id,
                errors,
            ),
            min_picks: a.min_picks,
            filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
            bind_as: a.bind_as.clone(),
            prompt: a.prompt.clone(),
            then: a
                .then
                .iter()
                .enumerate()
                .map(|(i, s)| compile_step(s, &format!("{prefix}.then[{i}]"), card_id, errors))
                .collect(),
            deletion_cap: false,
        },
        S::SelectZoneCards(a) => CompiledStep::SelectZoneCards {
            of: compile_player_ref(a.of),
            zones: a.zones.clone(),
            filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
            min: a.min,
            max: a.max,
            optional_zero: a.optional_zero,
            distinct_by: a.distinct_by.map(compile_distinct_by),
            play_cost_budget: a.play_cost_budget.as_ref().map(|f| {
                compile_formula(f, &format!("{prefix}.play_cost_budget"), card_id, errors)
            }),
            exact_level_sum: a.exact_level_sum,
            exclude: a.exclude.as_ref().map(compile_binding_ref),
            bind_as: a.bind_as.clone(),
            prompt: a.prompt.clone(),
        },
        S::PlayCardsFree(a) => CompiledStep::PlayCardsFree {
            cards: compile_binding_ref(&a.cards),
        },
        S::PlaceCardsAsBottomSources(a) => CompiledStep::PlaceCardsAsBottomSources {
            cards: compile_binding_ref(&a.cards),
            target: compile_binding_ref(&a.target),
        },
        S::PlaceCardsAsTopSources(a) => CompiledStep::PlaceCardsAsTopSources {
            cards: compile_binding_ref(&a.cards),
            target: compile_binding_ref(&a.target),
        },
        S::ReturnTopStackedToDeck(a) => CompiledStep::ReturnTopStackedToDeck {
            targets: compile_binding_ref(&a.targets),
            count: compile_formula(&a.count, &format!("{prefix}.count"), card_id, errors),
            position: compile_stack_position(a.position),
            prompt: a.prompt.clone(),
        },
        S::SelectOpponentPlayCostBudget(a) => CompiledStep::SelectOpponentPlayCostBudget {
            play_cost_budget: compile_formula(
                &a.play_cost_budget,
                &format!("{prefix}.play_cost_budget"),
                card_id,
                errors,
            ),
            min_picks: a.min_picks,
            filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
            bind_as: a.bind_as.clone(),
            prompt: a.prompt.clone(),
            then: a
                .then
                .iter()
                .enumerate()
                .map(|(i, s)| compile_step(s, &format!("{prefix}.then[{i}]"), card_id, errors))
                .collect(),
        },
        S::SelectOwnBreedingPermanent(a) => CompiledStep::SelectOwnBreedingPermanent {
            bind_as: a.bind_as.clone(),
            prompt: a.prompt.clone(),
            optional: a.optional,
            filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
            then: a
                .then
                .iter()
                .enumerate()
                .map(|(i, s)| compile_step(s, &format!("{prefix}.then[{i}]"), card_id, errors))
                .collect(),
        },
        S::SelectReveal(a) => CompiledStep::SelectReveal {
            of: compile_player_ref(a.of),
            filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
            bind_as: a.bind_as.clone(),
            prompt: a.prompt.clone(),
            prompt_key: a.prompt_key.clone(),
            optional: a.optional,
            then: compile_then_tail(&a.then, prefix, card_id, errors),
        },
        S::SelectRevealBuckets(a) => CompiledStep::SelectRevealBuckets {
            from: a.from.clone(),
            buckets: a
                .buckets
                .iter()
                .enumerate()
                .map(|(i, bucket)| CompiledRevealBucket {
                    bind_as: bucket.bind_as.clone(),
                    filter: bucket.filter.as_ref().map(|filter| {
                        compile_predicate(
                            filter,
                            &format!("{prefix}.buckets[{i}].filter"),
                            card_id,
                            errors,
                        )
                    }),
                    min: bucket.min.unwrap_or(0),
                    max: bucket.max.unwrap_or(1),
                })
                .collect(),
            no_duplicate_cards: a.no_duplicate_cards,
            prompt: a.prompt.clone(),
        },
        S::SelectSecurity(a) => CompiledStep::SelectSecurity {
            continue_on_decline: a.continue_on_decline,
            of: compile_player_ref(a.of),
            filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
            bind_as: a.bind_as.clone(),
            prompt: a.prompt.clone(),
            prompt_key: a.prompt_key.clone(),
            optional: a.optional,
            then: compile_then_tail(&a.then, prefix, card_id, errors),
        },
        S::SelectUnionZone(a) => CompiledStep::SelectUnionZone {
            of: compile_player_ref(a.of),
            zones: a.zones.iter().map(|z| compile_zone(*z)).collect(),
            material_of: a.material_of.as_ref().map(compile_binding_ref),
            filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
            zone_filters: a
                .zone_filters
                .as_ref()
                .map(|zf| crate::compiled::CompiledUnionZoneFilters {
                    hand: zf.hand.as_ref().map(|p| {
                        compile_predicate(
                            p,
                            &format!("{prefix}.zone_filters.hand"),
                            card_id,
                            errors,
                        )
                    }),
                    trash: zf.trash.as_ref().map(|p| {
                        compile_predicate(
                            p,
                            &format!("{prefix}.zone_filters.trash"),
                            card_id,
                            errors,
                        )
                    }),
                    material: zf.material.as_ref().map(|p| {
                        compile_predicate(
                            p,
                            &format!("{prefix}.zone_filters.material"),
                            card_id,
                            errors,
                        )
                    }),
                })
                .unwrap_or_default(),
            material_carrier_filter: a.material_carrier_filter.as_ref().map(|p| {
                compile_predicate(
                    p,
                    &format!("{prefix}.material_carrier_filter"),
                    card_id,
                    errors,
                )
            }),
            bind_as: a.bind_as.clone(),
            prompt: a.prompt.clone(),
            prompt_key: a.prompt_key.clone(),
            optional: a.optional,
            cost: a.cost,
            then: a
                .then
                .iter()
                .enumerate()
                .map(|(i, s)| compile_step(s, &format!("{prefix}.then[{i}]"), card_id, errors))
                .collect(),
        },
        S::SelectOrderedPermutation(a) => CompiledStep::SelectOrderedPermutation {
            items: compile_binding_ref(&a.items),
            bind_as: a.bind_as.clone(),
            prompt: a.prompt.clone(),
            prompt_key: a.prompt_key.clone(),
        },
        S::SelectCountCappedMulti(a) => {
            // The runtime (`count_capped_candidate_count`) only scans hand,
            // trash and the battle area; any other zone used to install
            // NOTHING and silently skip the rest of the slice (BT18-102 had
            // `zone: material`). Use `select_own_sources` / `select_materials`
            // for digivolution cards.
            if !matches!(
                a.zone,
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
                        a.zone
                    ),
                });
            }
            CompiledStep::SelectCountCappedMulti {
                of: compile_player_ref(a.of),
                zone: compile_zone(a.zone),
                max: compile_count_bound(&a.max, &format!("{prefix}.max"), card_id, errors),
                min: a.min,
                clamp_to_available: a.clamp_to_available,
                filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
                bind_as: a.bind_as.clone(),
                prompt: a.prompt.clone(),
                prompt_key: a.prompt_key.clone(),
                optional_zero: a.optional_zero,
                distinct_by: a.distinct_by.map(compile_distinct_by),
            }
        }
        S::SelectEffectChoice(a) => CompiledStep::SelectEffectChoice {
            labels: a.labels.clone(),
            legal_when: a.legal_when.as_ref().map(|conds| {
                if conds.len() != a.labels.len() {
                    errors.push(ValidationError {
                        card_id: card_id.into(),
                        path: format!("{prefix}.legal_when"),
                        message: format!(
                            "legal_when has {} entries but labels has {}; they must be parallel",
                            conds.len(),
                            a.labels.len()
                        ),
                    });
                }
                conds
                    .iter()
                    .enumerate()
                    .map(|(k, p)| {
                        compile_predicate(p, &format!("{prefix}.legal_when[{k}]"), card_id, errors)
                    })
                    .collect()
            }),
            bind_as: a.bind_as.clone(),
            prompt: a.prompt.clone(),
            prompt_key: a.prompt_key.clone(),
        },
        S::RepeatEffectChoice(a) => CompiledStep::RepeatEffectChoice {
            count: compile_formula(&a.count, &format!("{prefix}.count"), card_id, errors),
            labels: a.labels.clone(),
            bind_as: a.bind_as.clone(),
            prompt: a.prompt.clone(),
            prompt_key: a.prompt_key.clone(),
            body: a
                .body
                .iter()
                .enumerate()
                .map(|(i, s)| compile_step(s, &format!("{prefix}.body[{i}]"), card_id, errors))
                .collect(),
        },
        S::AsSelectingPlayer(a) => CompiledStep::AsSelectingPlayer {
            of: compile_player_ref(a.of),
            body: a
                .body
                .iter()
                .enumerate()
                .map(|(i, s)| compile_step(s, &format!("{prefix}.body[{i}]"), card_id, errors))
                .collect(),
        },

        // IfStep.condition is serde_yml::Value, not PredicateSpec — needs special handling.
        S::If(i) => CompiledStep::If {
            condition: compile_if_condition(
                &i.condition,
                &format!("{prefix}.if.condition"),
                card_id,
                errors,
            ),
            then: i
                .then
                .iter()
                .enumerate()
                .map(|(k, s)| compile_step(s, &format!("{prefix}.then[{k}]"), card_id, errors))
                .collect(),
            else_branch: i
                .else_
                .as_ref()
                .map(|v| {
                    v.iter()
                        .enumerate()
                        .map(|(k, s)| {
                            compile_step(s, &format!("{prefix}.else[{k}]"), card_id, errors)
                        })
                        .collect()
                })
                .unwrap_or_default(),
        },
        S::ForEach(f) => CompiledStep::ForEach {
            over: compile_predicate(&f.over, &format!("{prefix}.over"), card_id, errors),
            bind_as: f.bind_as.clone(),
            body: f
                .body
                .iter()
                .enumerate()
                .map(|(i, s)| compile_step(s, &format!("{prefix}.body[{i}]"), card_id, errors))
                .collect(),
        },
        S::PerSelected(ps) => CompiledStep::PerSelected {
            selection: ps.selection.clone(),
            bind_as: ps.bind_as.clone(),
            body: ps
                .body
                .iter()
                .enumerate()
                .map(|(i, s)| compile_step(s, &format!("{prefix}.body[{i}]"), card_id, errors))
                .collect(),
        },
        S::ScheduleDelayed(sd) => CompiledStep::ScheduleDelayed {
            when: compile_timing(sd.when),
            body: sd
                .body
                .iter()
                .enumerate()
                .map(|(i, s)| compile_step(s, &format!("{prefix}.body[{i}]"), card_id, errors))
                .collect(),
        },
        S::ScheduleDeletePlayedAtTurnEnd(a) => CompiledStep::ScheduleDeletePlayedAtTurnEnd {
            binding: a.binding.clone(),
            at_opponents_turn: matches!(a.at, crate::step::DeleteTurnBoundary::OpponentsTurn),
            at_controller_turn: matches!(a.at, crate::step::DeleteTurnBoundary::ControllerTurn),
        },
        S::PlaceSelfAsDelayOption(_) => CompiledStep::PlaceSelfAsDelayOption,
        S::LinkToOwnDigimon(a) => {
            if !a.free {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.link_to_own_digimon.free"),
                    message: "link_to_own_digimon currently supports only free: true".to_string(),
                });
            }
            CompiledStep::LinkToOwnDigimon {
                optional: a.optional,
                free: a.free,
                filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
            }
        }
        S::ReduceLinkCost(a) => CompiledStep::ReduceLinkCost { amount: a.amount },
        S::LinkCards(a) => {
            use crate::compiled::{CompiledLinkCount, CompiledLinkSourceZone, CompiledLinkTo};
            use crate::step::{LinkCardSourceZone, LinkCardsCost, LinkCardsCount, LinkCardsTo};

            if a.from.is_empty() {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.link_cards.from"),
                    message: "link_cards requires at least one source zone".to_string(),
                });
            }

            let from = a
                .from
                .iter()
                .map(|z| match z {
                    LinkCardSourceZone::Hand => CompiledLinkSourceZone::Hand,
                    LinkCardSourceZone::Trash => CompiledLinkSourceZone::Trash,
                    LinkCardSourceZone::SelfSources => CompiledLinkSourceZone::SelfSources,
                    LinkCardSourceZone::OwnDigimonSources => {
                        CompiledLinkSourceZone::OwnDigimonSources
                    }
                    LinkCardSourceZone::SelfOption => CompiledLinkSourceZone::SelfOption,
                })
                .collect();

            let to = match a.to {
                LinkCardsTo::SelfPermanent => CompiledLinkTo::SelfPermanent,
                LinkCardsTo::OwnDigimon => CompiledLinkTo::OwnDigimon,
            };

            let count = match a.count {
                LinkCardsCount::Exactly { exactly } => CompiledLinkCount::Exactly(exactly),
                LinkCardsCount::UpTo { up_to } => CompiledLinkCount::UpTo(up_to),
            };

            // `free` pays 0; `reduce: N` pays each linked card's OWN printed
            // link cost (after ChangeLinkCost deltas) minus N, floored at 0 —
            // resolved per card at link time by the engine (BT26-007). A card
            // with no link condition has a base of 0.
            let (cost, cost_reduce) = match a.cost {
                LinkCardsCost::Free => (0u8, None),
                LinkCardsCost::Reduce(n) => (0u8, Some(n)),
            };

            let host_filter = if a.host_filter.is_empty() {
                None
            } else {
                Some(compile_predicate(
                    &a.host_filter,
                    &format!("{prefix}.host_filter"),
                    card_id,
                    errors,
                ))
            };

            CompiledStep::LinkCards {
                from,
                filter: compile_predicate(&a.filter, &format!("{prefix}.filter"), card_id, errors),
                to,
                count,
                cost,
                prompt: a.prompt.clone(),
                bind_as: a.bind_as.clone(),
                host_filter,
                exclude_source: a.exclude_source,
                cost_reduce,
            }
        }
        S::RelinkSelfToOwnDigimon(a) => {
            let host_filter = if a.host_filter.is_empty() {
                None
            } else {
                Some(compile_predicate(
                    &a.host_filter,
                    &format!("{prefix}.host_filter"),
                    card_id,
                    errors,
                ))
            };
            CompiledStep::RelinkSelfToOwnDigimon {
                host_filter,
                prompt: a.prompt.clone(),
            }
        }
        // OptionalStep is a newtype wrapping Vec<StepSpec> — access via .0
        S::Optional(o) => CompiledStep::Optional(
            o.0.iter()
                .enumerate()
                .map(|(i, s)| compile_step(s, &format!("{prefix}.optional[{i}]"), card_id, errors))
                .collect(),
        ),
        S::Battle(b) => CompiledStep::Battle {
            attacker: compile_binding_ref(&b.attacker),
            defender: compile_binding_ref(&b.defender),
            compare: match b.compare {
                crate::step::BattleCompareSpec::Dp => crate::compiled::CompiledBattleCompare::Dp,
                crate::step::BattleCompareSpec::DigivolutionCards => {
                    crate::compiled::CompiledBattleCompare::DigivolutionCards
                }
            },
        },
        S::MayAttackNow(a) => CompiledStep::MayAttackNow {
            attacker: compile_binding_ref(&a.attacker),
            targets: compile_attack_target_spec(a.targets),
            without_suspending: a.without_suspending,
            can_attack_unsuspended: a.can_attack_unsuspended,
            ignore_summoning_sickness: a.ignore_summoning_sickness,
            optional: a.optional,
            prompt: a.prompt.clone(),
            cost_upgrade: a.cost_upgrade.map(|u| CompiledAttackCostUpgrade {
                dp: u.dp.unwrap_or(0),
                security_attack: u.security_attack.unwrap_or(0),
            }),
        },
        S::MayDnaDigivolveNow(a) => CompiledStep::MayDnaDigivolveNow {
            anchor: compile_binding_ref(&a.anchor),
            partner_filter: compile_predicate(
                &a.partner_filter,
                &format!("{prefix}.partner_filter"),
                card_id,
                errors,
            ),
            target_filter: compile_predicate(
                &a.target_filter,
                &format!("{prefix}.target_filter"),
                card_id,
                errors,
            ),
            cost: a.cost,
            ignore_requirements: a.ignore_requirements,
            optional: a.optional,
            prompt: a.prompt.clone(),
        },
        S::ForceAttack(a) => CompiledStep::ForceAttack {
            affects_player: a.affects_player,
            attacker: compile_binding_ref(&a.attacker),
            targets: compile_attack_target_spec(a.targets),
            without_suspending: a.without_suspending,
            can_attack_unsuspended: a.can_attack_unsuspended,
            prompt: a.prompt.clone(),
            cost_upgrade: a.cost_upgrade.map(|u| CompiledAttackCostUpgrade {
                dp: u.dp.unwrap_or(0),
                security_attack: u.security_attack.unwrap_or(0),
            }),
        },
        S::RedirectAttackTarget(a) => CompiledStep::RedirectAttackTarget {
            new_target: a.new_target.as_ref().map(compile_binding_ref),
            player: a.player.map(compile_player_ref),
            targets: compile_attack_target_spec(a.targets),
            optional: a.optional,
            prompt: a.prompt.clone(),
        },
        S::CancelAttack(_) => CompiledStep::CancelAttack,
        S::RefundOpt(_) => CompiledStep::RefundOpt,
        S::OpenCounterWindow(_) => CompiledStep::OpenCounterWindow,
        S::RefireEffect(a) => {
            if a.timing == "on_play_or_when_digivolving" && a.optional {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.refire_effect.optional"),
                    message: "refire_effect optional: true is not supported with timing: on_play_or_when_digivolving; put optionality on the target selection or containing clause".to_string(),
                });
            }
            CompiledStep::RefireEffect {
                source: compile_binding_ref(&a.source),
                timing: if matches!(
                    a.timing.as_str(),
                    "on_play"
                        | "when_digivolving"
                        | "on_play_or_when_digivolving"
                        | "on_deletion"
                        | "option_main"
                ) {
                    a.timing.clone()
                } else {
                    errors.push(ValidationError {
                        card_id: card_id.to_string(),
                        path: format!("{prefix}.refire_effect.timing"),
                        message: format!(
                            "unsupported refire_effect timing: {}",
                            a.timing
                        ),
                    });
                    "when_digivolving".to_string()
                },
                optional: a.optional,
                target_attribution: a.target_attribution,
            }
        }
        S::RefireCardEffect(a) => CompiledStep::RefireCardEffect {
            card: compile_binding_ref(&a.card),
            timing: if matches!(
                a.timing.as_str(),
                "on_play" | "when_digivolving" | "on_play_or_when_digivolving" | "on_deletion"
            ) {
                a.timing.clone()
            } else {
                errors.push(ValidationError {
                    card_id: card_id.to_string(),
                    path: format!("{prefix}.refire_card_effect.timing"),
                    message: format!(
                        "unsupported refire_card_effect timing: {}",
                        a.timing
                    ),
                });
                "on_play".to_string()
            },
        },
        S::EndAttack(enabled) => CompiledStep::EndAttack { enabled: *enabled },
        S::CancelReplacement(_) => CompiledStep::CancelReplacement,
        S::HandleReplacement(_) => CompiledStep::HandleReplacement,
        S::RedirectReplacement(r) => CompiledStep::RedirectReplacement {
            zone: compile_zone(r.zone),
        },
        S::SubstituteReplacement(s) => CompiledStep::SubstituteReplacement {
            subject: compile_binding_ref(&s.subject),
        },
        S::RawRust(r) => CompiledStep::RawRust {
            fn_name: r.fn_name.clone(),
            consumes: r.consumes.clone(),
            binds: r.binds.clone(),
        },
        S::ActivationCost(a) => {
            use crate::compiled::CompiledActivationCostKind as K;
            let set: Vec<K> = [
                (a.suspend_self, K::SuspendSelf),
                (a.return_self_to_deck_bottom, K::ReturnSelfToDeckBottom),
                (a.trash_self, K::TrashSelf),
                (
                    a.place_self_at_security_bottom,
                    K::PlaceSelfAtSecurityBottom,
                ),
            ]
            .into_iter()
            .filter_map(|(on, k)| on.then_some(k))
            .collect();
            let kind = match set.as_slice() {
                [k] => Some(*k),
                [] => {
                    errors.push(ValidationError {
                        card_id: card_id.to_string(),
                        path: format!("{}.activation_cost", prefix),
                        message:
                            "activation_cost requires exactly one cost kind: suspend_self, return_self_to_deck_bottom, trash_self, or place_self_at_security_bottom"
                                .to_string(),
                    });
                    None
                }
                _ => {
                    errors.push(ValidationError {
                        card_id: card_id.to_string(),
                        path: format!("{}.activation_cost", prefix),
                        message:
                            "activation_cost: suspend_self, return_self_to_deck_bottom, trash_self, and place_self_at_security_bottom are mutually exclusive"
                                .to_string(),
                    });
                    None
                }
            };
            CompiledStep::ActivationCost {
                kind: kind.unwrap_or(crate::compiled::CompiledActivationCostKind::SuspendSelf),
            }
        }
        S::ArmDigivolveCostReducer(a) => CompiledStep::ArmDigivolveCostReducer {
            amount: a.amount,
            single_fire: a.single_fire,
            target_color: a.target_color.map(compile_color),
            suspend_cost: a.suspend_cost,
            from_level: a.from_level,
            to_level: a.to_level,
        },
    }
}

// ── Tests ───────────────────────────────────────────────────────────

fn compile_turn_phase(p: crate::predicate::TurnPhaseSpec) -> crate::compiled::CompiledTurnPhase {
    use crate::compiled::CompiledTurnPhase as C;
    use crate::predicate::TurnPhaseSpec as S;
    match p {
        S::Unsuspend => C::Unsuspend,
        S::Draw => C::Draw,
        S::Breeding => C::Breeding,
        S::Main => C::Main,
        S::EndTurn => C::EndTurn,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiled::{
        CompiledBindingRef, CompiledClause, CompiledCostDelta, CompiledDeclarativeClause,
        CompiledPlayerRef, CompiledStep,
    };
    use crate::loader::load_dir_ok;
    use crate::CardSpec;
    use std::path::PathBuf;

    fn parse_spec(yaml: &str) -> CardSpec {
        serde_yml::from_str(yaml).expect("test YAML parses")
    }

    fn replacement_spec(effect_body: &str) -> CardSpec {
        parse_spec(&format!(
            r#"
card: TEST-001
name: "Replacement Test"
kind: option
color: [blue]
cost: 0
traits: []
effects:
  - kind: replacement
{effect_body}
"#
        ))
    }

    fn compile_error_text(spec: &CardSpec) -> String {
        compile(spec)
            .expect_err("spec should fail compilation")
            .into_iter()
            .map(|err| err.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn run_example_suite_test(test: impl FnOnce() + Send + 'static) {
        let handle = std::thread::Builder::new()
            .name("digimon-dsl-example-suite".into())
            .stack_size(32 * 1024 * 1024)
            .spawn(test)
            .expect("spawn example-suite test");
        if let Err(payload) = handle.join() {
            std::panic::resume_unwind(payload);
        }
    }

    fn high_level_delay_replacement_body(timing_line: &str) -> String {
        format!(
            r#"    {timing_line}
    active_when:
      all:
        - subject_trait: Free
        - replacement_cause: opponent_effect
    cost:
      delay_self: true
    choose:
      from: hand
      card_filter:
        trait: Imperialdramon
      min: 1
      max: 1
    outcome: prevent
    then:
      - digivolve_without_cost:
          target: replacement_subject
          card: chosen"#
        )
    }

    #[test]
    fn every_example_compiles() {
        run_example_suite_test(|| {
            // digimon-dsl is the CWD at test time; fixtures live under
            // ../digimon-engine/cards/_examples/.
            let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("digimon-engine")
                .join("cards")
                .join("_examples");
            let (specs, errs) = load_dir_ok(&examples);
            assert!(errs.is_empty(), "parse errors: {errs:#?}");
            assert!(!specs.is_empty(), "example fixtures must not be empty");

            let mut failures = Vec::new();
            for spec in &specs {
                if let Err(e) = compile(spec) {
                    failures.push(format!("{}: {e:#?}", spec.card));
                }
            }
            assert!(
                failures.is_empty(),
                "compile failures:\n{}",
                failures.join("\n")
            );
        });
    }

    #[test]
    fn high_level_delay_replacement_lowers_to_process_steps() {
        let body = high_level_delay_replacement_body("timing: when_would_be_deleted");
        let compiled = compile(&replacement_spec(&body)).expect("replacement compiles");
        let CompiledClause::Declarative(CompiledDeclarativeClause::Replacement {
            trigger,
            process,
            ..
        }) = &compiled.effects[0]
        else {
            panic!("expected replacement clause");
        };

        assert_eq!(trigger, "when_would_be_deleted");
        assert!(
            matches!(
                process.as_slice(),
                [
                    CompiledStep::DeletePermanent {
                        target: CompiledBindingRef::Source
                    },
                    CompiledStep::SelectHand {
                        of: CompiledPlayerRef::You,
                        bind_as: Some(chosen),
                        optional: true,
                        ..
                    },
                    CompiledStep::EffectInitiatedDigivolve {
                        target: CompiledBindingRef::Named(target),
                        from_hand: CompiledBindingRef::Named(card),
                        cost: CompiledCostDelta::Free,
                        ignore_requirements: true,
                        ignore_level: false,
                        source_treated_as: None,
                    },
                    CompiledStep::CancelReplacement
                ] if chosen == "chosen" && target == "replacement_subject" && card == "chosen"
            ),
            "unexpected replacement process: {process:#?}"
        );
    }

    #[test]
    fn replacement_requires_a_timing_or_trigger() {
        let body = high_level_delay_replacement_body("");
        let errors = compile_error_text(&replacement_spec(&body));

        assert!(
            errors.contains("requires exactly one of timing or trigger"),
            "unexpected errors:\n{errors}"
        );
    }

    #[test]
    fn replacement_rejects_both_timing_and_trigger() {
        let body = high_level_delay_replacement_body(
            "timing: when_would_be_deleted\n    trigger: when_would_be_deleted",
        );
        let errors = compile_error_text(&replacement_spec(&body));

        assert!(
            errors.contains("requires exactly one of timing or trigger"),
            "unexpected errors:\n{errors}"
        );
    }

    #[test]
    fn replacement_rejects_unknown_timing() {
        let body = high_level_delay_replacement_body("timing: when_would_be_smudged");
        let errors = compile_error_text(&replacement_spec(&body));

        assert!(
            errors.contains("unknown replacement timing"),
            "unexpected errors:\n{errors}"
        );
    }

    #[test]
    fn can_gain_memory_predicate_compiles_and_round_trips() {
        // G-DSL-CAN-GAIN-MEMORY (BT10-057): a game-level leaf, carried
        // verbatim; absent stays `None`.
        let spec: crate::predicate::PredicateSpec =
            serde_yml::from_str("can_gain_memory: true").unwrap();
        let mut errors = Vec::new();
        let compiled = compile_predicate(&spec, "t", "TEST", &mut errors);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(compiled.can_gain_memory, Some(true));
        let bytes = bincode::serialize(&compiled).unwrap();
        let back: CompiledPredicate = bincode::deserialize(&bytes).unwrap();
        assert_eq!(back, compiled);
        let none: crate::predicate::PredicateSpec =
            serde_yml::from_str("your_turn: true").unwrap();
        assert_eq!(
            compile_predicate(&none, "t", "TEST", &mut errors).can_gain_memory,
            None
        );
    }

    #[test]
    fn delay_rejects_both_clause_and_nested_active_when() {
        let mut spec = parse_spec(
            r#"
card: TEST-DELAY
name: "Delay Test"
kind: option
color: [yellow]
cost: 0
traits: []
effects:
  - kind: delay
    scope: face_up
    trigger: on_suspend
    process: []
"#,
        );
        let clause_active_when: crate::predicate::PredicateSpec =
            serde_yml::from_str("your_turn: true").unwrap();
        let nested_active_when: crate::predicate::PredicateSpec =
            serde_yml::from_str("event_card_name_contains: \"Arisa Kinosaki\"").unwrap();
        let crate::clause::ClauseSpec::Declarative(delay) = &mut spec.effects[0] else {
            panic!("expected delay declarative");
        };
        delay.active_when = Some(clause_active_when);
        delay.body.insert(
            "active_when".into(),
            serde_yml::to_value(nested_active_when).unwrap(),
        );
        let errors = compile_error_text(&spec);

        assert!(
            errors.contains("delay.active_when cannot be combined with clause active_when yet"),
            "unexpected errors:\n{errors}"
        );
    }
}

#[cfg(test)]
#[path = "compile_cost_reduction_scope_tests.rs"]
mod cost_reduction_scope_tests;
