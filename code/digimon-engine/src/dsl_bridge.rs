//! Bridge between engine-side `CardData` and DSL-side `CardDataDb`.
//! Lives in digimon-engine (not digimon-dsl) because it depends on the
//! engine's card_data + enums. digimon-dsl stays engine-agnostic so
//! build.rs can use it without a circular dependency.

use digimon_dsl::compiled::{
    CompiledAltPath, CompiledAltPathKind, CompiledCard, CompiledCardKind, CompiledColor,
    CompiledCost, CompiledPredicate,
};
use digimon_dsl::errors::DslError;
use digimon_dsl::loader::{CardDataDb, CardDataRow};
use digimon_dsl::spec::{CardKind, ColorSpec};
use std::collections::HashMap;
use std::path::Path as StdPath;

use crate::card_data::{CardData, DnaCost, DnaRequirement};

pub struct RealCardDataAdapter {
    cards: HashMap<String, RealRow>,
}

struct RealRow {
    name: String,
    kind: CardKind,
    level: Option<u8>,
    dp: Option<i32>,
    cost: Option<i32>,
    colors: Vec<ColorSpec>,
}

impl RealCardDataAdapter {
    pub fn from_path(path: &StdPath) -> Result<Self, DslError> {
        let raw = std::fs::read_to_string(path).map_err(|e| DslError::Io {
            path: path.display().to_string(),
            source: e,
        })?;
        let parsed = crate::card_data::CardData::load_from_str(&raw).map_err(|e| DslError::Io {
            path: path.display().to_string(),
            source: std::io::Error::new(std::io::ErrorKind::InvalidData, format!("{e}")),
        })?;
        let mut cards = HashMap::new();
        for (card_id, data) in parsed {
            let kind = engine_card_kind_to_dsl(data.card_kind);
            let level = data.digimon_level();
            let dp = data.digimon_dp();
            let cost = data
                .option_use_cost()
                .map(i32::from)
                .or(Some(data.play_cost as i32));
            let colors = data
                .digimon_colors()
                .iter()
                .map(|c| engine_color_to_dsl(*c))
                .collect();
            cards.insert(
                card_id,
                RealRow {
                    name: data.card_name,
                    kind,
                    level,
                    dp,
                    cost,
                    colors,
                },
            );
        }
        Ok(Self { cards })
    }
}

fn engine_card_kind_to_dsl(k: crate::enums::CardKind) -> CardKind {
    use crate::enums::CardKind as E;
    match k {
        E::Digimon => CardKind::Digimon,
        E::Tamer => CardKind::Tamer,
        E::Option => CardKind::Option,
        E::DigiEgg => CardKind::DigiEgg,
        E::Token => CardKind::Token,
        E::Dual => CardKind::Dual,
    }
}

fn engine_color_to_dsl(c: crate::enums::CardColor) -> ColorSpec {
    use crate::enums::CardColor as E;
    match c {
        E::Red => ColorSpec::Red,
        E::Blue => ColorSpec::Blue,
        E::Yellow => ColorSpec::Yellow,
        E::Green => ColorSpec::Green,
        E::Black => ColorSpec::Black,
        E::Purple => ColorSpec::Purple,
        E::White => ColorSpec::White,
    }
}

impl CardDataDb for RealCardDataAdapter {
    fn lookup(&self, card_id: &str) -> Option<CardDataRow<'_>> {
        self.cards.get(card_id).map(|r| CardDataRow {
            name: &r.name,
            kind: r.kind,
            level: r.level,
            dp: r.dp,
            cost: r.cost,
            colors: &r.colors,
        })
    }
}

/// Thread compiled DSL DNA alt-path metadata into engine `CardData`.
///
/// The engine already decides whether a hand card can DNA digivolve from
/// `CardData::dna_costs`; this adapter lets DSL-authored `alt_paths:
/// kind: dna_digivolve` populate that same runtime surface without adding a
/// second DNA metadata model.
pub fn enrich_card_data_with_dsl_alt_paths(
    cards: &mut HashMap<String, CardData>,
    registry: &digimon_dsl::CardRegistry,
) -> usize {
    let mut inserted = 0;
    if let Some(enrichments) = registry.enrichments() {
        let apply = |card: &mut CardData, e: &digimon_dsl::pack::CardPackEnrichment| -> usize {
            card.ace_overflow = e.ace_overflow;
            card.digixros_aliases = e.digixros_aliases.clone();
            card.also_treated_as = e.also_treated_as.clone();
            if e.arts_dna_digivolve {
                if let Some(dual) = card.dual.as_mut() {
                    if !dual
                        .option
                        .keywords
                        .contains(&crate::enums::Keyword::ArtsDnaDigivolve)
                    {
                        dual.option
                            .keywords
                            .push(crate::enums::Keyword::ArtsDnaDigivolve);
                    }
                }
            }
            let mut added = 0;
            for dna_cost in e.alt_paths.iter().filter_map(compiled_dna_cost) {
                if !card.dna_costs.contains(&dna_cost) {
                    card.dna_costs.push(dna_cost);
                    added += 1;
                }
            }
            added
        };

        // Test runners routinely pass 1-20 card DBs while the embedded pack
        // holds ~5,000 enrichments. When `cards` is smaller, index the static
        // enrichment slice once and probe only the cards present.
        if cards.len() < enrichments.len() {
            if let Ok(embedded) = crate::dsl_registry::from_embedded_cached() {
                if embedded
                    .enrichments()
                    .is_some_and(|emb| std::ptr::eq(emb.as_ptr(), enrichments.as_ptr()))
                {
                    static EMBEDDED_INDEX: std::sync::OnceLock<HashMap<String, usize>> =
                        std::sync::OnceLock::new();
                    let index = EMBEDDED_INDEX.get_or_init(|| {
                        enrichments
                            .iter()
                            .enumerate()
                            .map(|(i, e)| (e.card_id.clone(), i))
                            .collect()
                    });
                    for (card_id, card) in cards.iter_mut() {
                        if let Some(&idx) = index.get(card_id) {
                            inserted += apply(card, &enrichments[idx]);
                        }
                    }
                    return inserted;
                }
            }
        }

        for e in enrichments {
            let Some(card) = cards.get_mut(&e.card_id) else {
                continue;
            };
            inserted += apply(card, e);
        }
        return inserted;
    }
    for (card_id, compiled) in registry.iter() {
        let Some(card) = cards.get_mut(card_id) else {
            continue;
        };
        card.ace_overflow = compiled.ace_overflow;
        card.digixros_aliases = compiled.digixros_aliases.clone();
        card.also_treated_as = compiled.also_treated_as.clone();
        if let (Some(dual), Some(compiled_dual)) = (&mut card.dual, &compiled.dual) {
            if compiled_dual.option.keywords.iter().any(|kw| kw == "ArtsDnaDigivolve")
                && !dual.option.keywords.contains(&crate::enums::Keyword::ArtsDnaDigivolve)
            {
                dual.option.keywords.push(crate::enums::Keyword::ArtsDnaDigivolve);
            }
        }
        let authored: Vec<_> = compiled_dna_costs(compiled).collect();
        for dna_cost in &authored {
            let legacy = legacy_dna_cost(dna_cost);
            if &legacy != dna_cost && !authored.contains(&legacy) {
                card.dna_costs.retain(|cost| cost != &legacy);
            }
        }
        for dna_cost in authored {
            if !card.dna_costs.contains(&dna_cost) {
                card.dna_costs.push(dna_cost);
                inserted += 1;
            }
        }
    }
    inserted
}

fn legacy_dna_cost(cost: &DnaCost) -> DnaCost {
    let mut legacy = cost.clone();
    for requirement in [&mut legacy.requirement1, &mut legacy.requirement2] {
        let name = std::mem::take(&mut requirement.name_is);
        if requirement.name_contains.is_empty() {
            requirement.name_contains = name;
        }
    }
    legacy
}

fn compiled_dna_costs(card: &CompiledCard) -> impl Iterator<Item = DnaCost> + '_ {
    card.alt_paths
        .iter()
        .filter_map(|path| compiled_dna_cost(path))
}

fn compiled_dna_cost(path: &CompiledAltPath) -> Option<DnaCost> {
    if !matches!(path.kind, CompiledAltPathKind::DnaDigivolve) {
        return None;
    }
    compiled_alt_path_dna_cost(path)
}

pub(crate) fn compiled_alt_path_dna_cost(path: &CompiledAltPath) -> Option<DnaCost> {
    if path.materials.len() != 2 {
        return None;
    }
    let memory_cost = match &path.cost {
        Some(CompiledCost::Literal(n)) => i16::try_from(*n).ok()?,
        None => 0,
        Some(CompiledCost::Formula(_)) => return None,
    };

    Some(DnaCost {
        requirement1: compiled_dna_requirement(&path.materials[0].filter)?,
        requirement2: compiled_dna_requirement(&path.materials[1].filter)?,
        memory_cost,
    })
}

fn compiled_dna_requirement(pred: &CompiledPredicate) -> Option<DnaRequirement> {
    if let Some(kind) = pred.kind {
        if !matches!(kind, CompiledCardKind::Digimon) {
            return None;
        }
    }

    let any_of_colors: Option<Vec<CompiledColor>> = if pred.any_of.is_empty() {
        None
    } else {
        let mut colors = Vec::with_capacity(pred.any_of.len());
        for branch in &pred.any_of {
            let Some(c) = branch.color_is else {
                return None;
            };
            let expected = CompiledPredicate {
                color_is: Some(c),
                ..CompiledPredicate::default()
            };
            if branch != &expected {
                return None;
            }
            colors.push(c);
        }
        Some(colors)
    };

    let mut supported = CompiledPredicate::default();
    supported.kind = pred.kind;
    supported.level_eq = pred.level_eq;
    supported.color_is = pred.color_is;
    supported.color_only = pred.color_only.clone();
    supported.any_of = pred.any_of.clone();
    supported.name_is = pred.name_is.clone();
    supported.name_contains = pred.name_contains.clone();
    // "w/[X] in text" (in_text_contains) lowers to the requirement's
    // `text_contains`, searched over the whole-card text surface.
    supported.in_text_contains = pred.in_text_contains.clone();
    if &supported != pred {
        return None;
    }

    let card_colors = if let Some(colors) = any_of_colors {
        colors.into_iter().map(compiled_color_to_engine).collect()
    } else {
        pred.color_only
            .clone()
            .unwrap_or_else(|| pred.color_is.into_iter().collect())
            .into_iter()
            .map(compiled_color_to_engine)
            .collect()
    };

    Some(DnaRequirement {
        level: pred.level_eq.unwrap_or(0),
        card_colors,
        name_is: pred.name_is.clone().unwrap_or_default(),
        name_contains: pred.name_contains.clone().unwrap_or_default(),
        text_contains: pred.in_text_contains.clone().unwrap_or_default(),
    })
}

fn compiled_color_to_engine(color: CompiledColor) -> crate::enums::CardColor {
    match color {
        CompiledColor::Red => crate::enums::CardColor::Red,
        CompiledColor::Blue => crate::enums::CardColor::Blue,
        CompiledColor::Yellow => crate::enums::CardColor::Yellow,
        CompiledColor::Green => crate::enums::CardColor::Green,
        CompiledColor::Black => crate::enums::CardColor::Black,
        CompiledColor::Purple => crate::enums::CardColor::Purple,
        CompiledColor::White => crate::enums::CardColor::White,
    }
}

#[cfg(test)]
mod dna_requirement_tests {
    use super::*;

    #[test]
    fn in_text_contains_lowers_to_the_requirement_text() {
        // BT20-081: "[DNA Digivolve] [Fenriloogamon] + yellow Lv.6 w/[Pulsemon]
        // in text". The text must survive lowering, never be dropped.
        let mut pred = CompiledPredicate::default();
        pred.level_eq = Some(6);
        pred.color_is = Some(CompiledColor::Yellow);
        pred.in_text_contains = Some("Pulsemon".to_string());
        let req = compiled_dna_requirement(&pred).expect("lowers");
        assert_eq!(req.level, 6);
        assert_eq!(req.card_colors, vec![crate::enums::CardColor::Yellow]);
        assert_eq!(req.text_contains, "Pulsemon");
    }
}
