//! Typed schema for `AegisNormalizedTrace v1` JSONL emitted by Stage 1
//! (`extract/extract_aegis_trace.mjs`) from Aegis `aegis-replay-inputs/1` or
//! `.aegis-replay` files.

use std::collections::HashMap;
use std::io::BufRead;

use serde::{Deserialize, Serialize};

pub const TRACE_FORMAT: &str = "aegis-normalized-trace/1";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TraceRow {
    MatchStart(TraceStart),
    Intent(TraceIntentRow),
    Reveal(TraceRevealRow),
    MatchEnd(TraceEnd),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceStart {
    pub format: String,
    pub match_id: String,
    pub timestamp: String,
    pub first_player: u8,
    pub is_ai: bool,
    pub p0_deck_post_shuffle: Vec<String>,
    pub p1_deck_post_shuffle: Option<Vec<String>>,
    #[serde(default)]
    pub p1_decklist_composition: Option<Vec<String>>,
    #[serde(default)]
    pub p0_egg_deck: Option<Vec<String>>,
    #[serde(default)]
    pub p1_egg_deck: Option<Vec<String>>,
    #[serde(default)]
    pub is_partial: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceIntentRow {
    pub seq: u32,
    pub seat: u8,
    #[serde(default)]
    pub memory_before: Option<i16>,
    /// Optional resolved card ID for the primary card referenced by this intent
    /// (hand card played/digivolved, attacker top card, effect source).
    #[serde(default)]
    pub resolved_card_id: Option<String>,
    /// Optional resolved target card ID (digivolve target, attack defender, etc.).
    #[serde(default)]
    pub resolved_target_card_id: Option<String>,
    /// Optional map of Aegis `instanceId` / `permanentId` -> printed `card_id`
    /// for multi-target or material intents.
    #[serde(default)]
    pub resolved_ids: HashMap<String, String>,
    /// Optional origin zone emitted by Stage 1 for effect-initiated plays
    /// (e.g. `"hand"`, `"digivolutionCards"`, `"trash"`).
    #[serde(default)]
    pub from_zone: Option<String>,
    /// Optional trashed source card IDs emitted by Stage 1 on `trash-src-*`
    /// rows alongside the host permanent ID so `Material`/`SourceMulti`/`UnionZone`
    /// selections can match individual source cards while field prompts match the host.
    #[serde(default)]
    pub trashed_card_ids: Option<Vec<String>>,
    /// Optional explicit memory cost paid on `digivolve` / `eff-evo` rows,
    /// extracted from the same-frame `memoryChanged` event so multi-route
    /// digivolution cost pickers choose the exact human-paid route.
    #[serde(default)]
    pub paid_cost: Option<i32>,
    /// Optional security owner seat (`0` or `1`) emitted by Stage 1 when an effect
    /// trashes a card from either player's security stack, allowing modal
    /// `EffectChoice` prompts ("Trash your top security" vs "Trash opponent's top
    /// security") to pick the exact branch chosen in Aegis.
    #[serde(default)]
    pub trashed_security_seat: Option<u8>,
    /// Optional declared card count emitted by Stage 1 on `dedigi-*` rows from
    /// `cardsMoved(battleArea -> trash)` so `<De-Digivolve>` declared-count prompts
    /// (`count_choice`) pick the exact number of cards trashed in Aegis.
    #[serde(default)]
    pub de_digivolve_count: Option<u32>,
    pub intent: AegisIntent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceRevealRow {
    pub seq: u32,
    pub owner: u8,
    pub card_id: String,
    pub zone: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceEnd {
    pub winner: Option<u8>,
    #[serde(default)]
    pub total_turns: u16,
    #[serde(default)]
    pub reason: String,
}

/// Discriminated union mirroring Aegis `packages/shared/src/protocol/intents.ts`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum AegisIntent {
    Ready,
    Mulligan {
        keep: bool,
    },
    HatchEgg,
    MoveFromBreeding {
        #[serde(rename = "permanentId")]
        permanent_id: String,
    },
    EndPhase {
        #[serde(default)]
        phase: Option<String>,
    },
    PlayCard {
        #[serde(rename = "instanceId")]
        instance_id: String,
        #[serde(rename = "useAs", default)]
        use_as: Option<String>,
        #[serde(rename = "digiXros", default)]
        digi_xros: Option<MaterialPlan>,
        #[serde(default)]
        assembly: Option<MaterialPlan>,
    },
    Digivolve {
        #[serde(rename = "permanentId")]
        permanent_id: String,
        #[serde(rename = "instanceId")]
        instance_id: String,
        #[serde(rename = "useBlastDigivolve", default)]
        use_blast_digivolve: Option<bool>,
    },
    DnaDigivolve {
        #[serde(rename = "materialPermanentIds")]
        material_permanent_ids: Vec<String>,
        #[serde(rename = "instanceId")]
        instance_id: String,
    },
    AppFusion {
        #[serde(rename = "permanentId")]
        permanent_id: String,
        #[serde(rename = "instanceId")]
        instance_id: String,
        #[serde(rename = "linkedInstanceId")]
        linked_instance_id: String,
    },
    LinkCard {
        #[serde(rename = "instanceId")]
        instance_id: String,
        #[serde(rename = "targetPermanentId")]
        target_permanent_id: String,
    },
    ActivateEffect {
        #[serde(rename = "sourceInstanceId")]
        source_instance_id: String,
        #[serde(rename = "effectKey")]
        effect_key: String,
    },
    Attack {
        #[serde(rename = "attackerPermanentId")]
        attacker_permanent_id: String,
        target: AegisAttackTarget,
        #[serde(default)]
        vortex: Option<bool>,
    },
    DeclareBlock {
        #[serde(rename = "blockerPermanentId")]
        blocker_permanent_id: String,
    },
    DeclineBlock,
    RespondCounter {
        #[serde(rename = "sourceInstanceId", default)]
        source_instance_id: Option<String>,
        #[serde(rename = "effectKey", default)]
        effect_key: Option<String>,
    },
    RespondAlliance {
        #[serde(rename = "allyPermanentId", default)]
        ally_permanent_id: Option<String>,
    },
    RespondEvade {
        #[serde(rename = "permanentId")]
        permanent_id: String,
        accept: bool,
    },
    RespondBarrier {
        #[serde(rename = "permanentId")]
        permanent_id: String,
        accept: bool,
    },
    RespondDecision {
        #[serde(rename = "decisionId")]
        decision_id: String,
        response: AegisDecisionResponse,
    },
    Surrender,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MaterialPlan {
    #[serde(rename = "materialInstanceIds", default)]
    pub material_instance_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AegisAttackTarget {
    Player,
    Permanent {
        #[serde(rename = "permanentId")]
        permanent_id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AegisDecisionResponse {
    Optional {
        accept: bool,
    },
    ChooseTargets {
        #[serde(rename = "instanceIds")]
        instance_ids: Vec<String>,
    },
    SelectCards {
        #[serde(rename = "instanceIds")]
        instance_ids: Vec<String>,
    },
    OrderCards {
        order: Vec<String>,
        #[serde(default)]
        direction: Option<String>,
    },
    OrderTriggers {
        order: Vec<String>,
        #[serde(rename = "optionalAnswers", default)]
        optional_answers: HashMap<String, bool>,
    },
    ChooseOption {
        #[serde(rename = "optionIndex")]
        option_index: usize,
    },
}

#[derive(Debug, Clone)]
pub struct NormalizedTrace {
    pub start: TraceStart,
    pub rows: Vec<TraceRow>,
    pub end: Option<TraceEnd>,
}

pub fn parse_trace<R: BufRead>(reader: R) -> Result<NormalizedTrace, String> {
    let mut start: Option<TraceStart> = None;
    let mut end: Option<TraceEnd> = None;
    let mut rows = Vec::new();

    for (line_no, line) in reader.lines().enumerate() {
        let line = line.map_err(|e| format!("line {}: IO error: {e}", line_no + 1))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let row: TraceRow = serde_json::from_str(trimmed)
            .map_err(|e| format!("line {}: JSON parse error: {e}", line_no + 1))?;
        match &row {
            TraceRow::MatchStart(s) => start = Some(s.clone()),
            TraceRow::MatchEnd(e) => end = Some(e.clone()),
            _ => rows.push(row),
        }
    }

    let start = start.ok_or_else(|| "missing match_start header row".to_string())?;
    Ok(NormalizedTrace { start, rows, end })
}
