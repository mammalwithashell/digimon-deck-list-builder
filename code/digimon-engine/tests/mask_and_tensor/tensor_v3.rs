use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use digimon_dsl::compiled::{CompiledPlayerRef, CompiledPredicate};
use digimon_engine::card_data::CardData;
use digimon_engine::card_registry::CardRegistry;
use digimon_engine::card_source::CardSource;
use digimon_engine::debug_runner::DebugRunner;
use digimon_engine::enums::{EffectSourceKind, EffectTiming, Expiry, GamePhase, ModifierType};
use digimon_engine::game::Game;
use digimon_engine::modifiers::{
    EffectControllerFilter, EffectImmunityFilter, ModifierEntry, PlayerModifierEntry,
};
use digimon_engine::observation::{
    build_observation_tensor, parse_observation_profile, ObservationProfileId,
};
use digimon_engine::rules::Rules;
use digimon_engine::selection::{AttackState, AttackTarget, PendingAttack};
use digimon_engine::tensor::DP_NORM;
use digimon_engine::tensor_profiles::{
    profile_by_id,
    standard::{v2_lite_deck, v3},
    STANDARD_V3_PROFILE_ID,
};

fn load_cards() -> HashMap<String, CardData> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let path = manifest_dir.join("../../data/cards.json");
    CardData::load_from_file(&path).expect("load data/cards.json")
}

#[test]
fn standard_v3_profile_metadata_and_unique_size() {
    let p = profile_by_id(STANDARD_V3_PROFILE_ID).expect("standard_v3 registered");
    assert_eq!(p.id, "standard_v3");
    assert_eq!(p.version, 3);
    assert_eq!(p.tensor_version, 3);
    assert_eq!(p.feature_schema_version, "standard_v3.0");
    assert_eq!(p.tensor_size, 5890);
    assert_ne!(p.tensor_size, v2_lite_deck::TENSOR_SIZE);
    assert_eq!(p.card_id_slot_count, 727);
    assert_eq!(p.scalar_slot_count, 5163);
    assert_eq!(
        parse_observation_profile("standard_v3").unwrap(),
        ObservationProfileId::StandardV3
    );

    let (cards, scalars) = p.positions();
    assert_eq!(cards.len(), p.card_id_slot_count);
    assert_eq!(scalars.len(), p.scalar_slot_count);
    let card_set: BTreeSet<_> = cards.into_iter().collect();
    let scalar_set: BTreeSet<_> = scalars.into_iter().collect();
    assert!(card_set.is_disjoint(&scalar_set));
    let all: BTreeSet<_> = card_set.union(&scalar_set).copied().collect();
    assert_eq!(all, (0..p.tensor_size).collect());
}

#[test]
fn standard_v3_surfaces_combat_floodgates_linked_ids_modifiers_and_deck() {
    let db = load_cards();
    let registry = CardRegistry::from_cards(&db);

    let mut deck: Vec<String> = vec!["ST1-01".to_string(); 4];
    deck.extend(vec!["ST1-03".to_string(); 46]);
    deck.extend(vec!["ST1-07".to_string(); 4]);
    let game = Game::new(&[deck.clone(), deck], &db, Rules::standard(), Some(7)).unwrap();
    let mut runner = DebugRunner::wrap(game);
    runner.game.current_phase = GamePhase::Main;
    runner.game.turn_count = 3;
    let h0 = runner.place_on_field(0, "ST1-03", Some(1));
    let h1 = runner.place_on_field(1, "ST1-07", Some(1));

    // 1. Permanent DP + CannotUnsuspend modifier
    let before =
        build_observation_tensor(&runner.game, 0, &registry, ObservationProfileId::StandardV3);
    assert_eq!(before.len(), v3::TENSOR_SIZE);
    assert_eq!(before[0], 3.0);

    let base_dp0 = runner.game.players[0].battle_area[0]
        .base_dp(&runner.game.card_data)
        .unwrap_or(0);
    runner.game.modifiers.add(
        h0,
        ModifierEntry::simple(ModifierType::ChangeDp, 2000, Expiry::EndOfTurn, 0),
    );
    runner.game.modifiers.add(
        h1,
        ModifierEntry::simple(ModifierType::CannotUnsuspend, 0, Expiry::EndOfTurn, 0),
    );
    let after_perm_mods =
        build_observation_tensor(&runner.game, 0, &registry, ObservationProfileId::StandardV3);

    let p0_slot0 = v3::OFF_PERMANENT_SLOTS;
    assert!(
        (after_perm_mods[p0_slot0 + v3::PERM_EFFECTIVE_DP_OFFSET]
            - (base_dp0 + 2000) as f32 / DP_NORM)
            .abs()
            < 1e-5
    );
    assert!(
        (after_perm_mods[p0_slot0 + v3::PERM_DP_MODIFIER_DELTA_OFFSET] - 2000.0 / DP_NORM).abs()
            < 1e-5
    );
    let opp_slot0 =
        v3::OFF_PERMANENT_SLOTS + v3::PERMANENT_SLOTS_PER_PLAYER * v3::PERMANENT_SLOT_SIZE;
    assert_eq!(before[opp_slot0 + v3::PERM_MOD_CANNOT_UNSUSPEND_OFFSET], 0.0);
    assert_eq!(
        after_perm_mods[opp_slot0 + v3::PERM_MOD_CANNOT_UNSUSPEND_OFFSET],
        1.0
    );

    // 2. Player-level floodgate modifier (CannotGainMemoryByEffect + CannotPlayDigimonByEffect)
    assert_eq!(
        after_perm_mods[v3::OFF_PLAYER_SUMMARY + v3::PLAYER_MOD_CANNOT_GAIN_MEMORY_OFFSET],
        0.0
    );
    runner.game.modifiers.add_player_modifier(
        0,
        PlayerModifierEntry::simple(
            ModifierType::CannotGainMemoryByEffect,
            0,
            Expiry::EndOfTurn,
            Some(h1),
            1,
        ),
    );
    runner.game.modifiers.add_player_modifier(
        1,
        PlayerModifierEntry::simple(
            ModifierType::CannotPlayDigimonByEffect,
            0,
            Expiry::EndOfTurn,
            Some(h0),
            0,
        ),
    );
    let after_floodgate =
        build_observation_tensor(&runner.game, 0, &registry, ObservationProfileId::StandardV3);
    assert_eq!(
        after_floodgate[v3::OFF_PLAYER_SUMMARY + v3::PLAYER_MOD_CANNOT_GAIN_MEMORY_OFFSET],
        1.0
    );
    assert_eq!(
        after_floodgate[v3::OFF_PLAYER_SUMMARY
            + v3::PLAYER_SUMMARY_ROW_SIZE
            + v3::PLAYER_MOD_CANNOT_PLAY_DIGIMON_BY_EFFECT_OFFSET],
        1.0
    );

    // 3. Linked card identity swap (ST1-03 vs ST1-07, identical linked_count == 1)
    let link_a_idx = runner
        .game
        .card_data
        .iter()
        .position(|c| c.card_id == "ST1-03")
        .unwrap();
    let link_b_idx = runner
        .game
        .card_data
        .iter()
        .position(|c| c.card_id == "ST1-07")
        .unwrap();
    runner.game.players[0].battle_area[0]
        .linked_cards
        .push(CardSource::new(link_a_idx, 0, 9001));
    let with_link_a =
        build_observation_tensor(&runner.game, 0, &registry, ObservationProfileId::StandardV3);
    runner.game.players[0].battle_area[0].linked_cards[0] = CardSource::new(link_b_idx, 0, 9002);
    let with_link_b =
        build_observation_tensor(&runner.game, 0, &registry, ObservationProfileId::StandardV3);
    assert_ne!(
        with_link_a[p0_slot0 + v3::PERM_LINKED_CARD_ID_0_OFFSET],
        with_link_b[p0_slot0 + v3::PERM_LINKED_CARD_ID_0_OFFSET]
    );
    assert_eq!(
        with_link_a[p0_slot0 + v3::PERM_LINKED_CARD_ID_0_OFFSET],
        registry.get_index("ST1-03") as f32
    );

    // 4. Active combat context + is_current_attacker / is_current_defender
    runner.game.current_phase = GamePhase::BlockTiming;
    runner.game.pending_attack = Some(PendingAttack {
        attacker: h0,
        original_target: AttackTarget::Digimon(h1),
        effective_target: AttackTarget::Digimon(h1),
        effective_target_removed: false,
        is_blocked: false,
        blocker: None,
        is_vortex: false,
        is_overclock: false,
        declaration_committed: true,
        cancelled: false,
        battle_occurred: false,
        battle_defender_deleted: false,
        effect_battle_piercing_pending: false,
        security_check_started: false,
        return_phase: GamePhase::Main,
        state: AttackState::Declared,
        counter_depth: 0,
    });
    let in_combat =
        build_observation_tensor(&runner.game, 0, &registry, ObservationProfileId::StandardV3);
    assert_eq!(in_combat[v3::GLOBAL_IN_COMBAT_OFFSET], 1.0);
    assert_eq!(in_combat[v3::GLOBAL_ATTACKER_OWNER_OFFSET], 1.0);
    assert_eq!(in_combat[v3::GLOBAL_IN_BLOCK_OR_COUNTER_OFFSET], 1.0);
    assert_eq!(in_combat[p0_slot0 + v3::PERM_IS_CURRENT_ATTACKER_OFFSET], 1.0);
    assert_eq!(in_combat[opp_slot0 + v3::PERM_IS_CURRENT_DEFENDER_OFFSET], 1.0);

    // 5. Fair-information remaining unseen decklist count
    let deck_row0 = v3::OFF_OWN_ORIGINAL_DECKLIST;
    assert_eq!(in_combat[deck_row0 + v3::DECKLIST_PRESENT_OFFSET], 1.0);
    assert!(in_combat[deck_row0 + v3::DECKLIST_REMAINING_UNSEEN_OFFSET] > 0.0);
}

#[test]
fn standard_v3_surfaces_ruin_mode_venusmon_ceresmon_and_bacchusmon_succession_opt() {
    let db = load_cards();
    let registry = CardRegistry::from_cards(&db);

    let mut deck: Vec<String> = vec!["ST1-01".to_string(); 4];
    deck.extend(vec!["ST1-03".to_string(); 42]);
    deck.push("EX4-074".to_string()); // ShineGreymon: Ruin Mode
    deck.push("BT25-059".to_string()); // Ceresmon
    deck.push("BT25-077".to_string()); // Bacchusmon
    deck.push("BT26-080".to_string()); // Bacchusmon (<Succession ([Bacchusmon])>)
    let game = Game::new(&[deck.clone(), deck], &db, Rules::standard(), Some(19)).unwrap();
    let mut runner = DebugRunner::wrap(game);
    runner.game.current_phase = GamePhase::Main;
    runner.game.turn_count = 4;

    // 1. EX4-074 ShineGreymon: Ruin Mode lingering -5000 DP blanket installed by Player 1
    //    affecting Player 0 — verify Player 0 sees it EVEN WITH AN EMPTY BATTLE AREA!
    let ruin_data_idx = runner
        .game
        .card_data
        .iter()
        .position(|c| c.card_id == "EX4-074")
        .expect("EX4-074 in cards.json");
    let ruin_card = CardSource::new(ruin_data_idx, 1, 9101);
    let ruin_handle = ruin_card.handle();
    runner.game.players[1].trash.push(ruin_card);

    let mut ruin_filter = CompiledPredicate::default();
    ruin_filter.owner = Some(CompiledPlayerRef::Opponent);
    runner.game.add_floating_mass_modifier(
        ruin_filter,
        ModifierType::ChangeDp,
        -5000,
        ruin_handle,
        1,
        Expiry::EndOfOpponentsNextTurn,
        None,
        None,
    );

    // 2. BT25-059 Ceresmon lingering immunity blanket on Player 1's own suspended TS/Vegetation
    let ceres_data_idx = runner
        .game
        .card_data
        .iter()
        .position(|c| c.card_id == "BT25-059")
        .expect("BT25-059 in cards.json");
    let ceres_card = CardSource::new(ceres_data_idx, 1, 9102);
    let ceres_handle = ceres_card.handle();
    runner.game.players[1].trash.push(ceres_card);

    let mut ceres_filter = CompiledPredicate::default();
    ceres_filter.owner = Some(CompiledPlayerRef::You);
    runner.game.add_floating_mass_modifier(
        ceres_filter,
        ModifierType::CannotBeAffected,
        0,
        ceres_handle,
        1,
        Expiry::EndOfOpponentsTurn,
        Some(EffectImmunityFilter {
            source_kind: Some(EffectSourceKind::Digimon),
            controller: EffectControllerFilter::OpponentOnly,
        }),
        None,
    );

    // Player 0 has NO battle-area permanents yet, yet MUST see both blankets!
    assert!(runner.game.players[0].battle_area.is_empty());
    let obs_empty_board =
        build_observation_tensor(&runner.game, 0, &registry, ObservationProfileId::StandardV3);
    // Player 0's own summary row reports -5000 / DP_NORM floating DP debuff
    assert!(
        (obs_empty_board[v3::OFF_PLAYER_SUMMARY + v3::PLAYER_FLOATING_DP_DELTA_OFFSET]
            - (-5000.0 / DP_NORM))
            .abs()
            < 1e-5
    );
    // Lingering row 0 = EX4-074 Ruin Mode (-5000 DP targeting Player 0 = +1.0)
    let lg0 = v3::OFF_ACTIVE_LINGERING_EFFECTS;
    assert_eq!(obs_empty_board[lg0 + v3::LINGERING_PRESENT_OFFSET], 1.0);
    assert_eq!(
        obs_empty_board[lg0 + v3::LINGERING_SOURCE_CARD_ID_OFFSET],
        registry.get_index("EX4-074") as f32
    );
    assert_eq!(obs_empty_board[lg0 + v3::LINGERING_SOURCE_PLAYER_OFFSET], -1.0);
    assert_eq!(obs_empty_board[lg0 + v3::LINGERING_AFFECTS_SIDE_OFFSET], 1.0);
    assert!(
        (obs_empty_board[lg0 + v3::LINGERING_DP_DELTA_OFFSET] - (-5000.0 / DP_NORM)).abs() < 1e-5
    );
    // Lingering row 1 = BT25-059 Ceresmon immunity targeting Player 1 (-1.0)
    let lg1 = v3::OFF_ACTIVE_LINGERING_EFFECTS + v3::LINGERING_EFFECT_ROW_SIZE;
    assert_eq!(obs_empty_board[lg1 + v3::LINGERING_PRESENT_OFFSET], 1.0);
    assert_eq!(
        obs_empty_board[lg1 + v3::LINGERING_SOURCE_CARD_ID_OFFSET],
        registry.get_index("BT25-059") as f32
    );
    assert_eq!(obs_empty_board[lg1 + v3::LINGERING_AFFECTS_SIDE_OFFSET], -1.0);
    assert_eq!(
        obs_empty_board[lg1 + v3::LINGERING_IS_IMMUNITY_OR_PROTECTION_OFFSET],
        1.0
    );

    // 3. BT10-042 / BT24-040 Venusmon non-Lv.3 floodgate & effect-suppression flags
    let h0 = runner.place_on_field(0, "ST1-03", Some(2));
    runner.game.modifiers.add(
        h0,
        ModifierEntry::simple(
            ModifierType::CannotActivateWhenDigivolvingEffects,
            0,
            Expiry::EndOfOpponentsTurn,
            1,
        ),
    );
    runner.game.modifiers.add(
        h0,
        ModifierEntry::disable_effect(EffectTiming::WhenAttacking, Expiry::EndOfOpponentsTurn, 1),
    );
    runner.game.modifiers.add(
        h0,
        ModifierEntry::simple(ModifierType::CannotSuspend, 0, Expiry::EndOfOpponentsTurn, 1),
    );
    runner.game.modifiers.add_player_modifier(
        0,
        PlayerModifierEntry::simple(
            ModifierType::CannotUseOptionCards,
            0,
            Expiry::EndOfTurn,
            None,
            1,
        ),
    );
    runner.game.modifiers.add_player_modifier(
        0,
        PlayerModifierEntry::simple(
            ModifierType::CannotPlayDigimonWithDPAtMost,
            5000,
            Expiry::EndOfTurn,
            None,
            1,
        ),
    );

    // 4. Opponent OPT tracking with <Succession> (BT26-080 Bacchusmon over BT25-077 Bacchusmon)
    let opp_bacchus = runner.place_stack(1, &["BT25-077", "BT26-080"]);
    let before_opt_spent =
        build_observation_tensor(&runner.game, 0, &registry, ObservationProfileId::StandardV3);

    // Check Venusmon & player floodgates on Player 0
    let p0_slot0 = v3::OFF_PERMANENT_SLOTS;
    assert_eq!(
        before_opt_spent[p0_slot0 + v3::PERM_MOD_CANNOT_ACTIVATE_WHEN_DIGIVOLVING_OFFSET],
        1.0
    );
    assert_eq!(
        before_opt_spent[p0_slot0 + v3::PERM_MOD_CANNOT_ACTIVATE_WHEN_ATTACKING_OFFSET],
        1.0
    );
    assert_eq!(
        before_opt_spent[p0_slot0 + v3::PERM_MOD_CANNOT_SUSPEND_OFFSET],
        1.0
    );
    assert_eq!(
        before_opt_spent[v3::OFF_PLAYER_SUMMARY + v3::PLAYER_MOD_CANNOT_USE_OPTION_CARDS_OFFSET],
        1.0
    );
    assert!(
        (before_opt_spent[v3::OFF_PLAYER_SUMMARY
            + v3::PLAYER_MOD_CANNOT_PLAY_DIGIMON_DP_CAP_OFFSET]
            - (5000.0 / DP_NORM))
            .abs()
            < 1e-5
    );

    // Check opponent's BT26-080 Bacchusmon (<Succession> over BT25-077):
    // Both BT26-080's own [When Attacking][OPT] AND BT25-077's adopted [All Turns][OPT] must be counted!
    let opp_slot0 =
        v3::OFF_PERMANENT_SLOTS + v3::PERMANENT_SLOTS_PER_PLAYER * v3::PERMANENT_SLOT_SIZE;
    let total_opts = before_opt_spent[opp_slot0 + v3::PERM_OPT_TOTAL_OFFSET];
    let used_before = before_opt_spent[opp_slot0 + v3::PERM_OPT_USED_OFFSET];
    let src0_opt_before = before_opt_spent
        [opp_slot0 + v3::PERM_SOURCE_START_OFFSET + v3::PERM_SOURCE_OPT_STATE_OFFSET];
    assert!(
        total_opts >= 2.0,
        "expected >= 2 OPTs (BT26-080 top + BT25-077 adopted via Succession), got {total_opts}"
    );
    assert_eq!(used_before, 0.0);
    assert_eq!(
        src0_opt_before, 1.0,
        "BT25-077 adopted OPT under BT26-080 must show armed (1.0)"
    );

    // Spend BT25-077's adopted OPT on opponent's permanent and verify Player 0 immediately observes it!
    let under_card = runner.game.players[1].battle_area[opp_bacchus.index as usize].card_sources[0]
        .handle();
    let effects = runner
        .game
        .effect_registry
        .get("BT25-077")
        .expect("BT25-077 effects registered")
        .effects(under_card);
    let (slot, eff) = effects
        .iter()
        .enumerate()
        .find(|(_, e)| e.max_per_turn > 0 && !e.inherited)
        .expect("BT25-077 has top-scope [All Turns][OPT]");
    let base_key = eff.shared_opt_group.unwrap_or(slot as u8);
    let adopted_key = runner
        .game
        .opt_key_for_source(opp_bacchus, under_card, false, false, base_key);
    runner.game.players[1].battle_area[opp_bacchus.index as usize]
        .record_activation(under_card, adopted_key);

    let after_opt_spent =
        build_observation_tensor(&runner.game, 0, &registry, ObservationProfileId::StandardV3);
    assert_eq!(
        after_opt_spent[opp_slot0 + v3::PERM_OPT_USED_OFFSET],
        1.0,
        "Player 0 must see opponent's adopted Bacchusmon OPT transition to used"
    );
    assert_eq!(
        after_opt_spent
            [opp_slot0 + v3::PERM_SOURCE_START_OFFSET + v3::PERM_SOURCE_OPT_STATE_OFFSET],
        0.0,
        "BT25-077 adopted source opt_state must flip from 1.0 -> 0.0 when spent"
    );
}
