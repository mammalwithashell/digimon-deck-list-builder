//! Observation output port — read-only projection of `Game` into RL tensors.
//!
//! This module is the engine's sole observation/output-port boundary: every
//! entry point takes an immutable `&Game` and returns a tensor; nothing here
//! mutates game state. The rules core does NOT depend on this module — the
//! dependency points only inward (observation → core). The per-profile tensor
//! builders (`tensor`, `tensor_v1`, `tensor_v2_full`, `tensor_v2_lite`,
//! `tensor_v2_lite_deck`) are submodules here; their public paths are
//! preserved at the crate root via `pub use` re-exports in `lib.rs`
//! (`crate::tensor`, …) so the PyO3 and Tauri consumers are unaffected.
//! Layout/spec data lives in the sibling `crate::tensor_profiles`.

pub mod tensor;
pub mod tensor_v1;
pub mod tensor_v2_full;
pub mod tensor_v2_lite;
pub mod tensor_v2_lite_deck;
pub mod tensor_v3;
pub mod tensor_v4;
mod card_choice;

use crate::card_registry::CardRegistry;
use crate::enums::PlayerId;
use crate::game::Game;
use crate::tensor_profiles::{
    all_profile_ids, profile_by_id, TensorProfile, COMPACT_V1_LEGACY_PROFILE_ID,
    STANDARD_COMPACT_V1_PROFILE_ID, STANDARD_FULL_V2_PROFILE_ID, STANDARD_LITE_DECK_V2_PROFILE_ID,
    STANDARD_LITE_V2_PROFILE_ID, STANDARD_V1_LEGACY_PROFILE_ID, STANDARD_V3_PROFILE_ID,
    STANDARD_V4_PROFILE_ID, V2_LITE_TRANSITION_PROFILE_ID,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObservationProfileId {
    StandardCompactV1,
    StandardLiteV2,
    StandardLiteDeckV2,
    StandardFullV2,
    StandardV3,
    StandardV4,
}

impl ObservationProfileId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StandardCompactV1 => STANDARD_COMPACT_V1_PROFILE_ID,
            Self::StandardLiteV2 => STANDARD_LITE_V2_PROFILE_ID,
            Self::StandardLiteDeckV2 => STANDARD_LITE_DECK_V2_PROFILE_ID,
            Self::StandardFullV2 => STANDARD_FULL_V2_PROFILE_ID,
            Self::StandardV3 => STANDARD_V3_PROFILE_ID,
            Self::StandardV4 => STANDARD_V4_PROFILE_ID,
        }
    }
}

pub fn default_observation_profile() -> ObservationProfileId {
    ObservationProfileId::StandardLiteDeckV2
}

pub fn parse_observation_profile(raw: &str) -> Result<ObservationProfileId, String> {
    match raw.trim() {
        STANDARD_COMPACT_V1_PROFILE_ID
        | STANDARD_V1_LEGACY_PROFILE_ID
        | COMPACT_V1_LEGACY_PROFILE_ID => Ok(ObservationProfileId::StandardCompactV1),
        STANDARD_LITE_V2_PROFILE_ID | V2_LITE_TRANSITION_PROFILE_ID => {
            Ok(ObservationProfileId::StandardLiteV2)
        }
        STANDARD_LITE_DECK_V2_PROFILE_ID => Ok(ObservationProfileId::StandardLiteDeckV2),
        STANDARD_FULL_V2_PROFILE_ID => Ok(ObservationProfileId::StandardFullV2),
        STANDARD_V3_PROFILE_ID => Ok(ObservationProfileId::StandardV3),
        STANDARD_V4_PROFILE_ID => Ok(ObservationProfileId::StandardV4),
        other => Err(format!("unknown observation profile: {other}")),
    }
}

pub fn list_observation_profiles() -> Vec<&'static str> {
    all_profile_ids()
}

pub fn observation_layout(profile: ObservationProfileId) -> TensorProfile {
    profile_by_id(profile.as_str()).expect("registered observation profile")
}

pub fn build_observation_tensor(
    game: &Game,
    player_id: PlayerId,
    registry: &CardRegistry,
    profile: ObservationProfileId,
) -> Vec<f32> {
    match profile {
        ObservationProfileId::StandardCompactV1 => {
            crate::tensor_v1::build_tensor_standard_compact_v1(game, player_id, registry)
        }
        ObservationProfileId::StandardLiteV2 => {
            crate::tensor_v2_lite::build_tensor_standard_lite_v2(game, player_id, registry)
        }
        ObservationProfileId::StandardLiteDeckV2 => {
            crate::tensor_v2_lite_deck::build_tensor_standard_lite_deck_v2(
                game, player_id, registry,
            )
        }
        ObservationProfileId::StandardFullV2 => {
            crate::tensor_v2_full::build_tensor_standard_full_v2(game, player_id, registry)
        }
        ObservationProfileId::StandardV3 => {
            crate::tensor_v3::build_tensor_standard_v3(game, player_id, registry)
        }
        ObservationProfileId::StandardV4 => {
            crate::tensor_v4::build_tensor_standard_v4(game, player_id, registry)
        }
    }
}

/// Reuse a legal mask already computed for this exact game state and observer.
/// Callers must not pass a mask from another world, player, phase or earlier state.
/// This only changes projection work; the mask remains the engine's legality oracle.
pub fn build_observation_tensor_with_mask(
    game: &Game,
    player_id: PlayerId,
    registry: &CardRegistry,
    profile: ObservationProfileId,
    mask: &[f32],
) -> Vec<f32> {
    assert_eq!(mask.len(), crate::action::ACTION_SPACE_SIZE);
    match profile {
        ObservationProfileId::StandardCompactV1 => {
            tensor_v1::build_tensor_standard_compact_v1(game, player_id, registry)
        }
        ObservationProfileId::StandardLiteV2 => {
            tensor_v2_lite::build_tensor_standard_lite_v2_with_mask(game, player_id, registry, mask)
        }
        ObservationProfileId::StandardLiteDeckV2 => {
            tensor_v2_lite_deck::build_tensor_standard_lite_deck_v2_with_mask(
                game, player_id, registry, mask,
            )
        }
        ObservationProfileId::StandardFullV2 => {
            tensor_v2_full::build_tensor_standard_full_v2_with_mask(game, player_id, registry, mask)
        }
        ObservationProfileId::StandardV3 => {
            tensor_v3::build_tensor_standard_v3_with_mask(game, player_id, registry, mask)
        }
        ObservationProfileId::StandardV4 => {
            tensor_v4::build_tensor_standard_v4_with_mask(game, player_id, registry, mask)
        }
    }
}
