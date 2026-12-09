//! Pack container: manifest + compiled cards.
//!
//! Pack format (bincode-serialized):
//!   pack_version: pack-level semver
//!   min_engine_version: minimum digimon-engine semver that can load this pack
//!   max_engine_version: optional upper bound for breaking schema changes
//!   required_raw_rust_fns: fn names the pack references; desktop rejects if missing
//!   pack_id: "BT17", "core", etc. for cache-dir segregation
//!   cards: every compiled card in the pack

use crate::compiled::CompiledCard;
use crate::compiled::*;
use crate::raw_rust_registry::RawRustRegistry;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

// 0.8 adds explicit target attribution for refiring and captured-event kind /
// effect-play candidate predicates after 0.7's source costs and dynamic grants.
// Rebuild packs; bincode layouts differ.
// 0.9 adds hand-to-breeding play and its eligibility predicate; rebuild bincode packs.
// 0.10 adds direction-specific unsuspend eligibility; rebuild bincode packs.
// 0.11 adds source-play entry orientation; rebuild bincode packs.
// 0.12.0 adds engine-generated source-play continuation variants.
// 0.13.0 adds named-role source selection fields to compiled steps.
// 0.14.0 appends internal deletion receipt continuations.
// 0.15.0 adds source-bound printed deck-copy metadata.
// 0.16.0 adds typed play-cost assignment, prefix payment and runtime payment receipts.
// 0.17.0 adds captured surviving-battle-deleter predicates. Rebuild packs.
// 0.18.0 adds typed physical-payer deletion prevention and post-payment
// simultaneous-member target continuations. Rebuild packs.
// 0.19.0 distinguishes explicit plural paid prevention from singular choice.
// 0.20.0 adds explicit grouped returns and captured remaining ForEach iterations.
// 0.22.0 adds triggered-clause trigger qualifiers (`trigger_if:`). Rebuild packs.
// 0.23.0 adds `to_owner` to the cancel-via-bottom-security replacement step and
// the engine-only `SecurityPlacementCancelFinalize` continuation, and the
// `owner_can_add_security` permanent predicate.
// 0.24.0 adds `play_from_hand_free.suspended` and
// `grant_triggered_effect.trigger_if`, and the `can_gain_memory` predicate
// leaf. Rebuild packs; bincode layouts differ.
// 0.25.0 adds an explicit plural subject filter to atomic security-paid
// replacement prevention. Rebuild packs; bincode layouts differ.
// 0.26.0 adds correlated, payment-aware hand-partner DNA candidate predicates.
// 0.27.0 adds distinctness constraints to mixed-zone card picks. Rebuild packs.
// 0.28.0 adds target-hand evolution reducers and cost-base predicates. Rebuild packs.
// 0.29.0 adds opponent-scoped modifiers and opt-in security decline tails. Rebuild packs.
// 0.30.0 adds top-security placement success bindings and owner destinations. Rebuild packs.
// 0.31.0 extends selected-source security placements with receipts and owner destinations.
// 0.32.0 adds controller-relative security-add eligibility to predicates.
// 0.33.0 adds exact-source evolution predicates, player-directed ForceAttack,
// and selected-permanent color count. Rebuild packs; bincode layouts differ.
// 0.34.0 adds `ignore_requirements` to the compiled `has_digivolve_candidate`
// leaf. Rebuild packs; bincode layouts differ.
// 0.35.0 adds the `add_top_face_down_security_to_hand` compiled step and the
// `event_card_face_up_in_security` compiled predicate leaf (EX11-025 / EX11-003).
// Rebuild packs; bincode layouts differ.
// 0.36.0 adds the `event_batch_card_trait_has` compiled predicate leaf (any card of
// the event's moved-card batch has the trait). Rebuild packs; bincode layouts differ.
// 0.37.0 removes the `windowed` field from the compiled `may_attack_now` step
// (an effect's "may attack" is declared inside the effect). Rebuild packs;
// bincode layouts differ.
// 0.38.0 adds `continue_on_decline` and `bind_as` to the compiled
// `trash_bottom_face_down_source_under_tamer` step. Rebuild packs; bincode
// layouts differ.
// 0.39.0 is the merge of main's unbumped 0.36.0-era layout changes
// (`TrashBottomSources.bind_trashed_as`, the `LowestMaterialCountRedirection`
// field selector) with 0.37.0 and 0.38.0 above. Rebuild packs; bincode
// layouts differ.
// A parallel branch (claude/mf3-opt) numbered its own two changes 0.39.0
// and 0.40.0 from 0.38.0: `offer_unpayable_deletion_payers` on the compiled
// `select_own_permanent` / `select_opponent_permanent` /
// `select_any_permanent` steps, and the `link_requirement_met_by_self`
// compiled predicate leaf.
// 0.41.0 is the merge of that branch: the union of the 0.39.0 layout above
// and both of its changes, a layout neither 0.39.0 nor 0.40.0 describes.
// Rebuild packs; bincode layouts differ.
// 0.42.0 adds optional fixed credit to deletion cost reducers, `PlaceDeckTopUnder`,
// `PayBreedingDeletion`, `TrashFieldOption`, and `SuspendAsCost`. Rebuild packs;
// bincode layouts differ.
// 0.43.0 adds `event_target_materials_count_lte`, `CompiledAttackTargetSpec::DigimonFewerSources`,
// and `can_attack_unsuspended` on `MayAttackNow`/`ForceAttack`. Rebuild packs;
// bincode layouts differ.
// 0.50.0 adds Batch-2B-1 replay-parity steps/predicates/declarative fields
// (Succession.all_matching, Delay.main_places_in_battle_area, CostReduction
// bonus_condition/bonus_amount, SelectOpponentSources.include_tamers,
// ReturnSelfFromTrashToDeck, TrashSelfFromSecurityAndCancelReplacement,
// TrashBreedingSelfAndCancelReplacement, TrashHandList, EffectTrashedHandCount,
// self_source_distinct_names_gte, event_cause_is_digimon).
// 0.51.0 adds Batch-2B-2 replay-parity primitives: ZoneCardZone::SelfMaterials,
// SelectZoneCards.exact_level_sum, MoveBreedingSelfAndCancelAllMatchingLeaves,
// ScheduleDeleteAllPlayedAtTurnEnd, GrantKeywordToAllPlayed, PerSelectedCardsRemaining,
// is_cost_target_permanent, source_in_breeding.
pub const PACK_FORMAT_VERSION: &str = "0.51.0";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CardPack {
    pub manifest: PackManifest,
    pub cards: Vec<CompiledCard>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackManifest {
    pub pack_id: String,
    pub pack_version: String,
    pub min_engine_version: String,
    pub max_engine_version: Option<String>,
    pub required_raw_rust_fns: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CardPackIndexEntry {
    pub card_id: String,
    pub offset: u32,
    pub len: u32,
    pub has_raw_declarative: bool,
    pub max_copies_override: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CardPackEnrichment {
    pub card_id: String,
    pub ace_overflow: Option<i32>,
    pub digixros_aliases: Vec<String>,
    pub also_treated_as: Vec<String>,
    pub alt_paths: Vec<CompiledAltPath>,
    pub arts_dna_digivolve: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CardPackIndex {
    pub manifest: PackManifest,
    pub entries: Vec<CardPackIndexEntry>,
    pub enrichments: Vec<CardPackEnrichment>,
}

/// True when `card` carries any `CompiledDeclarativeClause::RawRust` clause on
/// its main or DUAL faces — mirrors `construction_facts::direct_raw_factory_requests`
/// so lazy registration knows `read_fence_constructible` without deserializing
/// the card.
pub fn card_has_raw_declarative(card: &CompiledCard) -> bool {
    fn clauses_have_raw(clauses: &[CompiledClause]) -> bool {
        use CompiledDeclarativeClause as D;
        clauses.iter().any(|clause| match clause {
            CompiledClause::Triggered(_) => false,
            CompiledClause::Declarative(d) => match d {
                D::RawRust { .. } => true,
                D::Aura { .. }
                | D::CostReduction { .. }
                | D::Replacement { .. }
                | D::Partition { .. }
                | D::AceOverflow { .. }
                | D::GrantKeyword { .. }
                | D::Delay { .. }
                | D::LinkRequirement { .. }
                | D::LinkCondition { .. }
                | D::UseCostIncrease { .. }
                | D::Succession { .. }
                | D::FloodGate { .. }
                | D::AltPathRegistration { .. } => false,
            },
        })
    }
    clauses_have_raw(&card.effects)
        || card.dual.as_ref().is_some_and(|dual| {
            clauses_have_raw(&dual.digimon.effects) || clauses_have_raw(&dual.option.effects)
        })
}

impl CardPack {
    pub fn new(pack_id: impl Into<String>, cards: Vec<CompiledCard>) -> Self {
        Self::from_compiled_cards(pack_id, cards)
    }

    pub fn from_compiled_cards(pack_id: impl Into<String>, cards: Vec<CompiledCard>) -> Self {
        let required_raw_rust_fns = required_raw_rust_fns_for_cards(&cards);
        Self::new_with_required_raw_rust_fns(pack_id, cards, required_raw_rust_fns)
    }

    pub fn new_with_required_raw_rust_fns<I, S>(
        pack_id: impl Into<String>,
        cards: Vec<CompiledCard>,
        required_raw_rust_fns: I,
    ) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            manifest: PackManifest {
                pack_id: pack_id.into(),
                pack_version: PACK_FORMAT_VERSION.to_string(),
                min_engine_version: "0.1.0".into(),
                max_engine_version: None,
                required_raw_rust_fns: normalize_raw_rust_names(required_raw_rust_fns),
            },
            cards,
        }
    }

    /// Serialize to bincode bytes.
    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        bincode::serialize(self).map_err(|e| format!("bincode serialize failed: {e}"))
    }

    /// Serialize to the exact same `CardPack` bincode byte stream as
    /// [`Self::to_bytes`], plus a compact sidecar [`CardPackIndex`] recording
    /// each card's `(offset, len)` byte slice inside `pack_bytes` and the tiny
    /// startup-enrichment metadata needed without deserializing every card.
    pub fn to_bytes_with_index(&self) -> Result<(Vec<u8>, Vec<u8>), String> {
        let mut pack_bytes = Vec::new();
        bincode::serialize_into(&mut pack_bytes, &self.manifest)
            .map_err(|e| format!("bincode serialize manifest failed: {e}"))?;
        let count = self.cards.len() as u64;
        bincode::serialize_into(&mut pack_bytes, &count)
            .map_err(|e| format!("bincode serialize card count failed: {e}"))?;

        let mut entries = Vec::with_capacity(self.cards.len());
        let mut enrichments = Vec::new();
        for card in &self.cards {
            let start = u32::try_from(pack_bytes.len())
                .map_err(|_| "cards.pack exceeded u32 byte offset".to_string())?;
            bincode::serialize_into(&mut pack_bytes, card)
                .map_err(|e| format!("bincode serialize card '{}' failed: {e}", card.card))?;
            let end = u32::try_from(pack_bytes.len())
                .map_err(|_| "cards.pack exceeded u32 byte length".to_string())?;
            entries.push(CardPackIndexEntry {
                card_id: card.card.clone(),
                offset: start,
                len: end - start,
                has_raw_declarative: card_has_raw_declarative(card),
                max_copies_override: card.deck_rule.as_ref().map(|r| r.max_copies),
            });
            let arts_dna_digivolve = card.dual.as_ref().is_some_and(|dual| {
                dual.option
                    .keywords
                    .iter()
                    .any(|kw| kw == "ArtsDnaDigivolve")
            });
            if card.ace_overflow.is_some()
                || !card.digixros_aliases.is_empty()
                || !card.also_treated_as.is_empty()
                || !card.alt_paths.is_empty()
                || arts_dna_digivolve
            {
                enrichments.push(CardPackEnrichment {
                    card_id: card.card.clone(),
                    ace_overflow: card.ace_overflow,
                    digixros_aliases: card.digixros_aliases.clone(),
                    also_treated_as: card.also_treated_as.clone(),
                    alt_paths: card.alt_paths.clone(),
                    arts_dna_digivolve,
                });
            }
        }
        let index = CardPackIndex {
            manifest: self.manifest.clone(),
            entries,
            enrichments,
        };
        let index_bytes = bincode::serialize(&index)
            .map_err(|e| format!("bincode serialize card pack index failed: {e}"))?;
        Ok((pack_bytes, index_bytes))
    }

    /// Deserialize only the current compiled layout. The manifest precedes
    /// cards in every supported envelope; inspect it before bincode can decode
    /// enum discriminants using a different CompiledStep layout.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        // The slice reader bounds-checks lengths before allocating; an I/O
        // reader could allocate from a corrupt manifest's length prefix.
        let manifest: PackManifest = bincode::deserialize(bytes)
            .map_err(|e| format!("bincode manifest deserialize failed: {e}"))?;
        if manifest.pack_version != PACK_FORMAT_VERSION {
            return Err(format!(
                "unsupported pack format '{}'; expected '{}'; rebuild this card pack",
                manifest.pack_version, PACK_FORMAT_VERSION,
            ));
        }
        bincode::deserialize(bytes).map_err(|e| format!("bincode deserialize failed: {e}"))
    }
}

impl CardPackIndex {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        let manifest: PackManifest = bincode::deserialize(bytes)
            .map_err(|e| format!("bincode index manifest deserialize failed: {e}"))?;
        if manifest.pack_version != PACK_FORMAT_VERSION {
            return Err(format!(
                "unsupported pack index format '{}'; expected '{}'; rebuild this card pack",
                manifest.pack_version, PACK_FORMAT_VERSION,
            ));
        }
        bincode::deserialize(bytes)
            .map_err(|e| format!("bincode pack index deserialize failed: {e}"))
    }
}

pub fn missing_required_raw_rust_fns(
    manifest: &PackManifest,
    raw_rust: &dyn RawRustRegistry,
) -> Vec<String> {
    manifest
        .required_raw_rust_fns
        .iter()
        .filter(|name| !raw_rust.contains_fn(name))
        .cloned()
        .collect()
}

pub fn required_raw_rust_fns_for_cards(cards: &[CompiledCard]) -> Vec<String> {
    let mut names = BTreeSet::new();
    for card in cards {
        collect_card_raw_rust_fns(card, &mut names);
    }
    names.into_iter().collect()
}

fn normalize_raw_rust_names<I, S>(names: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    names
        .into_iter()
        .map(Into::into)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn collect_card_raw_rust_fns(card: &CompiledCard, names: &mut BTreeSet<String>) {
    collect_optional_predicate_raw_rust_fns(card.use_requirement.as_ref(), names);
    if let Some(dual) = &card.dual {
        collect_optional_predicate_raw_rust_fns(dual.option.use_requirement.as_deref(), names);
    }
    for alt_path in &card.alt_paths {
        collect_alt_path_raw_rust_fns(alt_path, names);
    }
    for clause in &card.effects {
        collect_clause_raw_rust_fns(clause, names);
    }
}

fn collect_alt_path_raw_rust_fns(alt_path: &CompiledAltPath, names: &mut BTreeSet<String>) {
    if let Some(from) = &alt_path.from {
        collect_predicate_raw_rust_fns(from, names);
    }
    for material in &alt_path.materials {
        collect_predicate_raw_rust_fns(&material.filter, names);
    }
    if let Some(CompiledCost::Formula(formula)) = &alt_path.cost {
        collect_formula_raw_rust_fns(formula, names);
    }
    for step in &alt_path.extra_cost {
        collect_step_raw_rust_fns(step, names);
    }
    for step in &alt_path.on_burst_turn_end {
        collect_step_raw_rust_fns(step, names);
    }
}

fn collect_clause_raw_rust_fns(clause: &CompiledClause, names: &mut BTreeSet<String>) {
    match clause {
        CompiledClause::Triggered(triggered) => {
            if let Some(active_when) = &triggered.active_when {
                collect_predicate_raw_rust_fns(active_when, names);
            }
            if let Some(condition) = &triggered.condition {
                collect_predicate_raw_rust_fns(condition, names);
            }
            if let Some(trigger_if) = &triggered.trigger_if {
                collect_predicate_raw_rust_fns(trigger_if, names);
            }
            for step in &triggered.process {
                collect_step_raw_rust_fns(step, names);
            }
        }
        CompiledClause::Declarative(declarative) => {
            collect_declarative_raw_rust_fns(declarative, names);
        }
    }
}

fn collect_declarative_raw_rust_fns(
    declarative: &CompiledDeclarativeClause,
    names: &mut BTreeSet<String>,
) {
    match declarative {
        CompiledDeclarativeClause::Aura {
            active_when,
            target,
            ..
        } => {
            collect_optional_predicate_raw_rust_fns(active_when.as_ref(), names);
            collect_predicate_raw_rust_fns(target, names);
        }
        CompiledDeclarativeClause::CostReduction {
            active_when,
            when_any_ally_played,
            when_any_ally_used,
            condition,
            amount_fn,
            pay_cost,
            ..
        } => {
            collect_optional_predicate_raw_rust_fns(active_when.as_ref(), names);
            collect_optional_predicate_raw_rust_fns(when_any_ally_played.as_ref(), names);
            collect_optional_predicate_raw_rust_fns(when_any_ally_used.as_ref(), names);
            collect_optional_predicate_raw_rust_fns(condition.as_ref(), names);
            if let Some(formula) = amount_fn {
                collect_formula_raw_rust_fns(formula, names);
            }
            for step in pay_cost {
                collect_step_raw_rust_fns(step, names);
            }
        }
        CompiledDeclarativeClause::Replacement {
            active_when,
            process,
            ..
        } => {
            collect_optional_predicate_raw_rust_fns(active_when.as_ref(), names);
            for step in process {
                collect_step_raw_rust_fns(step, names);
            }
        }
        CompiledDeclarativeClause::Partition {
            active_when,
            sources,
            ..
        } => {
            collect_optional_predicate_raw_rust_fns(active_when.as_ref(), names);
            for source in sources {
                collect_predicate_raw_rust_fns(source, names);
            }
        }
        CompiledDeclarativeClause::GrantKeyword { active_when, .. } => {
            collect_optional_predicate_raw_rust_fns(active_when.as_ref(), names);
        }
        CompiledDeclarativeClause::Delay {
            active_when,
            process,
            ..
        } => {
            collect_optional_predicate_raw_rust_fns(active_when.as_ref(), names);
            for step in process {
                collect_step_raw_rust_fns(step, names);
            }
        }
        CompiledDeclarativeClause::LinkRequirement { filter, .. } => {
            collect_predicate_raw_rust_fns(filter, names);
        }
        CompiledDeclarativeClause::LinkCondition { filter, .. } => {
            collect_predicate_raw_rust_fns(filter, names);
        }
        CompiledDeclarativeClause::UseCostIncrease { amount, .. } => {
            collect_formula_raw_rust_fns(amount, names);
        }
        CompiledDeclarativeClause::Succession {
            active_when,
            filter,
            ..
        } => {
            collect_optional_predicate_raw_rust_fns(active_when.as_ref(), names);
            collect_predicate_raw_rust_fns(filter, names);
        }
        CompiledDeclarativeClause::FloodGate {
            active_when,
            target,
            ..
        } => {
            collect_optional_predicate_raw_rust_fns(active_when.as_ref(), names);
            if let Some(target) = target {
                collect_predicate_raw_rust_fns(target, names);
            }
        }
        CompiledDeclarativeClause::AltPathRegistration {
            active_when,
            applies_to,
            registers,
            ..
        } => {
            collect_optional_predicate_raw_rust_fns(active_when.as_ref(), names);
            collect_optional_predicate_raw_rust_fns(applies_to.as_ref(), names);
            collect_alt_path_raw_rust_fns(registers, names);
        }
        CompiledDeclarativeClause::RawRust { fn_name, .. } => {
            names.insert(fn_name.clone());
        }
        CompiledDeclarativeClause::AceOverflow { .. } => {}
    }
}

fn collect_step_raw_rust_fns(step: &CompiledStep, names: &mut BTreeSet<String>) {
    match step {
        CompiledStep::PaySourcePrefix { host_filter, .. } => {
            collect_predicate_raw_rust_fns(host_filter, names)
        }
        CompiledStep::AddDpModifier { value, .. } => {
            collect_modifier_value_raw_rust_fns(value, names);
        }
        CompiledStep::AddModifier { target, value, .. } => {
            if let CompiledModifierTarget::Filter(filter) = target {
                collect_predicate_raw_rust_fns(filter, names);
            }
            collect_modifier_value_raw_rust_fns(value, names);
        }
        CompiledStep::AddPlayerModifier { .. } => {}
        CompiledStep::SelectOwnPermanent { filter, .. }
        | CompiledStep::SelectOpponentPermanent { filter, .. }
        | CompiledStep::SelectHand { filter, .. }
        | CompiledStep::UseOptionFromHand { filter, .. }
        | CompiledStep::UseOptionFromTrash { filter, .. }
        | CompiledStep::SelectTrash { filter, .. }
        | CompiledStep::SelectMaterial { filter, .. }
        | CompiledStep::SelectReveal { filter, .. }
        | CompiledStep::SelectSecurity { filter, .. }
        | CompiledStep::SelectCountCappedMulti { filter, .. }
        | CompiledStep::SelectZoneCards { filter, .. }
        | CompiledStep::LinkToOwnDigimon { filter, .. } => {
            collect_predicate_raw_rust_fns(filter, names);
        }
        CompiledStep::SelectUnionZone {
            filter,
            zone_filters,
            material_carrier_filter,
            ..
        } => {
            collect_predicate_raw_rust_fns(filter, names);
            for pred in [
                &zone_filters.hand,
                &zone_filters.trash,
                &zone_filters.material,
                material_carrier_filter,
            ]
            .into_iter()
            .flatten()
            {
                collect_predicate_raw_rust_fns(pred, names);
            }
        }
        CompiledStep::SelectRevealBuckets { buckets, .. } => {
            for bucket in buckets {
                if let Some(filter) = &bucket.filter {
                    collect_predicate_raw_rust_fns(filter, names);
                }
            }
        }
        CompiledStep::If {
            condition,
            then,
            else_branch,
        } => {
            collect_predicate_raw_rust_fns(condition, names);
            for step in then {
                collect_step_raw_rust_fns(step, names);
            }
            for step in else_branch {
                collect_step_raw_rust_fns(step, names);
            }
        }
        CompiledStep::ForEach { over, body, .. } => {
            collect_predicate_raw_rust_fns(over, names);
            for step in body {
                collect_step_raw_rust_fns(step, names);
            }
        }
        CompiledStep::DeleteAllPermanents { over, .. } | CompiledStep::ReturnAllToHand {over,..} | CompiledStep::ReturnAllToDeck {over,..} => {
            collect_predicate_raw_rust_fns(over, names);
        }
        CompiledStep::ForEachRemaining { body, .. }
        | CompiledStep::PerSelectedCardsRemaining { body, .. }
        | CompiledStep::PerSelected { body, .. }
        | CompiledStep::ScheduleDelayed { body, .. }
        | CompiledStep::AsSelectingPlayer { body, .. } => {
            for step in body {
                collect_step_raw_rust_fns(step, names);
            }
        }
        CompiledStep::Optional(body) => {
            for step in body {
                collect_step_raw_rust_fns(step, names);
            }
        }
        CompiledStep::RawRust { fn_name, .. } => {
            names.insert(fn_name.clone());
        }
        CompiledStep::DeDigivolve { amount_fn, .. } => {
            if let Some(formula) = amount_fn {
                collect_formula_raw_rust_fns(formula, names);
            }
        }
        _ => {}
    }
}

fn collect_modifier_value_raw_rust_fns(
    value: &CompiledModifierValue,
    names: &mut BTreeSet<String>,
) {
    if let CompiledModifierValue::Formula(formula) = value {
        collect_formula_raw_rust_fns(formula, names);
    }
}

fn collect_optional_predicate_raw_rust_fns(
    predicate: Option<&CompiledPredicate>,
    names: &mut BTreeSet<String>,
) {
    if let Some(predicate) = predicate {
        collect_predicate_raw_rust_fns(predicate, names);
    }
}

fn collect_predicate_raw_rust_fns(predicate: &CompiledPredicate, names: &mut BTreeSet<String>) {
    for dp in [
        &predicate.level_lte,
        &predicate.level_gte,
        &predicate.play_cost_lte,
        &predicate.dp_eq,
        &predicate.dp_lte,
        &predicate.dp_gte,
        &predicate.stack_size_lte,
        &predicate.stack_size_gte,
        &predicate.materials_count_lte,
        &predicate.materials_count_gte,
        &predicate.memory_lte,
        &predicate.memory_gte,
        &predicate.security_count_lte,
        &predicate.security_count_gte,
        &predicate.total_security_count_lte,
        &predicate.total_security_count_gte,
        &predicate.total_security_count_eq,
        &predicate.face_up_security_count_lte,
        &predicate.face_up_security_count_gte,
        &predicate.opponent_face_up_security_count_lte,
        &predicate.opponent_face_up_security_count_gte,
        &predicate.effect_deleted_opponent_digimon_dp_gte,
    ]
    .into_iter()
    .flatten()
    {
        if let CompiledDpConstraint::Formula(formula) = dp {
            collect_formula_raw_rust_fns(formula, names);
        }
    }
    if let Some(inner) = &predicate.cost_target_permanent {
        collect_predicate_raw_rust_fns(inner, names);
    }
    if let Some(has_inherited) = &predicate.has_inherited {
        collect_predicate_raw_rust_fns(has_inherited, names);
    }
    if let Some((filter, _)) = &predicate.source_count {
        collect_predicate_raw_rust_fns(filter, names);
    }
    if let Some((filter, _)) = &predicate.link_card_count {
        collect_predicate_raw_rust_fns(filter, names);
    }
    if let Some(ssc) = &predicate.self_source_count {
        if let Some(filter) = &ssc.filter {
            collect_predicate_raw_rust_fns(filter, names);
        }
        if let CompiledDpConstraint::Formula(formula) = &ssc.value {
            collect_formula_raw_rust_fns(formula, names);
        }
    }
    if let Some(distinct) = &predicate.distinct_named_count_gte {
        collect_predicate_raw_rust_fns(&distinct.filter, names);
    }
    if let Some(distinct) = &predicate.distinct_colors_gte {
        collect_predicate_raw_rust_fns(&distinct.filter, names);
    }
    for aggregate in [
        &predicate.count_lte,
        &predicate.count_gte,
        &predicate.level_sum_gte,
    ]
    .into_iter()
    .flatten()
    {
        if let CompiledDpConstraint::Formula(formula) = &aggregate.n {
            collect_formula_raw_rust_fns(formula, names);
        }
        collect_predicate_raw_rust_fns(&aggregate.filter, names);
    }
    for existential in [
        &predicate.any_permanent,
        &predicate.any_field_permanent,
        &predicate.no_permanent,
        &predicate.all_permanents,
    ]
    .into_iter()
    .flatten()
    {
        collect_predicate_raw_rust_fns(&existential.predicate, names);
    }
    for child in predicate
        .all_of
        .iter()
        .chain(&predicate.any_of)
        .chain(&predicate.none_of)
    {
        collect_predicate_raw_rust_fns(child, names);
    }
    if let Some(not) = &predicate.not {
        collect_predicate_raw_rust_fns(not, names);
    }
    if let Some(inner) = &predicate.event_target_had_source_matching {
        collect_predicate_raw_rust_fns(inner, names);
    }
}

fn collect_formula_raw_rust_fns(formula: &CompiledFormula, names: &mut BTreeSet<String>) {
    match formula {
        CompiledFormula::RawRust(name) => {
            names.insert(name.clone());
        }
        CompiledFormula::FloorDiv(args)
        | CompiledFormula::Max(args)
        | CompiledFormula::Min(args)
        | CompiledFormula::Subtract(args)
        | CompiledFormula::Multiply(args) => {
            for arg in args {
                collect_formula_raw_rust_fns(arg, names);
            }
        }
        CompiledFormula::BasePerDelta { per, .. } => {
            collect_per_selector_raw_rust_fns(per, names);
        }
        CompiledFormula::SourceStackCount { filter, .. }
        | CompiledFormula::SourceStackDpSum { filter, .. } => {
            if let Some(filter) = filter {
                collect_predicate_raw_rust_fns(filter, names);
            }
        }
        CompiledFormula::Literal(_)
        | CompiledFormula::SourceDp
        | CompiledFormula::SourceMaterialCount
        | CompiledFormula::EventTargetLevel
        | CompiledFormula::SourceColorCount
        | CompiledFormula::Aggregate(_)
        | CompiledFormula::AggregateScoped { .. }
        | CompiledFormula::BindingDp(_)
        | CompiledFormula::BindingPlayCost(_)
        | CompiledFormula::BindingValue(_)
        | CompiledFormula::LastDeletedDp => {}
    }
}

fn collect_per_selector_raw_rust_fns(sel: &CompiledPerSelector, names: &mut BTreeSet<String>) {
    match sel {
        CompiledPerSelector::FilteredCardCountInZoneScoped { filter, .. } => {
            collect_predicate_raw_rust_fns(filter, names);
        }
        CompiledPerSelector::DistinctColorsCountScoped {
            filter: Some(filter),
            ..
        }
        | CompiledPerSelector::DistinctNamesCountScoped {
            filter: Some(filter),
            ..
        } => {
            collect_predicate_raw_rust_fns(filter, names);
        }
        CompiledPerSelector::SourceStackCountFiltered {
            filter: Some(filter),
        } => {
            collect_predicate_raw_rust_fns(filter, names);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiled::*;
    use crate::raw_rust_registry::StubRegistry;

    #[test]
    fn empty_pack_round_trips() {
        let pack = CardPack::new("test", vec![]);
        assert_eq!(pack.manifest.pack_version, PACK_FORMAT_VERSION);
        let bytes = pack.to_bytes().unwrap();
        let reparsed = CardPack::from_bytes(&bytes).unwrap();
        assert_eq!(reparsed.manifest.pack_id, "test");
        assert_eq!(reparsed.cards.len(), 0);
    }

    #[test]
    fn pack_with_one_card_round_trips() {
        let card = CompiledCard {
            deck_rule: None,
            card: "X-1".into(),
            name: "Test".into(),
            kind: CompiledCardKind::Option,
            level: None,
            color: vec![CompiledColor::Red],
            cost: Some(0),
            dp: None,
            traits: vec![],
            form: None,
            attribute: Vec::new(),
            ace_overflow: None,
            identity: None,
            digixros_aliases: vec![],
            also_treated_as: vec![],
            dual: None,
            use_requirement: None,
            alt_paths: vec![],
            effects: vec![],
        };
        let pack = CardPack::new("test", vec![card.clone()]);
        let bytes = pack.to_bytes().unwrap();
        let reparsed = CardPack::from_bytes(&bytes).unwrap();
        assert_eq!(reparsed.cards, vec![card]);
    }

    #[test]
    fn pack_metadata_collects_required_raw_rust_fns() {
        let card = CompiledCard {
            deck_rule: None,
            card: "X-RAW".into(),
            name: "Raw".into(),
            kind: CompiledCardKind::Digimon,
            level: Some(3),
            color: vec![CompiledColor::Red],
            cost: Some(3),
            dp: Some(2000),
            traits: vec![],
            form: None,
            attribute: Vec::new(),
            ace_overflow: None,
            identity: None,
            digixros_aliases: vec![],
            also_treated_as: vec![],
            dual: Some(CompiledDual {
                digimon: CompiledDualDigimon {
                    level: 3,
                    dp: 2000,
                    colors: vec![CompiledColor::Red],
                    traits: vec![],
                    effect_text: String::new(),
                    inherited_text: String::new(),
                    effects: vec![],
                },
                option: CompiledDualOption {
                    use_cost: 3,
                    colors: vec![CompiledColor::Red],
                    effect_text: String::new(),
                    security_text: String::new(),
                    keywords: vec![],
                    use_requirement: Some(Box::new(CompiledPredicate {
                        any_field_permanent: Some(Box::new(CompiledExistential {
                            of: CompiledPlayerRef::You,
                            predicate: CompiledPredicate {
                                dp_gte: Some(CompiledDpConstraint::Formula(
                                    CompiledFormula::RawRust(
                                        "dual_use_req_nested_formula_fn".into(),
                                    ),
                                )),
                                ..Default::default()
                            },
                        })),
                        ..Default::default()
                    })),
                    effects: vec![],
                },
            }),
            use_requirement: Some(CompiledPredicate {
                dp_lte: Some(CompiledDpConstraint::Formula(CompiledFormula::RawRust(
                    "use_req_formula_fn".into(),
                ))),
                ..Default::default()
            }),
            alt_paths: vec![],
            effects: vec![
                CompiledClause::Declarative(CompiledDeclarativeClause::RawRust {
                    fn_name: "whole_clause_fn".into(),
                    triggers: vec![],
                    scope: CompiledScope::FaceUp,
                    summary: None,
                    summary_key: None,
                }),
                CompiledClause::Triggered(CompiledTriggeredClause {
                    when: vec![CompiledTiming::OnPlay],
                    scope: CompiledScope::FaceUp,
                    active_when: None,
                    condition: None,
                    trigger_if: None,
                    timing_conditions: Vec::new(),
                    optional: false,
                    outer_prompt: false,
                    requires_target_to_activate: false,
                    opt_group: None,
                    once_per_turn: false,
                    as_option_effect: false,
                    max_per_turn: None,
                    process: vec![CompiledStep::RawRust {
                        fn_name: "step_fn".into(),
                        consumes: vec![],
                        binds: vec![],
                    }],
                    summary: None,
                    summary_key: None,
                }),
                CompiledClause::Declarative(CompiledDeclarativeClause::CostReduction {
                    set_cost: None,
                    scope: CompiledScope::FaceUp,
                    active_when: None,
                    reduction_timing: None,
                    when_playing_this: true,
                    when_digivolving_this: false,
                    when_any_ally_played: None,
                    when_any_ally_used: None,
                    when_any_ally_digivolves_into: None,
                    condition: None,
                    optional: false,
                    once_per_turn: false,
                    amount: None,
                    bonus_condition: None,
                    bonus_amount: None,
                    amount_fn: Some(CompiledFormula::Max(vec![
                        CompiledFormula::RawRust("formula_fn".into()),
                        CompiledFormula::BasePerDelta {
                            base: 0,
                            per: CompiledPerSelector::FilteredCardCountInZoneScoped {
                                zone: CompiledZone::Trash,
                                of: CompiledPlayerRef::Any,
                                filter: Box::new(CompiledPredicate {
                                    dp_lte: Some(CompiledDpConstraint::Formula(
                                        CompiledFormula::RawRust(
                                            "filtered_count_formula_fn".into(),
                                        ),
                                    )),
                                    ..Default::default()
                                }),
                            },
                            delta: 1,
                        },
                    ])),
                    pay_cost: vec![],
                    summary: None,
                    summary_key: None,
                }),
            ],
        };

        let pack = CardPack::from_compiled_cards("raw-pack", vec![card]);
        assert_eq!(
            pack.manifest.required_raw_rust_fns,
            vec![
                "dual_use_req_nested_formula_fn",
                "filtered_count_formula_fn",
                "formula_fn",
                "step_fn",
                "use_req_formula_fn",
                "whole_clause_fn"
            ]
        );
    }

    #[test]
    fn missing_required_raw_rust_fns_reports_manifest_gaps() {
        let pack = CardPack::new_with_required_raw_rust_fns(
            "raw-pack",
            vec![],
            ["present_fn", "missing_fn"],
        );
        let registry = StubRegistry::with(["present_fn"]);
        assert_eq!(
            missing_required_raw_rust_fns(&pack.manifest, &registry),
            vec!["missing_fn"]
        );
    }
}
