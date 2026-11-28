use crate::tensor_profiles::{TensorProfile, TensorSection, TensorSectionKind};

use super::{v2_lite, v2_lite_deck};

pub const PROFILE_ID: &str = "standard_v3";
pub const GAME_MODE: &str = v2_lite::GAME_MODE;
pub const VERSION: u32 = 3;
pub const TENSOR_VERSION: u16 = 3;
pub const FEATURE_SCHEMA_VERSION: &str = "standard_v3.0";
// Computed by `compute_layout_hash` over `standard_v3`'s canonical sections and
// card/scalar positions; verified by `every_profile_has_schema_version_and_layout_hash`.
pub const LAYOUT_HASH: &str =
    "sha256:a2485a6ba260a4774e3d46eb3024c972ef0d3612235cb90f5a26f69eedbecfef";

pub const DECKLIST_ROWS: usize = v2_lite_deck::DECKLIST_ROWS;
pub const DECKLIST_ROW_SIZE: usize = v2_lite_deck::DECKLIST_ROW_SIZE;
pub const DECKLIST_SIZE: usize = v2_lite_deck::DECKLIST_SIZE;
pub const DECKLIST_CARD_ID_OFFSET: usize = v2_lite_deck::DECKLIST_CARD_ID_OFFSET;
pub const DECKLIST_REMAINING_UNSEEN_OFFSET: usize = 5;
pub const DECKLIST_IN_HAND_OFFSET: usize = 6;
pub const DECKLIST_IN_TRASH_OFFSET: usize = 7;

// Compact trailing headroom (`128` vs `256` in `standard_lite_deck_v2`) yields a
// strictly unique `TENSOR_SIZE = 9746` across all registered profiles so
// shape-based lookup never collides with `standard_lite_deck_v2` (`9874`).
pub const RESERVED_SIZE: usize = 128;

pub const OFF_GLOBAL_FEATURES: usize = v2_lite_deck::OFF_GLOBAL_FEATURES;
pub const OFF_PLAYER_SUMMARY: usize = v2_lite_deck::OFF_PLAYER_SUMMARY;
pub const OFF_PERMANENT_SLOTS: usize = v2_lite_deck::OFF_PERMANENT_SLOTS;
pub const OFF_OWN_HAND: usize = v2_lite_deck::OFF_OWN_HAND;
pub const OFF_KNOWN_ZONE_CARDS: usize = v2_lite_deck::OFF_KNOWN_ZONE_CARDS;
pub const OFF_DECISION_CONTEXT: usize = v2_lite_deck::OFF_DECISION_CONTEXT;
pub const OFF_PENDING_CHOICE_FEATURES: usize = v2_lite_deck::OFF_PENDING_CHOICE_FEATURES;
pub const OFF_OWN_ORIGINAL_DECKLIST: usize = v2_lite_deck::OFF_OWN_ORIGINAL_DECKLIST;
pub const OFF_RESERVED: usize = v2_lite_deck::OFF_RESERVED;
pub const TENSOR_SIZE: usize = OFF_RESERVED + RESERVED_SIZE;

// New v3 global feature offsets (inside `global_features[64]`)
pub const GLOBAL_CAN_HATCH_OFFSET: usize = 3;
pub const GLOBAL_CAN_MOVE_FROM_BREEDING_OFFSET: usize = 4;
pub const GLOBAL_CAN_PASS_OFFSET: usize = 5;
pub const GLOBAL_LEGAL_ACTION_COUNT_OFFSET: usize = 6;
pub const GLOBAL_IS_TURN_1_OFFSET: usize = 7;

// New v3 permanent header offsets (allocated inside unused `permanent_slots` header `0..63`)
pub const PERM_TURN_PLAYED_DELTA_OFFSET: usize = 27;
pub const PERM_PLACED_THIS_TURN_OFFSET: usize = 28;
pub const PERM_DELAY_ARMED_OFFSET: usize = 29;
pub const PERM_SUMMONING_SICK_OFFSET: usize = 30;
pub const PERM_EFFECTIVE_DP_OFFSET: usize = 31;
pub const PERM_EFFECTIVE_SA_DELTA_OFFSET: usize = 32;
pub const PERM_CAN_ATTACK_OFFSET: usize = 33;
pub const PERM_CAN_ACTIVATE_FIELD_MAIN_OFFSET: usize = 34;
pub const PERM_CAN_ACTIVATE_FIELD_OTHER_OFFSET: usize = 35;
pub const PERM_CAN_LINK_FROM_SLOT_OFFSET: usize = 36;
pub const PERM_CAN_PROMOTE_IF_BREEDING_OFFSET: usize = 37;
pub const PERM_MODIFIER_FLAGS_START: usize = 38;
pub const PERM_MOD_CANNOT_ATTACK_OFFSET: usize = 38;
pub const PERM_MOD_CANNOT_BLOCK_OFFSET: usize = 39;
pub const PERM_MOD_CANNOT_UNSUSPEND_OFFSET: usize = 40;
pub const PERM_MOD_CANNOT_BE_DELETED_BATTLE_OFFSET: usize = 41;
pub const PERM_MOD_CANNOT_BE_DELETED_EFFECT_OFFSET: usize = 42;
pub const PERM_MOD_IMMUNE_OPP_EFFECTS_OFFSET: usize = 43;
pub const PERM_MOD_CAN_ATTACK_UNSUSPENDED_OFFSET: usize = 44;
pub const PERM_KW_BLOCKER_OFFSET: usize = 45;
pub const PERM_KW_RUSH_OFFSET: usize = 46;
pub const PERM_KW_JAMMING_OFFSET: usize = 47;
pub const PERM_KW_PIERCING_OFFSET: usize = 48;
pub const PERM_KW_REBOOT_OFFSET: usize = 49;
pub const PERM_KW_ALLIANCE_OFFSET: usize = 50;
pub const PERM_KW_RAID_OFFSET: usize = 51;
pub const PERM_KW_COLLISION_OFFSET: usize = 52;
pub const PERM_KW_VORTEX_OR_OVERCLOCK_OFFSET: usize = 53;
pub const PERM_HAS_FACEDOWN_SOURCE_OFFSET: usize = 54;
pub const PERM_DP_MODIFIER_DELTA_OFFSET: usize = 55;

// New v3 own_hand offsets (allocated inside unused `own_hand[30][32]` slots `23..31`)
pub const OWN_HAND_EFFECTIVE_PLAY_COST_OFFSET: usize = 23;
pub const OWN_HAND_MIN_DIGIVOLVE_COST_OFFSET: usize = 24;
pub const OWN_HAND_CAN_DIGIVOLVE_BREEDING_OFFSET: usize = 25;
pub const OWN_HAND_CAN_DIGIVOLVE_BATTLE_OFFSET: usize = 26;

// New v3 pending_choice offsets (inside `pending_choice_features[32][128]`)
pub const PENDING_RAW_ACTION_ID_OFFSET: usize = 5;
pub const PENDING_SOURCE_KIND_START: usize = 34;
pub const PENDING_SOURCE_KIND_DIGIEGG_OFFSET: usize = 38;

pub const SHAPE_GLOBAL_FEATURES: &[usize] = v2_lite_deck::SHAPE_GLOBAL_FEATURES;
pub const SHAPE_PLAYER_SUMMARY: &[usize] = v2_lite_deck::SHAPE_PLAYER_SUMMARY;
pub const SHAPE_PERMANENT_SLOTS: &[usize] = v2_lite_deck::SHAPE_PERMANENT_SLOTS;
pub const SHAPE_OWN_HAND: &[usize] = v2_lite_deck::SHAPE_OWN_HAND;
pub const SHAPE_KNOWN_ZONE_CARDS: &[usize] = v2_lite_deck::SHAPE_KNOWN_ZONE_CARDS;
pub const SHAPE_DECISION_CONTEXT: &[usize] = v2_lite_deck::SHAPE_DECISION_CONTEXT;
pub const SHAPE_PENDING_CHOICE_FEATURES: &[usize] = v2_lite_deck::SHAPE_PENDING_CHOICE_FEATURES;
pub const SHAPE_OWN_ORIGINAL_DECKLIST: &[usize] = v2_lite_deck::SHAPE_OWN_ORIGINAL_DECKLIST;
pub const SHAPE_RESERVED: &[usize] = &[RESERVED_SIZE];

pub const SECTIONS: &[TensorSection] = &[
    TensorSection {
        id: "global_features",
        start: OFF_GLOBAL_FEATURES,
        len: v2_lite::GLOBAL_FEATURES_SIZE,
        shape: SHAPE_GLOBAL_FEATURES,
        kind: TensorSectionKind::Scalars,
    },
    TensorSection {
        id: "player_summary",
        start: OFF_PLAYER_SUMMARY,
        len: v2_lite::PLAYER_SUMMARY_SIZE,
        shape: SHAPE_PLAYER_SUMMARY,
        kind: TensorSectionKind::Scalars,
    },
    TensorSection {
        id: "permanent_slots",
        start: OFF_PERMANENT_SLOTS,
        len: v2_lite::PERMANENT_SLOTS_SIZE,
        shape: SHAPE_PERMANENT_SLOTS,
        kind: TensorSectionKind::StandardLiteV2Rows,
    },
    TensorSection {
        id: "own_hand",
        start: OFF_OWN_HAND,
        len: v2_lite::OWN_HAND_SIZE,
        shape: SHAPE_OWN_HAND,
        kind: TensorSectionKind::StandardLiteV2Rows,
    },
    TensorSection {
        id: "known_zone_cards",
        start: OFF_KNOWN_ZONE_CARDS,
        len: v2_lite::KNOWN_ZONE_SIZE,
        shape: SHAPE_KNOWN_ZONE_CARDS,
        kind: TensorSectionKind::StandardLiteV2Rows,
    },
    TensorSection {
        id: "decision_context",
        start: OFF_DECISION_CONTEXT,
        len: v2_lite::DECISION_CONTEXT_SIZE,
        shape: SHAPE_DECISION_CONTEXT,
        kind: TensorSectionKind::Scalars,
    },
    TensorSection {
        id: "pending_choice_features",
        start: OFF_PENDING_CHOICE_FEATURES,
        len: v2_lite::PENDING_CHOICE_SIZE,
        shape: SHAPE_PENDING_CHOICE_FEATURES,
        kind: TensorSectionKind::StandardLiteV2Rows,
    },
    TensorSection {
        id: "own_original_decklist",
        start: OFF_OWN_ORIGINAL_DECKLIST,
        len: DECKLIST_SIZE,
        shape: SHAPE_OWN_ORIGINAL_DECKLIST,
        kind: TensorSectionKind::StandardLiteV2Rows,
    },
    TensorSection {
        id: "reserved",
        start: OFF_RESERVED,
        len: RESERVED_SIZE,
        shape: SHAPE_RESERVED,
        kind: TensorSectionKind::Scalars,
    },
];

pub const CARD_ID_SLOT_COUNT: usize = v2_lite_deck::CARD_ID_SLOT_COUNT;
pub const SCALAR_SLOT_COUNT: usize = TENSOR_SIZE - CARD_ID_SLOT_COUNT;

pub const PROFILE: TensorProfile = TensorProfile {
    id: PROFILE_ID,
    game_mode: GAME_MODE,
    version: VERSION,
    tensor_version: TENSOR_VERSION,
    feature_schema_version: FEATURE_SCHEMA_VERSION,
    layout_hash: LAYOUT_HASH,
    tensor_size: TENSOR_SIZE,
    field_slots: v2_lite::PERMANENT_SLOTS_PER_PLAYER,
    slot_size: v2_lite::PERMANENT_SLOT_SIZE,
    max_sources: v2_lite::PERM_MAX_SOURCES,
    slot_layout: v2_lite::SLOT_LAYOUT,
    card_id_slot_count: CARD_ID_SLOT_COUNT,
    scalar_slot_count: SCALAR_SLOT_COUNT,
    sections: SECTIONS,
};
