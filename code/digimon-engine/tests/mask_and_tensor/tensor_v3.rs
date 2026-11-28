//! Unit & behavioral tests for the `standard_v3` observation profile.

use std::path::Path;

use digimon_engine::card_data::CardData;
use digimon_engine::card_registry::CardRegistry;
use digimon_engine::enums::{Expiry, ModifierType};
use digimon_engine::game::Game;
use digimon_engine::modifiers::ModifierEntry;
use digimon_engine::observation::{
    build_observation_tensor, build_observation_tensor_with_mask, parse_observation_profile,
    ObservationProfileId,
};
use digimon_engine::rules::Rules;
use digimon_engine::tensor::DP_NORM;
use digimon_engine::tensor_profiles::standard::{v2_lite, v3};
use digimon_engine::tensor_profiles::{profile_by_id, STANDARD_V3_PROFILE_ID};
use digimon_engine::DebugRunner;

fn load_cards() -> std::collections::HashMap<String, CardData> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let path = manifest_dir.join("../../data/cards.json");
    CardData::load_from_file(&path).expect("load data/cards.json")
}

#[test]
fn standard_v3_profile_metadata_and_unique_size() {
    let profile = profile_by_id(STANDARD_V3_PROFILE_ID).expect("standard_v3 registered");
    assert_eq!(profile.id, "standard_v3");
    assert_eq!(profile.version, 3);
    assert_eq!(profile.tensor_version, 3);
    assert_eq!(profile.feature_schema_version, "standard_v3.0");
    assert_eq!(profile.tensor_size, 9746);
    assert_eq!(profile.card_id_slot_count, 659);
    assert_eq!(profile.scalar_slot_count, 9087);
    assert_eq!(
        parse_observation_profile("standard_v3").unwrap(),
        ObservationProfileId::StandardV3
    );

    let (cards, scalars) = profile.positions();
    assert_eq!(cards.len(), profile.card_id_slot_count);
    assert_eq!(scalars.len(), profile.scalar_slot_count);
    assert_eq!(cards.len() + scalars.len(), profile.tensor_size);
}

#[test]
fn standard_v3_surfaces_effective_dp_modifiers_and_remaining_deck() {
    let data = load_cards();
    let registry = CardRegistry::from_cards(&data);
    let mut deck1 = vec!["ST1-01".to_string(); 4];
    deck1.extend(vec!["ST1-03".to_string(); 50]);
    let deck2 = deck1.clone();

    let game = Game::new(&[deck1, deck2], &data, Rules::standard(), Some(7)).expect("new game");
    let mut runner = DebugRunner::wrap(game);
    runner.skip_mulligan();

    runner.game.turn_count = 3;
    let handle = runner.place_on_field(0, "ST1-03", Some(3));

    let obs_before = build_observation_tensor(
        &runner.game,
        0,
        &registry,
        ObservationProfileId::StandardV3,
    );
    assert_eq!(obs_before.len(), v3::TENSOR_SIZE);
    assert_eq!(obs_before[0], 3.0);

    let perm_base = v3::OFF_PERMANENT_SLOTS;
    assert_eq!(obs_before[perm_base + v3::PERM_PLACED_THIS_TURN_OFFSET], 1.0);
    assert_eq!(obs_before[perm_base + v3::PERM_SUMMONING_SICK_OFFSET], 1.0);
    assert_eq!(
        obs_before[perm_base + v3::PERM_MOD_CANNOT_UNSUSPEND_OFFSET],
        0.0
    );
    assert_eq!(obs_before[perm_base + v3::PERM_DP_MODIFIER_DELTA_OFFSET], 0.0);

    // Apply +2000 DP and CannotUnsuspend modifiers and advance turn.
    runner.game.modifiers.add(
        handle,
        ModifierEntry::simple(ModifierType::ChangeDp, 2000, Expiry::EndOfTurn, 0),
    );
    runner.game.modifiers.add(
        handle,
        ModifierEntry::simple(
            ModifierType::CannotUnsuspend,
            1,
            Expiry::EndOfOpponentsTurn,
            1,
        ),
    );
    runner.game.turn_count = 4;

    let obs_after = build_observation_tensor(
        &runner.game,
        0,
        &registry,
        ObservationProfileId::StandardV3,
    );
    assert_eq!(obs_after[perm_base + v3::PERM_PLACED_THIS_TURN_OFFSET], 0.0);
    assert_eq!(obs_after[perm_base + v3::PERM_SUMMONING_SICK_OFFSET], 0.0);
    assert_eq!(
        obs_after[perm_base + v3::PERM_MOD_CANNOT_UNSUSPEND_OFFSET],
        1.0
    );
    assert!(
        (obs_after[perm_base + v3::PERM_DP_MODIFIER_DELTA_OFFSET] - (2000.0 / DP_NORM)).abs()
            < 1e-5
    );
    assert!(
        obs_after[perm_base + v3::PERM_EFFECTIVE_DP_OFFSET]
            > obs_before[perm_base + v3::PERM_EFFECTIVE_DP_OFFSET]
    );

    // Verify with-mask fast path matches default builder identically.
    let mask = digimon_engine::action::build_action_mask(&runner.game, 0);
    let obs_masked = build_observation_tensor_with_mask(
        &runner.game,
        0,
        &registry,
        ObservationProfileId::StandardV3,
        &mask,
    );
    assert_eq!(obs_after, obs_masked);

    // Verify fair-info remaining decklist counts are populated and finite.
    let deck_row0 = v3::OFF_OWN_ORIGINAL_DECKLIST;
    assert_eq!(obs_after[deck_row0], 1.0);
    assert!(obs_after[deck_row0 + v3::DECKLIST_REMAINING_UNSEEN_OFFSET] >= 0.0);
    assert_eq!(v2_lite::PERMANENT_SLOT_SIZE, 99);
}
