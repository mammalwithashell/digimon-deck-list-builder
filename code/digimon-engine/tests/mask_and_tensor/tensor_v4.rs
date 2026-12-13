use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use digimon_engine::card_data::CardData;
use digimon_engine::card_registry::CardRegistry;
use digimon_engine::debug_runner::DebugRunner;
use digimon_engine::enums::GamePhase;
use digimon_engine::observation::{
    build_observation_tensor, parse_observation_profile, ObservationProfileId,
};
use digimon_engine::tensor_profiles::{
    profile_by_id,
    standard::v4,
    STANDARD_V4_PROFILE_ID,
};

fn load_cards() -> HashMap<String, CardData> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let path = manifest_dir.join("../../data/cards.json");
    CardData::load_from_file(&path).expect("load data/cards.json")
}

#[test]
fn standard_v4_positions_cover_tensor_once_and_match_hash() {
    let profile = profile_by_id(STANDARD_V4_PROFILE_ID).expect("standard_v4 registered");
    assert_eq!(
        parse_observation_profile("standard_v4").unwrap(),
        ObservationProfileId::StandardV4
    );
    assert_eq!(profile.tensor_size, v4::TENSOR_SIZE);
    assert_eq!(profile.tensor_size, 6450);

    let (cards, scalars) = profile.positions();
    assert_eq!(cards.len(), profile.card_id_slot_count);
    assert_eq!(scalars.len(), profile.scalar_slot_count);
    assert_eq!(cards.len(), 775);
    assert_eq!(scalars.len(), 5675);

    let card_set: BTreeSet<usize> = cards.iter().copied().collect();
    let scalar_set: BTreeSet<usize> = scalars.iter().copied().collect();
    assert_eq!(card_set.len(), cards.len());
    assert_eq!(scalar_set.len(), scalars.len());
    assert!(card_set.is_disjoint(&scalar_set));

    let all: BTreeSet<usize> = card_set.union(&scalar_set).copied().collect();
    let expected: BTreeSet<usize> = (0..profile.tensor_size).collect();
    assert_eq!(all, expected);

    let computed = profile.layout_hash_with_schema_version_for_test(profile.feature_schema_version);
    println!("COMPUTED_V4_HASH={computed}");
    assert_eq!(profile.layout_hash, computed);
}

#[test]
fn standard_v4_surfaces_jupitermon_elecmon_host_link_and_armed_reaction() {
    let cards = load_cards();
    let registry = CardRegistry::from_cards(&cards);

    let mut runner = DebugRunner::builder()
        .add_card(cards["BT24-031"].clone())
        .add_card(cards["BT24-101"].clone())
        .add_card(cards["BT1-010"].clone())
        .dsl_card("BT24-031")
        .expect("BT24-031")
        .dsl_card("BT24-101")
        .expect("BT24-101")
        .deck(0, &["BT1-010"; 10])
        .deck(1, &["BT1-010"; 10])
        .security(0, &["BT1-010", "BT1-010"])
        .security(1, &["BT1-010"])
        .start();

    runner.game.turn_count = 5;
    runner.game.set_memory(3);
    runner.game.current_phase = GamePhase::Main;
    runner.place_stack(0, &["BT24-031", "BT24-101"]);
    runner.game.players[0].battle_area[0].turn_played = 3;

    // Before attacking: Elecmon's [When Attacking][OPT] AND Jupitermon's [All Turns][OPT] are both ready!
    let t_pre =
        build_observation_tensor(&runner.game, 0, &registry, ObservationProfileId::StandardV4);
    let p0 = v4::OFF_PERMANENT_SLOTS;
    assert_eq!(t_pre[p0 + v4::PERM_OPT_WHEN_ATTACKING_READY_OFFSET], 1.0);
    assert_eq!(t_pre[p0 + v4::PERM_OPT_REACTIVE_READY_OFFSET], 1.0);

    // Attack opponent security -> opens Elecmon optional prompt
    runner.game.decode_action(114, 0);
    assert!(runner.game.pending_selection.is_some());

    let t = build_observation_tensor(&runner.game, 0, &registry, ObservationProfileId::StandardV4);
    assert_eq!(t.len(), v4::TENSOR_SIZE);
    assert_eq!(t[v4::OFF_GLOBAL_FEATURES + v4::GLOBAL_TENSOR_VERSION_OFFSET], 4.0);

    // Global armed security-loss reaction (Jupitermon [All Turns]) must be lit!
    assert_eq!(
        t[v4::OFF_GLOBAL_FEATURES + v4::GLOBAL_OWN_ARMED_SEC_LOSS_REACTION_OFFSET],
        1.0
    );

    // Permanent 0 (Jupitermon) must be flagged as the pending prompt host AND reactive-ready!
    assert_eq!(t[p0 + v4::PERM_IS_PENDING_SOURCE_HOST_OFFSET], 1.0);
    assert_eq!(t[p0 + v4::PERM_OPT_REACTIVE_READY_OFFSET], 1.0);

    // Pending choice rows must carry Jupitermon as host_top_card_id and crisp accept/decline flags!
    let jup_idx = registry.get_index("BT24-101") as f32;
    let r0 = v4::OFF_PENDING_CHOICE_FEATURES;
    let r1 = v4::OFF_PENDING_CHOICE_FEATURES + v4::PENDING_CHOICE_ROW_SIZE;
    assert_eq!(t[r0 + v4::PENDING_IS_ACCEPT_OR_COMMIT_OFFSET], 1.0);
    assert_eq!(t[r0 + v4::PENDING_IS_DECLINE_OFFSET], 0.0);
    assert_eq!(t[r0 + v4::PENDING_SOURCE_HOST_OWNER_OFFSET], 1.0);
    assert_eq!(t[r0 + v4::PENDING_SOURCE_HOST_TOP_CARD_ID_OFFSET], jup_idx);

    assert_eq!(t[r1 + v4::PENDING_IS_ACCEPT_OR_COMMIT_OFFSET], 0.0);
    assert_eq!(t[r1 + v4::PENDING_IS_DECLINE_OFFSET], 1.0);
    assert_eq!(t[r1 + v4::PENDING_SOURCE_HOST_TOP_CARD_ID_OFFSET], jup_idx);
}

#[test]
fn standard_v4_surfaces_data_squad_tamer_fuel_and_hand_evo_chain() {
    let cards = load_cards();
    let registry = CardRegistry::from_cards(&cards);

    let mut runner = DebugRunner::builder()
        .add_card(cards["BT26-091"].clone()) // Yoshino Fujieda
        .add_card(cards["BT25-087"].clone()) // Thomas H. Norstein
        .add_card(cards["ST24-01"].clone())  // Koromon
        .add_card(cards["ST24-04"].clone())  // Agumon (Lv.3)
        .add_card(cards["ST24-05"].clone())  // GeoGreymon (Lv.4)
        .add_card(cards["BT27-030"].clone()) // MachGaogamon (Lv.5)
        .add_card(cards["BT1-010"].clone())
        .dsl_card("BT26-091")
        .expect("BT26-091")
        .dsl_card("BT25-087")
        .expect("BT25-087")
        .dsl_card("ST24-01")
        .expect("ST24-01")
        .dsl_card("ST24-04")
        .expect("ST24-04")
        .dsl_card("ST24-05")
        .expect("ST24-05")
        .dsl_card("BT27-030")
        .expect("BT27-030")
        .deck(0, &["BT1-010"; 10])
        .deck(1, &["BT1-010"; 10])
        .hand(0, &["ST24-05", "BT27-030"])
        .start();

    runner.game.turn_count = 3;
    runner.game.set_memory(2);
    runner.game.current_phase = GamePhase::Main;

    // Slot 0: Yoshino with 1 face-down source under her
    runner.place_stack(0, &["BT1-010", "BT26-091"]);
    runner.game.players[0].battle_area[0].card_sources[0].face_down = true;
    // Slot 1: Thomas H. Norstein (BeforePayCost digivolve reducer)
    runner.place_on_field(0, "BT25-087", Some(1));
    // Slot 2: Lv.3 Agumon with ST24-01 Koromon inherit
    runner.place_stack(0, &["ST24-01", "ST24-04"]);
    runner.game.players[0].battle_area[2].turn_played = 1;

    let t = build_observation_tensor(&runner.game, 0, &registry, ObservationProfileId::StandardV4);

    // Global armed tamer-trash reaction, cost reduction count, and hand evo chain
    assert_eq!(
        t[v4::OFF_GLOBAL_FEATURES + v4::GLOBAL_OWN_ARMED_TAMER_TRASH_REACTION_OFFSET],
        1.0
    );
    assert!(
        t[v4::OFF_GLOBAL_FEATURES + v4::GLOBAL_OWN_ARMED_COST_REDUCTION_COUNT_OFFSET] > 0.0
    );
    assert_eq!(
        t[v4::OFF_GLOBAL_FEATURES + v4::GLOBAL_OWN_HAND_HAS_EVO_CHAIN_OFFSET],
        1.0
    );

    // Slot 0 (Yoshino): tamer_fuel_armed + reactive_ready
    let p0 = v4::OFF_PERMANENT_SLOTS;
    assert_eq!(t[p0 + v4::PERM_TAMER_FUEL_ARMED_OFFSET], 1.0);
    assert_eq!(t[p0 + v4::PERM_OPT_REACTIVE_READY_OFFSET], 1.0);

    // Slot 1 (Thomas): cost_reduction_ready
    let p1 = v4::OFF_PERMANENT_SLOTS + v4::PERMANENT_SLOT_SIZE;
    assert_eq!(t[p1 + v4::PERM_OPT_COST_REDUCTION_READY_OFFSET], 1.0);

    // Slot 2 (Lv.3 Agumon + Koromon): when_attacking_ready + has_hand_evo_followup
    let p2 = v4::OFF_PERMANENT_SLOTS + 2 * v4::PERMANENT_SLOT_SIZE;
    assert_eq!(t[p2 + v4::PERM_OPT_WHEN_ATTACKING_READY_OFFSET], 1.0);
    assert_eq!(t[p2 + v4::PERM_HAS_HAND_EVO_FOLLOWUP_OFFSET], 1.0);

    // Hand 0 (Lv.4 GeoGreymon): has_next_level_in_hand == 1.0 (MachGaogamon Lv.5!)
    let h0 = v4::OFF_OWN_HAND;
    assert_eq!(t[h0 + v4::OWN_HAND_HAS_NEXT_LEVEL_IN_HAND_OFFSET], 1.0);
    // Hand 1 (Lv.5 MachGaogamon): can_chain_evo_this_turn == 1.0!
    let h1 = v4::OFF_OWN_HAND + v4::OWN_HAND_ROW_SIZE;
    assert_eq!(t[h1 + v4::OWN_HAND_CAN_CHAIN_EVO_THIS_TURN_OFFSET], 1.0);
}
