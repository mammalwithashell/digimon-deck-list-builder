//! Compact, collision-free, entity-native `standard_v3` tensor profile (`5,890` floats).
//!
//! Compared to `standard_lite_deck_v2` (`9,874`) and `standard_lite_v2` (`9,434`),
//! `standard_v3` drops redundant static card fields (already baked into
//! `SharedCardEncoder`), dead zero padding, duplicated `decision_context`, and
//! opaque 4-limb `u64` internal IDs in `pending_choice_features`, cutting total
//! tensor size by **38–40%** while adding:
//! - Active combat context (`global_features[35..48]`) + direct
//!   `is_current_attacker` / `is_current_defender` flags on `permanent_slots`,
//! - 20 player-level floodgate / restriction & lingering DP-blanket features
//!   (`player_summary[2][8..28]`),
//! - `active_lingering_effects[8][8]` (`FloatingMassModifier` & `DynamicTriggeredGrant`
//!   with `source_card_id` embedded by `SharedCardEncoder` — e.g. EX4-074 Ruin Mode,
//!   BT25-059 / BT26-032 Ceresmon, EX1-068 Ice Wall!),
//! - Full non-Lv.3 floodgate / effect-suppression / protection flags on permanents
//!   (BT10-042 / BT24-040 Venusmon `CannotActivateWhenDigivolving/WhenAttacking`,
//!   `CannotBeAttackedBySecurityAttackChanged`, `CannotSuspend`, `CannotDigivolve`,
//!   removal/stack protections, granted triggered effects),
//! - `<Succession>`-aware & linked-card OPT tracking on BOTH own and opponent
//!   permanents (BT25-077 / BT26-080 Bacchusmon, BT25-059 / BT26-032 Ceresmon),
//! - `delay_armed`, `placed_this_turn`, `turn_played_delta`, `summoning_sick`,
//!   `effective_dp`, `dp_modifier_delta`, `effective_sa_delta`, `effective_level`,
//!   `is_digimon_now`, `cannot_be_blocked`, `facedown_source_count`, 2 visible
//!   `linked_card_id`s, and 16 active permanent modifier/keyword bits,
//! - Strict permutation equivariance (omits `slot / 14.0` from permanent headers),
//! - Fair-information remaining unseen / hand / trash decklist counts.

use crate::tensor_profiles::{
    TensorFieldKind, TensorProfile, TensorSection, TensorSectionKind, TensorSlotField,
    TensorSlotLayout,
};

pub const PROFILE_ID: &str = "standard_v3";
pub const GAME_MODE: &str = "standard";
pub const VERSION: u32 = 3;
pub const TENSOR_VERSION: u16 = 3;
pub const FEATURE_SCHEMA_VERSION: &str = "standard_v3.0";
// Pinned hash computed by `compute_layout_hash`; verified by
// `every_profile_has_schema_version_and_layout_hash`.
pub const LAYOUT_HASH: &str =
    "sha256:605585e672149a748e818a42808786cad3d12dbe79de01e3b3b08d695a95ef2a";

// ── Section Dimensions ────────────────────────────────────────────────────────

pub const GLOBAL_FEATURES_SIZE: usize = 48;

pub const PLAYER_SUMMARY_PLAYERS: usize = 2;
pub const PLAYER_SUMMARY_ROW_SIZE: usize = 28;
pub const PLAYER_SUMMARY_SIZE: usize = PLAYER_SUMMARY_PLAYERS * PLAYER_SUMMARY_ROW_SIZE; // 56

pub const LINGERING_EFFECT_ROWS: usize = 8;
pub const LINGERING_EFFECT_ROW_SIZE: usize = 8;
pub const LINGERING_EFFECTS_SIZE: usize = LINGERING_EFFECT_ROWS * LINGERING_EFFECT_ROW_SIZE; // 64

pub const PERMANENT_PLAYERS: usize = 2;
pub const PERMANENT_SLOTS_PER_PLAYER: usize = 15;
pub const PERMANENT_ROW_COUNT: usize = PERMANENT_PLAYERS * PERMANENT_SLOTS_PER_PLAYER;
pub const PERM_SOURCE_START_OFFSET: usize = 56;
pub const PERM_SOURCE_ENTRY_SIZE: usize = 3;
pub const PERM_MAX_SOURCES: usize = 12;
pub const PERMANENT_SLOT_SIZE: usize =
    PERM_SOURCE_START_OFFSET + PERM_MAX_SOURCES * PERM_SOURCE_ENTRY_SIZE; // 92
pub const PERMANENT_SLOTS_SIZE: usize = PERMANENT_ROW_COUNT * PERMANENT_SLOT_SIZE; // 2760

pub const OWN_HAND_ROWS: usize = 30;
pub const OWN_HAND_ROW_SIZE: usize = 12;
pub const OWN_HAND_SIZE: usize = OWN_HAND_ROWS * OWN_HAND_ROW_SIZE; // 360

pub const KNOWN_ZONE_ROWS: usize = 120;
pub const KNOWN_ZONE_ROW_SIZE: usize = 4;
pub const KNOWN_ZONE_SIZE: usize = KNOWN_ZONE_ROWS * KNOWN_ZONE_ROW_SIZE; // 480

pub const PENDING_CHOICE_ROWS: usize = 32;
pub const PENDING_CHOICE_ROW_SIZE: usize = 56;
pub const PENDING_CHOICE_SIZE: usize = PENDING_CHOICE_ROWS * PENDING_CHOICE_ROW_SIZE; // 1792

pub const DECKLIST_ROWS: usize = 55;
pub const DECKLIST_ROW_SIZE: usize = 6;
pub const DECKLIST_SIZE: usize = DECKLIST_ROWS * DECKLIST_ROW_SIZE; // 330

// ── Section Offsets ───────────────────────────────────────────────────────────

pub const OFF_GLOBAL_FEATURES: usize = 0;
pub const OFF_PLAYER_SUMMARY: usize = OFF_GLOBAL_FEATURES + GLOBAL_FEATURES_SIZE; // 48
pub const OFF_ACTIVE_LINGERING_EFFECTS: usize = OFF_PLAYER_SUMMARY + PLAYER_SUMMARY_SIZE; // 104
pub const OFF_PERMANENT_SLOTS: usize = OFF_ACTIVE_LINGERING_EFFECTS + LINGERING_EFFECTS_SIZE; // 168
pub const OFF_OWN_HAND: usize = OFF_PERMANENT_SLOTS + PERMANENT_SLOTS_SIZE; // 2928
pub const OFF_KNOWN_ZONE_CARDS: usize = OFF_OWN_HAND + OWN_HAND_SIZE; // 3288
pub const OFF_PENDING_CHOICE_FEATURES: usize = OFF_KNOWN_ZONE_CARDS + KNOWN_ZONE_SIZE; // 3768
pub const OFF_OWN_ORIGINAL_DECKLIST: usize = OFF_PENDING_CHOICE_FEATURES + PENDING_CHOICE_SIZE; // 5560
pub const TENSOR_SIZE: usize = OFF_OWN_ORIGINAL_DECKLIST + DECKLIST_SIZE; // 5890

// ── Global Feature Offsets (0..48) ────────────────────────────────────────────

pub const GLOBAL_TENSOR_VERSION_OFFSET: usize = 0;
pub const GLOBAL_TURN_COUNT_OFFSET: usize = 1;
pub const GLOBAL_RELATIVE_MEMORY_OFFSET: usize = 2;
pub const GLOBAL_CAN_HATCH_OFFSET: usize = 3;
pub const GLOBAL_CAN_MOVE_FROM_BREEDING_OFFSET: usize = 4;
pub const GLOBAL_CAN_PASS_OFFSET: usize = 5;
pub const GLOBAL_LEGAL_ACTION_COUNT_OFFSET: usize = 6;
pub const GLOBAL_IS_TURN_1_OFFSET: usize = 7;
pub const GLOBAL_PHASE_ONE_HOT_START: usize = 8; // 8..28 (20 phases)
pub const GLOBAL_TURN_PLAYER_OFFSET: usize = 28;
pub const GLOBAL_GAME_OVER_OFFSET: usize = 29;
pub const GLOBAL_WINNER_OFFSET: usize = 30;
pub const GLOBAL_HAS_PENDING_SELECTION_OFFSET: usize = 31;
pub const GLOBAL_SELECTING_PLAYER_OFFSET: usize = 32;
pub const GLOBAL_SELECTION_OPTIONAL_OFFSET: usize = 33;
pub const GLOBAL_SELECTION_VALID_COUNT_OFFSET: usize = 34;
// Active combat context (35..48)
pub const GLOBAL_IN_COMBAT_OFFSET: usize = 35;
pub const GLOBAL_ATTACKER_OWNER_OFFSET: usize = 36;
pub const GLOBAL_ATTACKER_SLOT_OFFSET: usize = 37;
pub const GLOBAL_DEFENDER_IS_SECURITY_OFFSET: usize = 38;
pub const GLOBAL_DEFENDER_SLOT_OFFSET: usize = 39;
pub const GLOBAL_IS_BLOCKED_OFFSET: usize = 40;
pub const GLOBAL_ATTACKER_DP_OFFSET: usize = 41;
pub const GLOBAL_DEFENDER_DP_OFFSET: usize = 42;
pub const GLOBAL_COMBAT_DP_ADVANTAGE_OFFSET: usize = 43;
pub const GLOBAL_ATTACKER_SECURITY_CHECKS_OFFSET: usize = 44;
pub const GLOBAL_IS_VORTEX_OR_OVERCLOCK_OFFSET: usize = 45;
pub const GLOBAL_IN_BLOCK_OR_COUNTER_OFFSET: usize = 46;
pub const GLOBAL_IN_ALLIANCE_OFFSET: usize = 47;

// ── Player Summary Offsets (0..20 per player) ─────────────────────────────────

pub const PLAYER_DECK_OFFSET: usize = 0;
pub const PLAYER_EGG_DECK_OFFSET: usize = 1;
pub const PLAYER_HAND_OFFSET: usize = 2;
pub const PLAYER_SECURITY_OFFSET: usize = 3;
pub const PLAYER_TRASH_OFFSET: usize = 4;
pub const PLAYER_BATTLE_COUNT_OFFSET: usize = 5;
pub const PLAYER_HAS_BREEDING_OFFSET: usize = 6;
pub const PLAYER_RELATIVE_ID_OFFSET: usize = 7;
pub const PLAYER_MOD_CANNOT_GAIN_MEMORY_OFFSET: usize = 8;
pub const PLAYER_MOD_CANNOT_GAIN_MEMORY_EXCEPT_TAMERS_OFFSET: usize = 9;
pub const PLAYER_MOD_CANNOT_PLAY_DIGIMON_BY_EFFECT_OFFSET: usize = 10;
pub const PLAYER_MOD_CANNOT_PLAY_TAMER_BY_EFFECT_OFFSET: usize = 11;
pub const PLAYER_MOD_CANNOT_PLAY_FROM_HAND_OFFSET: usize = 12;
pub const PLAYER_MOD_CANNOT_PLAY_FROM_TRASH_OFFSET: usize = 13;
pub const PLAYER_MOD_CANNOT_REDUCE_PLAY_COST_OFFSET: usize = 14;
pub const PLAYER_MOD_CANNOT_REDUCE_DIGIVOLVE_COST_OFFSET: usize = 15;
pub const PLAYER_MOD_CANNOT_DRAW_BY_EFFECT_OFFSET: usize = 16;
pub const PLAYER_MOD_CANNOT_ADD_SECURITY_OFFSET: usize = 17;
pub const PLAYER_MOD_CANNOT_REDUCE_OPP_SECURITY_OFFSET: usize = 18;
pub const PLAYER_MOD_CANNOT_PLAY_DIGIMON_DP_CAP_OFFSET: usize = 19; // normalized cap / DP_NORM (0 if inactive)
pub const PLAYER_MOD_CANNOT_USE_OPTION_CARDS_OFFSET: usize = 20;
pub const PLAYER_MOD_CANNOT_ACTIVATE_ON_PLAY_OFFSET: usize = 21;
pub const PLAYER_MOD_CANNOT_ACTIVATE_WHEN_DIGIVOLVING_OFFSET: usize = 22;
pub const PLAYER_MOD_CANNOT_ACTIVATE_WHEN_ATTACKING_OFFSET: usize = 23;
pub const PLAYER_MOD_CANNOT_ACTIVATE_MAIN_OR_SEC_OFFSET: usize = 24;
pub const PLAYER_MOD_CANNOT_DIGIVOLVE_OR_TRASH_SEC_OFFSET: usize = 25;
pub const PLAYER_MOD_CANNOT_UNSUSPEND_PHASE_OFFSET: usize = 26;
pub const PLAYER_FLOATING_DP_DELTA_OFFSET: usize = 27; // sum of active floating ChangeDp blankets / DP_NORM

// ── Active Lingering Effect Offsets (0..8 per row, 8 rows) ────────────────────

pub const LINGERING_PRESENT_OFFSET: usize = 0;
pub const LINGERING_SOURCE_CARD_ID_OFFSET: usize = 1; // [CARD_ID]
pub const LINGERING_SOURCE_PLAYER_OFFSET: usize = 2; // +1 own, -1 opp
pub const LINGERING_AFFECTS_SIDE_OFFSET: usize = 3; // +1 own, -1 opp, 0 both/any
pub const LINGERING_DP_DELTA_OFFSET: usize = 4; // signed dp delta / DP_NORM
pub const LINGERING_IS_IMMUNITY_OR_PROTECTION_OFFSET: usize = 5;
pub const LINGERING_IS_RESTRICTION_OR_TRIGGER_OFFSET: usize = 6;
pub const LINGERING_TURNS_REMAINING_OFFSET: usize = 7;

// ── Permanent Slot Header Offsets (0..56; sources at 56..92) ──────────────────

pub const PERM_PRESENT_OFFSET: usize = 0;
pub const PERM_OWNER_OFFSET: usize = 1;
pub const PERM_IS_BATTLE_OFFSET: usize = 2;
pub const PERM_IS_BREEDING_OFFSET: usize = 3;
pub const PERM_TOP_CARD_ID_OFFSET: usize = 4; // [CARD_ID]
pub const PERM_BASE_DP_OFFSET: usize = 5;
pub const PERM_EFFECTIVE_DP_OFFSET: usize = 6;
pub const PERM_DP_MODIFIER_DELTA_OFFSET: usize = 7;
pub const PERM_SUSPENDED_OFFSET: usize = 8;
pub const PERM_SOURCE_COUNT_OFFSET: usize = 9;
pub const PERM_FACEDOWN_SOURCE_COUNT_OFFSET: usize = 10;
pub const PERM_HAS_FACEDOWN_SOURCE_OFFSET: usize = 11;
pub const PERM_LINKED_COUNT_OFFSET: usize = 12;
pub const PERM_LINKED_CARD_ID_0_OFFSET: usize = 13; // [CARD_ID]
pub const PERM_LINKED_CARD_ID_1_OFFSET: usize = 14; // [CARD_ID]
pub const PERM_OPT_TOTAL_OFFSET: usize = 15;
pub const PERM_OPT_USED_OFFSET: usize = 16;
pub const PERM_TURN_PLAYED_DELTA_OFFSET: usize = 17;
pub const PERM_PLACED_THIS_TURN_OFFSET: usize = 18;
pub const PERM_DELAY_ARMED_OFFSET: usize = 19;
pub const PERM_SUMMONING_SICK_OFFSET: usize = 20;
pub const PERM_EFFECTIVE_SA_DELTA_OFFSET: usize = 21;
pub const PERM_CAN_ATTACK_OFFSET: usize = 22;
pub const PERM_CAN_ACTIVATE_FIELD_MAIN_OFFSET: usize = 23;
pub const PERM_CAN_ACTIVATE_FIELD_OTHER_OFFSET: usize = 24;
pub const PERM_CAN_LINK_FROM_SLOT_OFFSET: usize = 25;
pub const PERM_CAN_PROMOTE_IF_BREEDING_OFFSET: usize = 26;
pub const PERM_IS_CURRENT_ATTACKER_OFFSET: usize = 27;
pub const PERM_IS_CURRENT_DEFENDER_OFFSET: usize = 28;
pub const PERM_MOD_CANNOT_ATTACK_OFFSET: usize = 29;
pub const PERM_MOD_CANNOT_BLOCK_OFFSET: usize = 30;
pub const PERM_MOD_CANNOT_UNSUSPEND_OFFSET: usize = 31;
pub const PERM_MOD_CANNOT_BE_DELETED_BATTLE_OFFSET: usize = 32;
pub const PERM_MOD_CANNOT_BE_DELETED_EFFECT_OFFSET: usize = 33;
pub const PERM_MOD_IMMUNE_OPP_EFFECTS_OFFSET: usize = 34;
pub const PERM_MOD_CAN_ATTACK_UNSUSPENDED_OFFSET: usize = 35;
pub const PERM_KW_BLOCKER_OFFSET: usize = 36;
pub const PERM_KW_RUSH_OFFSET: usize = 37;
pub const PERM_KW_JAMMING_OFFSET: usize = 38;
pub const PERM_KW_PIERCING_OFFSET: usize = 39;
pub const PERM_KW_REBOOT_OFFSET: usize = 40;
pub const PERM_KW_ALLIANCE_OFFSET: usize = 41;
pub const PERM_KW_RAID_OFFSET: usize = 42;
pub const PERM_KW_COLLISION_OFFSET: usize = 43;
pub const PERM_KW_VORTEX_OR_OVERCLOCK_OFFSET: usize = 44;
pub const PERM_EFFECTIVE_LEVEL_OFFSET: usize = 45;
pub const PERM_IS_DIGIMON_NOW_OFFSET: usize = 46;
pub const PERM_MOD_CANNOT_BE_BLOCKED_OFFSET: usize = 47;
pub const PERM_MOD_CANNOT_SUSPEND_OFFSET: usize = 48;
pub const PERM_MOD_CANNOT_DIGIVOLVE_OFFSET: usize = 49;
pub const PERM_MOD_CANNOT_ACTIVATE_WHEN_DIGIVOLVING_OFFSET: usize = 50;
pub const PERM_MOD_CANNOT_ACTIVATE_WHEN_ATTACKING_OFFSET: usize = 51;
pub const PERM_MOD_CANNOT_ACTIVATE_OTHER_EFFECTS_OFFSET: usize = 52;
pub const PERM_MOD_CANNOT_BE_ATTACKED_OR_TARGETED_OFFSET: usize = 53;
pub const PERM_MOD_REMOVAL_OR_STACK_PROTECTED_OFFSET: usize = 54;
pub const PERM_GRANTED_TRIGGERED_COUNT_OFFSET: usize = 55;

pub const PERM_SOURCE_CARD_ID_OFFSET: usize = 0; // [CARD_ID]
pub const PERM_SOURCE_OPT_STATE_OFFSET: usize = 1;
pub const PERM_SOURCE_DP_CONTRIBUTION_OFFSET: usize = 2;

// ── Own Hand Offsets (0..12 per row) ──────────────────────────────────────────

pub const OWN_HAND_PRESENT_OFFSET: usize = 0;
pub const OWN_HAND_CARD_ID_OFFSET: usize = 1; // [CARD_ID]
pub const OWN_HAND_CAN_PLAY_OFFSET: usize = 2;
pub const OWN_HAND_CAN_HAND_EFFECT_OFFSET: usize = 3;
pub const OWN_HAND_CAN_DIGIVOLVE_ANY_OFFSET: usize = 4;
pub const OWN_HAND_CAN_DNA_DIGIVOLVE_OFFSET: usize = 5;
pub const OWN_HAND_EFFECTIVE_PLAY_COST_OFFSET: usize = 6;
pub const OWN_HAND_MIN_DIGIVOLVE_COST_OFFSET: usize = 7;
pub const OWN_HAND_CAN_DIGIVOLVE_BREEDING_OFFSET: usize = 8;
pub const OWN_HAND_CAN_DIGIVOLVE_BATTLE_OFFSET: usize = 9;
pub const OWN_HAND_COST_REDUCTION_DELTA_OFFSET: usize = 10;
pub const OWN_HAND_CAN_COUNTER_OFFSET: usize = 11;

// ── Known Zone Offsets (0..4 per row) ─────────────────────────────────────────

pub const KNOWN_ZONE_PRESENT_OFFSET: usize = 0;
pub const KNOWN_ZONE_CARD_ID_OFFSET: usize = 1; // [CARD_ID]
pub const KNOWN_ZONE_OWNER_OFFSET: usize = 2;
pub const KNOWN_ZONE_POS_NORM_OFFSET: usize = 3;

// ── Pending Choice Offsets (0..56 per row) ────────────────────────────────────

pub const PENDING_PRESENT_OFFSET: usize = 0;
pub const PENDING_SELECTING_PLAYER_OFFSET: usize = 1;
pub const PENDING_NORM_ACTION_ID_OFFSET: usize = 2;
pub const PENDING_ROW_NORM_OFFSET: usize = 3;
pub const PENDING_TOTAL_ROWS_NORM_OFFSET: usize = 4;
pub const PENDING_RAW_ACTION_ID_OFFSET: usize = 5;
pub const PENDING_IS_OPTIONAL_OFFSET: usize = 6;
pub const PENDING_SOURCE_CARD_ID_OFFSET: usize = 7; // [CARD_ID]
pub const PENDING_TIMING_START: usize = 8; // 8..20 (12 buckets)
pub const PENDING_SOURCE_KIND_START: usize = 20; // 20..25 (Digimon, Tamer, Option, Rule, DigiEgg)
pub const PENDING_EFFECT_CATEGORIES_START: usize = 25; // 25..40 (15 category bits)
pub const PENDING_COUNT_COMMIT_OFFSET: usize = 40;
pub const PENDING_COUNT_PREV_OFFSET: usize = 41;
pub const PENDING_COUNT_NEXT_OFFSET: usize = 42;
pub const PENDING_COUNT_DECLARED_OFFSET: usize = 43;
pub const PENDING_COUNT_PAYABLE_OFFSET: usize = 44;
pub const PENDING_COUNT_HOST_OWNER_OFFSET: usize = 45;
pub const PENDING_COUNT_HOST_SLOT_OFFSET: usize = 46;
pub const PENDING_CARD_PRESENT_OFFSET: usize = 47;
pub const PENDING_CARD_COMMIT_OFFSET: usize = 48;
pub const PENDING_CARD_INSPECT_OFFSET: usize = 49;
pub const PENDING_CARD_NAV_DECLINE_OFFSET: usize = 50;
pub const PENDING_CARD_ZONE_OFFSET: usize = 51;
pub const PENDING_CARD_OWNER_OFFSET: usize = 52;
pub const PENDING_CARD_CARRIER_SLOT_OFFSET: usize = 53;
pub const PENDING_CARD_IDENTITY_VISIBLE_OFFSET: usize = 54;
pub const PENDING_CARD_ID_OFFSET: usize = 55; // [CARD_ID]

// ── Own Original Decklist Offsets (0..6 per row) ──────────────────────────────

pub const DECKLIST_PRESENT_OFFSET: usize = 0;
pub const DECKLIST_CARD_ID_OFFSET: usize = 1; // [CARD_ID]
pub const DECKLIST_ORIGINAL_COUNT_OFFSET: usize = 2;
pub const DECKLIST_REMAINING_UNSEEN_OFFSET: usize = 3;
pub const DECKLIST_IN_HAND_OFFSET: usize = 4;
pub const DECKLIST_IN_TRASH_OFFSET: usize = 5;

// ── Shapes & Sections ─────────────────────────────────────────────────────────

pub const SHAPE_GLOBAL_FEATURES: &[usize] = &[GLOBAL_FEATURES_SIZE];
pub const SHAPE_PLAYER_SUMMARY: &[usize] = &[PLAYER_SUMMARY_PLAYERS, PLAYER_SUMMARY_ROW_SIZE];
pub const SHAPE_ACTIVE_LINGERING_EFFECTS: &[usize] =
    &[LINGERING_EFFECT_ROWS, LINGERING_EFFECT_ROW_SIZE];
pub const SHAPE_PERMANENT_SLOTS: &[usize] = &[
    PERMANENT_PLAYERS,
    PERMANENT_SLOTS_PER_PLAYER,
    PERMANENT_SLOT_SIZE,
];
pub const SHAPE_OWN_HAND: &[usize] = &[OWN_HAND_ROWS, OWN_HAND_ROW_SIZE];
pub const SHAPE_KNOWN_ZONE_CARDS: &[usize] = &[KNOWN_ZONE_ROWS, KNOWN_ZONE_ROW_SIZE];
pub const SHAPE_PENDING_CHOICE_FEATURES: &[usize] = &[PENDING_CHOICE_ROWS, PENDING_CHOICE_ROW_SIZE];
pub const SHAPE_OWN_ORIGINAL_DECKLIST: &[usize] = &[DECKLIST_ROWS, DECKLIST_ROW_SIZE];

pub const SECTIONS: &[TensorSection] = &[
    TensorSection {
        id: "global_features",
        start: OFF_GLOBAL_FEATURES,
        len: GLOBAL_FEATURES_SIZE,
        shape: SHAPE_GLOBAL_FEATURES,
        kind: TensorSectionKind::Scalars,
    },
    TensorSection {
        id: "player_summary",
        start: OFF_PLAYER_SUMMARY,
        len: PLAYER_SUMMARY_SIZE,
        shape: SHAPE_PLAYER_SUMMARY,
        kind: TensorSectionKind::Scalars,
    },
    TensorSection {
        id: "active_lingering_effects",
        start: OFF_ACTIVE_LINGERING_EFFECTS,
        len: LINGERING_EFFECTS_SIZE,
        shape: SHAPE_ACTIVE_LINGERING_EFFECTS,
        kind: TensorSectionKind::StandardV3Rows,
    },
    TensorSection {
        id: "permanent_slots",
        start: OFF_PERMANENT_SLOTS,
        len: PERMANENT_SLOTS_SIZE,
        shape: SHAPE_PERMANENT_SLOTS,
        kind: TensorSectionKind::StandardV3Rows,
    },
    TensorSection {
        id: "own_hand",
        start: OFF_OWN_HAND,
        len: OWN_HAND_SIZE,
        shape: SHAPE_OWN_HAND,
        kind: TensorSectionKind::StandardV3Rows,
    },
    TensorSection {
        id: "known_zone_cards",
        start: OFF_KNOWN_ZONE_CARDS,
        len: KNOWN_ZONE_SIZE,
        shape: SHAPE_KNOWN_ZONE_CARDS,
        kind: TensorSectionKind::StandardV3Rows,
    },
    TensorSection {
        id: "pending_choice_features",
        start: OFF_PENDING_CHOICE_FEATURES,
        len: PENDING_CHOICE_SIZE,
        shape: SHAPE_PENDING_CHOICE_FEATURES,
        kind: TensorSectionKind::StandardV3Rows,
    },
    TensorSection {
        id: "own_original_decklist",
        start: OFF_OWN_ORIGINAL_DECKLIST,
        len: DECKLIST_SIZE,
        shape: SHAPE_OWN_ORIGINAL_DECKLIST,
        kind: TensorSectionKind::StandardV3Rows,
    },
];

pub const SLOT_HEADER_FIELDS: &[TensorSlotField] = &[
    TensorSlotField {
        id: "top_card_id",
        offset: PERM_TOP_CARD_ID_OFFSET,
        kind: TensorFieldKind::CardId,
    },
    TensorSlotField {
        id: "dp",
        offset: PERM_EFFECTIVE_DP_OFFSET,
        kind: TensorFieldKind::Scalar,
    },
    TensorSlotField {
        id: "suspended",
        offset: PERM_SUSPENDED_OFFSET,
        kind: TensorFieldKind::Scalar,
    },
    TensorSlotField {
        id: "opt_total",
        offset: PERM_OPT_TOTAL_OFFSET,
        kind: TensorFieldKind::Scalar,
    },
    TensorSlotField {
        id: "opt_used",
        offset: PERM_OPT_USED_OFFSET,
        kind: TensorFieldKind::Scalar,
    },
    TensorSlotField {
        id: "linked_count",
        offset: PERM_LINKED_COUNT_OFFSET,
        kind: TensorFieldKind::Scalar,
    },
    TensorSlotField {
        id: "source_count",
        offset: PERM_SOURCE_COUNT_OFFSET,
        kind: TensorFieldKind::Scalar,
    },
];

pub const SOURCE_FIELDS: &[TensorSlotField] = &[
    TensorSlotField {
        id: "card_id",
        offset: PERM_SOURCE_CARD_ID_OFFSET,
        kind: TensorFieldKind::CardId,
    },
    TensorSlotField {
        id: "opt_state",
        offset: PERM_SOURCE_OPT_STATE_OFFSET,
        kind: TensorFieldKind::Scalar,
    },
    TensorSlotField {
        id: "dp_contribution",
        offset: PERM_SOURCE_DP_CONTRIBUTION_OFFSET,
        kind: TensorFieldKind::Scalar,
    },
];

pub const SLOT_LAYOUT: TensorSlotLayout = TensorSlotLayout {
    size: PERMANENT_SLOT_SIZE,
    source_start: PERM_SOURCE_START_OFFSET,
    source_entry_size: PERM_SOURCE_ENTRY_SIZE,
    max_sources: PERM_MAX_SOURCES,
    header_fields: SLOT_HEADER_FIELDS,
    source_fields: SOURCE_FIELDS,
};

// 8 lingering + 30 * (1 top + 2 linked + 12 sources) + 30 hand + 120 known + 64 pending + 55 deck = 727
pub const CARD_ID_SLOT_COUNT: usize = LINGERING_EFFECT_ROWS
    + PERMANENT_ROW_COUNT * (3 + PERM_MAX_SOURCES)
    + OWN_HAND_ROWS
    + KNOWN_ZONE_ROWS
    + 2 * PENDING_CHOICE_ROWS
    + DECKLIST_ROWS;
pub const SCALAR_SLOT_COUNT: usize = TENSOR_SIZE - CARD_ID_SLOT_COUNT; // 5163

pub const PROFILE: TensorProfile = TensorProfile {
    id: PROFILE_ID,
    game_mode: GAME_MODE,
    version: VERSION,
    tensor_version: TENSOR_VERSION,
    feature_schema_version: FEATURE_SCHEMA_VERSION,
    layout_hash: LAYOUT_HASH,
    tensor_size: TENSOR_SIZE,
    field_slots: PERMANENT_SLOTS_PER_PLAYER,
    slot_size: PERMANENT_SLOT_SIZE,
    max_sources: PERM_MAX_SOURCES,
    slot_layout: SLOT_LAYOUT,
    card_id_slot_count: CARD_ID_SLOT_COUNT,
    scalar_slot_count: SCALAR_SLOT_COUNT,
    sections: SECTIONS,
};

pub fn positions_for_section(
    section: &TensorSection,
    card_positions: &mut Vec<usize>,
    scalar_positions: &mut Vec<usize>,
) {
    let mut card_markers = vec![false; section.len];
    let mut mark_card = |position: usize| {
        assert!(
            (section.start..section.start + section.len).contains(&position),
            "card position {position} is outside section {}",
            section.id
        );
        let local = position - section.start;
        assert!(
            !card_markers[local],
            "duplicate card position {position} in section {}",
            section.id
        );
        card_markers[local] = true;
        card_positions.push(position);
    };

    match section.id {
        "active_lingering_effects" => {
            for row in 0..LINGERING_EFFECT_ROWS {
                mark_card(
                    section.start
                        + row * LINGERING_EFFECT_ROW_SIZE
                        + LINGERING_SOURCE_CARD_ID_OFFSET,
                );
            }
        }
        "permanent_slots" => {
            for row in 0..PERMANENT_ROW_COUNT {
                let row_base = section.start + row * PERMANENT_SLOT_SIZE;
                mark_card(row_base + PERM_TOP_CARD_ID_OFFSET);
                mark_card(row_base + PERM_LINKED_CARD_ID_0_OFFSET);
                mark_card(row_base + PERM_LINKED_CARD_ID_1_OFFSET);
                for source_index in 0..PERM_MAX_SOURCES {
                    mark_card(
                        row_base
                            + PERM_SOURCE_START_OFFSET
                            + source_index * PERM_SOURCE_ENTRY_SIZE
                            + PERM_SOURCE_CARD_ID_OFFSET,
                    );
                }
            }
        }
        "own_hand" => {
            for row in 0..OWN_HAND_ROWS {
                mark_card(section.start + row * OWN_HAND_ROW_SIZE + OWN_HAND_CARD_ID_OFFSET);
            }
        }
        "known_zone_cards" => {
            for row in 0..KNOWN_ZONE_ROWS {
                mark_card(section.start + row * KNOWN_ZONE_ROW_SIZE + KNOWN_ZONE_CARD_ID_OFFSET);
            }
        }
        "pending_choice_features" => {
            for row in 0..PENDING_CHOICE_ROWS {
                mark_card(
                    section.start + row * PENDING_CHOICE_ROW_SIZE + PENDING_SOURCE_CARD_ID_OFFSET,
                );
                mark_card(section.start + row * PENDING_CHOICE_ROW_SIZE + PENDING_CARD_ID_OFFSET);
            }
        }
        "own_original_decklist" => {
            for row in 0..DECKLIST_ROWS {
                mark_card(section.start + row * DECKLIST_ROW_SIZE + DECKLIST_CARD_ID_OFFSET);
            }
        }
        _ => panic!("unsupported standard_v3 row section {}", section.id),
    }

    drop(mark_card);
    for (offset, is_card) in card_markers.iter().enumerate() {
        if !is_card {
            scalar_positions.push(section.start + offset);
        }
    }
}
