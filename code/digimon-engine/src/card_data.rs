use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

use crate::enums::{CardColor, CardKind};

/// Match a rules-name substring with verified language-standardization exceptions.
/// The twelve English pairs in Bandai Language Standardization Rules (2026-05-29),
/// pp. 2-4, 10, 12. See docs/digimon-rules/english-name-standardization.md.
/// Apply this per name so a different granted alias can still satisfy the query.
pub fn rules_name_contains(name: &str, needle: &str) -> bool {
    let name = name.to_lowercase();
    let needle = needle.to_lowercase();
    // Combined DUAL metadata must not bypass an exact face-name exclusion.
    // Each face can satisfy the query independently; never join across faces.
    name.split('/').map(str::trim).any(|name| {
        let excluded = matches!(
            (name, needle.as_str()),
            ("pagumon", "agumon")
                | ("demiveemon", "vee" | "veemon")
                | ("kendogarurumon", "garurumon")
                | ("burninggreymon" | "dorugreymon" | "dexdorugreymon", "greymon")
                | ("indramon", "dramon")
                | ("beelstarmon" | "beelstarmon (x antibody)", "starmon")
                | ("blimpmon" | "masterblimpmon", "impmon")
        );
        !excluded && name.contains(&needle)
    })
}

/// Digivolution cost entry from cards.json.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvoCost {
    pub card_color: u8,
    pub level: u8,
    pub memory_cost: u16,
}

/// One half of a DNA digivolve cost — a constraint that one of the two
/// sacrificed materials must satisfy. Mirror of Python's `DnaRequirement`
/// in `digimon_gym/engine/data/evo_cost.py`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DnaRequirement {
    /// Required level. 0 means "any level" (name/text-only requirement).
    #[serde(default)]
    pub level: u8,
    /// Color constraint. Empty means any color. Multiple entries come
    /// from slash-color printed text (e.g. "Blue/Purple Lv.6" — either
    /// a Blue or a Purple material satisfies the half). The `card_color`
    /// alias accepts the pre-migration scalar shape so cards.json files
    /// emitted before the multi-color pipeline still deserialize.
    #[serde(
        default,
        alias = "card_color",
        deserialize_with = "deserialize_card_colors"
    )]
    pub card_colors: Vec<CardColor>,
    /// Exact card name. Empty = no exact-name constraint.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name_is: String,
    /// Case-insensitive substring against `card_name`. Empty = no constraint.
    #[serde(default)]
    pub name_contains: String,
    /// Case-insensitive substring against `effect_text`. Empty = no constraint.
    #[serde(default)]
    pub text_contains: String,
}

/// Accept the integer form used throughout `cards.json` (`card_colors: [1, 3]`
/// — the same `parse_card_color` mapping the top-level `card_colors` field
/// and evo-cost entries use), as well as the name-string forms
/// (`["Blue", "Purple"]` / `"Blue"`) for resilience. Scalar variants of
/// each are accepted too. `#[serde(default)]` covers absent/null.
///
/// Historically this only accepted name strings, which silently mismatched
/// the integer convention everywhere else in `cards.json`. That mismatch
/// went unnoticed because `dna_costs` — the sole consumer — was never
/// populated; populating it (e.g. AD1-011 Paildramon DNA digivolve) is what
/// surfaced it.
fn deserialize_card_colors<'de, D>(deserializer: D) -> Result<Vec<CardColor>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize;
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Form {
        // Integer forms first — the cards.json convention.
        ManyInt(Vec<u8>),
        OneInt(u8),
        // Name-string forms (CardColor's derived Deserialize reads variant
        // names) for backward/forward resilience.
        Many(Vec<CardColor>),
        One(CardColor),
    }
    match Option::<Form>::deserialize(deserializer)? {
        Some(Form::ManyInt(v)) => Ok(v.into_iter().map(parse_card_color).collect()),
        Some(Form::OneInt(c)) => Ok(vec![parse_card_color(c)]),
        Some(Form::Many(v)) => Ok(v),
        Some(Form::One(c)) => Ok(vec![c]),
        None => Ok(vec![]),
    }
}

/// A DNA digivolve cost entry. Two requirements plus a memory cost.
/// Mirror of Python's `DnaCost` in `digimon_gym/engine/data/evo_cost.py`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DnaCost {
    pub requirement1: DnaRequirement,
    pub requirement2: DnaRequirement,
    #[serde(default)]
    pub memory_cost: i16,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DualCardData {
    pub digimon: DualDigimonFace,
    pub option: DualOptionFace,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DualDigimonFace {
    pub level: u8,
    pub dp: i32,
    pub colors: Vec<CardColor>,
    pub traits: Vec<String>,
    pub evo_costs: Vec<EvoCost>,
    #[serde(default)]
    pub effect_text: String,
    #[serde(default)]
    pub inherited_text: String,
    #[serde(default)]
    pub keywords: Vec<crate::enums::Keyword>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DualOptionFace {
    pub use_cost: u16,
    pub colors: Vec<CardColor>,
    #[serde(default)]
    pub effect_text: String,
    #[serde(default)]
    pub security_text: String,
    #[serde(default)]
    pub keywords: Vec<crate::enums::Keyword>,
}

/// Static card metadata loaded from cards.json.
/// One instance per unique card_id, shared across all game instances.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CardData {
    pub card_id: String,
    pub card_name: String,
    pub card_kind: CardKind,
    pub level: Option<u8>,
    pub dp: Option<i32>,
    pub play_cost: u16,
    pub colors: Vec<CardColor>,
    pub traits: Vec<String>,
    pub evo_costs: Vec<EvoCost>,
    /// DNA digivolve costs. Empty for cards without a DNA variant.
    /// Currently defaults to empty for every card loaded from cards.json —
    /// the JSON export pipeline doesn't yet emit this field (§4.5b).
    #[serde(default)]
    pub dna_costs: Vec<DnaCost>,
    pub effect_text: String,
    pub inherited_text: String,
    pub security_text: String,
    /// A link card's printed link effect (general_rule.pdf 2-3-11-4-6), from
    /// cards.json's `link_effect_description_eng`. A Digimon gains it while this
    /// card is one of its link cards (4-3-5), never while the card is one of its
    /// digivolution cards: that is `inherited_text` (4-3-3), and a link card isn't
    /// a stacked card (4-9-2). "[X] in its text" searches don't read it: the
    /// official ruling enumerating that text lists no link effects, and DCGO's
    /// `CardSource.HasText` skips `LinkEffect`.
    #[serde(default)]
    pub link_text: String,
    /// Printed special requirement wording (compatibility `xros_req`).
    /// Searchable card text, separate from effects and numeric route costs.
    #[serde(default)]
    pub requirement_text: String,
    pub effect_class_name: String,
    /// Stable integer index from cards.json (1-based; 0 = unset/legacy).
    /// This is the source of truth for tensor encoding — must match Python.
    /// See docs/RUST_ENGINE_API.md §11 and card_registry.rs.
    #[serde(default)]
    pub index: u16,
    /// Normalized ID (index / CAPACITY) from cards.json. 0.0 if unset.
    #[serde(default)]
    pub norm_id: f32,
    /// Keywords printed on the card's face (Rush, Jamming, Blocker, etc.),
    /// parsed from effect_text / inherited_text / security_text at load
    /// time via parse_printed_keywords. Distinct from modifier-granted
    /// keywords managed by ModifierRegistry. The unified Game::has_keyword
    /// query considers both sources.
    #[serde(default)]
    pub keywords: Vec<crate::enums::Keyword>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ace_overflow: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dual: Option<DualCardData>,
    /// Alternate names visible only to DigiXros material matching.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub digixros_aliases: Vec<String>,
    /// Static identity aliases — "this card is also treated as [Other
    /// Name]" (DCGO `ChangeCardNamesClass`). Populated from DSL-authored
    /// `also_treated_as`; honored by generic name-matching predicates
    /// (`name_is` / `name_contains` / `name_in`) and by
    /// `CardSource::card_names` / `contains_card_name` in every zone.
    /// Unlike `digixros_aliases`, NOT scoped to DigiXros recipes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also_treated_as: Vec<String>,
}

/// Raw JSON shape from cards.json — matches the actual file format.
///
/// `dp`, `level`, and `play_cost` accept both `null` (production) and `-1`
/// (legacy / some Python tooling) for "not applicable".
#[derive(Debug, Deserialize)]
struct RawCard {
    card_id: String,
    card_name_eng: String,
    #[serde(default)]
    card_effect_class_name: String,
    #[serde(default)]
    play_cost: Option<i32>,
    #[serde(default)]
    dp: Option<i32>,
    #[serde(default)]
    level: Option<i32>,
    card_kind: u8,
    card_colors: Vec<u8>,
    #[serde(default)]
    type_eng: Vec<String>,
    #[serde(default)]
    form_eng: Vec<String>,
    #[serde(default)]
    attribute_eng: Vec<String>,
    #[serde(default)]
    effect_description_eng: String,
    #[serde(default)]
    inherited_effect_description_eng: String,
    #[serde(default)]
    security_effect_description_eng: String,
    #[serde(default)]
    link_effect_description_eng: String,
    #[serde(default)]
    xros_req: String,
    #[serde(default)]
    evo_costs: Vec<RawEvoCost>,
    /// DNA digivolve costs — absent in cards.json today; deserializes to
    /// empty. When the Python export pipeline starts emitting this field
    /// (§4.5b), the structure here is already the deserialization target.
    #[serde(default)]
    dna_costs: Vec<DnaCost>,
    /// Stable tensor-encoding index. Present in the current cards.json dict
    /// format; absent in legacy array format or minimal test fixtures.
    #[serde(default)]
    index: u16,
    /// Pre-computed index / REGISTRY_CAPACITY. Absent in legacy format.
    #[serde(default)]
    norm_id: f32,
    #[serde(default)]
    ace_overflow: Option<i32>,
    #[serde(default)]
    dual: Option<DualCardData>,
    #[serde(default)]
    digixros_aliases: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct RawEvoCost {
    card_color: u8,
    level: u8,
    memory_cost: u16,
}

fn parse_card_kind(raw: u8) -> CardKind {
    match raw {
        0 => CardKind::Digimon,
        1 => CardKind::Tamer,
        2 => CardKind::Option,
        3 => CardKind::DigiEgg,
        4 => CardKind::Dual,
        _ => CardKind::Digimon, // fallback
    }
}

fn parse_card_color(raw: u8) -> CardColor {
    // Must match Python's `CardColor` enum in
    // `digimon_gym/engine/data/enums.py` and the ingester's `COLOR_MAP` in
    // `tools/ingest_cards.py`, which together are the source of truth for
    // the integers stored in `cards.json`.
    match raw {
        0 => CardColor::Red,
        1 => CardColor::Blue,
        2 => CardColor::Yellow,
        3 => CardColor::Green,
        4 => CardColor::White,
        5 => CardColor::Black,
        6 => CardColor::Purple,
        _ => CardColor::Red, // fallback
    }
}

impl CardData {
    pub fn is_color(&self, color: CardColor) -> bool {
        self.colors.contains(&color)
    }

    pub fn is_digimon_card_for_search(&self) -> bool {
        matches!(
            self.card_kind,
            CardKind::Digimon | CardKind::DigiEgg | CardKind::Dual
        )
    }

    pub fn is_option_card_for_search(&self) -> bool {
        matches!(self.card_kind, CardKind::Option | CardKind::Dual)
    }

    /// Whether this card has a play cost at all. An Option has a use cost,
    /// not a play cost; a DUAL card prints "Play cost: D" and has none even
    /// on the field, where it is treated as a Digimon (§4-6-3) — DCGO
    /// `CEntity_Base.HasPlayCost` = `!cardKind.Contains(Option) && PlayCost
    /// >= 0`, and a DUAL's kinds contain Option. Play-cost-budget picks
    /// (`select_opponent_play_cost_budget`) never offer a card without one.
    /// G-ENGINE-PLAY-COST-BUDGET-DUAL-TOP.
    pub fn has_play_cost(&self) -> bool {
        !matches!(self.card_kind, CardKind::Option | CardKind::Dual)
    }

    pub fn digimon_level(&self) -> Option<u8> {
        self.dual.as_ref().map(|d| d.digimon.level).or(self.level)
    }

    pub fn digimon_dp(&self) -> Option<i32> {
        self.dual.as_ref().map(|d| d.digimon.dp).or(self.dp)
    }

    pub fn digimon_colors(&self) -> &[CardColor] {
        self.dual
            .as_ref()
            .map(|d| d.digimon.colors.as_slice())
            .unwrap_or(self.colors.as_slice())
    }

    pub fn option_colors(&self) -> &[CardColor] {
        self.dual
            .as_ref()
            .map(|d| d.option.colors.as_slice())
            .unwrap_or(self.colors.as_slice())
    }

    pub fn option_use_cost(&self) -> Option<u16> {
        match self.card_kind {
            CardKind::Option => Some(self.play_cost),
            CardKind::Dual => self.dual.as_ref().map(|d| d.option.use_cost),
            _ => None,
        }
    }

    pub fn digivolution_costs(&self) -> &[EvoCost] {
        self.dual
            .as_ref()
            .map(|d| d.digimon.evo_costs.as_slice())
            .unwrap_or(self.evo_costs.as_slice())
    }

    /// Whole-card "[X] in its text" scan (G-DSL-IN-TEXT-CONTAINS), the broad
    /// DCGO `CardSource.HasText` surface: name, identity aliases, the whole
    /// trait line, printed requirement wording and all printed text (both faces
    /// of a DUAL). Case-insensitive substring. Shared by the `in_text_contains`
    /// predicate and by DNA-requirement text matching (`text_contains`).
    pub fn in_text_contains(&self, needle: &str) -> bool {
        let needle = needle.to_lowercase();
        if needle.is_empty() {
            return false;
        }
        if self.card_name.to_lowercase().contains(&needle)
            || self
                .also_treated_as
                .iter()
                .any(|a| a.to_lowercase().contains(&needle))
            || self
                .digixros_aliases
                .iter()
                .any(|a| a.to_lowercase().contains(&needle))
        {
            return true;
        }
        // The top-level trait list AND the DUAL Digimon-face traits.
        if self
            .traits
            .iter()
            .chain(self.dual.iter().flat_map(|d| d.digimon.traits.iter()))
            .any(|t| t.to_lowercase().contains(&needle))
        {
            return true;
        }
        if self.requirement_text.to_lowercase().contains(&needle) {
            return true;
        }
        self.text_for_search_all_faces()
            .to_lowercase()
            .contains(&needle)
    }

    pub fn text_for_search_all_faces(&self) -> String {
        if let Some(dual) = &self.dual {
            return [
                dual.digimon.effect_text.as_str(),
                dual.digimon.inherited_text.as_str(),
                dual.option.effect_text.as_str(),
                dual.option.security_text.as_str(),
            ]
            .join("\n");
        }
        [
            self.effect_text.as_str(),
            self.inherited_text.as_str(),
            self.security_text.as_str(),
        ]
        .join("\n")
    }

    /// Load all card data from a cards.json file.
    pub fn load_from_file(path: &Path) -> Result<HashMap<String, CardData>, String> {
        let contents = std::fs::read_to_string(path)
            .map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;
        Self::load_from_str(&contents)
    }

    /// Load all card data from a JSON string.
    pub fn load_from_str(json_str: &str) -> Result<HashMap<String, CardData>, String> {
        let raw: HashMap<String, RawCard> = serde_json::from_str(json_str)
            .map_err(|e| format!("Failed to parse cards.json: {}", e))?;

        let mut cards = HashMap::with_capacity(raw.len());
        for (id, raw_card) in raw {
            // Printed Lv.2 for hatchable In-Training Digi-Eggs: the API ingest
            // omits the level on a few of them (EX13-001 and EX11-005 in the
            // 2026-11 data), which left the breeding-area digivolve with no
            // route (`collect_rules_digivolve_routes` needs a base level).
            // Every other In-Training Digi-Egg prints and carries Lv.2. An egg
            // counts as In-Training by its form, or -- because the ingest also
            // drops the form of 182 eggs, EX11-005 among them -- by the [Lesser]
            // type every In-Training egg carries. The four genuinely levelless
            // special eggs (BT13-007, BT22-007, EX2-007, EX6-006) have neither
            // and stay levelless (CR 4.3 2-9-2).
            let is_in_training_egg = parse_card_kind(raw_card.card_kind) == CardKind::DigiEgg
                && (raw_card.form_eng.iter().any(|f| f == "In-Training")
                    || raw_card.type_eng.iter().any(|t| t == "Lesser"));
            // Combine type, form, attribute into traits
            let mut traits = Vec::new();
            traits.extend(raw_card.form_eng);
            traits.extend(raw_card.attribute_eng);
            traits.extend(raw_card.type_eng);

            // Parse keywords before moving the text fields into CardData.
            let keywords = parse_printed_keywords(
                &raw_card.effect_description_eng,
                &raw_card.inherited_effect_description_eng,
                &raw_card.security_effect_description_eng,
            );

            let mut digixros_aliases = raw_card.digixros_aliases;
            for alias in parse_digixros_aliases(&raw_card.effect_description_eng) {
                if !digixros_aliases.contains(&alias) {
                    digixros_aliases.push(alias);
                }
            }

            let card = CardData {
                card_id: raw_card.card_id.clone(),
                card_name: raw_card.card_name_eng,
                card_kind: parse_card_kind(raw_card.card_kind),
                level: match raw_card.level {
                    Some(l) if l >= 0 => Some(l as u8),
                    _ if is_in_training_egg => Some(IN_TRAINING_EGG_LEVEL),
                    _ => None,
                },
                dp: match raw_card.dp {
                    Some(d) if d >= 0 => Some(d),
                    _ => None,
                },
                play_cost: raw_card.play_cost.unwrap_or(0).max(0) as u16,
                colors: raw_card
                    .card_colors
                    .iter()
                    .map(|&c| parse_card_color(c))
                    .collect(),
                traits,
                evo_costs: raw_card
                    .evo_costs
                    .into_iter()
                    .map(|e| EvoCost {
                        card_color: e.card_color,
                        level: e.level,
                        memory_cost: e.memory_cost,
                    })
                    .collect(),
                dna_costs: raw_card.dna_costs,
                effect_text: raw_card.effect_description_eng,
                inherited_text: raw_card.inherited_effect_description_eng,
                security_text: raw_card.security_effect_description_eng,
                link_text: raw_card.link_effect_description_eng,
                requirement_text: raw_card.xros_req,
                keywords,
                effect_class_name: raw_card.card_effect_class_name,
                index: raw_card.index,
                norm_id: raw_card.norm_id,
                ace_overflow: raw_card.ace_overflow,
                dual: raw_card.dual,
                digixros_aliases,
                // cards.json carries no static identity aliases; DSL-authored
                // `also_treated_as` is merged in by the DSL→engine bridge.
                also_treated_as: Vec::new(),
            };
            cards.insert(id, card);
        }
        Ok(cards)
    }
}

/// Level printed on every hatchable In-Training Digi-Egg ("Lv.2").
const IN_TRAINING_EGG_LEVEL: u8 = 2;

fn parse_digixros_aliases(effect_text: &str) -> Vec<String> {
    let marker = "also treated as ";
    let mut aliases = Vec::new();
    for (start, _) in effect_text.match_indices(marker) {
        let before = &effect_text[..start];
        let tail = &effect_text[start + marker.len()..];
        let current_sentence = current_sentence_tail(tail);
        if let Some(scope_start) = digixros_scope_start(current_sentence) {
            aliases.extend(parse_bracketed_names(&current_sentence[..scope_start]));
        } else if current_sentence_has_digixros(before) {
            aliases.extend(parse_bracketed_names(current_sentence));
        }
    }
    aliases
}

fn digixros_scope_start(text: &str) -> Option<usize> {
    ["for DigiXros", "for a DigiXros"]
        .iter()
        .filter_map(|marker| text.find(marker))
        .min()
}

fn current_sentence_has_digixros(text: &str) -> bool {
    current_sentence_prefix(text).contains("DigiXros")
}

fn current_sentence_prefix(text: &str) -> &str {
    text.rsplit(['.', '\r', '\n']).next().unwrap_or(text)
}

fn current_sentence_tail(text: &str) -> &str {
    let end = ['.', '\r', '\n']
        .iter()
        .filter_map(|marker| text.find(*marker))
        .min()
        .unwrap_or(text.len());
    &text[..end]
}

fn parse_bracketed_names(text: &str) -> Vec<String> {
    let mut aliases = Vec::new();
    let mut remaining = text;
    while let Some((_, after_open)) = remaining.split_once('[') {
        let Some((name, after_close)) = after_open.split_once(']') else {
            break;
        };
        aliases.push(name.trim().to_string());
        remaining = after_close;
    }
    aliases
}

/// Convert the inside of a `<Decoy (...)>` parenthetical into a CardColor
/// bitmask. Color names are split on `/`. A trait-form parenthetical such
/// as `[Bagra Army] trait` returns `0` (no color filter — caller must
/// override the auto-install for trait-filter cards). Unknown color names
/// are silently dropped.
///
/// Bit layout matches `CardColor as u8`: Red=0, Blue=1, Yellow=2, Green=3,
/// White=4, Black=5, Purple=6.
fn decoy_color_mask_from_paren(inside: &str) -> u8 {
    let inside = inside.trim();
    // Trait-form filter (`[Trait] trait` / `[Trait] or [Trait] trait`):
    // present a square bracket — drop to 0 (no color filter). Hand-rolled
    // overrides apply trait filtering per-card.
    if inside.contains('[') {
        return 0;
    }
    let mut mask: u8 = 0;
    for token in inside.split('/') {
        let t = token.trim();
        let bit = match t {
            "Red" => Some(0u8),
            "Blue" => Some(1),
            "Yellow" => Some(2),
            "Green" => Some(3),
            "White" => Some(4),
            "Black" => Some(5),
            "Purple" => Some(6),
            _ => None,
        };
        if let Some(b) = bit {
            mask |= 1u8 << b;
        }
    }
    mask
}

/// Strip a leading ingest header (`Inherited Effect` / `Security Effect` /
/// `Rule Effect`) from a card text field so the keyword line that may follow
/// it is reachable. Strips at most one header.
fn strip_leading_keyword_headers(text: &str) -> &str {
    let s = text.trim_start();
    for header in ["Inherited Effect", "Security Effect", "Rule Effect"] {
        if let Some(rest) = s.strip_prefix(header) {
            return rest.trim_start();
        }
    }
    s
}

/// True when the text right after a `＜kw＞` token — past an optional
/// `(reminder)` and an optional `.` — continues with `Then`, i.e. the token
/// is the first step of a sequenced effect body rather than an innate
/// keyword attribute. G-ENGINE-INNATE-SAVE-SEQUENCED-DUPLICATE.
fn keyword_token_continues_into_then(after: &str) -> bool {
    let mut rest = after.trim_start();
    if rest.starts_with('(') {
        match rest.find(')') {
            Some(close) => rest = rest[close + 1..].trim_start(),
            None => return false,
        }
    }
    if let Some(r) = rest.strip_prefix('.') {
        rest = r.trim_start();
    }
    rest.starts_with("Then")
}

/// Extract printed (INNATE) keywords from a card's text fields.
///
/// Innate keywords appear as a `＜Keyword＞` keyword LINE at the START of a
/// field (each optionally followed by a `(reminder)`), before any `[Timing]`
/// bracket or prose. Only that leading line is scanned — keyword tokens that
/// appear later are granted / conditional / formula units / target filters
/// and are modeled as DSL effects, not innate attributes. Parametric keywords
/// (`Security A. +N`, `De-Digivolve N`, `Draw N`, …) are parsed into their
/// typed variants.
///
/// Returns a deduplicated Vec in document order across the three input fields
/// (except `Digisorption`, whose every printed instance is kept, §16-10-4).
pub fn parse_printed_keywords(
    effect_text: &str,
    inherited_text: &str,
    security_text: &str,
) -> Vec<crate::enums::Keyword> {
    use crate::enums::Keyword;

    let mut found: Vec<Keyword> = Vec::new();

    let push_unique = |k: Keyword, found: &mut Vec<Keyword>| {
        if !found.contains(&k) {
            found.push(k);
        }
    };

    for text in [effect_text, inherited_text, security_text] {
        // Innate keywords are printed-ATTRIBUTE tokens, classified by each
        // token's LEFT CONTEXT (not merely its position). A `＜kw＞` is innate
        // when it is at the field start, or directly attached to a
        // `[Timing/Location]` label (`[Hand] [Counter] ＜Blast Digivolve＞`,
        // `[Main] ＜Digi-Burst 2＞`), or chained after a prior keyword / its
        // reminder. A `＜kw＞` introduced by PROSE — a grant verb
        // (`gains ＜Security A. +1＞`), a filter (`with ＜Blocker＞`), or a
        // DP-and-keyword clause (`+3000 DP, ＜Security A. +1＞`) — is GRANTED /
        // CONDITIONAL / a target filter, modeled as a DSL effect, NOT innate.
        // The old behavior scanned the whole blob and conflated the two, making
        // parametric keywords double-count and apply unconditionally. See the
        // `fix-innate-keyword-overextraction` change.
        let field = strip_leading_keyword_headers(text);
        let mut from = 0usize;
        let mut paren_depth = 0usize;
        while let Some(rel) = field[from..].find('＜') {
            let open = from + rel;
            // Track outer parentheses between keyword tokens so keywords inside
            // reminder text or Token definitions (e.g. EX12-057's
            // `(Digimon/Yellow/6000 DP/＜Blocker＞ ＜Guard＞)`) are never parsed
            // as innate keywords of the outer card. Parentheses inside a token
            // itself (e.g. `＜Decoy (Black)＞`, `＜Fragment (3)＞`) lie between
            // `open` and `from` and are skipped.
            for ch in field[from..open].chars() {
                match ch {
                    '(' | '（' => paren_depth += 1,
                    ')' | '）' => paren_depth = paren_depth.saturating_sub(1),
                    _ => {}
                }
            }
            let after_open = &field[open + '＜'.len_utf8()..];
            let Some(end) = after_open.find('＞') else {
                break;
            };
            let inside = &after_open[..end];
            from = open + '＜'.len_utf8() + end + '＞'.len_utf8();

            if paren_depth > 0 {
                continue;
            }

            // Innate iff the left context — after trimming trailing whitespace —
            // is empty (field start), ends with `]` (a `[Timing/Location]`
            // label), `)` (a prior keyword's reminder), or `＞` (a chained
            // keyword), or starts a fresh line immediately after a completed
            // sentence (`...\r\n＜Blocker＞`, e.g. ST15-08 / P-171 / EX10-029).
            // Anything else is prose (a grant verb, a `with`/`has` filter, or
            // a `, `/`and` DP-and-keyword clause) → not innate.
            let left_raw = &field[..open];
            let left = left_raw.trim_end();
            let starts_new_line_after_sentence =
                left_raw[left.len()..].contains('\n') && left.ends_with('.');
            let innate = left.is_empty()
                || left.ends_with(']')
                || left.ends_with(')')
                || left.ends_with('＞')
                || starts_new_line_after_sentence;
            if !innate {
                continue;
            }
            // A timing-attached token that the printed text CONTINUES with
            // "Then," is a step in that timing's effect body, not a standalone
            // keyword attribute: `[On Deletion] ＜Save＞. Then, place …`
            // (BT12-011 / BT12-051 / BT11-031 …) is ONE On Deletion effect
            // whose first step is <Save> — DCGO registers a single
            // OnDestroyedAnyone effect. Treating it as innate auto-installed a
            // second, independent <Save> trigger beside the card's own clause
            // (TriggerOrder prompt + double Save).
            // G-ENGINE-INNATE-SAVE-SEQUENCED-DUPLICATE.
            if keyword_token_continues_into_then(&field[from..]) {
                continue;
            }

            let trimmed = inside.trim();

            // Try non-parametric keywords first (longest-prefix wins).
            // Order matters: "Armor Purge" before any shorter Armor-prefixed
            // token, "Decode" before "Decoy" — longest-prefix wins.
            let mut matched = false;
            for (prefix, kw) in [
                ("Blast Digivolve", Keyword::BlastDigivolve),
                ("Blocker", Keyword::Blocker),
                ("Rush", Keyword::Rush),
                ("Jamming", Keyword::Jamming),
                ("Piercing", Keyword::Piercing),
                ("Reboot", Keyword::Reboot),
                ("Blitz", Keyword::Blitz),
                ("Armor Purge", Keyword::ArmorPurge),
                ("Raid", Keyword::Raid),
                ("Alliance", Keyword::Alliance),
                ("Save", Keyword::Save),
                ("Fortitude", Keyword::Fortitude),
                ("Overclock", Keyword::Overclock),
                ("Barrier", Keyword::Barrier),
                ("Evade", Keyword::Evade),
                ("Decode", Keyword::Decode),
                // Decoy is parametric (`<Decoy>` / `<Decoy (Black)>` /
                // `<Decoy (Red/Black)>` / `<Decoy ([Bagra Army] trait)>`).
                // Handled below the prefix table so the color-filter bitmask
                // is extracted from the parenthetical. A bare `<Decoy>`
                // resolves to `Keyword::Decoy(0)` (no filter).
                ("Partition", Keyword::Partition),
                ("Vortex", Keyword::Vortex),
                ("Collision", Keyword::Collision),
                ("Progress", Keyword::Progress),
                ("Retaliation", Keyword::Retaliation),
                ("Scapegoat", Keyword::Scapegoat),
                // Phase F additions:
                // "Mind Link" must precede any future "Mind*" prefix —
                // longest-prefix wins; printed token is ＜Mind Link＞.
                ("Mind Link", Keyword::MindLink),
                ("Iceclad", Keyword::Iceclad),
                ("Execute", Keyword::Execute),
                ("Engage", Keyword::Engage),
                ("Guard", Keyword::Guard),
                ("Training", Keyword::Training),
                ("Arts Digivolve", Keyword::ArtsDigivolve),
                ("Ascension", Keyword::Ascension),
            ] {
                if trimmed.starts_with(prefix) {
                    push_unique(kw, &mut found);
                    matched = true;
                    break;
                }
            }

            if matched {
                continue;
            }

            // Parametric: Security A. +N / -N
            if let Some(rest) = trimmed.strip_prefix("Security A.") {
                let rest = rest.trim();
                let (sign, digits) = if let Some(d) = rest.strip_prefix('+') {
                    (1i8, d)
                } else if let Some(d) = rest.strip_prefix('-') {
                    (-1i8, d)
                } else {
                    (1i8, rest)
                };
                let n_str = digits.trim().split_whitespace().next().unwrap_or("");
                if let Ok(n) = n_str.parse::<u8>() {
                    if sign < 0 {
                        push_unique(Keyword::SecurityAttackMinus(n as i8), &mut found);
                    } else {
                        push_unique(Keyword::SecurityAttackPlus(n as i8), &mut found);
                    }
                }
                continue;
            }

            // Parametric: De-Digivolve N
            if let Some(rest) = trimmed.strip_prefix("De-Digivolve") {
                let n_str = rest.trim().split_whitespace().next().unwrap_or("");
                if let Ok(n) = n_str.parse::<u8>() {
                    push_unique(Keyword::DeDigivolve(n), &mut found);
                }
                continue;
            }

            // Parametric: Draw N
            if let Some(rest) = trimmed.strip_prefix("Draw") {
                let n_str = rest.trim().split_whitespace().next().unwrap_or("");
                if let Ok(n) = n_str.parse::<u8>() {
                    push_unique(Keyword::DrawX(n), &mut found);
                }
                continue;
            }

            // Parametric: Material Save N
            if let Some(rest) = trimmed.strip_prefix("Material Save") {
                let n_str = rest.trim().split_whitespace().next().unwrap_or("");
                let n = n_str.parse::<u8>().unwrap_or(1);
                push_unique(Keyword::MaterialSave(n), &mut found);
                continue;
            }

            // Parametric: Digisorption -N. Every printed instance is kept,
            // duplicates included: multiple instances on one card all
            // activate for a single digivolution (§16-10-4).
            if let Some(rest) = trimmed.strip_prefix("Digisorption") {
                let rest = rest.trim();
                let digits = rest.strip_prefix('-').unwrap_or(rest);
                let n_str = digits.trim().split_whitespace().next().unwrap_or("");
                if let Ok(n) = n_str.parse::<u8>() {
                    found.push(Keyword::Digisorption(n));
                }
                continue;
            }

            // Parametric: Digi-Burst N
            if let Some(rest) = trimmed.strip_prefix("Digi-Burst") {
                let n_str = rest.trim().split_whitespace().next().unwrap_or("");
                if let Ok(n) = n_str.parse::<u8>() {
                    push_unique(Keyword::DigiBurst(n), &mut found);
                }
                continue;
            }

            // Parametric: Decoy / Decoy (Color1/Color2/...) /
            // Decoy ([TraitName] trait). Printed forms in cards.json:
            //   ＜Decoy＞                          → Keyword::Decoy(0)
            //   ＜Decoy (Black)＞                  → Keyword::Decoy(0x20) (bit 5)
            //   ＜Decoy (Red/Black)＞              → Keyword::Decoy(0x21) (bits 0,5)
            //   ＜Decoy (Black/White)＞            → Keyword::Decoy(0x30) (bits 4,5)
            //   ＜Decoy ([Bagra Army] trait)＞     → Keyword::Decoy(0)
            //   ＜Decoy ([X Antibody] trait)＞     → Keyword::Decoy(0)
            //
            // Trait filters are NOT encoded — the parser drops them. Cards
            // with trait-filtered Decoy must override via a hand-rolled
            // `CardEffect` (existing precedent). See `enums.rs::Keyword::Decoy`
            // doc comment and `RUST_ENGINE_GAPS.md` "Decoy color-filter
            // parameterisation" follow-up entry.
            if let Some(rest) = trimmed.strip_prefix("Decoy") {
                let rest = rest.trim();
                let mask = if rest.is_empty() {
                    0u8
                } else if let Some(inside) =
                    rest.strip_prefix('(').and_then(|s| s.strip_suffix(')'))
                {
                    decoy_color_mask_from_paren(inside)
                } else {
                    // Unrecognised tail; treat as bare `<Decoy>` for safety.
                    0u8
                };
                push_unique(Keyword::Decoy(mask), &mut found);
                continue;
            }

            // Parametric: Fragment (N) — printed form is ＜Fragment (3)＞.
            // Also accept `Fragment N` as a conservative fallback in case
            // some printings omit the parens.
            if let Some(rest) = trimmed.strip_prefix("Fragment") {
                let rest = rest.trim();
                // Strip optional surrounding parens/brackets around the number.
                let inner = rest
                    .trim_start_matches('(')
                    .trim_start_matches('[')
                    .trim_end_matches(')')
                    .trim_end_matches(']')
                    .trim();
                let n_str = inner.split_whitespace().next().unwrap_or("");
                // Trailing `)` could remain if the token is `3)` — strip it.
                let n_str = n_str.trim_end_matches(')').trim_end_matches(']');
                if let Ok(n) = n_str.parse::<u8>() {
                    push_unique(Keyword::Fragment(n), &mut found);
                }
                continue;
            }
        }
    }

    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_single_card() {
        let json = r#"{
            "BT1-001": {
                "index": 1,
                "norm_id": 0.00005,
                "card_id": "BT1-001",
                "card_index": 1,
                "card_name_eng": "Koromon",
                "card_name_jpn": "",
                "card_effect_class_name": "BT1_001",
                "play_cost": 0,
                "dp": -1,
                "level": 2,
                "card_kind": 3,
                "rarity": 0,
                "card_colors": [0],
                "type_eng": ["Lesser"],
                "form_eng": ["In-Training"],
                "attribute_eng": [],
                "effect_description_eng": "",
                "inherited_effect_description_eng": "",
                "security_effect_description_eng": "",
                "evo_costs": []
            }
        }"#;

        let cards = CardData::load_from_str(json).unwrap();
        assert_eq!(cards.len(), 1);

        let card = &cards["BT1-001"];
        assert_eq!(card.card_name, "Koromon");
        assert_eq!(card.card_kind, CardKind::DigiEgg);
        assert_eq!(card.level, Some(2));
        assert_eq!(card.dp, None); // -1 means no DP
        assert_eq!(card.colors, vec![CardColor::Red]);
        assert!(card.traits.contains(&"In-Training".to_string()));
        assert!(card.traits.contains(&"Lesser".to_string()));
    }

    /// Build a one-card cards.json document for a Digi-Egg-kind row.
    fn egg_row(id: &str, level: &str, form: &str, types: &str) -> String {
        format!(
            r#"{{
            "{id}": {{
                "index": 1, "norm_id": 0.00005, "card_id": "{id}", "card_index": 1,
                "card_name_eng": "Egg", "card_name_jpn": "",
                "card_effect_class_name": "X", "play_cost": 0, "dp": null,
                "level": {level}, "card_kind": 3, "rarity": 1, "card_colors": [0],
                "type_eng": [{types}], "form_eng": [{form}], "attribute_eng": [],
                "effect_description_eng": "", "inherited_effect_description_eng": "",
                "security_effect_description_eng": "", "evo_costs": []
            }}
        }}"#
        )
    }

    /// EX13-001 / EX11-005 reach us from the API ingest with `level: null`
    /// although both print "Lv.2" (card faces checked 2026-11-17). An In-Training
    /// Digi-Egg without a level had no breeding-area digivolve route at all, so a
    /// recorded breeding digivolve was a mask miss. The loader must give every
    /// In-Training Digi-Egg its printed Lv.2.
    #[test]
    fn in_training_digi_egg_with_null_level_loads_as_level_2() {
        let cards =
            CardData::load_from_str(&egg_row("EX13-001", "null", "\"In-Training\"", "\"Lesser\"")).unwrap();
        assert_eq!(cards["EX13-001"].card_kind, CardKind::DigiEgg);
        assert_eq!(cards["EX13-001"].level, Some(2));
    }

    /// EX11-005 reaches us with no form at all (the ingest drops it) but still
    /// carries the [Lesser] type every In-Training egg has.
    #[test]
    fn form_less_lesser_digi_egg_with_null_level_loads_as_level_2() {
        let cards = CardData::load_from_str(&egg_row("EX11-005", "null", "", "\"Lesser\"")).unwrap();
        assert_eq!(cards["EX11-005"].level, Some(2));
    }

    /// The four genuinely levelless special Digi-Eggs (BT13-007 / BT22-007 /
    /// EX2-007 / EX6-006) are not In-Training form: they print no level
    /// (CR 4.3 2-9-2) and must stay levelless.
    #[test]
    fn special_levelless_digi_egg_stays_levelless() {
        let cards = CardData::load_from_str(&egg_row("EX2-007", "null", "\"D-Reaper\"", "\"Ability Synthesis Agent\"")).unwrap();
        assert_eq!(cards["EX2-007"].level, None);
        let cards = CardData::load_from_str(&egg_row("BT13-007", "null", "", "")).unwrap();
        assert_eq!(cards["BT13-007"].level, None);
    }

    /// Whole-pool guard against the committed data: after loading, the ONLY
    /// levelless Digi-Eggs are the four special eggs that genuinely print no
    /// level. A new null-level hatchable egg from a future ingest is caught here
    /// (and restored to Lv.2 by the loader) instead of silently losing its
    /// breeding-area digivolve routes.
    #[test]
    fn committed_cards_json_has_only_the_four_special_levelless_digi_eggs() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/cards.json");
        let Ok(text) = std::fs::read_to_string(&path) else {
            return; // data/ not shipped alongside the crate (e.g. a packaged build)
        };
        let cards = CardData::load_from_str(&text).unwrap();
        let mut levelless: Vec<&str> = cards
            .values()
            .filter(|c| c.card_kind == CardKind::DigiEgg && c.level.is_none())
            .map(|c| c.card_id.as_str())
            .collect();
        levelless.sort_unstable();
        assert_eq!(
            levelless,
            vec!["BT13-007", "BT22-007", "EX2-007", "EX6-006"],
            "only the special Digi-Eggs that print no Lv. may be levelless"
        );
        assert_eq!(cards["EX13-001"].level, Some(2));
        assert_eq!(cards["EX11-005"].level, Some(2));
    }

    /// A printed level always wins over the In-Training default.
    #[test]
    fn explicit_digi_egg_level_is_preserved() {
        let cards = CardData::load_from_str(&egg_row("BT1-001", "2", "\"In-Training\"", "\"Lesser\"")).unwrap();
        assert_eq!(cards["BT1-001"].level, Some(2));
    }

    /// Lock in Rust's int→enum color mapping to match Python's
    /// `CardColor` enum (`digimon_gym/engine/data/enums.py`) and the
    /// ingester's `COLOR_MAP` (`tools/ingest_cards.py`). Regression
    /// guard for a prior bug where Rust had 4=Black / 5=Purple / 6=White
    /// while cards.json uses Python's 4=White / 5=Black / 6=Purple
    /// convention. Known references: Piedmon=Purple=6,
    /// Machinedramon=Black=5, Susanoomon=White=4.
    #[test]
    fn card_color_int_mapping_matches_python() {
        assert_eq!(parse_card_color(0), CardColor::Red);
        assert_eq!(parse_card_color(1), CardColor::Blue);
        assert_eq!(parse_card_color(2), CardColor::Yellow);
        assert_eq!(parse_card_color(3), CardColor::Green);
        assert_eq!(parse_card_color(4), CardColor::White);
        assert_eq!(parse_card_color(5), CardColor::Black);
        assert_eq!(parse_card_color(6), CardColor::Purple);
    }

    /// `CardColor` discriminants must equal the JSON-level ints because
    /// `policies/greedy.rs` does `(*c as u8) == evo.card_color` to match
    /// a live permanent's colors against an evo-cost entry without going
    /// through the `parse_card_color` table.
    #[test]
    fn card_color_discriminants_match_python_ints() {
        assert_eq!(CardColor::Red as u8, 0);
        assert_eq!(CardColor::Blue as u8, 1);
        assert_eq!(CardColor::Yellow as u8, 2);
        assert_eq!(CardColor::Green as u8, 3);
        assert_eq!(CardColor::White as u8, 4);
        assert_eq!(CardColor::Black as u8, 5);
        assert_eq!(CardColor::Purple as u8, 6);
    }

    #[test]
    fn parse_retaliation_and_scapegoat() {
        use crate::enums::Keyword;
        let kws = parse_printed_keywords("＜Retaliation＞ ＜Scapegoat＞", "", "");
        assert!(
            kws.contains(&Keyword::Retaliation),
            "should parse <Retaliation>"
        );
        assert!(
            kws.contains(&Keyword::Scapegoat),
            "should parse <Scapegoat>"
        );
    }

    #[test]
    fn parse_phase_f_keywords() {
        use crate::enums::Keyword;
        let inputs = [
            ("＜Execute＞", Keyword::Execute),
            ("＜Iceclad＞", Keyword::Iceclad),
            ("＜Mind Link＞", Keyword::MindLink),
            ("＜Training＞", Keyword::Training),
        ];
        for (text, expected) in inputs {
            let parsed = parse_printed_keywords(text, "", "");
            assert!(
                parsed.contains(&expected),
                "expected {:?} in parse of {:?}, got {:?}",
                expected,
                text,
                parsed,
            );
        }
    }

    #[test]
    fn parses_dual_card_payload() {
        let json = r#"{
            "DUAL-001": {
                "card_id": "DUAL-001",
                "card_name_eng": "Dual Test",
                "card_kind": 4,
                "play_cost": 5,
                "dp": 12000,
                "level": 6,
                "card_colors": [0, 2],
                "type_eng": ["TestTrait"],
                "form_eng": ["Mega"],
                "attribute_eng": ["Vaccine"],
                "effect_description_eng": "＜Raid＞\\n[When Digivolving] Draw 1.",
                "inherited_effect_description_eng": "",
                "security_effect_description_eng": "",
                "evo_costs": [{"card_color": 0, "level": 5, "memory_cost": 3}],
                "dual": {
                    "digimon": {
                        "level": 6,
                        "dp": 12000,
                        "colors": ["Red", "Yellow"],
                        "traits": ["Mega", "Vaccine", "TestTrait"],
                        "evo_costs": [{"card_color": 0, "level": 5, "memory_cost": 3}],
                        "effect_text": "＜Raid＞\\n[When Digivolving] Draw 1.",
                        "inherited_text": ""
                    },
                    "option": {
                        "use_cost": 5,
                        "colors": ["Purple"],
                        "effect_text": "Use Requirement: TestTrait trait\\n[Main] Delete 1 Digimon.",
                        "security_text": ""
                    }
                }
            }
        }"#;

        let cards = CardData::load_from_str(json).expect("dual card parses");
        let card = cards.get("DUAL-001").expect("card exists");
        assert_eq!(card.card_kind, CardKind::Dual);
        assert_eq!(card.level, Some(6));
        assert_eq!(card.dp, Some(12000));
        assert_eq!(card.play_cost, 5);
        assert!(card.dual.is_some());
        let dual = card.dual.as_ref().unwrap();
        assert_eq!(dual.option.use_cost, 5);
        assert_eq!(dual.option.colors, vec![CardColor::Purple]);
        assert_eq!(dual.digimon.colors, vec![CardColor::Red, CardColor::Yellow]);
    }

    /// G-ENGINE-PLAY-COST-BUDGET-DUAL-TOP: a DUAL ("Play cost: D") and an
    /// Option (use cost) have no play cost; Digimon / Tamers / eggs do — DCGO
    /// `CEntity_Base.HasPlayCost`.
    #[test]
    fn has_play_cost_is_false_for_dual_and_option_cards() {
        let json = r#"{
            "DUAL-001": {
                "card_id": "DUAL-001", "card_name_eng": "DualTest", "card_kind": 4,
                "play_cost": 5, "level": 6, "dp": 12000, "card_colors": [0],
                "dual": {
                    "digimon": {"level": 6, "dp": 12000, "colors": ["Red"], "traits": [],
                                "evo_costs": [], "effect_text": "", "inherited_text": ""},
                    "option": {"use_cost": 5, "colors": ["Purple"], "traits": [],
                               "effect_text": "", "security_text": ""}
                }
            }
        }"#;
        let cards = CardData::load_from_str(json).expect("dual card parses");
        let mut card = cards.get("DUAL-001").expect("card exists").clone();
        assert_eq!(card.card_kind, CardKind::Dual);
        assert!(!card.has_play_cost(), "a DUAL has no play cost");
        card.card_kind = CardKind::Option;
        assert!(!card.has_play_cost(), "an Option has a use cost, not a play cost");
        for kind in [CardKind::Digimon, CardKind::Tamer, CardKind::DigiEgg] {
            card.card_kind = kind;
            assert!(card.has_play_cost(), "{kind:?} has a play cost");
        }
    }

    #[test]
    fn parses_arts_digivolve_keyword() {
        use crate::enums::Keyword;
        let kws = parse_printed_keywords("＜Arts Digivolve＞", "", "");
        assert!(kws.contains(&Keyword::ArtsDigivolve));
    }

    // ── Innate-vs-granted separation (fix-innate-keyword-overextraction) ──
    // Innate keywords come ONLY from the leading keyword line; granted /
    // conditional / formula / filter tokens later in the prose do not.

    #[test]
    fn innate_leading_keyword_with_reminder_is_parsed() {
        use crate::enums::Keyword;
        // Monmon BT1-031: a bare leading <Blocker> with reminder text.
        let kws = parse_printed_keywords(
            "＜Blocker＞ (This Digimon can block in the blocker timing.)",
            "",
            "",
        );
        assert_eq!(kws, vec![Keyword::Blocker]);
    }

    #[test]
    fn granted_keyword_after_timing_is_not_innate() {
        // WarGreymon ST1-11: the <Security A. +1> is the unit of a formula,
        // introduced after a [Your Turn] timing label — NOT innate.
        let kws = parse_printed_keywords(
            "[Your Turn] For every 2 digivolution cards this Digimon has, it gains ＜Security A. +1＞ (This Digimon checks 1 additional security card.)",
            "",
            "",
        );
        assert!(
            kws.is_empty(),
            "formula/grant token must not be innate, got {kws:?}"
        );
    }

    #[test]
    fn target_filter_keyword_is_not_innate() {
        // SkullGreymon BT1-023: <Blocker> describes the DELETION TARGET,
        // after [On Play] — this card does not innately have Blocker.
        let kws = parse_printed_keywords(
            "[On Play] Delete 1 of your opponent's Digimon with ＜Blocker＞.",
            "",
            "",
        );
        assert!(
            kws.is_empty(),
            "target-filter token must not be innate, got {kws:?}"
        );
    }

    #[test]
    fn conditional_grant_keyword_is_not_innate() {
        // Flarerizamon BT1-018: conditional grant after [Your Turn].
        let kws = parse_printed_keywords(
            "[Your Turn] While you have 3 or more memory, this Digimon gains ＜Security A. +1＞ (This Digimon checks 1 additional security card.)",
            "",
            "",
        );
        assert!(
            kws.is_empty(),
            "conditional grant must not be innate, got {kws:?}"
        );
    }

    #[test]
    fn reminder_inner_bracket_does_not_end_keyword_line() {
        use crate::enums::Keyword;
        // A <Decoy> whose reminder parens contain a [trait] bracket, followed
        // by a second innate keyword. The inner [..] must not terminate the
        // line; both keywords parse.
        let kws = parse_printed_keywords(
            "＜Decoy＞ (Suspend this Digimon to negate [Bagra Army] effects.) ＜Blocker＞",
            "",
            "",
        );
        assert!(
            kws.contains(&Keyword::Decoy(0)),
            "Decoy innate, got {kws:?}"
        );
        assert!(
            kws.contains(&Keyword::Blocker),
            "second leading keyword innate, got {kws:?}"
        );
    }

    #[test]
    fn leading_keyword_then_timed_effect() {
        use crate::enums::Keyword;
        // Innate keyword line followed by a timed effect that mentions another
        // keyword — only the leading one is innate.
        let kws = parse_printed_keywords(
            "＜Reboot＞ (Unsuspend this Digimon during your opponent's unsuspend phase.) [Your Turn] This Digimon gains ＜Security A. +1＞",
            "",
            "",
        );
        assert_eq!(kws, vec![Keyword::Reboot]);
    }

    #[test]
    fn inherited_header_prefix_is_skipped() {
        use crate::enums::Keyword;
        // An ingest "Inherited Effect" header preceding the keyword line must
        // not hide the keyword; a header preceding a [Timing] yields none.
        let with_kw = parse_printed_keywords("", "Inherited Effect ＜Raid＞ (reminder)", "");
        assert_eq!(with_kw, vec![Keyword::Raid]);
        let granted = parse_printed_keywords(
            "",
            "Inherited Effect [Your Turn] While this Digimon has ＜Reboot＞, it gains ＜Security A. +1＞",
            "",
        );
        assert!(
            granted.is_empty(),
            "header + timed grant yields no innate, got {granted:?}"
        );
    }

    #[test]
    fn bracket_attached_keyword_is_innate() {
        use crate::enums::Keyword;
        // [Hand] [Counter] ＜Blast Digivolve＞ — an innate alt-play ability gated
        // by a timing/location label (AD1-005, BT14-014). The label must NOT
        // strip the keyword.
        let kws = parse_printed_keywords(
            "[Hand] [Counter] ＜Blast Digivolve＞ (Your Digimon may digivolve into this card without paying the cost.)",
            "",
            "",
        );
        assert_eq!(kws, vec![Keyword::BlastDigivolve]);
    }

    #[test]
    fn timing_attached_digiburst_is_innate() {
        use crate::enums::Keyword;
        // [Main] ＜Digi-Burst 2＞ — an innate activated ability (BT4-012).
        let kws = parse_printed_keywords(
            "[Main] ＜Digi-Burst 2＞ (You may trash 2 of this Digimon's digivolution cards to activate the effect below.)",
            "",
            "",
        );
        assert_eq!(kws, vec![Keyword::DigiBurst(2)]);
    }

    /// §16-10-1 `<Digisorption -N>` parses with its value; §16-10-4 every
    /// printed instance is kept (two `-1` instances both activate).
    #[test]
    fn digisorption_parses_value_and_keeps_every_instance() {
        use crate::enums::Keyword;
        let kws = parse_printed_keywords(
            "＜Digisorption -2＞ (When one of your Digimon digivolves into this card from your hand, you may suspend 1 of your Digimon to reduce the memory cost of the digivolution by 2.)",
            "",
            "",
        );
        assert_eq!(kws, vec![Keyword::Digisorption(2)]);
        let kws = parse_printed_keywords(
            "＜Digisorption -1＞ (reminder) ＜Digisorption -1＞ (reminder)",
            "",
            "",
        );
        assert_eq!(kws, vec![Keyword::Digisorption(1), Keyword::Digisorption(1)]);
    }

    #[test]
    fn digiburst_as_condition_reference_is_not_innate() {
        // "While this Digimon has ＜Digi-Burst＞" is a CONDITION, not innate
        // (BT4-004 inherited).
        let kws = parse_printed_keywords(
            "Inherited Effect [Your Turn] While this Digimon has ＜Digi-Burst＞, it gets +1000 DP.",
            "",
            "",
        );
        assert!(
            kws.is_empty(),
            "condition reference must not be innate, got {kws:?}"
        );
    }

    #[test]
    fn dp_and_keyword_grant_is_not_innate() {
        // "gets +3000 DP, ＜Security A. +1＞" — a granted clause after a comma
        // (BT4-098 head), not innate.
        let kws = parse_printed_keywords(
            "[Main] 1 of your Digimon gets +3000 DP, ＜Security A. +1＞ (This Digimon checks 1 additional security card.)",
            "",
            "",
        );
        assert!(
            kws.is_empty(),
            "DP-and-keyword grant must not be innate, got {kws:?}"
        );
    }

    #[test]
    fn sequenced_then_keyword_is_not_innate() {
        // G-ENGINE-INNATE-SAVE-SEQUENCED-DUPLICATE (BT12-011).
        let kws = parse_printed_keywords(
            "[On Deletion] ＜Save＞. Then, place 1 Digimon card with ＜Save＞ in its text from your trash under 1 of your Tamers.",
            "",
            "",
        );
        assert!(!kws.contains(&crate::enums::Keyword::Save));
        let kws = parse_printed_keywords(
            "[On Play] ＜Draw 1＞ (Draw 1 card from your deck.) Then, trash 1 card in your hand.",
            "",
            "",
        );
        assert!(kws.is_empty());
        // A bare timing-attached Save is still innate.
        let kws = parse_printed_keywords(
            "[On Deletion] ＜Save＞ (You may place this card under one of your Tamers.)",
            "",
            "",
        );
        assert_eq!(kws, vec![crate::enums::Keyword::Save]);
        let kws = parse_printed_keywords("＜Save＞", "", "");
        assert_eq!(kws, vec![crate::enums::Keyword::Save]);
    }

    #[test]
    fn multiple_innate_keywords_across_lines() {
        use crate::enums::Keyword;
        // AD1-005-style: a bracket-attached ability then chained innate keywords
        // on following lines — all innate.
        let kws = parse_printed_keywords(
            "[Hand] [Counter] ＜Blast Digivolve＞ (reminder)\r\n＜Security A. +1＞ (reminder)\r\n＜Blocker＞ (reminder)",
            "",
            "",
        );
        assert!(kws.contains(&Keyword::BlastDigivolve), "got {kws:?}");
        assert!(kws.contains(&Keyword::SecurityAttackPlus(1)), "got {kws:?}");
        assert!(kws.contains(&Keyword::Blocker), "got {kws:?}");
    }

    #[test]
    fn token_parenthetical_keywords_are_not_innate() {
        use crate::enums::Keyword;
        // EX12-057 Takutoumon: `<Blocker> <Guard>` describe the played [Paishu]
        // Token inside parentheses, NOT innate keywords of EX12-057 itself.
        let kws = parse_printed_keywords(
            "[On Play] [When Digivolving] [Counter] [Once Per Turn] You may play 1 [Paishu] Token. (Digimon/Yellow/6000 DP/＜Blocker＞ ＜Guard＞)\r\n[All Turns] [Once Per Turn] When any of your Digimon are played, ＜De-Digivolve 2＞ 1 of your opponent's Digimon.",
            "",
            "",
        );
        assert!(
            kws.is_empty(),
            "EX12-057 must not inherit [Paishu] Token's <Blocker>/<Guard>, got {kws:?}"
        );

        // BT23-013-style: real innate keywords survive while chained keywords
        // inside a Token parenthetical are ignored.
        let kws = parse_printed_keywords(
            "＜Rush＞ ＜Alliance＞\r\n[On Play] Play 1 Token (Digimon/White/6000 DP/＜Reboot＞ ＜Blocker＞ ＜Decoy (Red/Black)＞).",
            "",
            "",
        );
        assert_eq!(kws, vec![Keyword::Rush, Keyword::Alliance]);

        // Parentheses INSIDE a top-level keyword token (`＜Decoy (Red/Black)＞`)
        // remain innate and do not corrupt outer parenthesis tracking.
        let kws = parse_printed_keywords(
            "＜Decoy (Red/Black)＞ (reminder) ＜Blocker＞",
            "",
            "",
        );
        assert_eq!(
            kws,
            vec![Keyword::Decoy((1 << 0) | (1 << 5)), Keyword::Blocker]
        );
    }
}
